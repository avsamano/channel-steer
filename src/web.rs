//! The HTTP side: Dispatcharr's tuner files, redirects, and two status pages.

use crate::abandoned::Cleaner;
use crate::config::{Close, Config, Mode};
use crate::copies::{self, Finder, Picture, Sign, Target};
use crate::dispatcharr::{Dispatcharr, root, row, stream_channel};
use crate::events::{self, Event, Schedule};
use crate::export;
use crate::guide::{self, Finished, ROWS, Repairer, Summary};
use crate::listing::{Listing, norm};
use crate::locals::{self, Locals, Lookup, Station};
use crate::matcher::{Verdict, compare};
use crate::order::{self, Channel, NOT_SORTED, Order, Renumber, SECTIONS};
use crate::probe::{self, Found, History, Prober, Tally};
use crate::refresh::{self, Made, Refresher};
use crate::scan::{Group, scan};
use crate::steer::Steerer;
use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{Method, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use regex::Regex;
use std::fmt::Write;
use std::sync::{Arc, LazyLock, Mutex};

/// Anyone running a changed version for others must point this at their own source.
const SOURCE: &str = "https://github.com/avsamano/channel-steer";

const STYLE: &str = ":root{color-scheme:light dark}body{font:15px/1.5 system-ui;margin:2rem auto;max-width:1000px;padding:0 1rem}\
nav{position:sticky;top:0;background:Canvas;display:flex;flex-wrap:wrap;gap:.25rem 1rem;padding:.75rem 0;border-bottom:1px solid #8885}\
nav a[aria-current]{color:inherit;font-weight:600;text-decoration:none}nav span{opacity:.7}nav span[hidden]{display:none}h1,h2{scroll-margin-top:4rem}\
table{border-collapse:collapse;width:100%}td,th{text-align:left;padding:.5rem;border-bottom:1px solid #8885;vertical-align:top}\
.jumps a{margin-right:.75rem;white-space:nowrap}.even{table-layout:fixed}.even th:nth-child(2){width:50%}@media(max-width:600px){.even{font-size:.85em}}.hit{background:#2a92}.sets tbody{border-top:3px solid #8888}footer{margin-top:2rem;opacity:.7}h3{margin-bottom:0}h3::first-letter{text-transform:uppercase}ul{margin-top:.25rem}small{opacity:.7}";

pub struct App {
    pub cfg: Arc<Config>,
    pub api: Arc<Dispatcharr>,
    pub steerer: Arc<Steerer>,
    pub scanning: tokio::sync::Mutex<()>,
    /// What the last guide Jellyfin downloaded looked like.
    pub repaired: Mutex<Option<Summary>>,
    pub schedule: Schedule,
    pub order: Order,
    pub locals: Lookup,
    pub cleaner: Arc<Cleaner>,
    pub prober: Arc<Prober>,
    pub refresher: Arc<Refresher>,
    pub finder: Arc<Finder>,
}

pub fn router(app: Arc<App>) -> Router {
    Router::new().fallback(handle).with_state(app)
}

async fn handle(State(app): State<Arc<App>>, req: Request) -> Response {
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let path = req.uri().path().to_string();
    let query = req.uri().query().map(|q| format!("?{q}")).unwrap_or_default();
    let mut res = if let Some(wanted) = stream_channel(&path) {
        // HEAD only asks for the content type. Nobody is tuning in.
        let look_only = *req.method() == Method::HEAD;
        let target = match (events::slot_of(&wanted), look_only) {
            (Some(slot), look_only) => match open_event(&app, slot, &wanted, look_only).await {
                Some(id) => id,
                None => return (StatusCode::NOT_FOUND, "Nothing is on this event channel right now").into_response(),
            },
            (None, true) => wanted.clone(),
            (None, false) => app.steerer.choose(&wanted).await,
        };
        if !look_only {
            app.prober.make_way(&target).await;
            // An event's channels come from the guide's teams, and home and away cameras differ.
            if events::slot_of(&wanted).is_none() {
                app.prober.doubt(&wanted, &target);
            }
            app.cleaner.picked(&app, &wanted, &target).await;
        }
        let to = format!("{}/proxy/ts/stream/{target}{query}", app.cfg.public);
        (StatusCode::FOUND, [(header::LOCATION, to)]).into_response()
    } else if path.starts_with("/hdhr/") && (path.ends_with(".json") || path.ends_with(".xml")) {
        let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("localhost").to_string();
        device(&app, &format!("{path}{query}"), &host).await
    } else if guide::is_guide(&path) {
        if req.method() == Method::HEAD {
            ([(header::CONTENT_TYPE, "application/xml")], "").into_response()
        } else {
            // Someone looking at it in a browser doesn't count as Jellyfin having it.
            let agent = req.headers().get(header::USER_AGENT).and_then(|a| a.to_str().ok()).unwrap_or("");
            let jellyfin = agent.starts_with("Jellyfin");
            send_guide(app.clone(), &path, &query, jellyfin).await
        }
    } else {
        match path.as_str() {
            "/why" => why(&app, &query).await,
            "/healthz" => "ok".into_response(),
            "/export/download" if req.method() == Method::GET => download(&app).await,
            other => match show(&app, other).await {
                Some(page) => page,
                None => problem("", "Not Found", StatusCode::NOT_FOUND, "There's no page here"),
            },
        }
    };
    res.headers_mut().insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    res
}

/// One of the pages in the menu that needs nothing but its address.
pub(crate) async fn show(app: &App, path: &str) -> Option<Response> {
    Some(match path {
        "/" => Html(home(app)).into_response(),
        "/on-now" => on_now(app).await,
        "/events" => events_page(app).await,
        "/channels" => channels_page(app).await,
        "/guide" => guide_page(app).await,
        "/streams" => Html(streams_page(app).await).into_response(),
        "/copies" => copies_page(app).await,
        "/checks" => Html(checks_page(app)).into_response(),
        "/export" => Html(export_page()).into_response(),
        _ => return None,
    })
}

fn export_page() -> String {
    page(
        "/export",
        "Export",
        "<p>Puts everything channel-steer knows into one ZIP file, so someone can look into a problem or review the results.</p>\
         <p><a href=\"/export/download\" download>Download the Export</a></p>\
         <p>It reads the whole guide first, so the download can take a minute or two to start.</p>\
         <h2>What's in It</h2><ul><li>Every page in the menu\
         <li>Every channel, with its group, number, and guide source<li>Two days of the guide, as Dispatcharr sends it<li>All check results, decisions, and streams, not only the latest\
         <li>Your settings and the latest log lines</ul>\
         <h2>What's Left Out</h2><p>API keys, web and network addresses, and your ZIP code. Provider logins are numbered instead of named.</p>\
         <p>It still has your channel, group, and guide source names, your local stations, and what was watched. Only give it to someone you trust with that.</p>",
    )
}

async fn download(app: &App) -> Response {
    match export::make(app).await {
        Ok(file) => {
            let name =
                chrono::Local::now().format("attachment; filename=\"channel-steer-%Y-%m-%d-%H%M.zip\"").to_string();
            let kind = "application/zip".to_string();
            ([(header::CONTENT_TYPE, kind), (header::CONTENT_DISPOSITION, name)], file).into_response()
        }
        Err(e) => {
            log::error!("couldn't make the export: {e}");
            let what = format!("Couldn't make the export: {e}");
            problem("/export", "Export", StatusCode::INTERNAL_SERVER_ERROR, &what)
        }
    }
}

/// Pass Dispatcharr's tuner files through with their addresses changed to ours.
async fn device(app: &App, path: &str, host: &str) -> Response {
    static ADDRESS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"https?://[^/"<\s]+/(hdhr|proxy/ts/stream)\b"#).unwrap());
    match app.api.raw(path).await {
        Ok((text, kind)) => {
            let text =
                ADDRESS.replace_all(&text, |c: &regex::Captures| format!("http://{host}/{}", &c[1])).into_owned();
            let ours = path.split('?').next() == Some(app.cfg.lineup_path.as_str());
            let (locals, _) = if ours { locals(app).await } else { (None, None) };
            let text = if ours { lineup(app, locals.as_ref(), &text, host).unwrap_or(text) } else { text };
            ([(header::CONTENT_TYPE, kind)], text).into_response()
        }
        Err(e) => {
            log::error!("Dispatcharr didn't answer {path}: {e}");
            (StatusCode::BAD_GATEWAY, "Dispatcharr isn't reachable").into_response()
        }
    }
}

