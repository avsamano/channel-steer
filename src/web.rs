//! The HTTP side: Dispatcharr's tuner files, redirects to video, and the settings that start it all.

use crate::abandoned::Cleaner;
use crate::combined::Combined;
use crate::config::Config;
use crate::copies::{self, Finder, Target};
use crate::digest::Guide;
use crate::dispatcharr::{Dispatcharr, root, row, stream_channel};
use crate::doubts::Doubts;
use crate::events::{self, Event, Schedule};
use crate::guide::{self, Finished, Repairer, Summary};
use crate::listing::norm;
use crate::locals::{Locals, Lookup};
use crate::order::{self, Channel, Order, Renumber};
use crate::pages;
use crate::pairs::Pairs;
use crate::probe::Prober;
use crate::refresh::{self, Made, Refresher};
use crate::scan::Scan;
use crate::settings::{Store, Values};
use crate::steer::{Kind, Steerer};
use crate::verify::Checker;
use crate::watch::Recorder;
use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::task::AbortHandle;

/// Everything that runs with one set of settings.
pub struct App {
    pub cfg: Arc<Config>,
    pub api: Arc<Dispatcharr>,
    pub steerer: Arc<Steerer>,
    /// The last scan of what's on, for the On Now page.
    pub scanned: tokio::sync::Mutex<Option<(Instant, Arc<Scan>)>>,
    pub guide: Guide,
    /// What the last guide Jellyfin downloaded looked like.
    pub repaired: Mutex<Option<Summary>>,
    pub schedule: Schedule,
    pub order: Order,
    pub locals: Lookup,
    pub cleaner: Arc<Cleaner>,
    pub recorder: Arc<Recorder>,
    pub checker: Arc<Checker>,
    pub prober: Arc<Prober>,
    pub doubts: Arc<Doubts>,
    pub refresher: Arc<Refresher>,
    pub finder: Arc<Finder>,
    pub combined: Combined,
}

impl App {
    /// `before` is what ran until now, if the settings just changed.
    pub fn new(cfg: Config, before: Option<&App>) -> Arc<Self> {
        let cfg = Arc::new(cfg);
        let api = Arc::new(Dispatcharr::new(cfg.clone()));
        let pairs = before.map_or_else(|| Arc::new(Pairs::load(&cfg)), |b| b.checker.pairs.clone());
        let checker = Arc::new(Checker::new(cfg.clone(), api.clone(), pairs));
        let doubts = Arc::new(Doubts::load(&cfg));
        let prober = Arc::new(Prober::new(cfg.clone(), api.clone(), checker.clone()));
        Arc::new(Self {
            steerer: Arc::new(Steerer::new(cfg.clone(), api.clone(), checker.clone(), prober.clone(), doubts.clone())),
            scanned: Default::default(),
            guide: Guide::load(&cfg),
            repaired: Mutex::new(before.and_then(|b| b.repaired.lock().unwrap().clone())),
            schedule: Schedule::load(&cfg),
            order: Order::load(&cfg),
            locals: Lookup::load(&cfg),
            cleaner: Arc::new(Cleaner::new(cfg.clone(), api.clone())),
            recorder: Arc::new(Recorder::new(cfg.clone(), api.clone())),
            prober,
            doubts,
            checker,
            refresher: Arc::new(Refresher::new(cfg.clone())),
            finder: Arc::new(Finder::load(&cfg)),
            combined: Combined::load(&cfg),
            cfg,
            api,
        })
    }

    /// Starts everything that works in the background.
    fn spawn(self: &Arc<Self>) -> Vec<AbortHandle> {
        let mut tasks = vec![
            tokio::spawn(self.finder.clone().run(self.clone())),
            tokio::spawn(self.doubts.clone().run(self.clone())),
            tokio::spawn(self.refresher.clone().run(self.clone())),
            tokio::spawn(self.cleaner.clone().run(self.clone())),
            tokio::spawn(self.recorder.clone().run(self.clone())),
            tokio::spawn(self.prober.clone().run(self.clone())),
            tokio::spawn(self_check(self.clone())),
        ];
        if self.cfg.verify {
            tasks.push(tokio::spawn(self.checker.clone().run()));
        }
        tasks.iter().map(|t| t.abort_handle()).collect()
    }
}

