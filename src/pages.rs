//! The pages people look at, and the forms on them.

use crate::combined::{DAYS, Tie, tie};
use crate::config::{Close, Config, Mode};
use crate::copies::{self, Picture, Sign};
use crate::doubts::Level;
use crate::events::{self, Event};
use crate::export;
use crate::guide::{self, ROWS, Summary};
use crate::jellyfin::Jellyfin;
use crate::listing::{Listing, norm};
use crate::locals::{self, Locals, Station};
use crate::matcher::named_uhd;
use crate::matcher::{Verdict, compare};
use crate::order::{Channel, NOT_SORTED, SECTIONS, UHD};
use crate::pairs::{Compared, MISSES, pair_key};
use crate::probe::{self, Found, History, Tally};
use crate::scan::{Group, scan};
use crate::settings::{self, Values};
use crate::trouble;
use crate::ui::{self, escape, note, ok, page, pill, problem, search, time};
use crate::watch::{self, Viewing};
use crate::web::{App, Host, plan, sort_number};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use std::collections::HashMap;
use std::fmt::Write;
use std::sync::Arc;
use std::time::Duration;

/// A long table starts closed.
const LONG: usize = 60;

pub async fn get(host: &Arc<Host>, app: &Arc<App>, path: &str, query: &str, look_only: bool) -> Response {
    if let Some((_, to)) = ui::MOVED.iter().find(|(from, _)| *from == path) {
        return (StatusCode::PERMANENT_REDIRECT, [(header::LOCATION, format!("{to}{query}"))]).into_response();
    }
    if let Some(id) = path.strip_prefix("/channel/") {
        return channel_page(app, id, query).await;
    }
    match path {
        "/live/compare" => why(app, query).await,
        "/settings/export/status" => axum::Json(host.export.status()).into_response(),
        _ if is_settings(path) => settings_page(host, app, path, query).await,
        "/channels/names" => {
            let names: Vec<String> =
                app.api.lineup(None).await.map_or(vec![], |l| l.iter().map(|(_, n)| n.clone()).collect());
            axum::Json(names).into_response()
        }
        "/settings/export/download" if !look_only => download(host, app).await,
        _ => match show(app, path).await {
            Some(page) => page,
            None => problem("", "Not Found", StatusCode::NOT_FOUND, "There's no page here"),
        },
    }
}

/// A page that needs nothing but its address.
pub async fn show(app: &App, path: &str) -> Option<Response> {
    Some(match path {
        "/" => home(app).await,
        "/live" => on_now(app).await,
        "/live/events" => events_page(app).await,
        "/channels" => channels_page(app).await,
        "/channels/copies" => copies_page(app).await,
        "/activity" => decisions_page(app),
        "/activity/streams" => streams_page(app).await,
        "/activity/checks" => checks_page(app),
        "/activity/problems" => problems_page(app).await,
        "/live/rows" => guide_page(app).await,
        "/settings/export" => export_page(),
        _ => return None,
    })
}

/// Forms. They've already been checked to come from these pages.
pub async fn post(host: &Arc<Host>, path: &str, body: &str) -> Response {
    let see = |to: String| (StatusCode::SEE_OTHER, [(header::LOCATION, to)]).into_response();
    let now = host.store.values();
    if is_settings(path) {
        let done = match settings::read_form(body, &now) {
            Ok(values) => match host.change(values.clone()).await {
                Ok(()) => Ok(values),
                Err(e) => Err((e, values)),
            },
            Err(e) => Err((e, now.clone())),
        };
        return match done {
            Ok(values) => {
                let guide = settings::fields().any(|f| f.guide && now.get(f.name) != values.get(f.name));
                see(format!("{path}?saved={}", if guide { "guide" } else { "yes" }))
            }
            Err((e, values)) => {
                let groups = host.app().map_or(vec![], |a| group_names(&a));
                let body = note("bad", &format!("Nothing was saved. {}.", escape(&settings::plain(&e))));
                let body = body + &settings_body(host, path, &values, &groups);
                (StatusCode::UNPROCESSABLE_ENTITY, Html(page(path, settings_title(path), &body))).into_response()
            }
        };
    }
    if let Some(what) = path.strip_prefix("/settings/test/") {
        return match test(host, what, body, &now).await {
            Ok(text) => text.into_response(),
            Err(e) => (StatusCode::BAD_GATEWAY, format!("{}.", settings::plain(&e))).into_response(),
        };
    }
    if let ("/settings/export/start", Some(app)) = (path, host.app()) {
        export::start(host.clone(), app);
        return StatusCode::ACCEPTED.into_response();
    }
    let sent = |key: &str| {
        let url = reqwest::Url::parse(&format!("http://x/?{body}")).ok()?;
        url.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v.trim().to_string())
    };
    if let ("/activity/problems", Some(app)) = (path, host.app()) {
        return match app.recorder.report(&app, &sent("note").unwrap_or_default()).await {
            Ok(()) => see("/activity/problems?done=report".into()),
            Err(e) => problem(path, "Problems", StatusCode::INTERNAL_SERVER_ERROR, &e),
        };
    }
    if let ("/channels/copies", Some(app)) = (path, host.app()) {
        let known = |id: &Option<String>| id.as_ref().is_some_and(|i| app.api.name(i).is_some());
        let (a, b) = (sent("a"), sent("b"));
        let _ = app.api.lineup(None).await;
        let (true, Some(a), Some(b)) = (known(&a) && known(&b) && a != b, &a, &b) else {
            return problem(path, "Copies", StatusCode::NOT_FOUND, "Those channels aren't in the lineup");
        };
        let same = match sent("answer").as_deref() {
            Some("same") => Some(true),
            Some("different") => Some(false),
            _ => None,
        };
        app.checker.pairs.say(a, b, same);
        if let Err(e) = app.combined.update(&app).await {
            log::warn!("couldn't combine copies: {e}");
        }
        return see(format!("/channels/copies#{b}"));
    }
    if let Some((id, app)) = path.strip_prefix("/channel/").zip(host.app()) {
        // Names are only known once the lineup has been read.
        let lineup = app.api.lineup(Some(id)).await.unwrap_or_default();
        let Some(name) = lineup.iter().find(|(i, _)| i == id).map(|(_, n)| n.clone()) else {
            return problem("/channels", "Channel", StatusCode::NOT_FOUND, "That channel isn't in the lineup");
        };
        if sent("check").is_some() {
            app.prober.ask(id);
            return see(format!("/channel/{id}?done=check"));
        }
        if let Some(answer) = sent("guide") {
            let right = match answer.as_str() {
                "right" => Some(true),
                "wrong" => Some(false),
                _ => None,
            };
            if let Err(e) = app.doubts.say(&app, id, right).await {
                return problem(path, &name, StatusCode::BAD_GATEWAY, &format!("Couldn't read the guide sources: {e}"));
            }
            if let Err(e) = app.combined.update(&app).await {
                log::warn!("couldn't combine copies: {e}");
            }
            return see(format!("/channel/{id}?done=guide"));
        }
        if let Some(number) = sent("number") {
            return match host.change(settings::with_number(&now, &name, &number)).await {
                Ok(()) => see(format!("/channel/{id}?done=number")),
                Err(e) => problem(path, &name, StatusCode::UNPROCESSABLE_ENTITY, &settings::plain(&e)),
            };
        }
    }
    problem("", "Not Found", StatusCode::NOT_FOUND, "There's no page here")
}

/// Tries the addresses and keys in the form, without saving them.
async fn test(host: &Arc<Host>, what: &str, body: &str, now: &Values) -> Result<String, String> {
    let mut values = settings::read_form(body, now)?;
    // Only the connections matter here, so a mistake elsewhere doesn't get in the way.
    values.retain(|name, _| name.starts_with("DISPATCHARR_") || name.starts_with("JELLYFIN_") || name == "LINEUP_PATH");
    let cfg = Arc::new(host.store.config(&values)?);
    match what {
        "dispatcharr" => {
            let api = crate::dispatcharr::Dispatcharr::new(cfg);
            let channels = api.numbered().await?.len();
            api.playing().await?;
            api.groups().await?;
            Ok(format!("It works. The lineup has {channels} channels."))
        }
        "jellyfin" if cfg.jellyfin_url.is_empty() => Err("enter JELLYFIN_URL first".into()),
        "jellyfin" => {
            let watching = Jellyfin::new(&cfg).watching().await?.len();
            Ok(format!("It works. {} watching live TV now.", people(watching)))
        }
        _ => Err("there's no test for that".into()),
    }
}

fn people(n: usize) -> String {
    match n {
        0 => "Nobody is".into(),
        1 => "1 person is".into(),
        n => format!("{n} people are"),
    }
}