/// The real channel to open for an event channel.
async fn open_event(app: &App, slot: usize, picked: &str, look_only: bool) -> Option<String> {
    let all = app.schedule.events();
    let now = chrono::Utc::now();
    let Some(event) = events::current(&all, slot, now) else {
        log::info!("event | {} has nothing on", events::channel_name(slot));
        return None;
    };
    if look_only {
        return event.channels.first().map(|(id, _)| id.clone());
    }
    let name = format!("{}: {}", events::channel_name(slot), event.full_title());
    app.steerer.choose_for_event(picked, &name, &event.channels, event.start <= now && now < event.stop).await
}

/// The viewer's local stations, if they're used for anything.
async fn locals(app: &App) -> (Option<Locals>, Option<String>) {
    if app.cfg.channel_order { app.locals.get(&app.cfg).await } else { (None, None) }
}

/// The lineup as Jellyfin gets it: in order, without hidden channels, and with the event channels on top.
fn lineup(app: &App, locals: Option<&Locals>, lineup: &str, host: &str) -> Option<String> {
    if !app.cfg.changes_lineup() && app.cfg.event_channels == 0 {
        return None;
    }
    let mut rows: Vec<serde_json::Value> = serde_json::from_str(lineup).ok()?;
    if app.cfg.changes_lineup() {
        let known: Vec<events::Row> = rows.iter().filter_map(row).collect();
        let mut channels = app.order.apply(&app.cfg, locals, &known).into_iter();
        rows.retain_mut(|r| {
            let Some(channel) = row(r).and_then(|_| channels.next()) else { return true };
            if channel.number != channel.old {
                for key in ["GuideNumber", "Guide_ID", "Station"] {
                    if r.get(key).is_some() {
                        r[key] = channel.number.clone().into();
                    }
                }
            }
            !channel.hidden
        });
        if app.cfg.channel_order {
            rows.sort_by(|a, b| sort_number(&number_of(a)).total_cmp(&sort_number(&number_of(b))));
        }
    }
    let real: Vec<events::Row> = rows.iter().map(|r| (number_of(r), String::new(), String::new())).collect();
    // Dispatcharr may ask for a video format in its links, so ask for the same one.
    let query =
        rows.first().and_then(|r| r["URL"].as_str()?.split_once('?')).map_or(String::new(), |(_, q)| format!("?{q}"));
    let mut out = vec![];
    for (slot, number) in events::numbers(&app.cfg, &real).into_iter().enumerate() {
        let Some(number) = number else {
            log::warn!("{} is left out, because a real channel has its number", events::channel_name(slot));
            continue;
        };
        out.push(serde_json::json!({
            "GuideNumber": number, "GuideName": events::channel_name(slot), "Guide_ID": number, "Station": number,
            "URL": format!("http://{host}/proxy/ts/stream/{}{query}", events::channel_id(slot)),
        }));
    }
    out.extend(rows);
    serde_json::to_string(&out).ok()
}

fn number_of(entry: &serde_json::Value) -> String {
    entry["GuideNumber"].as_str().unwrap_or("").to_string()
}

fn sort_number(number: &str) -> f64 {
    number.parse().unwrap_or(f64::MAX)
}

/// The numbers Jellyfin sees on real channels.
fn shown(channels: &[Channel]) -> Vec<events::Row> {
    channels.iter().filter(|c| !c.hidden).map(|c| (c.number.clone(), c.id.clone(), c.name.clone())).collect()
}

/// The lineup in the order Jellyfin gets it, with the hidden channels marked.
pub(crate) async fn ordered(app: &App, rows: &[events::Row]) -> Vec<Channel> {
    if app.cfg.changes_lineup() {
        app.order.apply(&app.cfg, locals(app).await.0.as_ref(), rows)
    } else {
        order::unchanged(rows)
    }
}

/// Every channel Jellyfin may know, with the number it has there.
pub async fn known_channels(app: &App) -> Result<Vec<events::Row>, String> {
    let rows = app.api.numbered().await?;
    let channels = ordered(app, &rows).await;
    let slots = events::numbers(&app.cfg, &shown(&channels)).into_iter().enumerate();
    let slots = slots.map(|(i, n)| (n.unwrap_or_default(), events::channel_id(i), events::channel_name(i)));
    // The ones it sees go last, because a hidden channel's number may belong to one of them now.
    let hidden = channels.iter().filter(|c| c.hidden).map(|c| (c.number.clone(), c.id.clone(), c.name.clone()));
    Ok(hidden.chain(shown(&channels)).chain(slots).collect())
}

/// What Jellyfin's guide would be made from now. None while Dispatcharr is reading a new one.
pub async fn made_from(app: &App) -> Result<Option<Made>, String> {
    let Some(guide) = app.api.guide_updated().await? else { return Ok(None) };
    let rows = app.api.numbered().await?;
    let cfg = &app.cfg;
    let channels = ordered(app, &rows).await;
    let settings = (env!("CARGO_PKG_VERSION"), cfg.event_channels, &cfg.event_first_number, cfg.list_once);
    Ok(Some(Made {
        settings: refresh::hash((settings, &cfg.favorite_teams, &cfg.never, &cfg.public, &cfg.lineup_path)),
        guide,
        channels: refresh::hash(shown(&channels)),
    }))
}

