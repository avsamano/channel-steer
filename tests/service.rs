//! End to end over HTTP, with a stand-in for Dispatcharr that uses its response shapes.

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use channel_steer::settings::Store;
use channel_steer::steer::Steerer;
use channel_steer::web::{App, Host, router};
use chrono::{Duration as Mins, Utc};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Name, title, subtitle, minutes from the usual start, and extra detail.
const GUIDE: &[(&str, &str, &str, i64, &str)] = &[
    ("ESPN", "NFL Football", "Buffalo Bills at New England Patriots", 0, r#"{"is_live":true}"#),
    ("SKY", "Live NFL: Bills @ Patriots", "", -30, "{}"),
    ("TSN", "NFL on TSN", "Buffalo vs New England", -20, r#"{"is_live":true}"#),
    ("HGTV", "House Hunters", "Boise", 0, "{}"),
    ("NFLN", "NFL Football", "Buffalo Bills at New England Patriots", 0, r#"{"is_previously_shown":true}"#),
    ("TBS", "Friends", "", 0, "{}"),
    ("CW", "Friends", "", 0, "{}"),
    ("HIDDEN", "NFL Football", "Bills at Patriots", 0, r#"{"is_live":true}"#),
];

fn id(name: &str) -> String {
    format!("0000000a-0000-4000-8000-00000000000{}", GUIDE.iter().position(|g| g.0 == name).unwrap())
}

#[derive(Default)]
struct Fake {
    playing: Vec<Value>,
    broken: bool,
    /// A program Dispatcharr replaced since it was listed.
    gone: Option<usize>,
    /// What Jellyfin says is playing, or None if it's down.
    sessions: Option<Vec<Value>>,
    recording: Option<&'static str>,
    stopped: Vec<String>,
    /// When Dispatcharr's guide was updated, and how often Jellyfin was asked to refresh.
    guide_time: String,
    refreshes: usize,
    /// Other answers, by address.
    more: std::collections::HashMap<String, Value>,
}
type Shared = Arc<Mutex<Fake>>;

fn program(i: usize, detail: bool) -> Value {
    let (_, title, sub, off, extra) = GUIDE[i];
    let start = Utc::now() - Mins::minutes(20) + Mins::minutes(off);
    let extra: Value = serde_json::from_str(extra).unwrap();
    let mut p = json!({"id": i + 1, "channel_uuid": id(GUIDE[i].0), "title": title, "sub_title": sub, "description": null,
        "start_time": start.to_rfc3339(), "end_time": (start + Mins::minutes(200)).to_rfc3339(),
        "season": null, "episode": null, "is_new": false, "is_live": extra["is_live"].as_bool().unwrap_or(false)});
    if detail {
        p["is_previously_shown"] = json!(extra["is_previously_shown"].as_bool().unwrap_or(false));
        p["categories"] = json!([]);
    }
    p
}

async fn fake(State(s): State<Shared>, req: Request) -> Response {
    let path = req.uri().path().to_string();
    let base = format!("http://{}", req.headers()["host"].to_str().unwrap());
    if path.starts_with("/proxy/ts/stream/") {
        return Json(json!({"opened": req.uri().to_string()})).into_response();
    }
    if path.starts_with("/output/epg") {
        if s.lock().unwrap().broken {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        let at = |mins| (Utc::now() + Mins::minutes(mins)).format("%Y%m%d%H%M%S +0000").to_string();
        let row = |title: &str, desc: &str| {
            format!(
                "  <programme start=\"{}\" stop=\"{}\" channel=\"7\">\n    <title>{title}</title>\n    <desc>{desc}</desc>\n  </programme>\n",
                at(-20),
                at(100)
            )
        };
        if path.ends_with("/Games") || path == "/output/epg" && req.uri().query() == Some("games") {
            let game = |channel: usize, title: &str, from: i64| {
                format!(
                    "<programme start=\"{}\" stop=\"{}\" channel=\"{channel}\"><title>{title}</title><desc>A game. (sports)</desc><live /></programme>\n",
                    at(from),
                    at(from + 150)
                )
            };
            return format!(
                "<tv>\n<channel id=\"1\"><display-name>ESPN</display-name></channel>\n<channel id=\"2\"><display-name>SKY</display-name></channel>\n<channel id=\"3\"><display-name>TSN</display-name></channel>\n{}{}{}</tv>\n",
                game(1, "NFL Football - Buffalo Bills at New England Patriots", -20),
                game(2, "NFL Football - Buffalo Bills at New England Patriots", -20),
                game(3, "NHL Hockey - Boston Bruins at Ottawa Senators", 200)
            )
            .into_response();
        }
        if req.uri().query() == Some("clutter") {
            return format!(
                "<tv>\n<channel id=\"7\"><display-name>Film One</display-name></channel>\n<channel id=\"8\"><display-name>ES: Cine</display-name></channel>\n{}{}{}</tv>\n",
                row("Harbor Lights", "Two rivals. (Movie) - 2001"),
                row("Luces del Puerto", "Dos rivales. (Movie) - 2001").replace("\"7\"", "\"8\""),
                row("Better Knives", "They cut anything. (Movie, Consumer, Shopping)")
            )
            .into_response();
        }
        let end = if path.ends_with("/Cut") { "" } else { "</tv>\n" };
        return format!(
            "<?xml version=\"1.0\"?>\n<tv asked=\"{}\">\n  <channel id=\"7\">\n    <display-name>Film One</display-name>\n    <icon src=\"{base}/logo/1\" />\n  </channel>\n{}{}{end}",
            req.uri().to_string().replace('&', "+"),
            row("Harbor Lights", "Two rivals. (movie) - 2001"),
            row("Tiny Trains ᴺᵉʷ", "A friend. (Kids)")
        )
        .into_response();
    }
    if path == "/zip/99999" {
        if s.lock().unwrap().broken {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        return "<p>For ZIP code 99999, nearby station matches are WQCW-TV for <b>The CW</b> (channel 33) and WQPB for PBS (channel 21).</p>".into_response();
    }
    if let Some(answer) = s.lock().unwrap().more.get(&path) {
        return match answer {
            Value::String(text) => text.clone().into_response(),
            other => Json(other.clone()).into_response(),
        };
    }
    if path == "/hdhr/discover.json" {
        return Json(json!({"BaseURL": format!("{base}/hdhr"), "LineupURL": format!("{base}/hdhr/lineup.json"), "TunerCount": 4})).into_response();
    }
    if path == "/hdhr/lineup.json" {
        let rows: Vec<Value> = GUIDE
            .iter()
            .filter(|g| g.0 != "HIDDEN")
            .enumerate()
            .map(|(i, g)| json!({"GuideNumber": format!("{}", i + 1), "GuideName": g.0, "URL": format!("{base}/proxy/ts/stream/{}?output_format=mpegts", id(g.0))}))
            .collect();
        return Json(rows).into_response();
    }
    if path == "/ScheduledTasks" {
        let state = if s.lock().unwrap().refreshes > 9 { "Running" } else { "Idle" };
        return Json(
            json!([{"Key": "Other", "Id": "x", "State": "Idle"}, {"Key": "RefreshGuide", "Id": "abc", "State": state}]),
        )
        .into_response();
    }
    if path == "/ScheduledTasks/Running/abc" {
        assert_eq!(
            (req.method().as_str(), &req.headers()["authorization"]),
            ("POST", &"MediaBrowser Token=\"j\"".parse().unwrap())
        );
        s.lock().unwrap().refreshes += 1;
        return StatusCode::NO_CONTENT.into_response();
    }
    if path == "/Sessions" || path == "/LiveTv/Timers" {
        assert_eq!(req.headers()["authorization"], "MediaBrowser Token=\"j\"");
        let s = s.lock().unwrap();
        let Some(sessions) = &s.sessions else { return StatusCode::SERVICE_UNAVAILABLE.into_response() };
        if path == "/Sessions" {
            return Json(sessions.clone()).into_response();
        }
        let timers: Vec<Value> =
            s.recording.iter().map(|c| json!({"Status": "InProgress", "ChannelName": c})).collect();
        return Json(json!({"Items": timers})).into_response();
    }
    if s.lock().unwrap().broken {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    if req.headers().get("X-API-Key").is_none_or(|k| k != "k") {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Some(channel) = path.strip_prefix("/proxy/ts/stop/") {
        assert_eq!(req.method(), "POST");
        let mut s = s.lock().unwrap();
        s.playing.retain(|p| p["channel_id"] != channel);
        s.stopped.push(GUIDE.iter().find(|g| id(g.0) == channel).unwrap().0.to_string());
        return Json(json!({"message": "Channel stop request sent"})).into_response();
    }
    if path == "/api/epg/sources/" {
        let time = s.lock().unwrap().guide_time.clone();
        let status = if time.is_empty() { "parsing" } else { "success" };
        return Json(json!([{"id": 1, "name": "My Guide", "url": "http://tv/x", "password": "hush", "is_active": true, "status": status, "updated_at": time}])).into_response();
    }
    if path == "/api/epg/epgdata/" {
        return Json(json!([{"id": 4, "tvg_id": "espn.us", "name": "ESPN HD", "epg_source": 1}])).into_response();
    }
    if path == "/api/channels/groups/" {
        return Json(json!([{"id": 2, "name": "Sports"}])).into_response();
    }
    if path == "/api/channels/channels/summary/" {
        return Json(json!([{"uuid": id("ESPN"), "channel_group_id": 2, "epg_data_id": 4}])).into_response();
    }
    if path == "/api/m3u/accounts/" {
        return Json(json!([{"id": 1, "profiles": [{"id": 9, "name": "Login 3"}]}])).into_response();
    }
    if path == "/proxy/ts/status" {
        let mut rows = s.lock().unwrap().playing.clone();
        rows.push(json!({"channel_id": "abc123hash", "state": "active", "client_count": 1, "clients": []}));
        return Json(json!({"count": rows.len(), "channels": rows})).into_response();
    }
    if let Some(n) = path.strip_prefix("/api/epg/programs/") {
        let i = n.trim_end_matches('/').parse::<usize>().unwrap() - 1;
        if s.lock().unwrap().gone == Some(i) {
            return StatusCode::NOT_FOUND.into_response();
        }
        return Json(program(i, true)).into_response();
    }
    if path == "/api/epg/current-programs/" {
        let body = axum::body::to_bytes(req.into_body(), 1 << 20).await.unwrap();
        let ids: Value = serde_json::from_slice(&body).unwrap();
        let ids: Vec<&str> = ids["channel_uuids"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
        let rows: Vec<Value> =
            (0..GUIDE.len()).filter(|&i| ids.contains(&id(GUIDE[i].0).as_str())).map(|i| program(i, false)).collect();
        return Json(rows).into_response();
    }
    StatusCode::NOT_FOUND.into_response()
}

async fn serve(app: Router) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    at
}

struct Rig {
    at: String,
    fake: Shared,
    steerer: Arc<Steerer>,
    app: Arc<App>,
    host: Arc<Host>,
}

impl Rig {
    async fn new(vars: &[(&str, &str)]) -> Self {
        let fake_state = Shared::default();
        let up = serve(Router::new().fallback(fake).with_state(fake_state.clone())).await;
        // Each test gets its own folder, so a saved schedule doesn't leak into another test.
        static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join("channel-steer-tests").join(n.to_string());
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut env: std::collections::HashMap<String, String> = [
            ("DISPATCHARR_URL", up.clone()),
            ("DISPATCHARR_API_KEY", "k".into()),
            ("JELLYFIN_URL", up.clone()),
            ("JELLYFIN_API_KEY", "j".into()),
            ("LOCAL_SITE", format!("{up}/zip")),
            ("DATA_DIR", dir.display().to_string()),
            ("MODE", "steer".into()),
        ]
        .map(|(k, v)| (k.to_string(), v))
        .into();
        env.extend(vars.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        let host = Host::new(Store::load(&dir.display().to_string(), env), false);
        let app = host.app().expect("the settings are fine");
        let at = serve(router(host.clone())).await;
        Self { at, fake: fake_state, steerer: app.steerer.clone(), app, host }
    }

    /// Sends a form from one of the pages.
    async fn send(&self, path: &str, body: &str) -> (u16, String) {
        let http = reqwest::Client::new();
        let res = http.post(format!("{}{path}", self.at)).header("Origin", &self.at).body(body.to_string());
        let res = res.send().await.unwrap();
        (res.status().as_u16(), res.text().await.unwrap())
    }

    fn playing(&self, rows: &[(&str, &str, i64, &str)]) {
        self.fake.lock().unwrap().playing = rows
            .iter()
            .map(|(n, state, viewers, agent)| {
                json!({"channel_id": id(n), "state": state, "client_count": viewers, "m3u_profile_id": 9,
                    "clients": (0..*viewers).map(|_| json!({"user_agent": agent})).collect::<Vec<_>>()})
            })
            .collect();
    }

    /// What Jellyfin says people are watching.
    fn watching(&self, names: &[&str]) {
        let session = |n: &&str| json!({"Client": "Jellyfin Roku", "NowPlayingItem": {"Type": "TvChannel", "Name": n}});
        self.fake.lock().unwrap().sessions = Some(names.iter().map(session).collect());
    }

    async fn sweep_after(&self, secs: u64) -> Vec<String> {
        self.app.cleaner.age(Duration::from_secs(secs)).await;
        self.app.cleaner.sweep(&self.app).await.unwrap();
        std::mem::take(&mut self.fake.lock().unwrap().stopped)
    }

    async fn text(&self, path: &str) -> String {
        reqwest::get(format!("{}{path}", self.at)).await.unwrap().text().await.unwrap()
    }

    /// Take a link from the lineup and follow it, like Jellyfin does.
    async fn tune(&self, name: &str) -> &'static str {
        let lineup: Value = serde_json::from_str(&self.text("/hdhr/lineup.json").await).unwrap();
        let url = lineup.as_array().unwrap().iter().find(|c| c["GuideName"] == name).unwrap()["URL"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(url.starts_with(&self.at), "{url}");
        let opened: Value = reqwest::get(url).await.unwrap().json().await.unwrap();
        let opened = opened["opened"].as_str().unwrap();
        assert!(opened.ends_with("?output_format=mpegts"));
        GUIDE.iter().find(|g| opened.contains(&id(g.0))).unwrap().0
    }

    /// Open an event channel, and say which real channel answered.
    async fn open(&self, slot: usize) -> Option<&'static str> {
        let url = format!("{}/proxy/ts/stream/{}", self.at, channel_steer::events::channel_id(slot));
        let res = reqwest::get(url).await.unwrap();
        if res.status() == 404 {
            return None;
        }
        let opened: Value = res.json().await.unwrap();
        let opened = opened["opened"].as_str().unwrap().to_string();
        Some(GUIDE.iter().find(|g| opened.contains(&id(g.0))).unwrap().0)
    }

    async fn age(&self, secs: u64) {
        self.steerer.age(Duration::from_secs(secs)).await;
    }
}

#[tokio::test]
async fn tuner_files_point_here() {
    let r = Rig::new(&[]).await;
    let d: Value = serde_json::from_str(&r.text("/hdhr/discover.json").await).unwrap();
    assert_eq!(d["BaseURL"], format!("{}/hdhr", r.at));
    assert_eq!(d["LineupURL"], format!("{}/hdhr/lineup.json", r.at));
}

#[tokio::test]
async fn joins_the_same_live_game_only() {
    let r = Rig::new(&[]).await;
    r.playing(&[("ESPN", "active", 1, "Jellyfin")]);
    assert_eq!(r.tune("SKY").await, "ESPN");
    assert_eq!(r.tune("TSN").await, "ESPN");
    assert_eq!(r.tune("HGTV").await, "HGTV");
    // Same teams and time, but only the detail lookup says it's a replay.
    assert_eq!(r.tune("NFLN").await, "NFLN");
    assert!(r.steerer.history()[0].reason.contains("replay"));
}

#[tokio::test]
async fn ignores_channels_nobody_can_join() {
    let r = Rig::new(&[]).await;
    r.playing(&[("ESPN", "stopping", 1, "Jellyfin"), ("TSN", "active", 0, ""), ("HIDDEN", "active", 1, "VLC")]);
    assert_eq!(r.tune("SKY").await, "SKY");
}

#[tokio::test]
async fn our_own_video_check_is_not_a_viewer() {
    let r = Rig::new(&[]).await;
    r.playing(&[("ESPN", "active", 1, "channel-steer")]);
    assert_eq!(r.tune("SKY").await, "SKY");
}

#[tokio::test]
async fn two_people_tuning_in_together_share() {
    let r = Rig::new(&[]).await;
    assert_eq!(r.tune("ESPN").await, "ESPN");
    assert_eq!(r.tune("SKY").await, "ESPN");
}

#[tokio::test]
async fn picking_twice_gives_the_exact_channel() {
    let r = Rig::new(&[]).await;
    r.playing(&[("ESPN", "active", 1, "Jellyfin")]);
    assert_eq!(r.tune("SKY").await, "ESPN");
    assert_eq!(r.tune("SKY").await, "ESPN"); // a player retrying right away
    r.age(30).await;
    assert_eq!(r.tune("SKY").await, "SKY");
    r.age(2).await;
    assert_eq!(r.tune("SKY").await, "SKY");
}

#[tokio::test]
async fn unproven_matches_need_permission() {
    let playing: &[_] = &[("TBS", "active", 1, "Jellyfin")];
    let r = Rig::new(&[]).await;
    r.playing(playing);
    assert_eq!(r.tune("CW").await, "CW");
    assert!(r.steerer.history()[0].reason.contains("probably the same"));
    let r = Rig::new(&[("CONFIDENCE", "likely")]).await;
    r.playing(playing);
    assert_eq!(r.tune("CW").await, "TBS");
}

#[tokio::test]
async fn failures_open_the_channel_as_picked() {
    let r = Rig::new(&[]).await;
    r.playing(&[("ESPN", "active", 1, "Jellyfin")]);
    r.fake.lock().unwrap().broken = true;
    assert_eq!(r.tune("SKY").await, "SKY");
}

#[tokio::test]
async fn log_mode_moves_nobody() {
    let r = Rig::new(&[("MODE", "log")]).await;
    r.playing(&[("ESPN", "active", 1, "Jellyfin")]);
    assert_eq!(r.tune("SKY").await, "SKY");
    assert!(r.steerer.history()[0].matched);
    let page = r.text("/").await;
    assert!(
        page.contains("same live event (NFL game, Buffalo Bills and New England Patriots)")
            && page.contains("Source code")
    );
}

#[tokio::test]
async fn never_steer_list() {
    let r = Rig::new(&[("NEVER_STEER", "sky, news")]).await;
    r.playing(&[("ESPN", "active", 1, "Jellyfin")]);
    assert_eq!(r.tune("SKY").await, "SKY");
}

#[tokio::test]
async fn guide_scan_sorts_sure_from_likely() {
    let page = Rig::new(&[]).await.text("/live").await;
    let (same, likely) = page.split_once("Probably the Same").unwrap();
    assert!(
        ["ESPN", "SKY", "TSN"].iter().all(|c| same.contains(&format!(">{c}</a></b>"))) && !same.contains("Friends"),
        "{page}"
    );
    assert!(
        likely.contains(">TBS</a></b>")
            && likely.contains(">CW</a></b>")
            && !page.contains("House Hunters")
            && !page.contains("NFLN"),
        "{page}"
    );
}

#[tokio::test]
async fn why_page_explains_a_miss() {
    let r = Rig::new(&[]).await;
    let page = r.text("/live/compare?a=espn&b=NFLN").await;
    assert!(page.contains("<h2>Different</h2><p>same teams, but one is a replay</p>"), "{page}");
    assert!(
        r.text("/live/compare?a=espn&b=%3Cb%3Enope").await.contains("No channel in the lineup is named &lt;b&gt;nope")
    );
}

#[tokio::test]
async fn the_guide_is_repaired_on_its_way() {
    let r = Rig::new(&[("DISPATCHARR_PUBLIC_URL", "http://tv.example")]).await;
    let guide = r.text("/output/epg/Family?days=3&tvg_id_source=tvg_id").await;
    // The profile and options reach Dispatcharr.
    assert!(guide.contains("asked=\"/output/epg/Family?days=3+tvg_id_source=tvg_id\""), "{guide}");
    assert!(guide.contains("<category>Movie</category>") && guide.contains("<date>2001</date>"), "{guide}");
    assert!(guide.contains("<title>Tiny Trains</title>") && guide.contains("<new />"), "{guide}");
    assert!(guide.contains("<icon src=\"http://tv.example/logo/1\" />") && guide.ends_with("</tv>\n"), "{guide}");
    assert!(r.text("/").await.contains("Guide last sent"));
}

#[tokio::test]
async fn half_a_guide_never_looks_whole() {
    let r = Rig::new(&[]).await;
    let half = reqwest::get(format!("{}/output/epg/Cut", r.at)).await.unwrap();
    assert!(half.text().await.is_err());
    assert!(r.text("/").await.contains("No guide sent"));
    r.fake.lock().unwrap().broken = true;
    assert_eq!(reqwest::get(format!("{}/output/epg", r.at)).await.unwrap().status(), 502);
    assert_eq!(reqwest::get(format!("{}/output/m3u", r.at)).await.unwrap().status(), 404);
}

#[tokio::test]
async fn guide_page_shows_each_row() {
    let r = Rig::new(&[]).await;
    let page = r.text("/live/rows").await;
    assert!(page.contains("<td>Movies<td>0<td>1</tr>") && page.contains("<td>Kids<td>0<td>1</tr>"), "{page}");
    assert!(page.contains("<b>Harbor Lights</b> <small>Film One</small>"), "{page}");
}

#[tokio::test]
async fn event_channels_from_lineup_to_video() {
    let r = Rig::new(&[("EVENT_CHANNELS", "2")]).await;
    let lineup: Value = serde_json::from_str(&r.text("/hdhr/lineup.json").await).unwrap();
    assert_eq!((&lineup[0]["GuideName"], &lineup[0]["GuideNumber"]), (&json!("Live Event 1"), &json!("0.01")));
    assert_eq!(lineup[2]["GuideName"], "ESPN");
    let link = lineup[0]["URL"].as_str().unwrap();
    assert!(link.starts_with(&r.at) && link.ends_with("?output_format=mpegts"), "{link}");
    // Nothing to open until Jellyfin has a guide.
    assert_eq!(r.open(0).await, None);

    let guide = r.text("/output/epg?games").await;
    assert_eq!(guide.matches("<title>NFL: Buffalo Bills at New England Patriots</title>").count(), 1, "{guide}");
    assert!(
        guide.contains("channel=\"0.01\"") && guide.contains("On ESPN, SKY.") && guide.ends_with("</tv>\n"),
        "{guide}"
    );
    assert_eq!(r.open(0).await, Some("ESPN"));
    // The Bruins game isn't for hours.
    assert_eq!(r.open(1).await, None);
    // Nobody was watching, so the "Already playing" column stays empty.
    let home = r.text("/").await;
    assert!(
        home.contains("Live Event 1: NFL: Buffalo Bills at New England Patriots<td><td>opened ESPN: the best channel"),
        "{home}"
    );
}

#[tokio::test]
async fn an_event_joins_whoever_is_watching() {
    let r = Rig::new(&[("EVENT_CHANNELS", "2"), ("MODE", "log")]).await;
    r.text("/output/epg?games").await;
    r.playing(&[("SKY", "active", 1, "Jellyfin")]);
    assert_eq!(r.open(0).await, Some("SKY"));
    assert!(r.text("/").await.contains("<td>SKY<td>someone is already watching this event"));
    // A player retrying gets the same one, and picking it again later gets the next.
    assert_eq!(r.open(0).await, Some("SKY"));
    r.age(30).await;
    assert_eq!(r.open(0).await, Some("ESPN"));
}

#[tokio::test]
async fn an_event_joins_a_channel_its_list_missed() {
    // The guide says TSN has hockey, but it's really showing the football game.
    let r = Rig::new(&[("EVENT_CHANNELS", "2")]).await;
    r.text("/output/epg?games").await;
    r.playing(&[("HGTV", "active", 3, "Jellyfin"), ("TSN", "active", 1, "Jellyfin")]);
    assert_eq!(r.open(0).await, Some("TSN"));
    assert!(r.text("/").await.contains("<td>TSN<td>someone is already watching this event"));
    // Something else, or a replay, isn't the event.
    let r = Rig::new(&[("EVENT_CHANNELS", "2")]).await;
    r.text("/output/epg?games").await;
    r.playing(&[("HGTV", "active", 3, "Jellyfin"), ("NFLN", "active", 1, "Jellyfin")]);
    assert_eq!(r.open(0).await, Some("ESPN"));
}

#[tokio::test]
async fn events_open_even_when_the_status_fails() {
    let r = Rig::new(&[("EVENT_CHANNELS", "2")]).await;
    r.text("/output/epg?games").await;
    r.fake.lock().unwrap().broken = true;
    assert_eq!(r.open(0).await, Some("ESPN"));
}

#[tokio::test]
async fn event_channels_are_off_unless_asked_for() {
    let r = Rig::new(&[]).await;
    assert!(!r.text("/hdhr/lineup.json").await.contains("Live Event"));
    assert!(!r.text("/output/epg?games").await.contains("Live Event"));
    assert!(r.text("/live/events").await.contains("Event channels are off"));
}

#[tokio::test]
async fn channels_in_order_with_a_guide_to_match() {
    let r = Rig::new(&[("CHANNEL_ORDER", "true"), ("CHANNEL_NUMBERS", "8=Sky"), ("EVENT_CHANNELS", "1")]).await;
    let lineup: Vec<Value> = serde_json::from_str(&r.text("/hdhr/lineup.json").await).unwrap();
    let got: Vec<(&str, &str)> =
        lineup.iter().map(|c| (c["GuideNumber"].as_str().unwrap(), c["GuideName"].as_str().unwrap())).collect();
    let want = [
        ("0.01", "Live Event 1"),
        ("8", "SKY"),
        ("60", "CW"),
        ("100", "ESPN"),
        ("300", "TBS"),
        ("400", "HGTV"),
        ("900", "TSN"),
        ("950", "NFLN"),
    ];
    assert_eq!(got, want);
    let guide = r.text("/output/epg?games").await;
    for (id, name) in [("100", "ESPN"), ("8", "SKY"), ("900", "TSN")] {
        assert!(guide.contains(&format!("<channel id=\"{id}\"><display-name>{name}<")), "{guide}");
        assert!(guide.contains(&format!("channel=\"{id}\"><title>")), "{guide}");
    }
    assert!(!["1", "2", "3"].iter().any(|n| guide.contains(&format!("channel=\"{n}\""))), "{guide}");
    // Steering and the event channels work as before.
    assert_eq!(r.open(0).await, Some("ESPN"));
    r.playing(&[("ESPN", "active", 1, "Jellyfin")]);
    assert_eq!(r.tune("SKY").await, "ESPN");
    let page = r.text("/channels").await;
    assert!(
        page.contains(&format!("<td>8<td><a href=\"/channel/{}\">SKY</a>", id("SKY")))
            && page.contains(">Locals <small>(2)</small>"),
        "{page}"
    );
    // A guide with the old numbers would be wrong, so there's none.
    r.fake.lock().unwrap().broken = true;
    assert_eq!(reqwest::get(format!("{}/output/epg", r.at)).await.unwrap().status(), 502);
}

#[tokio::test]
async fn the_channels_page_is_a_preview_until_turned_on() {
    let r = Rig::new(&[("CHANNEL_NUMBERS", "9=Nowhere")]).await;
    let page = r.text("/channels").await;
    assert!(
        page.contains("Sorting is off")
            && page.contains(&format!("<td>100<td><a href=\"/channel/{}\">ESPN</a>", id("ESPN"))),
        "{page}"
    );
    let home = r.text("/").await;
    assert!(home.contains("No channel has the name you chose for 9 (nowhere)."), "{home}");
    let lineup: Vec<Value> = serde_json::from_str(&r.text("/hdhr/lineup.json").await).unwrap();
    assert_eq!((&lineup[0]["GuideName"], &lineup[0]["GuideNumber"]), (&json!("ESPN"), &json!("1")));
}

#[tokio::test]
async fn a_zip_code_sets_the_local_numbers() {
    let r = Rig::new(&[("CHANNEL_ORDER", "true"), ("LOCAL_ZIP", "99999")]).await;
    let number = |text: String| {
        let rows: Vec<Value> = serde_json::from_str(&text).unwrap();
        rows.iter().find(|c| c["GuideName"] == "CW").unwrap()["GuideNumber"].as_str().unwrap().to_string()
    };
    assert_eq!(number(r.text("/hdhr/lineup.json").await), "33");
    let page = r.text("/channels").await;
    assert!(
        page.contains("<td>33<td>CW (WQCW)<td>CW<td>May be from another city")
            && page.contains("<td>21<td>PBS (WQPB)<td><td>Not in your lineup"),
        "{page}"
    );

    // An unknown ZIP code changes nothing else, and says so.
    let r = Rig::new(&[("CHANNEL_ORDER", "true"), ("LOCAL_ZIP", "88888")]).await;
    assert_eq!(number(r.text("/hdhr/lineup.json").await), "60");
    assert!(r.text("/channels").await.contains("Couldn't look up your local stations"));
}

#[tokio::test]
async fn a_guide_update_during_a_scan_only_costs_that_channel() {
    let r = Rig::new(&[]).await;
    r.fake.lock().unwrap().gone = Some(1);
    let page = r.text("/live").await;
    assert!(page.contains("Channels left out: 1."), "{page}");
    assert!(
        page.contains(">ESPN</a></b>") && page.contains(">TSN</a></b>") && !page.contains(">SKY</a></b>"),
        "{page}"
    );
    // It can't tell whether SKY has a replay, so nobody is moved.
    r.playing(&[("ESPN", "active", 1, "Jellyfin")]);
    assert_eq!(r.tune("SKY").await, "SKY");
}

#[tokio::test]
async fn every_page_has_a_way_to_the_others() {
    let r = Rig::new(&[]).await;
    let menu = |page: &str| {
        for to in ["/", "/live", "/channels", "/activity", "/settings"] {
            assert!(page.contains(&format!("<a href=\"{to}\"")), "{to} is missing from {page}");
        }
    };
    for path in
        ["/", "/on-now", "/live/events?games", "/channels/copies", "/activity/checks", "/guide", "/export", "/nowhere"]
    {
        menu(&r.text(path).await);
    }
    // Errors too, since that's where someone would be stuck.
    let r = Rig::new(&[]).await;
    r.fake.lock().unwrap().broken = true;
    for path in ["/live", "/live/rows"] {
        let page = r.text(path).await;
        menu(&page);
        assert!(page.contains("Try again"), "{page}");
    }
}

#[tokio::test]
async fn the_export_has_everything_but_secrets() {
    let r = Rig::new(&[("CHANNEL_ORDER", "true"), ("LOCAL_ZIP", "99999"), ("EVENT_CHANNELS", "2")]).await;
    r.tune("SKY").await;
    let read = || async {
        let res = reqwest::get(format!("{}/export/download", r.at)).await.unwrap();
        assert!(res.headers()["content-disposition"].to_str().unwrap().ends_with(".zip\""));
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(res.bytes().await.unwrap().to_vec())).unwrap();
        let mut files = std::collections::BTreeMap::new();
        for i in 0..zip.len() {
            let mut f = zip.by_index(i).unwrap();
            let (name, mut text) = (f.name().unwrap().to_string(), String::new());
            std::io::Read::read_to_string(&mut f, &mut text).unwrap();
            assert!(!text.contains("127.0.0.1") && !text.contains("99999"), "{name}: {text}");
            files.insert(name, text);
        }
        files
    };
    let files = read().await;
    let json = |name: &str| serde_json::from_str::<Value>(&files[name]).unwrap();
    let channels = json("channels.json");
    let espn = channels.as_array().unwrap().iter().find(|c| c["name"] == "ESPN").unwrap();
    assert_eq!(
        (&espn["group"], &espn["guide"]["source"], &espn["guide"]["id"]),
        (&json!("Sports"), &json!("My Guide"), &json!("espn.us"))
    );
    assert_eq!(json("sources.json")[0]["name"], "My Guide");
    assert!(!files["sources.json"].contains("hush"));
    assert!(files["guide.xml"].contains("Harbor Lights") && files["guide.xml"].ends_with("</tv>\n"));
    assert!(json("now.json").as_array().unwrap().iter().any(|c| c["title"] == "House Hunters"));
    assert_eq!(json("summary.json")["settings"]["EVENT_CHANNELS"], "2");
    assert!(files["data/decisions.jsonl"].contains(&id("SKY")));
    assert!(files["pages/on-now.html"].contains("The Same") && files.contains_key("pages/checks.html"));
    // It still helps when Dispatcharr is down, and says what's missing.
    r.fake.lock().unwrap().broken = true;
    let files = read().await;
    let summary: Value = serde_json::from_str(&files["summary.json"]).unwrap();
    assert!(!summary["problems"].as_array().unwrap().is_empty() && files.contains_key("data/decisions.jsonl"));
}

const JELLYFIN: &str = "Jellyfin-Server/12.4.0";

#[tokio::test]
async fn abandoned_streams_are_closed() {
    let r = Rig::new(&[("CLOSE_ABANDONED", "close")]).await;
    r.watching(&[]);
    r.tune("TBS").await;
    r.playing(&[("TBS", "connecting", 1, JELLYFIN)]);
    assert!(r.sweep_after(0).await.is_empty());
    r.playing(&[("TBS", "active", 1, JELLYFIN)]);
    assert!(r.sweep_after(50).await.is_empty());
    assert!(r.sweep_after(19).await.is_empty());
    assert_eq!(r.sweep_after(2).await, ["TBS"]);
    let page = r.text("/activity/streams").await;
    assert!(page.contains("TBS</a><td>Login 3<td>Closed: nobody started watching for 21 seconds"), "{page}");

    // Someone who was sent to another channel is watching it.
    r.playing(&[("SKY", "active", 1, JELLYFIN)]);
    assert_eq!(r.tune("ESPN").await, "SKY");
    r.watching(&["ESPN"]);
    assert!(r.sweep_after(0).await.is_empty());
    assert!(r.sweep_after(60).await.is_empty());
    assert!(r.text("/activity/streams").await.contains("Watching: Jellyfin Roku"));
    // They leave, but it's being recorded.
    r.watching(&[]);
    r.fake.lock().unwrap().recording = Some("SKY");
    assert!(r.sweep_after(60).await.is_empty());
    r.fake.lock().unwrap().recording = None;
    // Jellyfin stops answering.
    r.fake.lock().unwrap().sessions = None;
    assert!(r.sweep_after(60).await.is_empty());
    assert!(r.text("/activity/streams").await.contains("Nothing is closed until it answers"));
    r.watching(&[]);
    // Another app is on it too.
    r.playing(&[("SKY", "active", 1, "VLC")]);
    assert!(r.sweep_after(60).await.is_empty());
    r.playing(&[("SKY", "active", 1, JELLYFIN)]);
    assert!(r.sweep_after(0).await.is_empty());
    assert_eq!(r.sweep_after(60).await, ["SKY"]);
}

#[tokio::test]
async fn a_pick_makes_room_when_every_stream_is_in_use() {
    for (mode, closes) in [("close", &["TBS"][..]), ("log", &[]), ("off", &[])] {
        // The preview Dispatcharr has open counts too.
        let r = Rig::new(&[("CLOSE_ABANDONED", mode), ("PROVIDER_STREAMS", "3")]).await;
        r.watching(&[]);
        r.tune("TBS").await;
        r.playing(&[("TBS", "active", 1, JELLYFIN)]);
        r.tune("HGTV").await;
        r.playing(&[("TBS", "active", 1, JELLYFIN), ("HGTV", "active", 1, JELLYFIN)]);
        r.sweep_after(0).await;
        // Both only just started, so someone may be waiting for them.
        r.tune("NFLN").await;
        assert!(r.fake.lock().unwrap().stopped.is_empty());
        r.app.cleaner.age(Duration::from_secs(12)).await;
        r.watching(&["HGTV"]);
        assert_eq!(r.tune("ESPN").await, "ESPN");
        assert_eq!(r.fake.lock().unwrap().stopped, closes, "{mode}");
        let page = r.text("/activity/streams").await;
        assert_eq!(page.contains("Would close: nobody started watching for 12 seconds, to make room"), mode == "log");
        assert_eq!(page.contains("Closing abandoned streams is off"), mode == "off");
    }
}

#[tokio::test]
async fn jellyfin_refreshes_when_the_guide_changed() {
    let r = Rig::new(&[("REFRESH_GUIDE", "true")]).await;
    let mut last = None;
    let asked = || r.fake.lock().unwrap().refreshes;
    // Dispatcharr is still reading its guide.
    r.app.refresher.look(&r.app, &mut last).await.unwrap();
    assert!(last.is_none());
    r.fake.lock().unwrap().guide_time = "2027-01-05T01:00:00Z".into();
    // A second look makes sure it settled.
    r.app.refresher.look(&r.app, &mut last).await.unwrap();
    assert_eq!(asked(), 0);
    r.app.refresher.look(&r.app, &mut last).await.unwrap();
    assert_eq!(asked(), 1);
    let get = async |agent: &str| {
        let http = reqwest::Client::builder().user_agent(agent).build().unwrap();
        http.get(format!("{}/output/epg", r.at)).send().await.unwrap().text().await.unwrap();
        // The page is updated just after the last piece goes out.
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    get("Mozilla/5.0").await;
    assert!(r.text("/").await.contains("Jellyfin is refreshing its guide"));
    get("Jellyfin-Server/12.4.0").await;
    assert!(!r.text("/").await.contains("Jellyfin is refreshing its guide"));
    r.app.refresher.look(&r.app, &mut last).await.unwrap();
    assert!(r.app.refresher.note().is_none());
    // A new guide has to wait, because Jellyfin still has the last one.
    r.fake.lock().unwrap().guide_time = "2027-01-05T02:00:00Z".into();
    for _ in 0..3 {
        r.app.refresher.look(&r.app, &mut last).await.unwrap();
    }
    assert_eq!(asked(), 1);
    assert!(r.text("/").await.contains("Jellyfin will refresh its guide, because Dispatcharr has a new guide, around"));
}

#[tokio::test]
async fn settings_change_without_a_restart() {
    let r = Rig::new(&[("MODE", "log")]).await;
    let page = r.text("/settings").await;
    assert!(page.contains("These come from the container's variables") && !page.contains("value=\"k\""), "{page}");
    r.playing(&[("ESPN", "active", 1, "Jellyfin")]);
    assert_eq!(r.tune("SKY").await, "SKY");
    let url = r.host.store.values()["DISPATCHARR_URL"].clone();
    let form = format!(
        "DISPATCHARR_URL={url}&JELLYFIN_URL={url}&MODE=steer&EVENT_CHANNELS=3&CONFIDENCE=certain&CLOSE_ABANDONED=off"
    );
    let (code, page) = r.send("/settings", &form).await;
    assert!(code == 200 && page.contains("Saved.") && page.contains("Refresh Guide"), "{page}");
    // The same address now steers, and has the event channels.
    assert_eq!(r.tune("SKY").await, "ESPN");
    assert!(r.text("/hdhr/lineup.json").await.contains("Live Event 3"));
    // What was decided before is still there.
    assert!(r.text("/activity").await.contains("SKY"));

    // Mistakes save nothing, and keys never go to a new address by themselves.
    let (code, page) = r.send("/settings", &format!("DISPATCHARR_URL={url}&LOCAL_ZIP=12")).await;
    assert!(code == 422 && page.contains("&quot;Your ZIP code&quot; must be a five-digit"), "{page}");
    let (code, page) = r.send("/settings", "DISPATCHARR_URL=http://elsewhere").await;
    assert!(code == 422 && page.contains("enter &quot;Dispatcharr API key&quot; again"), "{page}");
    assert_eq!(r.host.store.values()["MODE"], "steer");

    // The buttons try what's in the form.
    let (code, text) = r.send("/settings/test/dispatcharr", &format!("DISPATCHARR_URL={url}")).await;
    assert_eq!((code, text.as_str()), (200, "It works. The lineup has 7 channels."));
    let (code, text) =
        r.send("/settings/test/dispatcharr", &format!("DISPATCHARR_URL={url}&DISPATCHARR_API_KEY=bad")).await;
    assert!(code == 502 && text.contains("\"Dispatcharr API key\" must be an admin"), "{text}");

    // Another site can't send the form.
    let http = reqwest::Client::new();
    for origin in [None, Some("http://evil.example")] {
        let mut ask = http.post(format!("{}/settings", r.at)).body("MODE=log");
        if let Some(o) = origin {
            ask = ask.header("Origin", o);
        }
        assert_eq!(ask.send().await.unwrap().status(), 403);
    }
}

#[tokio::test]
async fn it_can_be_set_up_from_the_page() {
    let r = Rig::new(&[]).await;
    let dir = std::env::temp_dir().join("channel-steer-setup-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let data = dir.display().to_string();
    let host = Host::new(Store::load(&data, [("DATA_DIR".to_string(), data.clone())].into()), false);
    let at = serve(router(host.clone())).await;
    let get = async |path: &str| {
        let res = reqwest::get(format!("{at}{path}")).await.unwrap();
        (res.status().as_u16(), res.text().await.unwrap())
    };
    assert_eq!(get("/healthz").await.0, 200);
    assert_eq!(get("/hdhr/lineup.json").await.0, 503);
    assert!(get("/").await.1.contains("Welcome."));
    let url = r.host.store.values()["DISPATCHARR_URL"].clone();
    let send = reqwest::Client::new().post(format!("{at}/settings")).header("Origin", &at);
    let res = send.body(format!("DISPATCHARR_URL={url}&DISPATCHARR_API_KEY=k")).send().await.unwrap();
    assert_eq!(res.status(), 200);
    assert!(get("/hdhr/lineup.json").await.1.contains("ESPN"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_channel_has_its_own_page() {
    let r = Rig::new(&[("CHANNEL_ORDER", "true"), ("CHECK_CHANNELS", "true")]).await;
    let path = format!("/channel/{}", id("ESPN"));
    let page = r.text(&path).await;
    for part in ["Number 100", "Sports", "My Guide", "espn.us", "NFL Football", "Not checked yet"] {
        assert!(page.contains(part), "{part} is missing from {page}");
    }
    assert!(r.send(&path, "check=1").await.1.contains("checked next"));
    let (code, page) = r.send(&path, "number=7").await;
    assert!(code == 200 && page.contains("Number 7"), "{page}");
    assert_eq!(r.host.store.values()["CHANNEL_NUMBERS"], "7=ESPN");
    assert_eq!(reqwest::get(format!("{}/channel/nope", r.at)).await.unwrap().status(), 404);
}

#[tokio::test]
async fn copies_are_listed_once_and_open_the_best() {
    let r = Rig::new(&[("COMBINE_COPIES", "true")]).await;
    // CW and TBS stand in for copies of HGTV.
    let (face, cw, tbs) = (id("HGTV"), id("CW"), id("TBS"));
    r.app.combined.set(&face, &[&cw, &tbs]);
    let lineup = r.text("/hdhr/lineup.json").await;
    assert!(lineup.contains("HGTV") && !lineup.contains("CW") && !lineup.contains("TBS"), "{lineup}");
    let page = r.text("/channels").await;
    assert!(page.contains("Combined with"), "{page}");
    assert_eq!(r.tune("HGTV").await, "HGTV");
    assert!(r.steerer.history()[0].reason.contains("the best of 3 copies"));
    // The first one was bad, so each try gives another, and then they start over.
    let mut got = vec![];
    for _ in 0..3 {
        r.age(30).await;
        got.push(r.tune("HGTV").await);
    }
    assert!(got[0] != "HGTV" && got[1] != "HGTV" && got[0] != got[1], "{got:?}");
    assert_ne!(got[2], got[1]);
    // Someone else's copy is as good as any.
    r.age(500).await;
    r.playing(&[("CW", "active", 1, "Jellyfin")]);
    assert_eq!(r.tune("HGTV").await, "CW");
    // Off, they're all back.
    let r = Rig::new(&[]).await;
    r.app.combined.set(&face, &[&cw]);
    assert!(r.text("/hdhr/lineup.json").await.contains("CW"));
}

#[tokio::test]
async fn events_open_a_channel_that_works() {
    use channel_steer::listing::Listing;
    use channel_steer::pairs::Purpose;
    let r = Rig::new(&[("EVENT_CHANNELS", "2")]).await;
    r.text("/output/epg?games").await;
    let now = Utc::now().timestamp();
    let failed = json!({"at": now, "start": null, "aired": true});
    r.app.prober.set(&id("ESPN"), serde_json::from_value(json!({"name": "ESPN", "found": [failed]})).unwrap());
    assert_eq!(r.open(0).await, Some("SKY"));

    // A match that the picture keeps disproving isn't used again, unless it's a game.
    let r = Rig::new(&[("CONFIDENCE", "likely")]).await;
    let item = |name: &str| Listing {
        program_id: GUIDE.iter().position(|g| g.0 == name).unwrap() as i64 + 1,
        ..Default::default()
    };
    let disprove = |a: &str, b: &str| {
        for _ in 0..4 {
            r.steerer.pairs().note((&id(a), &item(a)), (&id(b), &item(b)), Some(false), Purpose::Steered, now);
        }
    };
    r.playing(&[("TBS", "active", 1, "Jellyfin"), ("ESPN", "active", 1, "Jellyfin")]);
    disprove("CW", "TBS");
    disprove("SKY", "ESPN");
    assert_eq!(r.tune("CW").await, "CW");
    assert_eq!(r.tune("SKY").await, "ESPN");
}

#[tokio::test]
async fn finished_events_leave_and_rows_stay_tidy() {
    let r = Rig::new(&[("HIDE_EMPTY", "true"), ("LIST_PROGRAMS_ONCE", "true")]).await;
    let guide = async || {
        let http = reqwest::Client::builder().user_agent("Jellyfin-Server/12").build().unwrap();
        http.get(format!("{}/output/epg?clutter", r.at)).send().await.unwrap().text().await.unwrap()
    };
    let row = |guide: &str, title: &str| {
        let at =
            guide.find(&format!("<title>{title}</title>")).unwrap_or_else(|| panic!("{title} is missing from {guide}"));
        guide[at..].split("</programme>").next().unwrap().contains("<category>Movie")
    };
    let g = guide().await;
    assert!(row(&g, "Harbor Lights") && !row(&g, "Luces del Puerto") && !row(&g, "Better Knives"), "{g}");
    let r = Rig::new(&[("TIDY_ROWS", "false")]).await;
    let g = reqwest::get(format!("{}/output/epg?clutter", r.at)).await.unwrap().text().await.unwrap();
    assert!(row(&g, "Harbor Lights") && row(&g, "Luces del Puerto") && row(&g, "Better Knives"), "{g}");
}

#[tokio::test]
async fn someone_can_settle_a_copy() {
    let r = Rig::new(&[("COMBINE_COPIES", "true")]).await;
    let (a, b) = (id("HGTV"), id("CW"));
    let say = async |answer: &str| r.send("/channels/copies", &format!("a={a}&b={b}&answer={answer}")).await.0;
    assert_eq!(say("same").await, 200);
    assert_eq!(r.steerer.pairs().get(&a, &b).unwrap().said, Some(true));
    // It lasts through a restart.
    let saved = std::fs::read_to_string(format!("{}/compared.json", r.app.cfg.data_dir)).unwrap();
    assert!(saved.contains("\"said\":true"), "{saved}");
    r.app.combined.set(&a, &[&b]);
    assert_eq!(say("different").await, 200);
    assert!(r.app.combined.versions(&a).is_none(), "they should come apart right away");
    assert_eq!(say("undo").await, 200);
    assert_eq!(r.steerer.pairs().get(&a, &b).unwrap().said, None);
    assert_eq!(r.send("/channels/copies", "a=x&b=y&answer=same").await.0, 404);
}

#[tokio::test]
async fn the_export_says_how_it_is_going() {
    let r = Rig::new(&[]).await;
    assert_eq!(r.send("/settings/export/start", "").await.0, 202);
    let status = async || serde_json::from_str::<Value>(&r.text("/settings/export/status").await).unwrap();
    for _ in 0..100 {
        if status().await["ready"] == true {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let s = status().await;
    assert!(s["ready"] == true && s["running"] == false && s["done"] == s["of"], "{s}");
    let file = reqwest::get(format!("{}/settings/export/download", r.at)).await.unwrap().bytes().await.unwrap();
    assert!(file.starts_with(b"PK"));
}

#[tokio::test]
async fn the_best_picture_that_works_is_used() {
    let look = |r: &Rig, name: &str, height: u32, rate: f32| {
        let found = json!({"at": Utc::now().timestamp(), "start": 1.5, "height": height, "fps": 60, "rate": rate, "aired": true});
        r.app.prober.set(&id(name), serde_json::from_value(json!({"name": name, "found": [found, found]})).unwrap());
    };
    // An event opens the best one, and picking it again gives the next best.
    let r = Rig::new(&[("EVENT_CHANNELS", "2")]).await;
    look(&r, "ESPN", 720, 5.0);
    look(&r, "SKY", 1080, 5.0);
    r.text("/output/epg?games").await;
    assert_eq!(r.app.schedule.events()[0].channels[0].1, "SKY");
    assert_eq!(r.open(0).await, Some("SKY"));
    r.age(30).await;
    assert_eq!(r.open(0).await, Some("ESPN"));
    // Working comes first.
    r.age(600).await;
    let failed = json!({"at": Utc::now().timestamp(), "start": null, "aired": true});
    r.app.prober.set(&id("SKY"), serde_json::from_value(json!({"name": "SKY", "found": [failed]})).unwrap());
    assert_eq!(r.open(0).await, Some("ESPN"));

    // Steering joins the best of the ones already playing, even if another has more viewers.
    for (espn, tsn, want) in [((720, 5.0), (1080, 5.0), "TSN"), ((1080, 9.0), (1080, 3.0), "ESPN")] {
        let r = Rig::new(&[("CONFIDENCE", "likely")]).await;
        look(&r, "ESPN", espn.0, espn.1);
        look(&r, "TSN", tsn.0, tsn.1);
        let (a, b) = if want == "TSN" { (3, 1) } else { (1, 3) };
        r.playing(&[("ESPN", "active", a, "Jellyfin"), ("TSN", "active", b, "Jellyfin")]);
        assert_eq!(r.tune("SKY").await, want);
    }
}

#[tokio::test]
async fn a_wrong_guide_is_not_trusted() {
    let r = Rig::new(&[("EVENT_CHANNELS", "2")]).await;
    let page = format!("/channel/{}", id("ESPN"));
    r.text("/output/epg?games").await;
    assert!(r.text(&page).await.contains("Wrong guide</button>"));
    r.playing(&[("ESPN", "active", 1, "Jellyfin")]);
    assert_eq!(r.tune("SKY").await, "ESPN");

    // Someone says its guide is wrong, so nobody is sent there, and the event uses another.
    assert_eq!(r.send(&page, "guide=wrong").await.0, 200);
    assert!(r.app.doubts.is_wrong(&id("ESPN")));
    r.age(600).await;
    assert_eq!(r.tune("SKY").await, "SKY");
    assert_eq!(r.open(0).await, Some("SKY"));
    r.text("/output/epg?games").await;
    assert!(r.app.schedule.events()[0].channels.iter().all(|(_, n)| n != "ESPN"));
    let text = r.text(&page).await;
    assert!(text.contains("You said its guide is wrong") && text.contains("Undo your answer"), "{text}");
    assert!(r.text("/channels").await.contains("You said its guide is wrong"));
    // Someone who picks it still gets it.
    r.playing(&[("SKY", "active", 1, "Jellyfin")]);
    r.age(600).await;
    assert_eq!(r.tune("ESPN").await, "ESPN");
    // It's kept through a restart.
    let saved = std::fs::read_to_string(format!("{}/guides.json", r.app.cfg.data_dir)).unwrap();
    assert!(saved.contains("\"entry\":\"espn.us\""), "{saved}");

    assert_eq!(r.send(&page, "guide=undo").await.0, 200);
    assert!(r.app.doubts.of(&id("ESPN")).is_none());
    r.age(600).await;
    assert_eq!(r.tune("ESPN").await, "SKY");
}

#[tokio::test]
async fn games_in_4k_have_their_own_channels() {
    let r = Rig::new(&[("EVENT_CHANNELS", "2"), ("UHD_EVENT_CHANNELS", "2"), ("LIST_PROGRAMS_ONCE", "true")]).await;
    let uhd = |r: &Rig, name: &str, height: u32, aired: bool| {
        let start = aired.then_some(1.5);
        let found = json!({"at": Utc::now().timestamp(), "start": start, "height": height, "rate": 9.0, "aired": true});
        r.app.prober.set(&id(name), serde_json::from_value(json!({"name": name, "found": [found, found]})).unwrap());
    };
    // Nothing is known to be in 4K, so those channels aren't there.
    let guide = r.text("/output/epg?games").await;
    assert!(guide.contains("Live Event 2") && !guide.contains("4K Event"), "{guide}");
    assert!(!r.text("/hdhr/lineup.json").await.contains("4K Event"));

    uhd(&r, "SKY", 2160, true);
    uhd(&r, "ESPN", 1080, true);
    let guide = r.text("/output/epg?games").await;
    assert!(guide.contains("<display-name>4K Event 1<") && !guide.contains("4K Event 2"), "{guide}");
    assert_eq!(guide.matches("Patriots (4K)</title>").count(), 1, "{guide}");
    let lineup = r.text("/hdhr/lineup.json").await;
    assert!(lineup.contains("\"4K Event 1\"") && lineup.contains("\"0.03\""), "{lineup}");
    assert!(!lineup.contains("4K Event 2"));

    // Each opens its own kind, and people only share with their own kind.
    let slot = channel_steer::events::UHD;
    assert_eq!((r.open(0).await, r.open(slot).await), (Some("ESPN"), Some("SKY")));
    r.age(600).await;
    r.playing(&[("SKY", "active", 1, "Jellyfin")]);
    assert_eq!(r.open(0).await, Some("ESPN"));
    r.age(600).await;
    r.playing(&[("ESPN", "active", 1, "Jellyfin")]);
    assert_eq!(r.open(slot).await, Some("SKY"));
    // Without a 4K channel that works, it's better to have the game than nothing.
    r.age(600).await;
    uhd(&r, "SKY", 0, false);
    assert_eq!(r.open(slot).await, Some("ESPN"));
}

#[tokio::test]
async fn a_channel_with_the_wrong_guide_is_recognized() {
    // ESPN's guide is wrong, and its picture is the same as TBS's.
    let r = Rig::new(&[("EVENT_CHANNELS", "2"), ("COMBINE_COPIES", "true")]).await;
    let page = format!("/channel/{}", id("ESPN"));
    r.text("/output/epg?games").await;
    assert_eq!(r.send(&page, "guide=wrong").await.0, 200);
    r.app.doubts.set_real(&id("ESPN"), &id("SKY"));
    assert_eq!(r.app.doubts.backups()[&id("SKY")], [id("ESPN")]);
    // It's the last choice for what it really is, even with the better picture.
    let look = |name: &str, height: u32, works: bool| {
        let start = works.then_some(1.5);
        let found = json!({"at": Utc::now().timestamp(), "start": start, "height": height, "rate": 9.0, "aired": true});
        r.app.prober.set(&id(name), serde_json::from_value(json!({"name": name, "found": [found]})).unwrap());
    };
    look("ESPN", 1080, true);
    look("SKY", 720, true);
    r.text("/output/epg?games").await;
    let on: Vec<String> = r.app.schedule.events()[0].channels.iter().map(|c| c.1.clone()).collect();
    assert_eq!((on[0].as_str(), on.last().unwrap().as_str()), ("SKY", "ESPN"), "{on:?}");
    assert_eq!(r.tune("SKY").await, "SKY");
    r.age(30).await;
    assert_eq!(r.tune("SKY").await, "ESPN");
    assert!(r.text(&page).await.contains("Jellyfin gets that channel's guide for it"));
}

#[tokio::test]
async fn a_new_4k_game_shows_up_right_away() {
    let r = Rig::new(&[("REFRESH_GUIDE", "true"), ("EVENT_CHANNELS", "2"), ("UHD_EVENT_CHANNELS", "2")]).await;
    r.fake.lock().unwrap().guide_time = "2027-01-05T01:00:00Z".into();
    let asked = || r.fake.lock().unwrap().refreshes;
    let found = json!({"at": Utc::now().timestamp(), "start": 1.5, "height": 2160, "rate": 9.0, "aired": true});
    r.app.prober.set(&id("SKY"), serde_json::from_value(json!({"name": "SKY", "found": [found]})).unwrap());
    // Jellyfin gets a guide with a 4K game, for a channel it hasn't heard of.
    let http = reqwest::Client::builder().user_agent("Jellyfin-Server/12.4.0").build().unwrap();
    http.get(format!("{}/output/epg?games", r.at)).send().await.unwrap().text().await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let mut last = None;
    let mut look = async || r.app.refresher.look(&r.app, &mut last).await.unwrap();
    // While it's still busy with that refresh, this tries again soon.
    r.fake.lock().unwrap().refreshes = 10;
    assert!(look().await && look().await);
    assert_eq!(asked(), 10);
    r.fake.lock().unwrap().refreshes = 0;
    assert!(!look().await);
    assert_eq!(asked(), 1);
    // Once is enough.
    for _ in 0..3 {
        assert!(!look().await);
    }
    assert_eq!(asked(), 1);
    assert!(r.app.refresher.note().is_none());
}

impl Rig {
    fn answer(&self, path: &str, with: Value) {
        self.fake.lock().unwrap().more.insert(path.into(), with);
    }

    /// Someone watching, by what Jellyfin and Dispatcharr say about it.
    fn seat(&self, channel: &str, position: i64, transcoding: Value) {
        let method = if transcoding.is_null() { "DirectPlay" } else { "Transcode" };
        self.fake.lock().unwrap().sessions = Some(vec![json!({
            "Id": "s1", "UserId": "u1", "UserName": "Patricia", "Client": "Jellyfin Roku", "ApplicationVersion": "3.1",
            "DeviceName": "Patricia's TV", "RemoteEndPoint": "10.0.0.9", "TranscodingInfo": transcoding,
            "LastPlaybackCheckIn": (Utc::now() + Mins::seconds(position)).to_rfc3339(),
            "PlayState": {"PlayMethod": method, "PositionTicks": position * 10_000_000, "IsPaused": false},
            "NowPlayingItem": {"Type": "TvChannel", "Name": channel, "ChannelNumber": "",
                "MediaStreams": [{"Type": "Video", "Codec": "h264"}, {"Type": "Audio", "Codec": "ac3"}]},
        })]);
    }

    fn feed(&self, channel: &str, speed: f64) {
        self.playing(&[(channel, "active", 1, "Jellyfin")]);
        let extra = json!({"ffmpeg_speed": speed, "uptime": 300.0, "source_fps": 60.0, "resolution": "1280x720",
            "url": "http://provider.example/live/user/pass/1.ts"});
        self.fake.lock().unwrap().playing[0].as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    }
}

#[tokio::test]
async fn how_streams_play_is_recorded() {
    let r = Rig::new(&[]).await;
    let dir = r.app.cfg.data_dir.clone();
    let look = async || r.app.recorder.look(&r.app).await.unwrap();
    let event = |n: i64, kind: &str| {
        json!({"id": n, "event_type": kind, "timestamp": Utc::now().to_rfc3339(), "channel_id": id("ESPN"),
            "channel_name": "ESPN", "details": {"reason": "timeout", "username": "Patricia", "url": "http://x/y"}})
    };
    r.answer("/api/core/system-events/", json!({"events": [event(7, "channel_start")]}));
    r.fake.lock().unwrap().sessions = Some(vec![]);
    // Nobody's watching, so there's nothing to keep.
    assert_eq!(look().await, Duration::from_secs(30));
    assert!(!std::path::Path::new(&dir).join("playback.jsonl").exists());

    assert_eq!(r.tune("ESPN").await, "ESPN");
    r.feed("ESPN", 0.7);
    assert_eq!(look().await, Duration::from_secs(2), "it should look often until it plays");
    let sound = json!({"IsVideoDirect": true, "VideoCodec": "h264", "AudioCodec": "aac", "Framerate": 60.0,
        "TranscodeReasons": ["AudioCodecNotSupported"]});
    r.seat("ESPN", 0, sound.clone());
    assert_eq!(look().await, Duration::from_secs(10));
    r.seat("ESPN", 10, sound.clone());
    look().await;
    let now = r.app.recorder.now().await;
    assert_eq!((now[0].who.as_str(), now[0].app.as_str(), now[0].slow), ("Viewer 1", "Jellyfin Roku 3.1", 2));
    assert!(now[0].wait.is_some() && now[0].login == "Login 3" && now[0].opened == "ESPN", "{now:?}");

    // The next channel ends that one.
    r.seat("HGTV", 20, Value::Null);
    r.feed("HGTV", 1.0);
    look().await;
    r.app.recorder.stop().await;
    let text = std::fs::read_to_string(format!("{dir}/viewings.jsonl")).unwrap();
    let rows: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!((&rows[0]["end"], &rows[0]["why"]), (&json!("Changed to HGTV"), &json!(["AudioCodecNotSupported"])));
    assert_eq!(rows.len(), 1, "a moment before a restart says nothing: {text}");
    let samples = std::fs::read_to_string(format!("{dir}/playback.jsonl")).unwrap();
    assert!(samples.contains("ac3 to aac") && samples.contains("\"speed\":0.7"), "{samples}");
    for private in ["Patricia", "10.0.0.9", "u1\"", "provider.example"] {
        assert!(!samples.contains(private) && !text.contains(private), "{private}");
    }
    let page = r.text("/activity/problems").await;
    assert!(page.contains("ESPN came in slower than it plays") && page.contains("play the sound format"), "{page}");
    assert!(page.contains("70% of the speed"), "{page}");

    // It can be turned off.
    let r = Rig::new(&[("RECORD_PLAYBACK", "false")]).await;
    tokio::time::timeout(Duration::from_secs(1), r.app.recorder.clone().run(r.app.clone())).await.unwrap();
    assert!(r.text("/activity/problems").await.contains("Nothing is being recorded"));
}

#[tokio::test]
async fn a_report_and_the_export_leave_out_private_details() {
    let r = Rig::new(&[]).await;
    let at = Utc::now().format("%Y-%m-%d %H:%M:%S%.3f +00:00");
    r.answer("/Users", json!([{"Name": "Patricia"}, {"Name": "Bo"}]));
    r.answer("/System/Info", json!({"Version": "12.4.0", "ServerName": "secret-server"}));
    r.answer(
        "/System/Configuration/livetv",
        json!({"TunerHosts": [{"Url": r.app.cfg.public, "AllowStreamSharing": true}],
        "ListingProviders": [{"Path": "http://my-server:9292/output/epg", "Password": "hush"}]}),
    );
    r.answer(
        "/System/Logs",
        json!([{"Name": "log_20270101.log", "DateModified": Utc::now().to_rfc3339(), "Size": 900}]),
    );
    r.answer("/System/Logs/Log", json!(format!(
        "[{at}] [ERR] [5] Jellyfin.LiveTv.LiveTvManager: Live stream for patricia at 10.0.0.9 from fe80::1c2b:33ff:fe44:5566 and http://tv/x?k=j failed\n   at Some.Detail\n\
         [{at}] [INF] [5] Session: Bo is playing a movie\n[{at}] [ERR] [5] MediaEncoder: ffmpeg /movies/Private Film.mkv\n"
    )));
    r.answer("/api/core/version/", json!({"version": "0.35.1"}));
    r.answer(
        "/api/core/settings/",
        json!([{"key": "proxy_settings", "value": {"buffering_timeout": 15, "note": "hush"}}]),
    );
    r.answer("/api/core/logs/", json!({"files": [{"name": "dispatcharr.log"}]}));
    r.answer(
        "/api/core/logs/dispatcharr.log/",
        json!({"content": "INFO fine\n2027 ERROR lost http://u:p@tv/1 for Bo\n"}),
    );
    r.feed("ESPN", 1.0);
    r.seat("ESPN", 0, Value::Null);
    assert_eq!(r.send("/activity/problems", "note=The+picture+froze").await.0, 200);
    let page = r.text("/activity/problems").await;
    assert!(page.contains("The picture froze") && page.contains("Saved. It will be in the export"), "{page}");
    assert!(page.contains("A tuner in Jellyfin goes straight to Dispatcharr"), "{page}");

    let bytes = reqwest::get(format!("{}/settings/export/download", r.at)).await.unwrap().bytes().await.unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut files = std::collections::BTreeMap::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).unwrap();
        let (name, mut text) = (f.name().unwrap().to_string(), String::new());
        std::io::Read::read_to_string(&mut f, &mut text).unwrap();
        for private in ["atricia", "10.0.0.9", "fe80", "secret-server", "hush", "Private Film", "127.0.0.1", "u:p@"] {
            assert!(!text.contains(private), "{private} is in {name}: {text}");
        }
        files.insert(name, text);
    }
    assert!(files["jellyfin/log.txt"].contains("Live stream for [name] at [address]"), "{files:?}");
    assert!(files["jellyfin/log.txt"].contains("Some.Detail") && !files["jellyfin/log.txt"].contains("movie"));
    assert!(files["dispatcharr/log.txt"].contains("ERROR lost [address] for [name]"));
    assert!(files["dispatcharr/about.json"].contains("15") && files["jellyfin/about.json"].contains("12.4.0"));
    assert!(files["problems.json"].contains("straight to Dispatcharr"));
    let report = files.iter().find(|(n, _)| n.starts_with("reports/")).expect("the report is missing").1;
    assert!(report.contains("The picture froze") && report.contains("\"login\":\"Login 1\""), "{report}");

    // Without the names to leave out, the logs stay out.
    r.fake.lock().unwrap().more.remove("/Users");
    let bytes = reqwest::get(format!("{}/settings/export/download", r.at)).await.unwrap().bytes().await.unwrap();
    let zip = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    assert!(!zip.file_names().any(|n| n.unwrap().starts_with("jellyfin/")));

    // Only the newest reports are kept.
    let folder = format!("{}/reports", r.app.cfg.data_dir);
    (0..60).for_each(|i| std::fs::write(format!("{folder}/20200101-0000{i:02}.json"), "{}").unwrap());
    r.send("/activity/problems", "note=").await;
    assert_eq!(std::fs::read_dir(folder).unwrap().count(), 25);
}