fn count(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

fn is_settings(path: &str) -> bool {
    path == "/settings" || settings::SECTIONS.iter().any(|s| s.path == path)
}

fn settings_title(path: &str) -> &'static str {
    settings::SECTIONS.iter().find(|s| s.path == path).map_or("Settings", |s| s.name)
}

fn settings_body(host: &Host, path: &str, values: &Values, groups: &[String]) -> String {
    if path == "/settings" {
        settings::cards(&host.store, values)
    } else {
        settings::form(&host.store, path, values, groups)
    }
}

/// What there is before channel-steer can run: the settings, starting with the ones in the way.
pub fn setup(host: &Host, path: &str) -> Response {
    let why = host.problem().unwrap_or_default();
    let first = host.store.values().get("DISPATCHARR_URL").is_none_or(String::is_empty);
    let top = if first {
        note(
            "",
            "<b>Welcome.</b> Enter Dispatcharr's address and API key, test them, and save. Everything else can wait.",
        )
    } else {
        note("bad", &format!("Nothing is running, because of a setting. {}.", escape(&settings::plain(&why))))
    };
    let cause = settings::page_of(&why).unwrap_or("/settings/connections");
    let path = if is_settings(path) && path != "/settings" { path } else { cause };
    ok(path, settings_title(path), &(top + &settings_body(host, path, &host.store.values(), &[])))
}

fn group_names(app: &App) -> Vec<String> {
    let mut names: Vec<String> = app.api.known_groups().values().cloned().collect();
    names.sort();
    names.dedup();
    names
}

async fn settings_page(host: &Host, app: &App, path: &str, query: &str) -> Response {
    let mut body = String::new();
    if query.contains("saved=") {
        body += &note("good", "Saved. The new settings are in use.");
    }
    if query.contains("saved=guide") {
        body += &if app.cfg.refresh_guide {
            note(
                "",
                "Jellyfin's guide will change too. channel-steer will ask Jellyfin to refresh it. Home shows when.",
            )
        } else {
            note(
                "warn",
                "Jellyfin's guide will change too, so run its <b>Refresh Guide</b> task. Wait until its last refresh was over an hour ago, because it reuses its download for an hour.",
            )
        };
    }
    if app.api.known_groups().is_empty() {
        let _ = tokio::time::timeout(Duration::from_secs(5), app.api.groups()).await;
    }
    body += &settings_body(host, path, &host.store.values(), &group_names(app));
    ok(path, settings_title(path), &body)
}

fn decision_rows<'a>(of: impl Iterator<Item = &'a crate::steer::Decision>) -> String {
    let rows: String = of
        .map(|d| {
            format!(
                "<tr{}><td>{}<td>{}<td>{}<td>{}</tr>",
                if d.matched { " class=hit data-f=shared" } else { "" },
                time(&d.time),
                escape(&d.picked),
                escape(d.active_channel.as_deref().unwrap_or("")),
                escape(&d.reason),
            )
        })
        .collect();
    format!("<table class=stack><tr><th>Time<th>Picked<th>Already playing<th>Why</tr>{rows}</table>")
}

fn decisions_page(app: &App) -> Response {
    let state = if app.cfg.mode == Mode::Steer {
        "Steering is on. Highlighted rows were moved to the channel already playing."
    } else {
        "Log only. Nobody is being moved. Highlighted rows show what it would have done."
    };
    let history = app.steerer.history();
    let body = format!(
        "<p>{state}</p>{}<div id=list>{}</div>",
        search("#list", "decisions", &[("shared", "Only shared streams")]),
        decision_rows(history.iter())
    );
    ok("/activity", "Decisions", &body)
}

/// When Jellyfin last got the guide, and when it will again.
fn guide_note(app: &App) -> String {
    let sent = match &*app.repaired.lock().unwrap() {
        Some(s) => format!("Guide last sent {}.", time(&s.at.unwrap_or_default().to_rfc3339())),
        None => "No guide sent since this started.".to_string(),
    };
    let next = app.refresher.note().map_or(String::new(), |(note, at)| match at {
        Some(at) => format!(" {note}, around {}.", time(&probe::when(at).to_rfc3339())),
        None => format!(" {note}."),
    });
    sent + &next
}

/// What it gives if it finishes soon enough.
async fn soon<T>(work: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    let done = tokio::time::timeout(Duration::from_secs(4), work).await;
    done.unwrap_or_else(|_| Err("it took too long to answer".into()))
}

/// Whether everything works, what's playing, and what needs a look.
async fn home(app: &App) -> Response {
    let (streams, most, jellyfin) = tokio::join!(soon(app.api.streams()), soon(app.api.stream_limit()), async {
        if app.cfg.jellyfin_url.is_empty() { None } else { Some(soon(app.cleaner.check()).await) }
    });
    let mut cards: Vec<(String, String, String)> = vec![];
    let mut card = |name: &str, kind: &str, state: &str, text: String| {
        cards.push((name.into(), pill(kind, state), text));
    };
    let mut alerts: Vec<(&str, String)> = vec![];

    match &streams {
        Ok((_, others, ours)) => {
            let of = most.as_ref().map_or(String::new(), |n| format!(" of {n}"));
            let checks = if *ours > 0 { format!(", and {ours} for checks") } else { String::new() };
            card("Dispatcharr", "good", "Working", format!("{others}{of} streams in use{checks}"));
        }
        Err(e) => {
            card("Dispatcharr", "bad", "Not answering", String::new());
            alerts.push((
                "bad",
                format!(
                    "Dispatcharr has a problem: {}. <a href=\"/settings/connections\">Check its settings</a>",
                    escape(e)
                ),
            ));
        }
    }
    match &jellyfin {
        None => card("Jellyfin", "", "Not connected", "Only needed for cleanup and guide refreshes".into()),
        Some(Ok(_)) => card("Jellyfin", "good", "Working", String::new()),
        Some(Err(e)) => {
            card("Jellyfin", "bad", "Not answering", String::new());
            alerts.push((
                "bad",
                format!("{}. <a href=\"/settings/connections\">Check its settings</a>", escape(&settings::plain(e))),
            ));
        }
    }
    let shared = app.steerer.history().iter().filter(|d| d.matched).count();
    match app.cfg.mode {
        Mode::Steer => {
            card("Steering", "good", "On", format!("{shared} of the last {} picks shared", app.steerer.history().len()))
        }
        Mode::Log => card("Steering", "warn", "Only recording", "Nobody is being moved".into()),
    }
    match app.cfg.close_abandoned {
        Close::Off => card("Abandoned streams", "", "Off", String::new()),
        Close::Log => card("Abandoned streams", "warn", "Only recording", "Nothing is being closed".into()),
        Close::Close => card("Abandoned streams", "good", "Closing", String::new()),
    }
    let results = app.prober.results();
    if app.cfg.check_channels {
        let done = results.values().filter(|h| !h.found.is_empty()).count();
        let running = app.prober.progress().running.len();
        card("Channel checks", "good", "On", format!("{done} of {} checked, {running} running", results.len()));
    } else {
        card("Channel checks", "", "Off", String::new());
    }

    let day = chrono::Utc::now().timestamp() - 24 * 3600;
    let mut let_down: Vec<(String, String)> = vec![];
    for r in app.cleaner.rows() {
        let recent = chrono::DateTime::parse_from_rfc3339(&r.time).is_ok_and(|t| t.timestamp() > day);
        if recent && !r.closed && r.playing.is_none() && !let_down.iter().any(|(_, n)| *n == r.channel) {
            let_down.push((r.id, r.channel));
        }
    }
    if !let_down.is_empty() {
        let names: Vec<String> = let_down.iter().take(5).map(|(id, name)| link(id, name)).collect();
        let more = if let_down.len() > 5 { format!(" and {} more", let_down.len() - 5) } else { String::new() };
        alerts.push((
            "warn",
            format!(
                "Opened today, but never played: {}{more}. <a href=\"/activity/streams\">See streams</a>",
                names.join(", ")
            ),
        ));
    }
    let dead = app.prober.dead().len();
    if dead > 0 {
        let what = if app.cfg.hide_dead {
            "They're hidden from Jellyfin."
        } else {
            "They can be hidden in <a href=\"/settings/channels#HIDE_DEAD\">Settings</a>."
        };
        alerts.push((
            "warn",
            format!("{} failed for days. <a href=\"/channels?show=dead\">See them</a>. {what}", count(dead, "channel")),
        ));
    }
    if let Ok(rows) = app.api.lineup(None).await {
        let missing: Vec<String> = app
            .cfg
            .channel_numbers
            .iter()
            .filter(|(_, name)| !rows.iter().any(|(_, n)| norm(n) == *name))
            .map(|(number, name)| format!("{number} ({})", escape(name)))
            .collect();
        if !missing.is_empty() {
            alerts.push((
                "warn",
                format!(
                    "No channel has the name you chose for {}. <a href=\"/settings/channels#CHANNEL_NUMBERS\">Fix it</a>",
                    missing.join(", ")
                ),
            ));
        }
    }
    let waiting = app.combined.would_hide().len();
    if waiting > 0 && !app.cfg.combine_copies {
        alerts.push((
            "",
            format!(
                "{} ready to combine. <a href=\"/channels/copies\">Review them</a>",
                if waiting == 1 { "1 copy is".into() } else { format!("{waiting} copies are") }
            ),
        ));
    }

    let mut body = String::new();
    for (kind, text) in &alerts {
        body += &note(kind, text);
    }
    if alerts.is_empty() {
        body += &note("good", "Everything is working.");
    }
    body += "<p>Is something wrong with what you're watching? <a href=\"/activity/problems\">Report it</a> while it's happening.</p>";
    body += "<ul class=cards>";
    for (name, state, text) in cards {
        let _ = write!(body, "<li><b>{name}</b>{state}<br><small>{text}</small></li>");
    }
    let _ = write!(body, "</ul><p>{}</p><h2>Playing Now</h2>", guide_note(app));
    let playing: Vec<_> =
        streams.map_or(vec![], |(open, ..)| open).into_iter().filter(|s| s.others || !s.clients.is_empty()).collect();
    if playing.is_empty() {
        body += "<p>Nothing right now.</p>";
    } else {
        let who: HashMap<String, String> = app.cleaner.now().await.into_iter().map(|n| (n.channel, n.state)).collect();
        body += "<table class=stack><tr><th>Channel<th>Who</tr>";
        for s in playing {
            let name = app.api.name(&s.id).unwrap_or(s.name);
            let state = who.get(&name).cloned().unwrap_or_default();
            let _ = write!(body, "<tr><td>{}<td>{}</tr>", link(&s.id, &name), escape(&state));
        }
        body += "</table>";
    }
    let _ = write!(
        body,
        "<h2>Recent Decisions</h2>{}<p><a href=\"/activity\">All decisions</a></p>",
        decision_rows(app.steerer.history().iter().take(8))
    );
    ok("/", "channel-steer", &format!("<div id=now data-live>{body}</div>"))
}