/// The channels Jellyfin can see, without dividers and games that aren't on.
pub async fn worth_checking(app: &App) -> Result<Vec<Target>, String> {
    let rows = app.api.numbered().await?;
    let channels = ordered(app, &rows).await;
    Ok(channels
        .into_iter()
        .filter(|c| !c.hidden && !order::is_empty(&c.name))
        .map(|c| Target { main: c.section.is_some() && sort_number(&c.number) < 1000.0, id: c.id, name: c.name })
        .collect())
}

/// Works out the event channels from the games found in the guide.
async fn plan(app: &App, found: Vec<events::Candidate>, slots: usize) -> Result<Vec<Event>, String> {
    let mut lineup = app.api.numbered().await?;
    lineup.retain(|(_, _, name)| !app.cfg.never_steer(name));
    let (before, favorites) = (app.schedule.events(), app.cfg.favorite_teams.clone());
    let rules = app.cfg.rules();
    tokio::task::spawn_blocking(move || {
        events::plan(found, &lineup, &before, slots, &favorites, rules, chrono::Utc::now())
    })
    .await
    .map_err(|e| e.to_string())
}

/// Pass the guide through, repairing it on the way.
async fn send_guide(app: Arc<App>, path: &str, query: &str, jellyfin: bool) -> Response {
    let ours = path.trim_end_matches('/') == guide::path_for(&app.cfg.lineup_path);
    // Read first, because a guide with the old numbers would put every listing on the wrong channel.
    let channels = match app.api.numbered().await {
        Ok(rows) if ours && app.cfg.changes_lineup() => app.order.apply(&app.cfg, locals(&app).await.0.as_ref(), &rows),
        Ok(rows) => order::unchanged(&rows),
        Err(_) if !app.cfg.changes_lineup() => vec![],
        Err(e) => {
            log::error!("Dispatcharr didn't answer {}: {e}", app.cfg.lineup_path);
            return (StatusCode::BAD_GATEWAY, "Dispatcharr isn't reachable").into_response();
        }
    };
    let numbers = (ours && app.cfg.changes_lineup()).then(|| Renumber::new(&channels));
    let mut from = match app.api.guide(&format!("{path}{query}")).await {
        Ok(r) => r,
        Err(e) => {
            log::error!("Dispatcharr didn't answer {path}: {e}");
            return (StatusCode::BAD_GATEWAY, "Dispatcharr isn't reachable").into_response();
        }
    };
    let made = if ours && jellyfin { app.refresher.made(&app).await } else { None };
    let once = listed_events(&app);
    // A few pieces at a time, so a slow reader doesn't fill memory.
    let (send, receive) = tokio::sync::mpsc::channel::<Result<Vec<u8>, std::io::Error>>(8);
    tokio::spawn(async move {
        let mut repairer = Repairer::new(false, app.cfg.event_channels > 0, &app.cfg.internal, &app.cfg.public)
            .renumber(numbers)
            .once(once);
        let result = async {
            while let Some(piece) = from.chunk().await.map_err(|e| root(&e))? {
                let out = repairer.push(&piece)?;
                if !out.is_empty() && send.send(Ok(out)).await.is_err() {
                    return Err("the download was canceled".to_string());
                }
            }
            let Finished { mut before_end, end_tag, candidates, summary } = repairer.finish()?;
            let mut planned = None;
            if app.cfg.event_channels > 0 {
                // Without them the guide is still worth having.
                match plan(&app, candidates, app.cfg.event_channels).await {
                    Ok(events) => {
                        before_end
                            .extend(events::xml(&events, &events::numbers(&app.cfg, &shown(&channels))).into_bytes());
                        planned = Some(events);
                    }
                    Err(e) => log::error!("the event channels are missing from this guide: {e}"),
                }
            }
            before_end.extend(end_tag);
            if send.send(Ok(before_end)).await.is_err() {
                return Err("the download was canceled".to_string());
            }
            if let Some(events) = planned {
                log::info!("event channels: {} games planned", events.len());
                app.schedule.save(events);
            }
            Ok(summary)
        }
        .await;
        match result {
            Ok(summary) => {
                log::info!("guide sent: {}", summary.counts());
                *app.repaired.lock().unwrap() = Some(summary);
                if let Some(made) = made {
                    app.refresher.sent(made);
                }
            }
            Err(e) => {
                log::error!("the guide wasn't sent completely: {e}");
                // Breaks the connection, so half a guide can't pass for a whole one.
                let _ = send.send(Err(std::io::Error::other(e))).await;
            }
        }
    });
    let pieces = futures_util::stream::unfold(receive, |mut r| async move { r.recv().await.map(|piece| (piece, r)) });
    ([(header::CONTENT_TYPE, "application/xml")], Body::from_stream(pieces)).into_response()
}

/// The games already on the event channels, if programs are only listed once.
fn listed_events(app: &App) -> Option<Vec<Event>> {
    app.cfg.list_once.then(|| if app.cfg.event_channels > 0 { app.schedule.events() } else { vec![] })
}

fn row_table(s: &Summary) -> String {
    let rows: String =
        (0..4).map(|i| format!("<tr><td>{}<td>{}<td>{}</tr>", ROWS[i], s.before[i], s.after[i])).collect();
    format!("<table><tr><th>Jellyfin's row<th>Listings before<th>Listings after</tr>{rows}</table>")
}

/// The whole repaired guide, without sending it anywhere.
async fn read_guide(app: &App, titles: bool, want_events: bool) -> Result<Finished, String> {
    let mut from = app.api.guide(&guide::path_for(&app.cfg.lineup_path)).await?;
    let once = if titles { listed_events(app) } else { None };
    let mut repairer = Repairer::new(titles, want_events, &app.cfg.internal, &app.cfg.public).once(once);
    while let Some(piece) = from.chunk().await.map_err(|e| root(&e))? {
        repairer.push(&piece)?;
    }
    repairer.finish()
}