/// Says at startup whether Dispatcharr's address and key work.
async fn self_check(app: Arc<App>) {
    let report = |what: &str, result: Result<String, String>| match result {
        Ok(note) => log::info!("check: {what} ok{note}"),
        Err(e) => log::error!("check: {what} FAILED: {e}"),
    };
    let lineup = app.api.lineup(None).await;
    let first = lineup.as_ref().ok().and_then(|l| l.first().cloned());
    report("lineup", lineup.map(|l| format!(" ({} channels)", l.len())));
    report("active streams", app.api.playing().await.map(|_| String::new()));
    if let Some(first) = first {
        report("guide", app.api.listings(&[first]).await.map(|_| String::new()));
    }
    if !app.cfg.jellyfin_url.is_empty() {
        report("Jellyfin", app.cleaner.check().await);
    }
    // So the first person to pick something doesn't wait for them.
    let _ = app.api.groups().await;
}

/// Keeps the app running, and replaces it when the settings change.
pub struct Host {
    app: RwLock<Option<Arc<App>>>,
    /// Why there's no app, if there isn't one.
    problem: Mutex<Option<String>>,
    pub store: Store,
    pub export: crate::export::Progress,
    tasks: Mutex<Vec<AbortHandle>>,
    /// Off for tests, which do the background work themselves.
    background: bool,
    changing: tokio::sync::Mutex<()>,
}

impl Host {
    pub fn new(store: Store, background: bool) -> Arc<Self> {
        let host = Self {
            app: RwLock::new(None),
            problem: Mutex::new(None),
            tasks: Mutex::default(),
            background,
            changing: Default::default(),
            store,
            export: Default::default(),
        };
        match host.store.config(&host.store.values()) {
            Ok(cfg) => host.start(cfg),
            Err(e) => {
                log::error!("{e}");
                *host.problem.lock().unwrap() = Some(e);
            }
        }
        Arc::new(host)
    }

    pub fn app(&self) -> Option<Arc<App>> {
        self.app.read().unwrap().clone()
    }

    pub fn problem(&self) -> Option<String> {
        self.problem.lock().unwrap().clone()
    }

    fn start(&self, cfg: Config) {
        log::info!(
            "mode={:?} confidence={:?} verify={} dispatcharr={}",
            cfg.mode,
            cfg.confidence,
            cfg.verify,
            cfg.internal
        );
        let app = App::new(cfg, self.app().as_deref());
        if self.background {
            *self.tasks.lock().unwrap() = app.spawn();
        }
        *self.app.write().unwrap() = Some(app);
        *self.problem.lock().unwrap() = None;
    }

    /// Saves the settings and starts over with them. Nobody's video is interrupted, because it
    /// doesn't come through here.
    pub async fn change(&self, values: Values) -> Result<(), String> {
        let _one_at_a_time = self.changing.lock().await;
        let cfg = self.store.config(&values)?;
        let changed = crate::settings::changes(&self.store.values(), &values);
        self.store.save(values)?;
        for task in self.tasks.lock().unwrap().drain(..) {
            task.abort();
        }
        if let Some(app) = self.app() {
            app.prober.stop();
            app.recorder.stop().await;
        }
        // The checks' streams take a moment to close.
        tokio::time::sleep(Duration::from_millis(300)).await;
        self.start(cfg);
        log::info!("the settings changed: {}", if changed.is_empty() { "nothing" } else { &changed });
        Ok(())
    }
}

pub fn router(host: Arc<Host>) -> Router {
    Router::new().fallback(handle).with_state(host)
}

fn header_of(req: &Request, name: header::HeaderName) -> &str {
    req.headers().get(name).and_then(|h| h.to_str().ok()).unwrap_or("")
}