/// A channel's name, going to its page if its ID is known.
fn link(id: &str, name: &str) -> String {
    if id.is_empty() { escape(name) } else { format!("<a href=\"/channel/{}\">{}</a>", escape(id), escape(name)) }
}

/// How a channel has been doing: a word for its label, the label, and a longer answer.
fn health(h: Option<&History>) -> (&'static str, String, String) {
    let Some(h) = h.filter(|h| !h.found.is_empty()) else { return ("", String::new(), "Not checked yet".into()) };
    let tries = h.found.iter().filter(|f| !f.off_air()).count();
    let worked = h.found.iter().filter(|f| f.works() && !f.off_air()).count();
    let count = format!("Worked {worked} of {tries}");
    let last = &h.found[0];
    match h.trouble(chrono::Utc::now().timestamp()) {
        _ if last.off_air() => ("off", pill("", "Off the air"), "Nothing scheduled".into()),
        3 => ("bad", pill("bad", "Failing"), count),
        2 => ("bad", pill("bad", "Just failed"), count),
        1 => ("bad", pill("warn", last.problems().first().unwrap_or(&"Problems")), count),
        _ => ("", pill("good", "Works"), count),
    }
}

/// Shows the event channels for the next day, from the guide as it is now.
async fn events_page(app: &App) -> Response {
    let slots = if app.cfg.event_channels > 0 { app.cfg.event_channels } else { 10 };
    let work = async {
        let guide = app.guide.get(app).await?;
        plan(app, guide.candidates.clone(), slots).await
    };
    let events = match work.await {
        Ok(events) => events,
        Err(e) => {
            log::error!("couldn't plan the event channels: {e}");
            let what = format!("Couldn't plan the event channels: {e}");
            return problem("/live/events", "Live Events", StatusCode::BAD_GATEWAY, &what);
        }
    };
    let state = if app.cfg.event_channels > 0 {
        "These go to Jellyfin the next time it refreshes its guide."
    } else {
        "Event channels are off. This shows what 10 of them would have. <a href=\"/settings/events#EVENT_CHANNELS\">Add them in Settings</a>"
    };
    let now = chrono::Utc::now();
    let soon: Vec<&Event> = events.iter().filter(|e| e.start < now + chrono::Duration::hours(24)).collect();
    let mut rows = String::new();
    for e in &soon {
        let names: Vec<String> = e.channels.iter().take(3).map(|(_, n)| escape(n)).collect();
        let more = if e.channels.len() > 3 { format!(" and {} more", e.channels.len() - 3) } else { String::new() };
        let _ = write!(
            rows,
            "<tr{}><td>{}<td>{}<td>{}<td><b>{}</b><br><small>{}</small><td>{}{more}</tr>",
            if e.start <= now { " class=hit data-f=now" } else { "" },
            time(&e.start.to_rfc3339()),
            events::channel_name(e.slot),
            escape(format!("{} {}", e.symbol, e.sport).trim()),
            escape(&if e.slot >= events::UHD { format!("{} (4K)", e.title) } else { e.title.clone() }),
            escape(&e.label),
            names.join(", "),
        );
    }
    let body = format!(
        "<p>{state} Highlighted games are on now.</p>\
         <p>{} games in the next 24 hours, and {} later.</p>\
         {}<div id=list><table class=stack><tr><th>Starts<th>Channel<th>Sport<th>Game<th>Shown on</tr>{rows}</table></div>",
        soon.len(),
        events.len() - soon.len(),
        search("#list", "teams, sports, or channels", &[("now", "On now")])
    );
    ok("/live/events", "Live Events", &body)
}

/// Repairs the guide without sending it anywhere, to show what Jellyfin would get.
async fn guide_page(app: &App) -> Response {
    let path = guide::path_for(&app.cfg.lineup_path);
    let digest = app.guide.get(app).await;
    let found = match &digest {
        Ok(f) => &f.summary,
        Err(e) => {
            log::error!("couldn't read the guide at {path}: {e}");
            return problem("/live/rows", "Guide", StatusCode::BAD_GATEWAY, &format!("Couldn't read the guide: {e}"));
        }
    };
    let mut body = format!(
        "<p>{}</p><p>What Jellyfin gets if its guide comes from here. {} listings read from <code>{}</code>.</p>{}",
        guide_note(app),
        found.listings,
        escape(&path),
        row_table(found)
    );
    if app.cfg.tidy_rows {
        let _ = write!(
            body,
            "<p>{} listings are kept out of the rows, because they're paid programming, have nothing on, aren't in English, or are on a channel that keeps failing. They're still in the guide. <a href=\"/settings/events#TIDY_ROWS\">Change this in Settings</a></p>",
            found.tidied
        );
    }
    if app.cfg.list_once {
        body += "<p>Each program is in these rows once, even if several channels have it. Games on the event channels are listed there instead.</p>";
    }
    for (name, titles) in ROWS.iter().zip(&found.on_now) {
        let _ = write!(body, "<details><summary>{name} on Now <small>({})</small></summary>", titles.len());
        if titles.is_empty() {
            body += "<p>None right now.</p></details>";
            continue;
        }
        body += "<ul>";
        for (title, channels) in titles {
            let more = if channels.len() > 3 { format!(" and {} more", channels.len() - 3) } else { String::new() };
            let first = channels.iter().take(3).map(|c| escape(c)).collect::<Vec<_>>().join(", ");
            let _ = write!(body, "<li><b>{}</b> <small>{first}{more}</small>", escape(title));
        }
        body += "</ul></details>";
    }
    ok("/live/rows", "Jellyfin's Rows", &body)
}