/// Shows the event channels for the next day, from the guide as it is now.
async fn events_page(app: &App) -> Response {
    let _one_at_a_time = app.scanning.lock().await;
    let slots = if app.cfg.event_channels > 0 { app.cfg.event_channels } else { 10 };
    let work = async {
        let found = read_guide(app, false, true).await?;
        plan(app, found.candidates, slots).await
    };
    let events = match work.await {
        Ok(events) => events,
        Err(e) => {
            log::error!("couldn't plan the event channels: {e}");
            return problem(
                "/events",
                "Live Events",
                StatusCode::BAD_GATEWAY,
                &format!("Couldn't plan the event channels: {e}"),
            );
        }
    };
    let state = if app.cfg.event_channels > 0 {
        "These go to Jellyfin the next time it refreshes its guide."
    } else {
        "Event channels are off. This shows what ten of them would have. To add them, set <code>EVENT_CHANNELS</code>."
    };
    let now = chrono::Utc::now();
    let soon: Vec<&Event> = events.iter().filter(|e| e.start < now + chrono::Duration::hours(24)).collect();
    let mut rows = String::new();
    for e in &soon {
        let names: Vec<String> = e.channels.iter().take(3).map(|(_, n)| escape(n)).collect();
        let more = if e.channels.len() > 3 { format!(" and {} more", e.channels.len() - 3) } else { String::new() };
        let _ = write!(
            rows,
            "<tr{}><td><time datetime=\"{t}\">{t}</time><td>{}<td>{}<td><b>{}</b><br><small>{}</small><td>{}{more}</tr>",
            if e.start <= now { " class=hit" } else { "" },
            events::channel_name(e.slot),
            escape(format!("{} {}", e.symbol, e.sport).trim()),
            escape(&e.title),
            escape(&e.label),
            names.join(", "),
            t = e.start.to_rfc3339(),
        );
    }
    let body = format!(
        "<p>{state} Highlighted games are on now.</p>\
         <p>{} games in the next 24 hours, and {} later.</p>\
         <table><tr><th>Starts<th>Channel<th>Sport<th>Game<th>Shown on</tr>{rows}</table>\
         <script>document.querySelectorAll('time').forEach(t=>t.textContent=new Date(t.dateTime).toLocaleString())</script>",
        soon.len(),
        events.len() - soon.len()
    );
    Html(page("/events", "Live Events", &body)).into_response()
}

/// Repairs the guide without sending it anywhere, to show what Jellyfin would get.
async fn guide_page(app: &App) -> Response {
    let _one_at_a_time = app.scanning.lock().await;
    let path = guide::path_for(&app.cfg.lineup_path);
    let found = match read_guide(app, true, false).await {
        Ok(f) => f.summary,
        Err(e) => {
            log::error!("couldn't read the guide at {path}: {e}");
            return problem("/guide", "Guide", StatusCode::BAD_GATEWAY, &format!("Couldn't read the guide: {e}"));
        }
    };
    let mut body = format!(
        "<p>What Jellyfin gets if its guide comes from here. {} listings read from <code>{}</code>.</p>{}",
        found.listings,
        escape(&path),
        row_table(&found)
    );
    if app.cfg.list_once {
        body += "<p>Each program is in these rows once, even if several channels have it. Games on the event channels are listed there instead.</p>";
    }
    for (name, titles) in ROWS.iter().zip(&found.on_now) {
        let _ = write!(body, "<h2>{name} on Now</h2>");
        if titles.is_empty() {
            body += "<p>None right now.</p>";
            continue;
        }
        body += "<ul>";
        for (title, channels) in titles {
            let more = if channels.len() > 3 { format!(" and {} more", channels.len() - 3) } else { String::new() };
            let first = channels.iter().take(3).map(|c| escape(c)).collect::<Vec<_>>().join(", ");
            let _ = write!(body, "<li><b>{}</b> <small>{first}{more}</small>", escape(title));
        }
        body += "</ul>";
    }
    Html(page("/guide", "Guide", &body)).into_response()
}

/// Every channel's section and number, as Jellyfin will get them.
async fn channels_page(app: &App) -> Response {
    let rows = match app.api.numbered().await {
        Ok(r) => r,
        Err(e) => {
            log::error!("couldn't read the lineup: {e}");
            return problem(
                "/channels",
                "Channels",
                StatusCode::BAD_GATEWAY,
                &format!("Couldn't read the lineup: {e}"),
            );
        }
    };
    // When a setting is off, this shows what it would do.
    let cfg = Config { channel_order: true, hide_empty: true, hide_other_locals: true, ..(*app.cfg).clone() };
    let (locals, problem) = app.locals.get(&cfg).await;
    let mut channels = app.order.preview(&cfg, locals.as_ref(), &rows);
    channels.sort_by(|a, b| sort_number(&a.number).total_cmp(&sort_number(&b.number)));
    let state = |on: bool, yes: &str, no: &str| format!("<p>{}</p>", if on { yes } else { no });
    let mut body = state(
        app.cfg.channel_order,
        "The channel order is on. Jellyfin gets these numbers.",
        "The channel order is off. This shows the numbers it would give. To turn it on, set <code>CHANNEL_ORDER</code> to <code>true</code>.",
    );
    body += &state(
        app.cfg.hide_empty,
        "Empty channels are hidden from Jellyfin.",
        "Empty channels aren't hidden. To hide the ones listed at the bottom, set <code>HIDE_EMPTY</code> to <code>true</code>.",
    );
    if !app.cfg.local_zip.is_empty() {
        body += &state(
            app.cfg.hide_other_locals,
            "Stations from other cities are hidden from Jellyfin.",
            "Stations from other cities aren't hidden. To hide the ones listed at the bottom, set <code>HIDE_OTHER_LOCALS</code> to <code>true</code>.",
        );
    }
    let list = |title: &str, note: &str, wanted: &dyn Fn(&Channel) -> bool| {
        let found: Vec<&Channel> = channels.iter().filter(|c| wanted(c)).collect();
        if found.is_empty() {
            return String::new();
        }
        let rows: String = found
            .iter()
            .map(|c| {
                let number = if c.hidden { "" } else { &c.number };
                format!("<tr><td>{}<td>{}<td>{}</tr>", escape(number), escape(&c.name), escape(&c.old))
            })
            .collect();
        format!(
            "<h2 id=\"{}\">{title} <small>({})</small></h2>{note}<table class=even><tr><th>Number<th>Channel<th>In Dispatcharr</tr>{rows}</table>",
            norm(title).replace(' ', "-"),
            found.len()
        )
    };
    let missing: Vec<String> = app
        .cfg
        .channel_numbers
        .iter()
        .filter(|(_, name)| !rows.iter().any(|(_, _, n)| norm(n) == *name))
        .map(|(number, name)| format!("{number} ({})", escape(name)))
        .collect();
    if !missing.is_empty() {
        let _ = write!(
            body,
            "<p class=hit>No channel has the name in <code>CHANNEL_NUMBERS</code> for {}. If it was renamed, update the setting.</p>",
            missing.join(", ")
        );
    }
    if let Some(l) = &locals {
        body += &local_table(&app.cfg, l, &channels);
    }
    if let Some(e) = problem {
        let after =
            if locals.is_some() { "The last ones it found are still used." } else { "It tries again every hour." };
        let _ = write!(body, "<p class=hit>Couldn't look up your local stations: {}. {after}</p>", escape(&e));
    }
    let (mut jumps, mut lists) = (String::new(), String::new());
    let mut add = |title: &str, note: &str, wanted: &dyn Fn(&Channel) -> bool| {
        let table = list(title, note, wanted);
        if !table.is_empty() {
            let _ = write!(jumps, "<a href=\"#{}\">{title}</a> ", norm(title).replace(' ', "-"));
            lists += &table;
        }
    };
    for (i, section) in SECTIONS.iter().enumerate() {
        let note = if i == NOT_SORTED {
            "<p>Their names don't say where they belong. To place one, give it a number in <code>CHANNEL_NUMBERS</code>.</p>"
        } else {
            ""
        };
        add(section.name, note, &|c| !c.hidden && c.section == Some(i));
    }
    add("Keeping Their Own Numbers", "", &|c| !c.hidden && c.section.is_none());
    add("Empty", "<p>These come back when they have something on.</p>", &|c| c.hidden && !c.away);
    let note = "<p>Event channels can still use these.</p>";
    add("Stations From Other Cities", note, &|c| c.away);
    let _ = write!(body, "<p class=jumps>{jumps}</p>{lists}");
    Html(page("/channels", "Channels", &body)).into_response()
}