async fn handle(State(host): State<Arc<Host>>, req: Request) -> Response {
    let path = req.uri().path().to_string();
    let query = req.uri().query().map(|q| format!("?{q}")).unwrap_or_default();
    let mut res = if *req.method() == Method::POST {
        // Another site's page can't change anything here.
        let from = header_of(&req, header::ORIGIN).split_once("://").map_or("", |(_, host)| host).to_string();
        if from.is_empty() || from != header_of(&req, header::HOST) {
            return (StatusCode::FORBIDDEN, "This has to come from channel-steer's own pages").into_response();
        }
        match axum::body::to_bytes(req.into_body(), 200_000).await {
            Ok(body) => pages::post(&host, &path, &String::from_utf8_lossy(&body)).await,
            Err(_) => StatusCode::PAYLOAD_TOO_LARGE.into_response(),
        }
    } else if req.method() != Method::GET && req.method() != Method::HEAD {
        StatusCode::METHOD_NOT_ALLOWED.into_response()
    } else if path == "/healthz" {
        "ok".into_response()
    } else if let Some(app) = host.app() {
        let ask = Ask {
            look_only: *req.method() == Method::HEAD,
            host: header_of(&req, header::HOST).to_string(),
            jellyfin: header_of(&req, header::USER_AGENT).starts_with("Jellyfin"),
        };
        serve(&host, &app, ask, &path, &query).await
    } else if path.starts_with("/hdhr/") || path.starts_with("/proxy/") || guide::is_guide(&path) {
        (StatusCode::SERVICE_UNAVAILABLE, "channel-steer isn't set up yet").into_response()
    } else {
        pages::setup(&host, &path)
    };
    res.headers_mut().insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    res
}

struct Ask {
    /// HEAD only asks for the content type. Nobody is tuning in.
    look_only: bool,
    host: String,
    /// Someone looking at the guide in a browser doesn't count as Jellyfin having it.
    jellyfin: bool,
}

async fn serve(host: &Arc<Host>, app: &Arc<App>, ask: Ask, path: &str, query: &str) -> Response {
    let Ask { look_only, host: here, jellyfin } = ask;
    if let Some(wanted) = stream_channel(path) {
        let Some(target) = choose(app, &wanted, look_only).await else {
            return (StatusCode::NOT_FOUND, "Nothing is on this event channel right now").into_response();
        };
        if !look_only {
            for id in app.steerer.unwanted() {
                app.prober.ask(&id);
            }
            app.prober.make_way(&target).await;
            app.recorder.picked(&wanted, &target);
            app.cleaner.picked(app, &wanted, &target).await;
        }
        let to = format!("{}/proxy/ts/stream/{target}{query}", app.cfg.public);
        (StatusCode::FOUND, [(header::LOCATION, to)]).into_response()
    } else if path.starts_with("/hdhr/") && (path.ends_with(".json") || path.ends_with(".xml")) {
        device(app, &format!("{path}{query}"), if here.is_empty() { "localhost" } else { &here }).await
    } else if guide::is_guide(path) {
        if look_only {
            ([(header::CONTENT_TYPE, "application/xml")], "").into_response()
        } else {
            send_guide(app.clone(), path, query, jellyfin).await
        }
    } else {
        pages::get(host, app, path, query, look_only).await
    }
}

/// The channel to open when someone picks one. None for an event channel with nothing on.
async fn choose(app: &App, wanted: &str, look_only: bool) -> Option<String> {
    if let Some(slot) = events::slot_of(wanted) {
        return open_event(app, slot, wanted, look_only).await;
    }
    if look_only {
        return Some(wanted.to_string());
    }
    let copies = app.combined.versions(wanted).or_else(|| {
        // One that turned out to be this channel is a copy too.
        (app.cfg.combine_copies && app.doubts.backups().contains_key(wanted)).then(|| vec![wanted.to_string()])
    });
    let Some(copies) = copies else {
        let target = app.steerer.choose(wanted).await;
        app.prober.doubt(wanted, &target);
        return Some(target);
    };
    let name = |id: &str| app.api.name(id).unwrap_or_default();
    let copies = best_first(app, copies.iter().map(|id| (id.clone(), name(id))).collect(), true);
    let copies = add_backups(app, copies);
    let target = app.steerer.choose_from(wanted, &name(wanted), &copies, Kind::Copies).await?;
    if !copies.iter().any(|(id, _)| *id == target) {
        app.prober.doubt(&copies[0].0, &target);
    }
    Some(target)
}

/// Channels with the same thing on, starting with the one most likely to work and look good. `now`
/// is false for something hours away.
pub fn best_first(app: &App, mut channels: Vec<(String, String)>, now: bool) -> Vec<(String, String)> {
    let (results, groups, doubts) = (app.prober.results(), app.api.known_groups(), app.doubts.all());
    channels.sort_by_cached_key(|(id, name)| {
        copies::rank(
            &app.cfg,
            name,
            groups.get(id).map_or("", String::as_str),
            results.get(id),
            doubts.contains_key(id),
            now,
        )
    });
    channels
}