fn row_table(s: &Summary) -> String {
    let rows: String =
        (0..4).map(|i| format!("<tr><td>{}<td>{}<td>{}</tr>", ROWS[i], s.before[i], s.after[i])).collect();
    format!("<table class=stack><tr><th>Jellyfin's row<th>Listings before<th>Listings after</tr>{rows}</table>")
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

/// What's open, how long channels took to start, and what was closed.
async fn streams_page(app: &App) -> Response {
    let state = match app.cfg.close_abandoned {
        Close::Off => {
            let how = "Closing abandoned streams is off. To see what it would close, choose <b>Only record what it would close</b> in \
                <a href=\"/settings/checks#CLOSE_ABANDONED\">Settings</a>.";
            return ok("/activity/streams", "Streams", &format!("<p>{how}</p>"));
        }
        Close::Log => "Log only. Nothing is being closed. This shows what it would have done.",
        Close::Close => "Streams that Jellyfin leaves open with nobody watching are closed.",
    };
    let mut body = format!("<p>{state}</p><div id=open data-live>");
    if let Some(e) = app.cleaner.problem() {
        body += &note("bad", &format!("{}. Nothing is closed until it answers.", escape(&settings::plain(&e))));
    }
    let open = app.cleaner.now().await;
    body += "<h2>Open Now</h2>";
    if open.is_empty() {
        body += "<p>None right now.</p>";
    } else {
        body += "<table class=stack><tr><th>Channel<th>Login<th>Video<th>Who</tr>";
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
    body += "</div>";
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
             here is close to that, raise it in <a href=\"/settings/checks#ABANDONED_SECONDS\">Settings</a>.</p>\
             <table class=stack><tr><th>App<th>Channels started<th>Usual<th>Longest</tr>",
            app.cfg.abandoned_secs
        );
        for (device, mut all) in devices {
            all.sort_unstable();
            let (usual, longest) = (all[all.len() / 2], all[all.len() - 1]);
            let _ = write!(
                body,
                "<tr><td>{}<td>{}<td>{}<td>{}</tr>",
                escape(device),
                all.len(),
                count(usual as usize, "second"),
                count(longest as usize, "second")
            );
        }
        body += "</table>";
    }
    let secs = |n: Option<u64>| n.map_or(String::new(), |n| count(n as usize, "second"));
    let (closed, started): (Vec<_>, Vec<_>) = rows.iter().partition(|r| r.closed);
    let title = if app.cfg.close_abandoned == Close::Close { "Closed" } else { "Would Have Closed" };
    let _ = write!(body, "<h2>{title}</h2>");
    if closed.is_empty() {
        body += "<p>None yet.</p>";
    } else {
        body += "<table class=stack><tr><th>Time<th>Channel<th>Login<th>Why</tr>";
        for r in closed {
            let _ = write!(
                body,
                "<tr><td><time datetime=\"{t}\">{t}</time><td>{}<td>{}<td>{}</tr>",
                link(&r.id, &r.channel),
                escape(&r.login),
                escape(&r.note),
                t = r.time
            );
        }
        body += "</table>";
    }
    body += "<h2>Channel Starts</h2><p>Both times count from the pick. Highlighted ones never played.</p>";
    body += &search("#starts", "channels, apps, or logins", &[("never", "Never played")]);
    body += "<div id=starts>";
    body += "<table class=stack><tr><th>Time<th>Channel<th>Login<th>App<th>First video<th>Playing<th>Result</tr>";
    for r in started {
        let _ = write!(
            body,
            "<tr{}><td><time datetime=\"{t}\">{t}</time><td>{}<td>{}<td>{}<td>{}<td>{}<td>{}</tr>",
            if r.playing.is_none() { " class=hit data-f=never" } else { "" },
            link(&r.id, &r.channel),
            escape(&r.login),
            escape(&r.device),
            secs(r.video),
            secs(r.playing),
            escape(&r.note),
            t = r.time
        );
    }
    body += "</table>";
    body += "</div>";
    ok("/activity/streams", "Streams", &body)
}

/// Channels that seem to be copies, and which one would be the main one.
async fn copies_page(app: &App) -> Response {
    let found = match app.finder.get(app).await {
        Ok(f) => f,
        Err(e) => {
            log::error!("couldn't look for copies: {e}");
            return problem(
                "/channels/copies",
                "Copies",
                StatusCode::BAD_GATEWAY,
                &format!("Couldn't look for copies: {e}"),
            );
        }
    };
    let (results, compared) = (app.prober.results(), app.checker.pairs.all());
    let groups = app.api.groups().await.unwrap_or_default();
    let of = |id: &str| groups.get(id).map_or("", String::as_str);
    let doubts = app.doubts.all();
    let (mut sure, mut unsure, mut wrong) = (String::new(), String::new(), String::new());
    let mut totals = [0; 3];
    for group in found.iter() {
        let first = app.combined.reference(group);
        let first_name = group.iter().find(|m| m.id == first).map_or("", |m| m.name.as_str());
        let look = |id: &str| copies::picture(compared.get(&pair_key(id, first)));
        // The guide says they're the same, but the picture may not.
        let (mut ranked, others): (Vec<_>, Vec<_>) =
            group.iter().enumerate().partition(|(_, m)| look(&m.id) != Picture::Differs);
        ranked.sort_by_cached_key(|(_, m)| {
            copies::rank(&app.cfg, &m.name, of(&m.id), results.get(&m.id), doubts.contains_key(&m.id), true)
        });
        let line = |m: &copies::Member, role: &str| {
            let why = match (m.sign, look(&m.id)) {
                _ if m.id == first => "",
                (_, Picture::Differs) => "Same schedule, but a different picture",
                (Sign::Same, Picture::Matches) => "Same schedule, name, and picture",
                (Sign::Same, Picture::NotYet) => "Same schedule and name",
                (Sign::Look, Picture::Matches) => "Same schedule and picture",
                (Sign::Look, Picture::NotYet) => "Same schedule. Picture not compared yet",
            };
            let tries = compared.get(&pair_key(&m.id, first)).map_or(0, |c| c.misses);
            let why = match (look(&m.id), tries) {
                _ if m.id == first => String::new(),
                (Picture::NotYet, 1..) => {
                    format!("Same schedule. The picture didn't match in {tries} of {} tries", MISSES)
                }
                _ => why.to_string(),
            };
            let days = app.finder.days(&m.id, first);
            let hits = compared.get(&pair_key(&m.id, first)).map_or(0, |c| c.hits);
            let why = match look(&m.id) {
                Picture::NotYet if m.id != first && hits > 0 => {
                    format!("{why}. The picture matched during one program, and needs one more")
                }
                _ => why,
            };
            let why = if m.id == first || days == 0 {
                why
            } else {
                format!("{why}. Matched for {}", count(days as usize, "day"))
            };
            let state = match tie(app, (first, first_name), (&m.id, &m.name)) {
                _ if m.id == first || look(&m.id) == Picture::Differs => String::new(),
                Tie::Sure if app.cfg.combine_copies => pill("good", "Combined"),
                Tie::Sure => pill("good", "Ready to combine"),
                Tie::Maybe if days < DAYS => pill("", &format!("{} to go", count((DAYS - days) as usize, "day"))),
                Tie::Maybe => pill("", "Waiting for its picture"),
                Tie::No => pill("", "Kept apart"),
            };
            let said = compared.get(&pair_key(&m.id, first)).and_then(|c| c.said);
            let why = match said {
                _ if m.id == first => why,
                Some(true) => "You said they're the same channel".into(),
                Some(false) => "You said they aren't the same channel".into(),
                None => why,
            };
            let why = match doubts.get(&m.id) {
                Some(d) => format!("{} {}<br>{why}", pill("bad", "Guide may be wrong"), escape(&d.why)),
                None => why,
            };
            let button =
                |answer: &str, text: &str| format!("<button class=plain name=answer value={answer}>{text}</button> ");
            let buttons = match said {
                _ if m.id == first => String::new(),
                Some(_) => button("undo", "Undo"),
                None => button("same", "Same channel") + &button("different", "Not the same"),
            };
            let ask = if buttons.is_empty() {
                buttons
            } else {
                format!(
                    "<form method=post action=\"/channels/copies\"><input type=hidden name=a value=\"{}\">\
                     <input type=hidden name=b value=\"{}\">{buttons}</form>",
                    escape(first),
                    escape(&m.id)
                )
            };
            let (_, label, detail) = health(results.get(&m.id));
            let last = results.get(&m.id).and_then(|h| h.found.iter().find(|f| f.works()));
            let picture =
                last.map_or(String::new(), |f| format!("<br><small>{}p, {:.1} Mbps</small>", f.height, f.rate));
            format!(
                "<tr id=\"{}\"><td>{role}<td>{}<br><small>{}</small><td>{label} <small>{detail}</small>{picture}<td>{state} {why}{ask}</tr>",
                escape(&m.id),
                link(&m.id, &m.name),
                escape(of(&m.id))
            )
        };
        if ranked.len() > 1 {
            let settled = |m: &copies::Member| m.id == first || m.sign == Sign::Same || look(&m.id) == Picture::Matches;
            let role = |n: usize| if n == 0 { "<b>Best</b>" } else { "Copy" };
            let rows: String = ranked.iter().enumerate().map(|(n, (_, m))| line(m, role(n))).collect();
            let (out, n) = if ranked.iter().all(|(_, m)| settled(m)) { (&mut sure, 0) } else { (&mut unsure, 1) };
            let _ = write!(out, "<tbody>{rows}</tbody>");
            totals[n] += 1;
        }
        if !others.is_empty() {
            let rows: String = others.iter().map(|(_, m)| line(m, "Not a copy")).collect();
            let _ = write!(
                wrong,
                "<tbody>{}{rows}</tbody>",
                line(group.iter().find(|m| m.id == first).unwrap_or(&group[0]), "")
            );
            totals[2] += 1;
        }
    }
    let mut body =
        "<p>These channels show the same programs at the same times, for up to a week ahead.</p>".to_string();
    body += if app.cfg.combine_copies {
        "<p>Combining is on. Ones marked <b>Combined</b> are listed once in Jellyfin, and picking one opens the best copy.</p>"
    } else {
        "<p>Combining is off, so this is only a list. Once it looks right, <a href=\"/settings/channels#COMBINE_COPIES\">turn it on in Settings</a>.</p>"
    };
    let _ = write!(
        body,
        "<p>Two copies are combined once they've matched for {DAYS} days and their pictures matched during two different programs. If you can tell, use the buttons, and it won't wait.</p>"
    );
    if app.cfg.preferred_groups.is_empty() {
        body += "<p>To favor your best groups when copies look the same, <a href=\"/settings/channels#PREFERRED_GROUPS\">list them in Settings</a>.</p>";
    }
    body += &search("#list", "copies", &[]);
    body += "<div id=list>";
    let sections = [
        ("Copies", "", &sure),
        (
            "Need a Look",
            "<p>These have different names, so they wait for their pictures to be compared. Channel checks do that.</p>",
            &unsure,
        ),
        (
            "Pictures Didn't Match",
            "<p>These have the same guide. One may have the wrong guide in Dispatcharr, or they may be copies that run too far apart or have different ads. Watch both, and say which.</p>",
            &wrong,
        ),
    ];
    for ((title, note, rows), n) in sections.into_iter().zip(totals) {
        let _ = write!(body, "<h2>{title} <small>({n})</small></h2>");
        if rows.is_empty() {
            body += "<p>None right now.</p>";
        } else {
            let _ = write!(
                body,
                "{note}<table class=\"sets stack\"><tr><th><th>Channel<th>Checks<th>State</tr>{rows}</table>"
            );
        }
    }
    body += "</div>";
    ok("/channels/copies", "Copies", &body)
}