/// Each local station, and the channel that has its number.
fn local_table(cfg: &Config, locals: &Locals, channels: &[Channel]) -> String {
    let mut rows = String::new();
    let mut stations: Vec<&Station> = locals.stations.iter().collect();
    stations.sort_by_key(|s| s.number);
    for s in stations {
        // The viewer may have put this network on a number of their own.
        let chosen = channels.iter().find(|c| {
            let theirs = |(n, _): &(u32, String)| c.number == n.to_string();
            !c.hidden
                && locals::network_of(&c.name).as_ref() == Some(&s.network)
                && cfg.channel_numbers.iter().any(theirs)
        });
        let holder = channels.iter().find(|c| !c.hidden && c.number == s.number.to_string());
        let holder = holder.filter(|c| locals::network_of(&c.name).is_none_or(|n| n == s.network));
        let (name, note) = match holder {
            _ if chosen.is_some_and(|c| c.number != s.number.to_string()) => {
                let c = chosen.expect("just checked");
                (escape(&c.name), format!("You put it on {}", escape(&c.number)))
            }
            Some(c) if locals.is_own(&c.name, s) => (escape(&c.name), "Your station".into()),
            Some(c) => (escape(&c.name), "May be from another city".into()),
            None => (String::new(), "Not in your lineup".into()),
        };
        let _ = write!(
            rows,
            "<tr><td>{}<td>{} ({})<td>{name}<td>{note}</tr>",
            s.number,
            s.network.to_uppercase(),
            escape(&s.call_sign)
        );
    }
    format!(
        "<h2>Your Local Stations</h2><p>The {} market, from <a href=\"https://wheresiton.com/local-channels\">Where's It On</a> \
         (<a href=\"https://creativecommons.org/licenses/by-sa/4.0/\">CC BY-SA 4.0</a>).</p>\
         <table><tr><th>Number<th>Station<th>Channel<th></tr>{rows}</table>",
        escape(&locals.market)
    )
}

pub(crate) fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// What the guide says about a listing, for working out why it did or didn't match.
fn evidence(i: &Listing) -> String {
    let mut parts = vec![];
    match i.start {
        Some(t) => parts.push(format!("started {}", t.with_timezone(&chrono::Local).format("%H:%M"))),
        None => parts.push("no guide data".into()),
    }
    for (on, word) in [(i.is_live, "live"), (i.is_new, "new"), (i.previously_shown, "rerun")] {
        if on {
            parts.push(word.into());
        }
    }
    if let (Some(s), Some(e)) = (i.season, i.episode) {
        parts.push(format!("S{s}E{e}"));
    }
    if let Some(d) = i.first_aired {
        parts.push(format!("first aired {d}"));
    }
    parts.extend(i.year.map(|y| format!("from {y}")));
    let about: String = i.description.chars().take(120).collect();
    if !about.is_empty() {
        parts.push(format!("\"{}{}\"", about.trim(), if i.description.chars().count() > 120 { "..." } else { "" }));
    }
    parts.join(", ")
}

/// Every page, in the order of the menu.
pub(crate) const PAGES: &[(&str, &str)] = &[
    ("/", "Decisions"),
    ("/on-now", "On Now"),
    ("/events", "Live Events"),
    ("/channels", "Channels"),
    ("/guide", "Guide"),
    ("/streams", "Streams"),
    ("/checks", "Checks"),
    ("/copies", "Copies"),
    ("/why", "Compare"),
    ("/export", "Export"),
];

fn page(path: &str, title: &str, body: &str) -> String {
    let menu: String = PAGES
        .iter()
        .map(|(to, name)| {
            let here = if *to == path { " aria-current=page" } else { "" };
            format!("<a href=\"{to}\"{here}>{name}</a>")
        })
        .collect();
    // Some pages read the whole guide first, so say that the click worked.
    format!(
        "<!doctype html><html lang=en><meta charset=utf-8><meta name=viewport content=\"width=device-width\"><title>{title}</title>\
         <style>{STYLE}</style><nav>{menu}<span id=wait hidden>Loading...</span></nav><h1 id=top>{title}</h1>{body}\
         <footer><a href=\"#top\">Back to top</a><br>channel-steer {} is free software under the GNU AGPL v3. \
         <a href=\"{SOURCE}\">Source code</a></footer>\
         <script>document.querySelector('nav').onclick=e=>{{if(e.target.href&&!e.ctrlKey&&!e.metaKey)wait.hidden=false}};\
         onpageshow=()=>wait.hidden=true</script>",
        env!("CARGO_PKG_VERSION")
    )
}

/// An error that still has the menu, so there's a way back.
fn problem(path: &str, title: &str, status: StatusCode, what: &str) -> Response {
    let again = if path.is_empty() { String::new() } else { format!(" <a href=\"{path}\">Try again</a>") };
    (status, Html(page(path, title, &format!("<p class=hit>{}.{again}</p>", escape(what))))).into_response()
}

fn home(app: &App) -> String {
    let state = if app.cfg.mode == Mode::Steer {
        "Steering is on. Highlighted rows were moved to the channel already playing."
    } else {
        "Log only. Nobody is being moved. Highlighted rows show what it would have done."
    };
    let mut rows = String::new();
    for d in app.steerer.history() {
        let _ = write!(
            rows,
            "<tr{}><td><time datetime=\"{t}\">{t}</time><td>{}<td>{}<td>{}</tr>",
            if d.matched { " class=hit" } else { "" },
            escape(&d.picked),
            escape(d.active_channel.as_deref().unwrap_or("")),
            escape(&d.reason),
            t = d.time,
        );
    }
    let sent = match &*app.repaired.lock().unwrap() {
        Some(s) => {
            format!("Guide last sent <time datetime=\"{t}\">{t}</time>.", t = s.at.unwrap_or_default().to_rfc3339())
        }
        None => "No guide sent since this started.".to_string(),
    };
    let next = app.refresher.note().map_or(String::new(), |(note, at)| match at {
        Some(at) => format!(" {note}, around <time datetime=\"{t}\">{t}</time>.", t = probe::when(at).to_rfc3339()),
        None => format!(" {note}."),
    });
    page(
        "/",
        "channel-steer",
        &format!(
            "<meta http-equiv=refresh content=30><p>{state} {sent}{next}</p>\
             <table><tr><th>Time<th>Picked<th>Already playing<th>Why</tr>{rows}</table>\
             <script>document.querySelectorAll('time').forEach(t=>t.textContent=new Date(t.dateTime).toLocaleString())</script>"
        ),
    )
}