/// Adds channels with the wrong guide that turned out to be one of these, for when nothing else works.
fn add_backups(app: &App, mut channels: Vec<(String, String)>) -> Vec<(String, String)> {
    let backups = app.doubts.backups();
    let more: Vec<String> = channels.iter().filter_map(|(id, _)| backups.get(id)).flatten().cloned().collect();
    for id in more {
        // It may be listed already, if it was planned before.
        channels.retain(|(c, _)| *c != id);
        let name = app.api.name(&id).unwrap_or_default();
        channels.push((id, name));
    }
    channels
}

/// An event's channels, best first. On a 4K event channel, the 4K ones that work come first.
fn for_event(app: &App, event: &Event, now: bool) -> Vec<(String, String)> {
    let mut channels = best_first(app, event.channels.clone(), now);
    if event.slot >= events::UHD {
        let (results, doubts, time) = (app.prober.results(), app.doubts.all(), chrono::Utc::now().timestamp());
        channels.sort_by_cached_key(|(id, name)| {
            let fails = results.get(id).is_some_and(|h| h.trouble(time) > if now { 1 } else { 2 });
            (doubts.contains_key(id), fails, !app.prober.is_uhd(id, name))
        });
    }
    channels.truncate(events::MAX_CHANNELS);
    add_backups(app, channels)
}

/// The real channel to open for an event channel.
async fn open_event(app: &App, slot: usize, picked: &str, look_only: bool) -> Option<String> {
    let all = app.schedule.events();
    let now = chrono::Utc::now();
    let Some(event) = events::current(&all, slot, now) else {
        log::info!("event | {} has nothing on", events::channel_name(slot));
        return None;
    };
    // The guide put the best ones first. Checks since then may know better.
    let mut channels = for_event(app, event, true);
    // It may have been found out since the guide was sent.
    let backups: HashSet<String> = app.doubts.backups().into_values().flatten().collect();
    if channels.iter().any(|(id, _)| !app.doubts.is_wrong(id)) {
        channels.retain(|(id, _)| !app.doubts.is_wrong(id) || backups.contains(id));
    }
    if look_only {
        return channels.first().map(|(id, _)| id.clone());
    }
    let name = format!("{}: {}", events::channel_name(slot), event.full_title());
    let uhd = if slot >= events::UHD { Some(true) } else { app.cfg.separate_4k.then_some(false) };
    let started = event.start <= now && now < event.stop;
    app.steerer.choose_from(picked, &name, &channels, Kind::Event { started, uhd }).await
}

/// Every channel with its number, before leaving out copies and dead ones.
pub async fn ordered(app: &App, rows: &[events::Row]) -> Vec<Channel> {
    if app.cfg.changes_lineup() {
        app.order.apply(&app.cfg, locals(app).await.0.as_ref(), rows, &app.prober.sizes())
    } else {
        order::unchanged(rows)
    }
}

/// Channels for one event that's over, if those are hidden. Often only the guide has the date.
fn finished(app: &App) -> Arc<copies::Learned> {
    if app.cfg.hide_empty { app.guide.learned() } else { Default::default() }
}

/// The channels that shouldn't put anything in Jellyfin's rows, by number. None if that's off.
pub fn out_of_rows(app: &App, lineup: &[events::Row]) -> Option<HashSet<String>> {
    let (learned, results) = (app.guide.learned(), app.prober.results());
    let now = chrono::Utc::now().timestamp();
    let bad = |id: &str| learned.foreign.contains(id) || results.get(id).is_some_and(|h| h.trouble(now) > 2);
    app.cfg.tidy_rows.then(|| lineup.iter().filter(|(_, id, _)| bad(id)).map(|(n, ..)| n.clone()).collect())
}

/// Channels that turned out to be another one, by number, under the number of the real one.
pub fn corrected(app: &App, lineup: &[events::Row]) -> HashMap<String, Vec<String>> {
    let number = |id: &String| lineup.iter().find(|(_, i, _)| i == id).map(|(n, ..)| n.clone());
    let all = app.doubts.backups().into_iter();
    all.filter_map(|(real, ids)| Some((number(&real)?, ids.iter().filter_map(number).collect()))).collect()
}