/// What trying the channels has found.
fn checks_page(app: &App) -> Response {
    if !app.cfg.check_channels {
        return ok(
            "/activity/checks",
            "Checks",
            "<p>Channel checks are off. They try your channels with streams nobody is using. <a href=\"/settings/checks#CHECK_CHANNELS\">Turn them on in Settings</a></p>",
        );
    }
    let (now, results) = (app.prober.progress(), app.prober.results());
    let done = results.values().filter(|h| !h.found.is_empty()).count();
    let running: Vec<String> = now.running.iter().map(|n| escape(n)).collect();
    let mut body = format!(
        "<p>Events and combined copies open the channels that do best here.</p>\
         <div id=running data-live><p>Checked {done} of {} channels. {}</p>",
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
        let whose = if app.cfg.provider_streams.is_some() { "from Settings" } else { "from Dispatcharr's tuner count" };
        let _ = write!(
            body,
            "<p>Streams: {all} ({whose}), minus {keep} kept free and {} other people are using, leaves {most} for checks.</p>",
            now.others
        );
    }
    body += "</div>";
    let share = |n: usize, of: usize| (n * 100 + of / 2).checked_div(of).map_or(String::new(), |p| format!("{p}%"));
    let table = |title: &str, first: &str, rows: &[Tally]| {
        let line = |t: &Tally| {
            let name = if t.name.is_empty() { "Unknown" } else { &t.name };
            let channels = if t.channels > 0 { format!("<td>{}", t.channels) } else { String::new() };
            format!(
                "<tr><td>{}{channels}<td>{}<td>{}<td>{}<td>{}<td>{}</tr>",
                escape(name),
                t.checks,
                share(t.worked, t.checks),
                seconds(t.start),
                share(t.hd, t.worked),
                share(t.troubled, t.worked)
            )
        };
        let rows: String = rows.iter().map(line).collect();
        format!(
            "<h2>{title}</h2><table class=stack><tr><th>{first}<th>Checks<th>Worked<th>Usual start<th>HD<th>Had a problem</tr>{rows}</table>"
        )
    };
    let (groups, logins) = probe::tallies(&results);
    if !groups.is_empty() {
        body += &table("By Group", "Group<th>Channels", &groups);
        body += &table("By Login", "Login", &logins);
    }
    let mut steered: Vec<Compared> = app.checker.pairs.all().into_values().filter(|c| c.steered).collect();
    steered.sort_by_key(|c| std::cmp::Reverse(c.at));
    if !steered.is_empty() {
        body += "<details><summary>Steering Decisions</summary><p>These compare the channel someone picked with the one they were sent to. Two broadcasts of one game can have different cameras, so a different picture isn't always a mistake.</p>\
                 <table class=stack><tr><th>Picked<th>Sent to<th>Picture<th>Last compared</tr>";
        for c in steered.iter().take(50) {
            let name = |id: &str| link(id, &app.api.name(id).unwrap_or_default());
            let answer = match (c.steer_hits, c.steer_misses) {
                (0, 0) => "Not sure yet",
                (0, _) => "Different",
                _ => "The same",
            };
            let _ = write!(
                body,
                "<tr><td>{}<td>{}<td>{answer}<td><time datetime=\"{t}\">{t}</time></tr>",
                name(&c.a),
                name(&c.b),
                t = probe::when(c.at).to_rfc3339()
            );
        }
        body += "</table></details>";
    }
    let mut list: Vec<(&String, &History, &Found)> =
        results.iter().filter_map(|(id, h)| Some((id, h, h.found.front()?))).collect();
    list.sort_by_cached_key(|(_, h, _)| {
        let bad = h.found.iter().filter(|f| !f.works() && !f.off_air()).count() * 100 / h.found.len();
        (std::cmp::Reverse(bad), h.name.to_lowercase())
    });
    let line = |(id, h, last): &(&String, &History, &Found)| {
        let tries = h.found.iter().filter(|f| !f.off_air()).count();
        let worked = h.found.iter().filter(|f| f.works() && !f.off_air()).count();
        let worked = if tries == 0 { "Nothing on".to_string() } else { format!("{worked} of {tries}") };
        format!(
            "<tr{}><td>{}<br><small>{}</small><td>{worked}<td>{}<td>{}<td>{}<td>{}</tr>",
            if last.works() || last.off_air() { "" } else { " class=hit" },
            link(id, &h.name),
            escape(&h.group),
            seconds(last.start),
            picture_of(last),
            last.problems().join(", "),
            time(&probe::when(last.at).to_rfc3339())
        )
    };
    let (off, on): (Vec<_>, Vec<_>) = list.iter().partition(|(_, _, last)| last.off_air());
    let (bad, good): (Vec<_>, Vec<_>) = on
        .into_iter()
        .partition(|(_, h, last)| !last.problems().is_empty() || h.found.iter().any(|f| !f.works() && !f.off_air()));
    body += "<h2>Channels</h2>";
    body += &search("#list", "channels, groups, or problems", &[]);
    body += "<div id=list>";
    for (title, about, rows) in [
        ("Problems", "One failure doesn't mean much. Look for channels that fail again and again.", bad),
        (
            "Off the Air",
            "Nothing to see, but the guide has nothing on either, like a team's channel with no game. These don't count as failures.",
            off,
        ),
        ("No Problems", "", good),
    ] {
        let open = if rows.len() <= LONG && title == "Problems" { " open" } else { "" };
        let _ = write!(
            body,
            "<details{open}><summary>{title} <small>({})</small></summary><p>{about}</p><table class=stack>\
             <tr><th>Channel<th>Worked<th>Last start<th>Picture<th>Problems<th>Last check</tr>{}</table></details>",
            rows.len(),
            rows.iter().map(line).collect::<String>()
        );
    }
    body += "</div>";
    ok("/activity/checks", "Checks", &body)
}