/// What's open, how long channels took to start, and what was closed.
async fn streams_page(app: &App) -> String {
    let state = match app.cfg.close_abandoned {
        Close::Off => {
            let how = "Closing abandoned streams is off. To see what it would close, set <code>CLOSE_ABANDONED</code> to \
                <code>log</code>, and add <code>JELLYFIN_URL</code> and <code>JELLYFIN_API_KEY</code>.";
            return page("/streams", "Streams", &format!("<p>{how}</p>"));
        }
        Close::Log => "Log only. Nothing is being closed. This shows what it would have done.",
        Close::Close => "Streams that Jellyfin leaves open with nobody watching are closed.",
    };
    let mut body = format!("<meta http-equiv=refresh content=15><p>{state}</p>");
    if let Some(e) = app.cleaner.problem() {
        let _ = write!(body, "<p class=hit>{}. Nothing is closed until it answers.</p>", escape(&e));
    }
    let open = app.cleaner.now().await;
    body += "<h2>Open Now</h2>";
    if open.is_empty() {
        body += "<p>None right now.</p>";
    } else {
        body += "<table><tr><th>Channel<th>Login<th>Video<th>Who</tr>";
        for s in open {
            let video = if s.video { "Arriving" } else { "None yet" };
            let _ = write!(
                body,
                "<tr><td>{}<td>{}<td>{video}<td>{}</tr>",
                escape(&s.channel),
                escape(&s.login),
                escape(&s.state)
            );
        }
        body += "</table>";
    }
    let rows = app.cleaner.rows();
    let mut devices: Vec<(&str, Vec<u64>)> = vec![];
    for r in &rows {
        let (Some(video), Some(playing)) = (r.video, r.playing) else { continue };
        let took = playing.saturating_sub(video);
        match devices.iter_mut().find(|(d, _)| *d == r.device) {
            Some((_, all)) => all.push(took),
            None => devices.push((&r.device, vec![took])),
        }
    }
    if !devices.is_empty() {
        let _ = write!(
            body,
            "<h2>From Video to Playing</h2><p>A channel has {} seconds to start playing once its video arrives. If the longest time \
             here is close to that, raise <code>ABANDONED_SECONDS</code>.</p>\
             <table><tr><th>App<th>Channels started<th>Usual<th>Longest</tr>",
            app.cfg.abandoned_secs
        );
        for (device, mut all) in devices {
            all.sort_unstable();
            let (usual, longest) = (all[all.len() / 2], all[all.len() - 1]);
            let _ = write!(
                body,
                "<tr><td>{}<td>{}<td>{usual} seconds<td>{longest} seconds</tr>",
                escape(device),
                all.len()
            );
        }
        body += "</table>";
    }
    let secs = |n: Option<u64>| n.map_or(String::new(), |n| format!("{n} seconds"));
    let (closed, started): (Vec<_>, Vec<_>) = rows.iter().partition(|r| r.closed);
    let title = if app.cfg.close_abandoned == Close::Close { "Closed" } else { "Would Have Closed" };
    let _ = write!(body, "<h2>{title}</h2>");
    if closed.is_empty() {
        body += "<p>None yet.</p>";
    } else {
        body += "<table><tr><th>Time<th>Channel<th>Login<th>Why</tr>";
        for r in closed {
            let _ = write!(
                body,
                "<tr><td><time datetime=\"{t}\">{t}</time><td>{}<td>{}<td>{}</tr>",
                escape(&r.channel),
                escape(&r.login),
                escape(&r.note),
                t = r.time
            );
        }
        body += "</table>";
    }
    body += "<h2>Channel Starts</h2><p>Both times count from the pick. Highlighted ones never played.</p>";
    body += "<table><tr><th>Time<th>Channel<th>Login<th>App<th>First video<th>Playing<th>Result</tr>";
    for r in started {
        let _ = write!(
            body,
            "<tr{}><td><time datetime=\"{t}\">{t}</time><td>{}<td>{}<td>{}<td>{}<td>{}<td>{}</tr>",
            if r.playing.is_none() { " class=hit" } else { "" },
            escape(&r.channel),
            escape(&r.login),
            escape(&r.device),
            secs(r.video),
            secs(r.playing),
            escape(&r.note),
            t = r.time
        );
    }
    body += "</table><script>document.querySelectorAll('time').forEach(t=>t.textContent=new Date(t.dateTime).toLocaleString())</script>";
    page("/streams", "Streams", &body)
}