/// Every channel as Jellyfin gets it, with the hidden ones marked.
pub async fn arranged(app: &App, rows: &[events::Row]) -> Vec<Channel> {
    let mut channels = ordered(app, rows).await;
    let copies = app.combined.hidden();
    let dead = if app.cfg.hide_dead { app.prober.dead() } else { HashSet::new() };
    let over = finished(app);
    for c in &mut channels {
        c.hidden |= copies.contains_key(&c.id) || dead.contains(&c.id) || over.finished.contains(&c.id);
    }
    channels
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
            let text = if ours { lineup(app, &text, host).await.unwrap_or(text) } else { text };
            ([(header::CONTENT_TYPE, kind)], text).into_response()
        }
        Err(e) => {
            log::error!("Dispatcharr didn't answer {path}: {e}");
            (StatusCode::BAD_GATEWAY, "Dispatcharr isn't reachable").into_response()
        }
    }
}

/// The viewer's local stations, if they're used for anything.
pub async fn locals(app: &App) -> (Option<Locals>, Option<String>) {
    if app.cfg.channel_order { app.locals.get(&app.cfg).await } else { (None, None) }
}

/// The lineup as Jellyfin gets it: in order, without hidden channels, and with the event channels on top.
async fn lineup(app: &App, lineup: &str, host: &str) -> Option<String> {
    if !app.cfg.changes_lineup() && !app.cfg.has_events() {
        return None;
    }
    let mut rows: Vec<serde_json::Value> = serde_json::from_str(lineup).ok()?;
    if app.cfg.changes_lineup() {
        let known: Vec<events::Row> = rows.iter().filter_map(row).collect();
        let mut channels = arranged(app, &known).await.into_iter();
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
    for (slot, number) in slots(app, &real, &app.schedule.events()) {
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

pub fn sort_number(number: &str) -> f64 {
    number.parse().unwrap_or(f64::MAX)
}

/// The event channels Jellyfin gets, and their numbers.
fn slots(app: &App, real: &[events::Row], events: &[Event]) -> Vec<(usize, Option<String>)> {
    let now = chrono::Utc::now();
    let mut all = events::numbers(&app.cfg, real);
    all.retain(|(slot, _)| events::is_needed(*slot, events, now));
    all
}

/// The numbers Jellyfin sees on real channels.
fn shown(channels: &[Channel]) -> Vec<events::Row> {
    channels.iter().filter(|c| !c.hidden).map(|c| (c.number.clone(), c.id.clone(), c.name.clone())).collect()
}

/// Every channel Jellyfin may know, with the number it has there.
pub async fn known_channels(app: &App) -> Result<Vec<events::Row>, String> {
    let rows = app.api.numbered().await?;
    let channels = arranged(app, &rows).await;
    let slots = events::numbers(&app.cfg, &shown(&channels)).into_iter();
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
    let channels = arranged(app, &rows).await;
    let settings = (
        env!("CARGO_PKG_VERSION"),
        cfg.event_channels,
        cfg.uhd_event_channels,
        &cfg.event_first_number,
        cfg.list_once,
        cfg.tidy_rows,
    );
    let mut corrected: Vec<_> = corrected(app, &rows).into_iter().collect();
    corrected.sort();
    let uhd: Vec<usize> =
        slots(app, &[], &app.schedule.events()).into_iter().map(|(s, _)| s).filter(|s| *s >= events::UHD).collect();
    Ok(Some(Made {
        settings: refresh::hash((settings, &cfg.favorite_teams, &cfg.never, &cfg.public, &cfg.lineup_path)),
        guide,
        channels: refresh::hash((shown(&channels), corrected)),
        uhd,
    }))
}

/// The channels Jellyfin can see, without dividers and games that aren't on.
pub async fn worth_checking(app: &App) -> Result<Vec<Target>, String> {
    let rows = app.api.numbered().await?;
    let (mut channels, over) = (ordered(app, &rows).await, finished(app));
    // In the guide's order, so the copy people see is the one with the best number.
    channels.sort_by(|a, b| sort_number(&a.number).total_cmp(&sort_number(&b.number)));
    Ok(channels
        .into_iter()
        .filter(|c| !c.hidden && !order::is_empty(&c.name) && !over.finished.contains(&c.id))
        .map(|c| Target { main: c.section.is_some() && sort_number(&c.number) < 1000.0, id: c.id, name: c.name })
        .collect())
}

/// Works out the event channels from the games found in the guide.
pub async fn plan(app: &App, mut found: Vec<events::Candidate>, slots: usize) -> Result<Vec<Event>, String> {
    let mut lineup = app.api.numbered().await?;
    // Several channels can have one name, so drop the listings of the ones with a wrong guide too.
    let wrong: HashSet<(String, String)> = lineup
        .iter()
        .filter(|(_, id, _)| app.doubts.is_wrong(id))
        .map(|(number, _, name)| (number.clone(), norm(name)))
        .collect();
    found.retain(|c| !wrong.contains(&(c.guide_id.clone(), norm(&c.item.channel))));
    lineup.retain(|(_, id, name)| !app.cfg.never_steer(name) && !app.doubts.is_wrong(id));
    // The best groups first. The order decides which channel's words describe a game.
    let groups = app.api.groups().await.unwrap_or_default();
    lineup.sort_by_cached_key(|(_, id, _)| copies::liked(&app.cfg, groups.get(id).map_or("", String::as_str)));
    let (before, favorites) = (app.schedule.events(), app.cfg.favorite_teams.clone());
    let rules = app.cfg.rules();
    let (prober, uhd) = (app.prober.clone(), events::UHD..events::UHD + app.cfg.uhd_event_channels);
    let mut events = tokio::task::spawn_blocking(move || {
        let (found, now) = (events::found(found, &lineup, &favorites, rules), chrono::Utc::now());
        let mut in_4k = found.clone();
        in_4k.retain(|(.., e)| e.channels.iter().any(|(id, name)| prober.is_uhd(id, name)));
        let mut events = events::place(found, &before, 0..slots, now);
        events.extend(events::place(in_4k, &before, uhd, now));
        events.sort_by_key(|e| (e.start, e.slot));
        events
    })
    .await
    .map_err(|e| e.to_string())?;
    events.iter_mut().for_each(|e| e.channels = for_event(app, e, false));
    Ok(events)
}

/// Pass the guide through, repairing it on the way.
async fn send_guide(app: Arc<App>, path: &str, query: &str, jellyfin: bool) -> Response {
    let ours = path.trim_end_matches('/') == guide::path_for(&app.cfg.lineup_path);
    // Read first, because a guide with the old numbers would put every listing on the wrong channel.
    let channels = match app.api.numbered().await {
        Ok(rows) if ours => arranged(&app, &rows).await,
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
    let old: Vec<events::Row> = channels.iter().map(|c| (c.old.clone(), c.id.clone(), String::new())).collect();
    let (tidy, corrected) = (out_of_rows(&app, &old), corrected(&app, &old));
    // A few pieces at a time, so a slow reader doesn't fill memory.
    let (send, receive) = tokio::sync::mpsc::channel::<Result<Vec<u8>, std::io::Error>>(8);
    tokio::spawn(async move {
        let mut repairer = Repairer::new(false, app.cfg.has_events(), &app.cfg.internal, &app.cfg.public)
            .renumber(numbers)
            .once(once)
            .tidy(tidy)
            .correct(corrected);
        let result = async {
            while let Some(piece) = from.chunk().await.map_err(|e| root(&e))? {
                let out = repairer.push(&piece)?;
                if !out.is_empty() && send.send(Ok(out)).await.is_err() {
                    return Err("the download was canceled".to_string());
                }
            }
            let Finished { mut before_end, end_tag, candidates, summary } = repairer.finish()?;
            let mut planned = None;
            if app.cfg.has_events() {
                // Without them the guide is still worth having.
                match plan(&app, candidates, app.cfg.event_channels).await {
                    Ok(events) => {
                        before_end.extend(events::xml(&events, &slots(&app, &shown(&channels), &events)).into_bytes());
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
pub fn listed_events(app: &App) -> Option<Vec<Event>> {
    let mut events = if app.cfg.event_channels > 0 { app.schedule.events() } else { vec![] };
    // Someone who can't watch in 4K needs the game in a row too.
    events.retain(|e| e.slot < events::UHD);
    app.cfg.list_once.then_some(events)
}