fn entry(i: &Listing) -> String {
    let sub = if i.sub_title.is_empty() { String::new() } else { format!(" - {}", i.sub_title) };
    let others = if i.others > 0 { format!(" and {} more like it", i.others) } else { String::new() };
    format!(
        "<li><b>{}</b>{others}: {}<br><small>{}</small>",
        link(&i.id, &i.channel),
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
        "<p>Compare what two channels are showing now.</p><form class=find>\
         <input name=a placeholder=\"First channel\" value=\"{}\"> \
         <input name=b placeholder=\"Second channel\" value=\"{}\"> <button>Compare</button></form>",
        escape(&names[0]),
        escape(&names[1])
    );
    if names.iter().all(|n| !n.is_empty()) {
        body += &compare_named(app, &names).await.unwrap_or_else(|e| format!("<p>{}</p>", escape(&e)));
    }
    ok("/live/compare", "Compare Two Channels", &body)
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
    let mut last = app.scanned.lock().await;
    let fresh = last.as_ref().filter(|(at, _)| at.elapsed() < Duration::from_secs(60)).map(|(_, s)| s.clone());
    let found = match fresh {
        Some(s) => Ok(s),
        None => scan(&app.cfg, &app.api).await.map(Arc::new),
    };
    let found = match found {
        Ok(f) => {
            *last = (f.changed == 0).then(|| (std::time::Instant::now(), f.clone()));
            f
        }
        Err(e) => {
            log::error!("guide scan failed: {e}");
            return problem("/live", "On Now", StatusCode::BAD_GATEWAY, &format!("Couldn't read the guide: {e}"));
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
         <a href=\"/live/compare\">Compare two channels</a>.</p>\
         <h2>The Same</h2><p>Each group would share one stream.</p>{}\
         <h2>Probably the Same</h2><p>The guide can't prove these, so they're left alone unless the video check confirms them \
         or you allow probable matches in <a href=\"/settings/steering#CONFIDENCE\">Settings</a>.</p>{}",
        found.channels,
        found.with_guide,
        list(&found.same),
        list(&found.likely)
    );
    ok("/live", "On Now", &body)
}

/// What looks wrong, by where it most likely comes from, and a way to say that something did.
async fn problems_page(app: &App) -> Response {
    let mut body = "<h2>Something Went Wrong?</h2>\
        <p>Press this while it's happening, or right after. It saves what every stream, app, and server was doing for the last 10 minutes, so it can be looked into later.</p>\
        <form method=post action=\"/activity/problems\"><p><input name=note class=wide maxlength=500 placeholder=\"What happened? (optional)\" aria-label=\"What happened\"></p>\
        <p><button>Something Went Wrong</button></p></form><div id=reports>"
        .to_string();
    let reports = app.recorder.reports();
    let newest = reports.first().and_then(|(_, text)| serde_json::from_str::<serde_json::Value>(text).ok());
    let at = newest.and_then(|r| chrono::DateTime::parse_from_rfc3339(r["time"].as_str()?).ok());
    if at.is_some_and(|t| (chrono::Utc::now() - t.to_utc()).num_seconds() < 60) {
        body += &note("good", "Saved. It will be in the export.");
    }
    if !reports.is_empty() {
        body += "<table class=stack><tr><th>When<th>What happened<th>Playing</tr>";
        for (_, text) in reports.iter().take(10) {
            let r: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
            let playing: Vec<String> = r["playing"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|v| escape(v["channel"].as_str().unwrap_or("")))
                .collect();
            let said = r["note"].as_str().filter(|n| !n.is_empty()).unwrap_or("No note");
            let playing = if playing.is_empty() { "Nothing".to_string() } else { playing.join(", ") };
            let _ = write!(
                body,
                "<tr><td>{}<td>{}<td>{playing}</tr>",
                time(r["time"].as_str().unwrap_or("")),
                escape(said)
            );
        }
        body += "</table>";
    }
    body += "</div>";
    let mut all = trouble::setup(app).await;
    all.extend(trouble::findings(app));
    let bad = all.iter().filter(|f| f.bad).count();
    let _ =
        write!(body, "<h2>What Looks Wrong</h2><p>From the last {} days. Causes are a best guess.</p>", trouble::DAYS);
    if bad == 0 {
        body += &note("good", "Nothing that needs fixing.");
    }
    for (from, name, about) in trouble::PLACES {
        let here: Vec<_> = all.iter().filter(|f| f.from == *from).collect();
        if here.is_empty() {
            continue;
        }
        let login = here.iter().any(|f| !f.login.is_empty());
        let _ = write!(
            body,
            "<h3>{name}</h3><p>{about}</p><table class=stack><tr><th>Problem<th>Details<th>Times<th>Last{}</tr>",
            if login { "<th>Login" } else { "" }
        );
        for f in here {
            let state = if f.bad { pill("bad", "Look into it") } else { pill("", "Good to know") };
            let what = if f.id.is_empty() { escape(&f.what) } else { link(&f.id, &f.what) };
            let times = if f.times > 0 { f.times.to_string() } else { String::new() };
            let last = f.last.as_deref().map_or(String::new(), time);
            let _ = write!(body, "<tr><td>{what}<br>{state}<td>{}<td>{times}<td>{last}", escape(&f.more));
            if login {
                let _ = write!(body, "<td>{}", escape(&f.login));
            }
            body += "</tr>";
        }
        body += "</table>";
    }
    body += "<h2>Watching Lately</h2>";
    let mut viewings = app.recorder.now().await;
    let saved: Vec<Viewing> = watch::lines(&app.cfg.data_dir, watch::VIEWINGS);
    let playing = viewings.len();
    viewings.extend(saved.into_iter().rev().take(30));
    if !app.cfg.record_playback {
        body += "<p>Nothing is being recorded. Turn on <a href=\"/settings/checks#RECORD_PLAYBACK\">Record how streams play</a>.</p>";
    } else if viewings.is_empty() {
        body += "<p>Nobody has watched anything since this was turned on. It needs Jellyfin's address and key.</p>";
    } else {
        body += "<table class=stack><tr><th>When<th>Channel<th>App<th>How it went<th>Login</tr>";
        for (i, v) in viewings.iter().enumerate() {
            let state = match v.cause() {
                _ if i < playing && v.cause().is_none() => pill("good", "Playing now"),
                None => pill("good", "Fine"),
                Some(watch::Cause::Provider) => pill("bad", "Video came too slowly or stopped"),
                Some(watch::Cause::Server) => pill("bad", "Jellyfin fell behind"),
                Some(watch::Cause::Player) => pill("bad", "The player fell behind"),
            };
            let long =
                if v.seconds < 120 { format!("{} seconds", v.seconds) } else { format!("{} minutes", v.seconds / 60) };
            let wait = v.wait.map_or(String::new(), |w| format!(", {w:.0}s to start"));
            let how = match v.method.as_str() {
                "DirectPlay" => "played directly",
                "Transcode" if v.converts_video => "video converted",
                "" => "",
                _ => "sound or wrapping converted",
            };
            let _ = write!(
                body,
                "<tr><td>{}<td>{}<td>{}<br><small>{}, {how}</small><td>{state}<br><small>{long}{wait}</small><td>{}</tr>",
                time(&v.time),
                link(&v.id, if v.opened.is_empty() { &v.channel } else { &v.opened }),
                escape(&v.app),
                escape(&v.who),
                escape(&v.login)
            );
        }
        body += "</table>";
    }
    ok("/activity/problems", "Problems", &body)
}

fn export_page() -> Response {
    ok(
        "/settings/export",
        "Export",
        "<p>Puts everything channel-steer knows into one ZIP file, so someone can look into a problem or review the results.</p>\
         <p><a class=button id=export href=\"/settings/export/download\" download>Download the Export</a></p>\
         <div id=progress role=status hidden><progress></progress><span></span></div>\
         <p>This can take a minute or two, because it reads the whole guide. The download starts by itself.</p>\
         <h2>What's in It</h2><ul><li>Every page in the menu\
         <li>Every channel, with its group, number, and guide source<li>Two days of the guide, as Dispatcharr sends it<li>All check results, decisions, and streams, not only the latest\
         <li>What looks wrong, how every stream played, and any problems you reported<li>What Jellyfin's and Dispatcharr's logs say about live TV<li>Your settings, and the log</ul>\
         <h2>What's Left Out</h2><p>API keys, web and network addresses, and your ZIP code. Provider logins and the people watching are numbered instead of named, and anything in Jellyfin's logs about movies and other files is left out.</p>\
         <p>It still has your channel, group, and guide source names, your local stations, and what was watched. Only give it to someone you trust with that.</p>",
    )
}

async fn download(host: &Arc<Host>, app: &App) -> Response {
    let made = match host.export.file() {
        Some(file) => Ok(file),
        // Someone without the script goes straight here.
        None => export::make(host, app, &|_| {}).await.map(axum::body::Bytes::from),
    };
    match made {
        Ok(file) => {
            let name = chrono::Local::now().format("attachment; filename=\"channel-steer-%Y-%m-%d-%H%M.zip\"");
            let kind = "application/zip".to_string();
            ([(header::CONTENT_TYPE, kind), (header::CONTENT_DISPOSITION, name.to_string())], file).into_response()
        }
        Err(e) => {
            log::error!("couldn't make the export: {e}");
            let what = format!("Couldn't make the export: {e}");
            problem("/settings/export", "Export", StatusCode::INTERNAL_SERVER_ERROR, &what)
        }
    }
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
        "<p>The {} market, from <a href=\"https://wheresiton.com/local-channels\">Where's It On</a> \
         (<a href=\"https://creativecommons.org/licenses/by-sa/4.0/\">CC BY-SA 4.0</a>).</p>\
         <table class=stack><tr><th>Number<th>Station<th>Channel<th></tr>{rows}</table>",
        escape(&locals.market)
    )
}