/// Channels that seem to be copies, and which one would be the main one.
async fn copies_page(app: &App) -> Response {
    let found = match app.finder.get(app).await {
        Ok(f) => f,
        Err(e) => {
            log::error!("couldn't look for copies: {e}");
            return problem("/copies", "Copies", StatusCode::BAD_GATEWAY, &format!("Couldn't look for copies: {e}"));
        }
    };
    let (results, compared) = (app.prober.results(), app.prober.compared());
    let groups = app.api.groups().await.unwrap_or_default();
    let of = |id: &str| groups.get(id).map_or("", String::as_str);
    let (mut sure, mut unsure, mut wrong) = (String::new(), String::new(), String::new());
    let mut count = [0; 3];
    for group in found.iter() {
        let first = &group[0].id;
        let look = |id: &str| copies::picture(compared.get(&probe::pair_key(id, first)));
        // The guide says they're the same, but the picture may not.
        let (mut ranked, others): (Vec<_>, Vec<_>) =
            group.iter().enumerate().partition(|(_, m)| look(&m.id) != Picture::Differs);
        ranked.sort_by_key(|(i, m)| copies::rank(&app.cfg, of(&m.id), results.get(&m.id), *i));
        let line = |m: &copies::Member, role: &str| {
            let why = match (m.sign, look(&m.id)) {
                _ if &m.id == first => "",
                (_, Picture::Differs) => "Same schedule, but a different picture",
                (Sign::Same, Picture::Matches) => "Same schedule, name, and picture",
                (Sign::Same, Picture::NotYet) => "Same schedule and name",
                (Sign::Look, Picture::Matches) => "Same schedule and picture",
                (Sign::Look, Picture::NotYet) => "Same schedule. Picture not compared yet",
            };
            let tries = compared.get(&probe::pair_key(&m.id, first)).map_or(0, |c| c.misses);
            let why = match (look(&m.id), tries) {
                _ if &m.id == first => String::new(),
                (Picture::NotYet, 1..) => {
                    format!("Same schedule. The picture didn't match in {tries} of {} tries", probe::MISSES)
                }
                _ => why.to_string(),
            };
            let days = app.finder.days(&m.id, first);
            let why = if &m.id == first || days == 0 { why } else { format!("{why}. Matched for {days} days") };
            let found = results.get(&m.id).map(|h| &h.found).filter(|f| !f.is_empty());
            let checks = found.map_or("Not checked yet".to_string(), |f| {
                let last = f.iter().find(|f| f.works());
                let picture =
                    last.map_or(String::new(), |f| format!("<br><small>{}p, {:.1} Mbps</small>", f.height, f.rate));
                let tries = f.iter().filter(|f| !f.off_air()).count();
                if tries == 0 {
                    return "Off the air".into();
                }
                format!("Worked {} of {tries}{picture}", f.iter().filter(|f| f.works() && !f.off_air()).count())
            });
            format!(
                "<tr><td>{role}<td>{}<br><small>{}</small><td>{checks}<td>{why}</tr>",
                escape(&m.name),
                escape(of(&m.id))
            )
        };
        if ranked.len() > 1 {
            let settled =
                |m: &copies::Member| &m.id == first || m.sign == Sign::Same || look(&m.id) == Picture::Matches;
            let role = |n: usize| if n == 0 { "<b>Main</b>" } else { "Copy" };
            let rows: String = ranked.iter().enumerate().map(|(n, (_, m))| line(m, role(n))).collect();
            let (out, n) = if ranked.iter().all(|(_, m)| settled(m)) { (&mut sure, 0) } else { (&mut unsure, 1) };
            let _ = write!(out, "<tbody>{rows}</tbody>");
            count[n] += 1;
        }
        if !others.is_empty() {
            let rows: String = others.iter().map(|(_, m)| line(m, "Not a copy")).collect();
            let _ = write!(wrong, "<tbody>{}{rows}</tbody>", line(&group[0], ""));
            count[2] += 1;
        }
    }
    let mut body = "<p>These channels show the same programs at the same times, for up to a week ahead. This is only a list. No channel is combined or hidden because of it.</p>".to_string();
    if app.cfg.preferred_groups.is_empty() {
        body += "<p>To have the main one come from your best group, list your groups in <code>PREFERRED_GROUPS</code>, best first.</p>";
    }
    let sections = [
        ("Copies", "", &sure),
        (
            "Need a Look",
            "<p>These have different names, so they wait for their pictures to be compared. <code>CHECK_CHANNELS</code> does that.</p>",
            &unsure,
        ),
        ("Not Copies After All", "<p>These may have the wrong guide in Dispatcharr.</p>", &wrong),
    ];
    for ((title, note, rows), n) in sections.into_iter().zip(count) {
        let _ = write!(body, "<h2>{title} <small>({n})</small></h2>");
        if rows.is_empty() {
            body += "<p>None right now.</p>";
        } else {
            let _ = write!(body, "{note}<table class=sets><tr><th><th>Channel<th>Checks<th>Why</tr>{rows}</table>");
        }
    }
    Html(page("/copies", "Copies", &body)).into_response()
}

/// What trying the channels has found.
fn checks_page(app: &App) -> String {
    if !app.cfg.check_channels {
        return page(
            "/checks",
            "Checks",
            "<p>Channel checks are off. To try channels with streams nobody is using, set <code>CHECK_CHANNELS</code> to <code>true</code>.</p>",
        );
    }
    let (now, results) = (app.prober.progress(), app.prober.results());
    let done = results.values().filter(|h| !h.found.is_empty()).count();
    let running: Vec<String> = now.running.iter().map(|n| escape(n)).collect();
    let mut body = format!(
        "<meta http-equiv=refresh content=30><p>These only collect results. No channel is changed because of them.</p>\
         <p>Checked {done} of {} channels. {}</p>",
        results.len(),
        if running.is_empty() {
            "Not checking any now.".into()
        } else {
            format!("Checking now: {}.", running.join(", "))
        }
    );
    let waiting: String = probe::REASONS
        .iter()
        .zip(now.waiting)
        .filter(|(_, n)| *n > 0)
        .map(|(why, n)| format!("<li>{n}: {why}"))
        .collect();
    if !waiting.is_empty() {
        let _ = write!(body, "<p>Waiting, in this order:</p><ul>{waiting}</ul>");
    }
    let (all, keep, most) = now.math;
    if all > 0 {
        let whose = if app.cfg.provider_streams.is_some() {
            "in <code>PROVIDER_STREAMS</code>"
        } else {
            "from Dispatcharr's tuner count"
        };
        let _ = write!(
            body,
            "<p>Streams: {all} ({whose}), minus {keep} kept free and {} other people are using, leaves {most} for checks.</p>",
            now.others
        );
    }
    let share = |n: usize, of: usize| (n * 100 + of / 2).checked_div(of).map_or(String::new(), |p| format!("{p}%"));
    let secs = |s: Option<f32>| s.map_or(String::new(), |s| format!("{s:.1} seconds"));
    let table = |title: &str, first: &str, rows: &[Tally]| {
        let line = |t: &Tally| {
            let name = if t.name.is_empty() { "Unknown" } else { &t.name };
            let channels = if t.channels > 0 { format!("<td>{}", t.channels) } else { String::new() };
            format!(
                "<tr><td>{}{channels}<td>{}<td>{}<td>{}<td>{}<td>{}</tr>",
                escape(name),
                t.checks,
                share(t.worked, t.checks),
                secs(t.start),
                share(t.hd, t.worked),
                share(t.troubled, t.worked)
            )
        };
        let rows: String = rows.iter().map(line).collect();
        format!(
            "<h2>{title}</h2><table><tr><th>{first}<th>Checks<th>Worked<th>Usual start<th>HD<th>Had a problem</tr>{rows}</table>"
        )
    };
    let (groups, logins) = probe::tallies(&results);
    if !groups.is_empty() {
        body += &table("By Group", "Group<th>Channels", &groups);
        body += &table("By Login", "Login", &logins);
    }
    let mut steered: Vec<probe::Compared> = app.prober.compared().into_values().filter(|c| c.steered).collect();
    steered.sort_by_key(|c| std::cmp::Reverse(c.at));
    if !steered.is_empty() {
        body += "<h2>Steering Decisions</h2><p>These compare the channel someone picked with the one they were sent to. Two broadcasts of one game can have different cameras, so a different picture isn't always a mistake.</p>\
                 <table><tr><th>Picked<th>Sent to<th>Picture<th>Last compared</tr>";
        for c in steered.iter().take(50) {
            let name = |id: &str| escape(&app.api.name(id).unwrap_or_default());
            let answer = match copies::picture(Some(c)) {
                Picture::Matches => "The same",
                Picture::Differs => "Different",
                Picture::NotYet => "Not sure yet",
            };
            let _ = write!(
                body,
                "<tr><td>{}<td>{}<td>{answer}<td><time datetime=\"{t}\">{t}</time></tr>",
                name(&c.a),
                name(&c.b),
                t = probe::when(c.at).to_rfc3339()
            );
        }
        body += "</table>";
    }
    let mut list: Vec<(&History, &Found)> = results.values().filter_map(|h| Some((h, h.found.front()?))).collect();
    list.sort_by_cached_key(|(h, _)| {
        let bad = h.found.iter().filter(|f| !f.works() && !f.off_air()).count() * 100 / h.found.len();
        (std::cmp::Reverse(bad), h.name.to_lowercase())
    });
    let line = |(h, last): &(&History, &Found)| {
        let picture = if last.height > 0 {
            format!("{}p, {} fps, {:.1} Mbps", last.height, last.fps, last.rate)
        } else {
            String::new()
        };
        let tries = h.found.iter().filter(|f| !f.off_air()).count();
        let worked = h.found.iter().filter(|f| f.works() && !f.off_air()).count();
        let worked = if tries == 0 { "Nothing on".to_string() } else { format!("{worked} of {tries}") };
        format!(
            "<tr{}><td>{}<br><small>{}</small><td>{worked}<td>{}<td>{picture}<td>{}<td><time datetime=\"{t}\">{t}</time></tr>",
            if last.works() || last.off_air() { "" } else { " class=hit" },
            escape(&h.name),
            escape(&h.group),
            secs(last.start),
            last.problems().join(", "),
            t = probe::when(last.at).to_rfc3339()
        )
    };
    let head = "<table><tr><th>Channel<th>Worked<th>Last start<th>Picture<th>Problems<th>Last check</tr>";
    let (bad, good): (Vec<_>, Vec<_>) = list
        .iter()
        .filter(|(_, last)| !last.off_air())
        .partition(|(h, last)| !last.problems().is_empty() || h.found.iter().any(|f| !f.works() && !f.off_air()));
    let off: Vec<_> = list.iter().filter(|(_, last)| last.off_air()).collect();
    let rows = |of: Vec<&(&History, &Found)>| of.into_iter().map(line).collect::<String>();
    let _ = write!(body, "<h2>Problems <small>({})</small></h2>", bad.len());
    body += "<p>One failure doesn't mean much. Look for channels that fail again and again.</p>";
    let _ = write!(body, "{head}{}</table>", rows(bad));
    let _ = write!(body, "<h2>Off the Air <small>({})</small></h2>", off.len());
    body += "<p>Nothing to see, but the guide has nothing on either, like a team's channel with no game. These don't count as failures.</p>";
    let _ = write!(body, "{head}{}</table>", rows(off));
    let _ = write!(body, "<h2>No Problems <small>({})</small></h2>{head}{}</table>", good.len(), rows(good));
    body += "<script>document.querySelectorAll('time').forEach(t=>t.textContent=new Date(t.dateTime).toLocaleString())</script>";
    page("/checks", "Checks", &body)
}

fn entry(i: &Listing) -> String {
    let sub = if i.sub_title.is_empty() { String::new() } else { format!(" - {}", i.sub_title) };
    let others = if i.others > 0 { format!(" and {} more like it", i.others) } else { String::new() };
    format!(
        "<li><b>{}</b>{others}: {}<br><small>{}</small>",
        escape(&i.channel),
        escape(&format!("{}{sub}", i.title)),
        escape(&evidence(i))
    )
}

/// Compares any two channels, to find out why they weren't matched.
async fn why(app: &App, query: &str) -> Response {
    let mut names = [String::new(), String::new()];
    if let Ok(url) = reqwest::Url::parse(&format!("http://x/{query}")) {
        for (key, value) in url.query_pairs() {
            match &*key {
                "a" => names[0] = value.trim().to_string(),
                "b" => names[1] = value.trim().to_string(),
                _ => {}
            }
        }
    }
    let mut body = format!(
        "<p>Compare what two channels are showing now.</p><form>\
         <input name=a placeholder=\"First channel\" value=\"{}\"> \
         <input name=b placeholder=\"Second channel\" value=\"{}\"> <button>Compare</button></form>",
        escape(&names[0]),
        escape(&names[1])
    );
    if names.iter().all(|n| !n.is_empty()) {
        body += &compare_named(app, &names).await.unwrap_or_else(|e| format!("<p>{}</p>", escape(&e)));
    }
    Html(page("/why", "Compare Two Channels", &body)).into_response()
}

async fn compare_named(app: &App, names: &[String; 2]) -> Result<String, String> {
    let lineup = app.api.lineup(None).await?;
    let mut items: Vec<Listing> = vec![];
    for name in names {
        let want = norm(name);
        let found = lineup
            .iter()
            .find(|(_, n)| norm(n) == want)
            .or_else(|| lineup.iter().find(|(_, n)| norm(n).contains(&want)))
            .ok_or_else(|| format!("No channel in the lineup is named {name}."))?;
        items.extend(app.api.listings(std::slice::from_ref(found)).await?.into_iter().map(|(_, l)| l));
    }
    app.api.add_details(items.iter_mut().collect()).await?;
    let m = compare(&items[0], &items[1], app.cfg.rules());
    let answer = match m.verdict {
        Verdict::Same => "The Same",
        Verdict::Likely => "Probably the Same",
        Verdict::No => "Different",
    };
    let list: String = items.iter().map(entry).collect();
    Ok(format!("<h2>{answer}</h2><p>{}</p><ul>{list}</ul>", escape(&m.why)))
}

async fn on_now(app: &App) -> Response {
    let _one_at_a_time = app.scanning.lock().await;
    let found = match scan(&app.cfg, &app.api).await {
        Ok(f) => f,
        Err(e) => {
            log::error!("guide scan failed: {e}");
            return problem("/on-now", "On Now", StatusCode::BAD_GATEWAY, &format!("Couldn't read the guide: {e}"));
        }
    };
    let list = |groups: &[Group]| {
        let mut out = String::new();
        for g in groups {
            let entries: String = g.items.iter().map(entry).collect();
            let _ = write!(out, "<h3>{}</h3><ul>{entries}</ul>", escape(&g.why));
        }
        if out.is_empty() { "<p>None right now.</p>".to_string() } else { out }
    };
    let changed = match found.changed {
        0 => String::new(),
        n => format!(
            "<p class=hit>Dispatcharr updated its guide during this scan. Channels left out: {n}. Reload in a minute to see them.</p>"
        ),
    };
    let body = format!(
        "{changed}<p>{} channels, {} with guide data for this moment. Is a match missing? \
         <a href=\"/why\">Compare two channels</a>.</p>\
         <h2>The Same</h2><p>Each group would share one stream.</p>{}\
         <h2>Probably the Same</h2><p>The guide can't prove these, so they're left alone unless the video check confirms them \
         or CONFIDENCE is set to likely.</p>{}",
        found.channels,
        found.with_guide,
        list(&found.same),
        list(&found.likely)
    );
    Html(page("/on-now", "On Now", &body)).into_response()
}