/// Every channel, with its number, how it's been doing, and why it's hidden if it is.
async fn channels_page(app: &App) -> Response {
    let rows = match app.api.numbered().await {
        Ok(r) => r,
        Err(e) => {
            log::error!("couldn't read the lineup: {e}");
            let what = format!("Couldn't read the lineup: {e}");
            return problem("/channels", "Channels", StatusCode::BAD_GATEWAY, &what);
        }
    };
    // When a setting is off, this shows what it would do.
    let cfg = Config { channel_order: true, hide_empty: true, hide_other_locals: true, ..(*app.cfg).clone() };
    let (locals, trouble) = app.locals.get(&cfg).await;
    let mut channels = app.order.preview(&cfg, locals.as_ref(), &rows, &app.prober.sizes());
    channels.sort_by(|a, b| sort_number(&a.number).total_cmp(&sort_number(&b.number)));
    let learned = app.guide.learned();
    for c in &mut channels {
        c.hidden |= learned.finished.contains(&c.id);
    }
    let mut body = String::new();
    if !app.cfg.channel_order {
        body += &note(
            "",
            "Sorting is off, so Jellyfin has Dispatcharr's numbers. This shows the ones it would get. <a href=\"/settings/channels#CHANNEL_ORDER\">Turn it on in Settings</a>",
        );
    }
    if let Some(l) = &locals {
        let table = local_table(&app.cfg, l, &channels);
        let _ = write!(body, "<details><summary>Your Local Stations</summary>{table}</details>");
    }
    if let Some(e) = trouble {
        let after =
            if locals.is_some() { "The last ones it found are still used." } else { "It tries again every hour." };
        body += &note("bad", &format!("Couldn't look up your local stations: {}. {after}", escape(&e)));
    }
    let mut groups = app.api.known_groups();
    if groups.is_empty() {
        let _ = tokio::time::timeout(Duration::from_secs(5), app.api.groups()).await;
        groups = app.api.known_groups();
    }
    let (results, copies, dead) = (app.prober.results(), app.combined.would_hide(), app.prober.dead());
    let doubts = app.doubts.all();
    let line = |c: &Channel| {
        let (flag, label, detail) = health(results.get(&c.id));
        let (mut flags, mut notes) = (vec![flag], vec![]);
        let mut gone = false;
        if let Some(face) = copies.get(&c.id) {
            flags.push("copy");
            gone |= app.cfg.combine_copies;
            let what = if app.cfg.combine_copies { "Combined with" } else { "Could be combined with" };
            notes.push(format!("{what} {}", link(face, &app.api.name(face).unwrap_or_default())));
        }
        if dead.contains(&c.id) {
            flags.push("dead");
            gone |= app.cfg.hide_dead;
            notes.push(format!("Failed for days{}", if app.cfg.hide_dead { ", so it's hidden" } else { "" }));
        }
        if let Some(height) = not_4k(&c.name, results.get(&c.id)) {
            notes.push(format!("Says 4K, but it's {height}p"));
        }
        if let Some(d) = doubts.get(&c.id) {
            flags.push("guide");
            notes.push(escape(&d.why));
        }
        if c.hidden {
            let (on, why) = match c.away {
                true => (app.cfg.hide_other_locals, "it's from another city"),
                false if learned.finished.contains(&c.id) => (app.cfg.hide_empty, "its event is over"),
                false => (app.cfg.hide_empty, "it's empty"),
            };
            gone |= on;
            notes.push(format!("{} because {why}", if on { "Hidden" } else { "Would be hidden" }));
        }
        if gone {
            flags.push("hidden");
        }
        if c.old != c.number || c.hidden {
            notes.push(format!("{} in Dispatcharr", escape(&c.old)));
        }
        format!(
            "<tr data-f=\"{}\"><td>{}<td>{}<br><small>{}</small><td>{label} <small>{detail}</small><td><small>{}</small></tr>",
            flags.join(" ").trim(),
            if c.hidden { "" } else { &c.number },
            link(&c.id, &c.name),
            escape(groups.get(&c.id).map_or("", String::as_str)),
            notes.join(". ")
        )
    };
    let mut lists = String::new();
    let mut add = |title: &str, note: &str, wanted: &dyn Fn(&Channel) -> bool| {
        let found: Vec<&Channel> = channels.iter().filter(|c| wanted(c)).collect();
        if found.is_empty() {
            return;
        }
        let rows: String = found.iter().map(|c| line(c)).collect();
        let open = if channels.len() <= LONG { " open" } else { "" };
        let _ = write!(
            lists,
            "<details{open}><summary>{title} <small>({})</small></summary>{note}<table class=stack>\
             <tr><th>Number<th>Channel<th>Checks<th>Notes</tr>{rows}</table></details>",
            found.len()
        );
    };
    for (i, section) in SECTIONS.iter().enumerate() {
        let note = if i == NOT_SORTED {
            "<p>Their names don't say where they belong. To place one, open it and give it a number.</p>"
        } else if i == UHD {
            "<p>Channels that say they're 4K. Channel checks correct this after about two weeks, if it's always 4K or never.</p>"
        } else {
            ""
        };
        add(section.name, note, &|c| !c.hidden && c.section == Some(i));
    }
    add("Keeping Their Own Numbers", "", &|c| !c.hidden && c.section.is_none());
    add("Empty or Over", "<p>These come back when they have something on.</p>", &|c| c.hidden && !c.away);
    add("Stations From Other Cities", "<p>Event channels can still use these.</p>", &|c| c.away);
    let choices = [
        ("bad", "With problems"),
        ("copy", "Copies"),
        ("dead", "Failed for days"),
        ("off", "Off the air"),
        ("hidden", "Hidden"),
        ("guide", "Guide may be wrong"),
    ];
    let _ = write!(body, "{}<div id=list>{lists}</div>", search("#list", "names, groups, or numbers", &choices));
    ok("/channels", "Channels", &body)
}

/// Everything known about one channel.
async fn channel_page(app: &App, id: &str, query: &str) -> Response {
    let path = format!("/channel/{id}");
    let rows = match app.api.numbered().await {
        Ok(r) => r,
        Err(e) => {
            return problem(&path, "Channel", StatusCode::BAD_GATEWAY, &format!("Couldn't read the lineup: {e}"));
        }
    };
    let channels = crate::web::arranged(app, &rows).await;
    let Some(c) = channels.iter().find(|c| c.id == id) else {
        return problem("", "Channel", StatusCode::NOT_FOUND, "That channel isn't in the lineup");
    };
    let limit = Duration::from_secs(8);
    let one = [(c.id.clone(), c.name.clone())];
    let (listing, sources) = tokio::join!(
        async { tokio::time::timeout(limit, app.api.listings(&one)).await.ok()?.ok()?.into_iter().next() },
        async { tokio::time::timeout(limit, app.api.guide_sources()).await.ok()?.ok() },
    );
    let results = app.prober.results();
    let history = results.get(id);
    let (_, label, detail) = health(history);
    let mut body = String::new();
    if query.contains("done=check") {
        body += &note("good", "It's checked next, once a stream is free.");
    }
    if query.contains("done=guide") {
        body += &note("good", "Saved, and in use right away.");
    }
    if query.contains("done=number") {
        body += &note("good", "Saved. Jellyfin gets the new number the next time it refreshes its guide.");
    }
    let copies = app.combined.would_hide();
    let mut facts: Vec<(&str, String)> = vec![];
    let hidden = match copies.get(id) {
        _ if !c.hidden => String::new(),
        Some(face) if app.cfg.combine_copies => {
            format!("It's combined with {}", link(face, &app.api.name(face).unwrap_or_default()))
        }
        _ if c.away => "It's from another city".into(),
        _ if app.cfg.hide_dead && app.prober.dead().contains(id) => "It has failed for days".into(),
        _ if app.guide.learned().finished.contains(id) => "Its event is over".into(),
        _ => "It's empty".into(),
    };
    facts.push((
        "In Jellyfin",
        if c.hidden { format!("Hidden. {hidden}") } else { format!("Number {}", escape(&c.number)) },
    ));
    facts.push(("In Dispatcharr", format!("Number {}", escape(&c.old))));
    if let Some(s) = c.section {
        facts.push(("Section", SECTIONS[s].name.into()));
    }
    facts.push(("Group", escape(app.api.known_groups().get(id).map_or("Unknown", String::as_str))));
    facts.push((
        "On now",
        match &listing {
            Some((_, l)) if !l.title.is_empty() => format!(
                "{}<br><small>{}</small>",
                escape(&if l.sub_title.is_empty() {
                    l.title.clone()
                } else {
                    format!("{} - {}", l.title, l.sub_title)
                }),
                escape(&evidence(l))
            ),
            _ => "Nothing in the guide".into(),
        },
    ));
    if let Some(s) = &sources {
        let text = |v: &serde_json::Value| escape(v.as_str().unwrap_or("Unknown"));
        facts.push((
            "Guide source",
            s.channels.get(id).map_or("None".into(), |g| {
                format!("{}<br><small>{}, {}</small>", text(&g["source"]), text(&g["name"]), text(&g["id"]))
            }),
        ));
    }
    let (doubt, answer) = (app.doubts.of(id), app.doubts.answer(id));
    if let Some(d) = &doubt {
        let (label, what) = match d.level {
            Level::Wrong if d.real.is_some() => (
                "Wrong guide",
                "Jellyfin gets that channel's guide for it. Events and copies use it when nothing else works.",
            ),
            Level::Wrong => ("Wrong guide", "It isn't used for events, steering, or copies."),
            Level::Unsure => {
                ("Guide may be wrong", "Events and copies use other channels first, and steering leaves it alone.")
            }
        };
        let with: Vec<String> = app.doubts.suspects().into_iter().filter(|(_, b)| b == id).map(|(a, _)| a).collect();
        let with: Vec<String> = with.iter().map(|a| link(a, &app.api.name(a).unwrap_or_default())).collect();
        let next = match with.len() {
            _ if d.real.is_some() => String::new(),
            0 => " There's no other channel to compare it with, to find out what it really is.".into(),
            _ if !app.cfg.check_channels => String::new(),
            _ => format!(" Its picture is being compared with {}, to find out what it really is.", with.join(", ")),
        };
        facts.push(("Guide check", format!("{} {}. {what}{next}", pill("bad", label), escape(&d.why))));
    } else if let Some(name) = app.doubts.cleared_by(id) {
        let why = format!("Its picture and its guide both match {name}, so only its name is off.");
        facts.push(("Guide check", format!("{} {}", pill("good", "Right guide"), escape(&why))));
    } else if answer.is_some() {
        facts.push(("Guide check", format!("{} You said its guide is right.", pill("good", "Right guide"))));
    }
    if let Some(text) = size_note(&c.name, history) {
        facts.push(("4K", text));
    }
    facts.push(("Checks", format!("{label} {detail}")));
    body += "<table class=stack>";
    for (name, value) in facts {
        let _ = write!(body, "<tr><td><b>{name}</b><td>{value}</tr>");
    }
    body += "</table>";

    let _ = write!(
        body,
        "<h2>Change It</h2><form class=find method=post action=\"{path}\">\
        <input name=number type=number min=1 max=999 aria-label=\"Number\" placeholder=\"Number from 1 to 999\" value=\"{}\"><button>Set its number</button></form>",
        app.cfg.channel_numbers.iter().find(|(_, n)| *n == norm(&c.name)).map_or(String::new(), |(n, _)| n.to_string())
    );
    if app.cfg.channel_order {
        body += "<p class=dim>Leave it blank to go back to the usual number.</p>";
    } else {
        body += "<p class=dim>Numbers need sorting, which is off. <a href=\"/settings/channels#CHANNEL_ORDER\">Turn it on in Settings</a></p>";
    }
    let button = |value: &str, text: &str| format!("<button class=plain name=guide value={value}>{text}</button> ");
    let buttons = match (&answer, &doubt) {
        (Some(_), _) => button("undo", "Undo your answer about its guide"),
        (None, Some(_)) => button("wrong", "Wrong guide") + &button("right", "Guide is right"),
        (None, None) => button("wrong", "Wrong guide"),
    };
    let _ = write!(
        body,
        "<form method=post action=\"{path}\">{buttons}</form>\
         <p class=dim>Use Wrong guide if the guide lists something other than what's on. Nothing changes in Dispatcharr. Your answer lasts until Dispatcharr gives the channel a different guide.</p>"
    );
    if app.cfg.check_channels {
        let _ = write!(
            body,
            "<form method=post action=\"{path}\"><button class=plain name=check value=1>Check it next</button></form>"
        );
    }

    let groups = app.finder.known();
    if let Some(group) = groups.iter().find(|g| g.iter().any(|m| m.id == id)) {
        let list: Vec<(String, String)> = group.iter().map(|m| (m.id.clone(), m.name.clone())).collect();
        body += "<h2>Copies</h2><p>Best first. <a href=\"/channels/copies\">See all copies</a></p><table class=stack><tr><th>Channel<th>Checks</tr>";
        for (other, name) in crate::web::best_first(app, list, true) {
            let (_, label, detail) = health(results.get(&other));
            let name = if other == id { format!("{} (this one)", escape(&name)) } else { link(&other, &name) };
            let _ = write!(body, "<tr><td>{name}<td>{label} <small>{detail}</small></tr>");
        }
        body += "</table>";
    }
    if let Some(h) = history.filter(|h| !h.found.is_empty()) {
        body += "<h2>Latest Checks</h2><table class=stack><tr><th>Time<th>Start<th>Picture<th>Login<th>Result</tr>";
        for f in &h.found {
            let result = match f.problems() {
                _ if f.off_air() => "Nothing scheduled".to_string(),
                p if p.is_empty() => "Works".into(),
                p => p.join(", "),
            };
            let _ = write!(
                body,
                "<tr><td>{}<td>{}<td>{}<td>{}<td>{result}</tr>",
                time(&probe::when(f.at).to_rfc3339()),
                seconds(f.start),
                picture_of(f),
                escape(&f.login)
            );
        }
        body += "</table>";
    }
    let starts: Vec<_> = app.cleaner.rows().into_iter().filter(|r| r.id == id).take(10).collect();
    if !starts.is_empty() {
        body += "<h2>Latest Streams</h2><table class=stack><tr><th>Time<th>What happened</tr>";
        for r in starts {
            let _ = write!(body, "<tr><td>{}<td>{}</tr>", time(&r.time), escape(&r.note));
        }
        body += "</table>";
    }
    ok(&path, &escape(&c.name), &body)
}

/// The size of a channel that says it's 4K and lately isn't.
fn not_4k(name: &str, history: Option<&History>) -> Option<u32> {
    let h = history.filter(|h| named_uhd(name) && h.is_uhd() == Some(false))?;
    h.found.iter().find(|f| f.works()).map(|f| f.height)
}

/// What the checks say about a channel being 4K, if that or its name makes it worth saying.
fn size_note(name: &str, history: Option<&History>) -> Option<String> {
    let size = history?.size.as_ref()?;
    let says = named_uhd(name);
    if !says && !size.uhd && size.settled.is_none_or(|(uhd, _)| !uhd) {
        return None;
    }
    let what = if size.uhd { "In 4K" } else { "Not in 4K" };
    let since = time(&probe::when(size.since).to_rfc3339());
    let mut text = format!("{what} every time since {since}, in {}", count(size.checks as usize, "check"));
    if let Some((uhd, at)) = size.settled.filter(|(uhd, _)| *uhd != says) {
        let place = if uhd { "in" } else { "out of" };
        let _ = write!(
            text,
            "<br><small>It's been kept {place} the 4K section since {}, whatever its name says.</small>",
            time(&probe::when(at).to_rfc3339())
        );
    }
    Some(text)
}

fn seconds(s: Option<f32>) -> String {
    s.map_or(String::new(), |s| format!("{s:.1} seconds"))
}

fn picture_of(f: &Found) -> String {
    if f.height > 0 { format!("{}p, {} fps, {:.1} Mbps", f.height, f.fps, f.rate) } else { String::new() }
}
