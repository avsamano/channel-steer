//! Records how streams play, so a problem can be traced to the provider, the server, or the app
//! someone watches with. It only looks at what Dispatcharr and Jellyfin already know, so it never
//! opens a stream. Every file here has a limit.

use crate::abandoned::Names;
use crate::config::Config;
use crate::dispatcharr::{Dispatcharr, Feed};
use crate::jellyfin::{Jellyfin, Player};
use crate::quiet::Quiet;
use crate::web::App;
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

pub const SAMPLES: &str = "playback.jsonl";
pub const VIEWINGS: &str = "viewings.jsonl";
pub const EVENTS: &str = "events-dispatcharr.jsonl";
pub const TIMINGS: &str = "timings.jsonl";
/// Where "Something went wrong" reports go.
pub const REPORTS: &str = "reports";
/// Bytes in each file before it starts a new one. One older file is kept too.
const SAMPLES_LIMIT: u64 = 4_000_000;
const SMALL_LIMIT: u64 = 1_000_000;
const MOST_REPORTS: usize = 25;
const MOST_REPORT_BYTES: usize = 400_000;

const WATCHING: Duration = Duration::from_secs(10);
/// While someone waits for a channel to start.
const STARTING: Duration = Duration::from_secs(2);
const NOBODY: Duration = Duration::from_secs(30);
const EVENTS_EVERY: Duration = Duration::from_secs(60);
const TIMINGS_EVERY: Duration = Duration::from_secs(3600);
/// How long a pick can take to play and still be the same one.
const PICK_LASTS: Duration = Duration::from_secs(180);
/// How a viewing ends here when this program does, not the viewing.
pub const RESTARTED: &str = "channel-steer restarted";
/// Samples kept in memory for a report, about ten minutes.
const RECENT: usize = 60;

/// Adds a line to a file, and starts a new one when it's full.
pub fn append(dir: &str, name: &str, line: &str, limit: u64) -> std::io::Result<()> {
    let path = Path::new(dir).join(name);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > limit) {
        std::fs::rename(&path, Path::new(dir).join(format!("{name}.1")))?;
    }
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{line}")
}

/// Everything in a file like that, oldest first.
pub fn read_back(dir: &str, name: &str) -> String {
    let read = |name: String| {
        let bytes = std::fs::read(Path::new(dir).join(name)).unwrap_or_default();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    read(format!("{name}.1")) + &read(name.into())
}

pub fn lines<T: serde::de::DeserializeOwned>(dir: &str, name: &str) -> Vec<T> {
    read_back(dir, name).lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

fn stamp() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// How long answers took from one address.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Timing {
    pub count: u64,
    pub errors: u64,
    pub total_ms: u64,
    pub worst_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

impl Timing {
    pub fn add(&mut self, other: &Timing) {
        self.count += other.count;
        self.errors += other.errors;
        self.total_ms += other.total_ms;
        self.worst_ms = self.worst_ms.max(other.worst_ms);
        if other.last_error.is_some() {
            self.last_error.clone_from(&other.last_error);
        }
    }
}

pub type Timings = BTreeMap<String, Timing>;
static TIMED: LazyLock<Mutex<Timings>> = LazyLock::new(Mutex::default);

/// An address without the parts that change, like a channel's ID.
fn plain(path: &str) -> String {
    let path = path.split('?').next().unwrap_or("").trim_end_matches('/');
    let changes = |s: &str| s.len() > 20 || s.chars().any(|c| c.is_ascii_digit());
    path.split('/').map(|s| if changes(s) { "*" } else { s }).collect::<Vec<_>>().join("/")
}

/// Notes how long something took. `who` is who was asked.
pub fn timed(who: &str, path: &str, began: Instant, error: Option<&str>) {
    let mut all = TIMED.lock().unwrap();
    let what = format!("{who} {}", plain(path));
    if all.len() >= 80 && !all.contains_key(&what) {
        return;
    }
    let ms = began.elapsed().as_millis() as u64;
    all.entry(what).or_default().add(&Timing {
        count: 1,
        errors: error.is_some().into(),
        total_ms: ms,
        worst_ms: ms,
        last_error: error.map(|e| e.chars().take(200).collect()),
    });
}

/// The ones since they were last saved.
pub fn timings() -> Timings {
    TIMED.lock().unwrap().clone()
}

/// How busy the server is. Nothing if it can't be read here.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Load {
    /// Percent of the processor in use, and percent of the time spent waiting for disks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<f32>,
    /// Megabytes free.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<u64>,
    /// Percent of the last 10 seconds that something had to wait for the processor, disks, or memory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stalled: Option<[f32; 3]>,
}

/// Busy, waiting, and total time so far, from /proc/stat.
fn cpu_times(stat: &str) -> Option<[u64; 3]> {
    let all: Vec<u64> = stat.lines().next()?.strip_prefix("cpu ")?.split_whitespace().flat_map(str::parse).collect();
    let (idle, wait) = (*all.get(3)?, *all.get(4)?);
    // The guest times are already part of the first two.
    let total: u64 = all.iter().take(8).sum();
    Some([total - idle - wait, wait, total])
}

fn load(before: &mut Option<[u64; 3]>) -> Load {
    let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
    let now = cpu_times(&read("/proc/stat"));
    let share = |i: usize| {
        let ((a, b), total) = ((*before)?, now?).into_pair(i);
        (total > 0).then(|| (b.saturating_sub(a) as f32 * 1000.0 / total as f32).round() / 10.0)
    };
    let memory = read("/proc/meminfo");
    let free = memory.lines().find_map(|l| l.strip_prefix("MemAvailable:")?.split_whitespace().next()?.parse().ok());
    let pressure = |what: &str| -> Option<f32> {
        read(&format!("/proc/pressure/{what}")).split("avg10=").nth(1)?.split(' ').next()?.parse().ok()
    };
    let stalled = pressure("cpu").zip(pressure("io")).zip(pressure("memory")).map(|((c, i), m)| [c, i, m]);
    let out = Load { cpu: share(0), wait: share(1), memory: free.map(|kb: u64| kb / 1024), stalled };
    *before = now;
    out
}

trait Pair {
    fn into_pair(self, i: usize) -> ((u64, u64), u64);
}

impl Pair for ([u64; 3], [u64; 3]) {
    fn into_pair(self, i: usize) -> ((u64, u64), u64) {
        ((self.0[i], self.1[i]), self.1[2].saturating_sub(self.0[2]))
    }
}

/// Megabytes free where the settings are kept.
pub async fn disk_free(dir: &str) -> Option<u64> {
    let out = tokio::process::Command::new("df").args(["-Pk", dir]).output().await.ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    Some(text.lines().nth(1)?.split_whitespace().nth(3)?.parse::<u64>().ok()? / 1024)
}

/// Someone watching one channel, from start to end.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Viewing {
    pub time: String,
    pub who: String,
    pub app: String,
    /// The channel in Jellyfin, and the one it was sent to.
    pub channel: String,
    pub opened: String,
    pub id: String,
    pub login: String,
    /// Seconds from the pick until it played.
    pub wait: Option<f32>,
    pub seconds: u64,
    /// Seconds the player fell behind, from its own reports.
    pub stalled: u64,
    /// "DirectPlay", "DirectStream", or "Transcode", and why.
    pub method: String,
    pub why: Vec<String>,
    /// The video is converted too, not only the sound.
    pub converts_video: bool,
    pub height: u32,
    /// Times Dispatcharr wasn't getting video fast enough, and the slowest.
    pub slow: u32,
    pub slowest: Option<f32>,
    /// Times Jellyfin converted video slower than it plays.
    pub behind: u32,
    pub most_cpu: Option<f32>,
    /// Reconnects, buffering, and the like that Dispatcharr noted meanwhile.
    pub drops: Vec<String>,
    pub end: String,
}

/// Where a viewing's trouble most likely came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Cause {
    Provider,
    Server,
    Player,
}

impl Viewing {
    pub fn cause(&self) -> Option<Cause> {
        if self.slow >= 2 || !self.drops.is_empty() {
            Some(Cause::Provider)
        } else if self.behind >= 2 {
            Some(Cause::Server)
        } else if self.stalled >= 15 {
            Some(Cause::Player)
        } else {
            None
        }
    }
}

struct Open {
    v: Viewing,
    began: Instant,
    seen: Instant,
    /// The player's last report: when, and where it was.
    report: Option<(i64, f64)>,
}

#[derive(Default)]
struct State {
    open: HashMap<String, Open>,
    names: Option<(Instant, Arc<Names>)>,
    logins: HashMap<i64, String>,
    cpu: Option<[u64; 3]>,
    last_event: i64,
    events_read: Option<Instant>,
    timings_saved: Option<Instant>,
    /// People, in the order they were first seen, so the files never have names.
    people: Vec<String>,
}

pub struct Recorder {
    cfg: Arc<Config>,
    api: Arc<Dispatcharr>,
    pub jellyfin: Jellyfin,
    state: tokio::sync::Mutex<State>,
    recent: Mutex<VecDeque<Value>>,
    /// The channel picked, the one it was sent to, and when.
    picks: Mutex<Vec<(String, String, Instant)>>,
    wake: tokio::sync::Notify,
}

/// Dispatcharr's events worth keeping. The rest are mostly the channel checks opening and closing.
const TROUBLE: &[(&str, &str)] = &[
    ("channel_buffering", "ran out of video"),
    ("channel_reconnect", "reconnected"),
    ("channel_failover", "switched to a backup"),
    ("channel_error", "stopped working"),
    ("stream_switch", "switched streams"),
];

pub fn is_trouble(kind: &str) -> bool {
    TROUBLE.iter().any(|(k, _)| *k == kind)
}

pub fn in_words(kind: &str) -> &str {
    TROUBLE.iter().find(|(k, _)| *k == kind).map_or(kind, |(_, words)| words)
}

/// One of Dispatcharr's events without names, addresses, or anything else private.
fn event(e: &Value, watched: &HashSet<String>) -> Option<Value> {
    const KEEP: &[&str] = &[
        "attempt",
        "max_attempts",
        "attempts",
        "error_type",
        "reason",
        "speed",
        "empty_for",
        "since_last_buffering",
        "duration",
        "bytes_sent",
        "stream_id",
        "previous_stream_id",
        "error",
        "message",
        "channels",
        "programs",
    ];
    let kind = e["event_type"].as_str()?;
    let from_jellyfin = e["details"]["user_agent"].as_str().is_some_and(|u| u.starts_with("Jellyfin"));
    let wanted = match kind {
        "client_connect" | "client_disconnect" => from_jellyfin,
        k => is_trouble(k) || k.starts_with("m3u_") || k.starts_with("epg_"),
    };
    if !wanted {
        return None;
    }
    let mut details = serde_json::Map::new();
    for key in KEEP {
        match &e["details"][*key] {
            Value::Null | Value::Object(_) | Value::Array(_) => {}
            Value::String(s) => {
                details.insert(key.to_string(), s.chars().take(200).collect::<String>().into());
            }
            other => {
                details.insert(key.to_string(), other.clone());
            }
        }
    }
    let id = e["channel_id"].as_str().unwrap_or("").to_lowercase();
    Some(json!({
        "n": e["id"], "time": e["timestamp"], "kind": kind, "watched": watched.contains(&id), "id": id,
        "channel": e["channel_name"], "details": details,
    }))
}

impl Recorder {
    pub fn new(cfg: Arc<Config>, api: Arc<Dispatcharr>) -> Self {
        let saved: Vec<Value> = lines(&cfg.data_dir, EVENTS);
        let people = std::fs::read(Path::new(&cfg.data_dir).join("people.json")).ok();
        let state = State {
            last_event: saved.last().and_then(|e| e["n"].as_i64()).unwrap_or(0),
            people: people.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default(),
            ..Default::default()
        };
        Self {
            jellyfin: Jellyfin::new(&cfg),
            cfg,
            api,
            state: tokio::sync::Mutex::new(state),
            recent: Default::default(),
            picks: Default::default(),
            wake: Default::default(),
        }
    }

    pub fn picked(&self, picked: &str, opened: &str) {
        if !self.cfg.record_playback {
            return;
        }
        let mut picks = self.picks.lock().unwrap();
        picks.retain(|(_, _, at)| at.elapsed() < PICK_LASTS);
        // Players often ask twice. The wait counts from the first.
        if picks.len() < 100 && !picks.iter().any(|(p, o, _)| p == picked && o == opened) {
            picks.push((picked.into(), opened.into(), Instant::now()));
        }
        self.wake.notify_one();
    }

    fn save<T: Serialize>(&self, name: &str, what: &T, limit: u64) {
        let line = serde_json::to_string(what).unwrap_or_default();
        if let Err(e) = append(&self.cfg.data_dir, name, &line, limit) {
            static SAID: LazyLock<Mutex<Quiet>> = LazyLock::new(Mutex::default);
            if SAID.lock().unwrap().failed(&e.to_string(), Instant::now()) {
                log::warn!("couldn't save how streams are playing: {e}");
            }
        }
    }

    /// "Viewer 1" and so on. Only a fingerprint of the account is kept.
    fn who(&self, state: &mut State, user: &str) -> String {
        let mark = format!("{:016x}", crate::refresh::hash(("channel-steer viewer", user)));
        let at = state.people.iter().position(|p| *p == mark).unwrap_or_else(|| {
            if state.people.len() >= 200 {
                return state.people.len();
            }
            state.people.push(mark);
            let text = serde_json::to_vec(&state.people).unwrap_or_default();
            let _ = std::fs::write(Path::new(&self.cfg.data_dir).join("people.json"), text);
            state.people.len() - 1
        });
        format!("Viewer {}", at + 1)
    }

    async fn names(&self, app: &App, state: &mut State) -> Arc<Names> {
        if let Some((at, names)) = &state.names
            && at.elapsed() < Duration::from_secs(600)
        {
            return names.clone();
        }
        let names = Arc::new(Names::new(crate::web::known_channels(app).await.unwrap_or_default()));
        state.names = Some((Instant::now(), names.clone()));
        names
    }

    /// One look at what's playing. Says how long to wait for the next.
    pub async fn look(&self, app: &App) -> Result<Duration, String> {
        let mut state = self.state.lock().await;
        let feeds = self.api.feeds().await?;
        let watched: HashSet<String> = feeds.iter().filter(|f| f.viewers > 0).map(|f| f.id.clone()).collect();
        // Sooner while someone watches, so a problem is noted before they leave.
        let every = if watched.is_empty() { EVENTS_EVERY } else { EVENTS_EVERY / 3 };
        if state.events_read.is_none_or(|t| t.elapsed() >= every) {
            self.read_events(&mut state, &watched).await;
        }
        if state.timings_saved.get_or_insert_with(Instant::now).elapsed() >= TIMINGS_EVERY {
            self.save_timings();
            state.timings_saved = Some(Instant::now());
        }
        let server = load(&mut state.cpu);
        if watched.is_empty() && state.open.is_empty() {
            return Ok(NOBODY);
        }
        if feeds.iter().any(|f| !state.logins.contains_key(&f.login_id)) {
            state.logins = self.api.logins().await.unwrap_or_default();
        }
        // Loads the names, which are only for show.
        let _ = self.api.lineup(None).await;
        let players = self.jellyfin.players().await;
        let mut seats = vec![];
        for p in players.as_deref().unwrap_or_default() {
            seats.push(self.follow(app, &mut state, p, &feeds, &server).await);
        }
        if players.is_ok() {
            self.finish(&mut state, false);
        }
        let tidy = |v: Option<f32>| v.map(|v| (f64::from(v) * 100.0).round() / 100.0);
        let login = |f: &Feed| state.logins.get(&f.login_id).cloned().unwrap_or_default();
        let streams: Vec<Value> = feeds
            .iter()
            .filter(|f| f.viewers > 0)
            .map(|f| {
                let name = self.api.name(&f.id).unwrap_or_else(|| f.name.clone());
                json!({"id": f.id, "channel": name, "login": login(f), "state": f.state, "viewers": f.viewers,
                    "speed": tidy(f.speed), "cushion": tidy(f.cushion), "kbps": tidy(f.kbps), "size": f.size, "fps": tidy(f.fps), "up": f.up.round()})
            })
            .collect();
        let sample = json!({"time": stamp(), "streams": streams, "players": seats, "server": server,
            "problem": players.err()});
        self.save(SAMPLES, &sample, SAMPLES_LIMIT);
        {
            let mut recent = self.recent.lock().unwrap();
            recent.push_back(sample);
            while recent.len() > RECENT {
                recent.pop_front();
            }
        }
        let waiting = {
            let mut picks = self.picks.lock().unwrap();
            picks.retain(|(_, _, at)| at.elapsed() < PICK_LASTS);
            let playing = |id: &String| state.open.values().any(|o| o.v.id == *id);
            picks.iter().any(|(_, opened, at)| at.elapsed() < Duration::from_secs(60) && !playing(opened))
        };
        Ok(if waiting { STARTING } else { WATCHING })
    }

    /// Takes in what one player says.
    async fn follow(&self, app: &App, state: &mut State, p: &Player, feeds: &[Feed], server: &Load) -> Value {
        let who = self.who(state, &p.user);
        let changed = state.open.get(&p.session).is_some_and(|o| o.v.channel != p.viewer.channel);
        if changed && let Some(o) = state.open.remove(&p.session) {
            self.close(o, &format!("Changed to {}", p.viewer.channel));
        }
        if !state.open.contains_key(&p.session) {
            let could_be = self.names(app, state).await.find(&p.viewer);
            let mut picks = self.picks.lock().unwrap();
            let at = picks.iter().rposition(|(picked, ..)| could_be.contains(picked));
            let pick = at.map(|i| picks.remove(i));
            drop(picks);
            let id = pick.as_ref().map(|(_, opened, _)| opened.clone()).or_else(|| {
                let open = |id: &&String| feeds.iter().any(|f| f.id == **id);
                could_be.iter().find(open).or(could_be.first()).cloned()
            });
            let id = id.unwrap_or_default();
            let v = Viewing {
                time: stamp(),
                who: who.clone(),
                app: p.app.clone(),
                channel: p.viewer.channel.clone(),
                opened: self.api.name(&id).unwrap_or_default(),
                id,
                wait: pick.map(|(_, _, at)| (at.elapsed().as_secs_f32() * 10.0).round() / 10.0),
                ..Default::default()
            };
            let now = Instant::now();
            state.open.insert(p.session.clone(), Open { v, began: now, seen: now, report: None });
        }
        let logins = state.logins.clone();
        let Some(o) = state.open.get_mut(&p.session) else { return Value::Null };
        o.seen = Instant::now();
        o.v.seconds = o.began.elapsed().as_secs();
        let feed = feeds.iter().find(|f| f.id == o.v.id);
        // A player says where it is every few seconds. If that moved less than the clock did, it
        // wasn't playing the whole time.
        let mut late = 0.0;
        if let Some((at, position)) = o.report
            && p.reported > at
        {
            let (clock, moved) = ((p.reported - at) as f64, p.position - position);
            if !p.paused && moved >= 0.0 && clock <= 60.0 && clock - moved >= 3.0 {
                late = clock - moved;
                o.v.stalled += late.round() as u64;
            }
        }
        if p.reported > 0 {
            o.report = Some((p.reported, p.position));
        }
        o.v.method.clone_from(&p.method);
        o.v.converts_video |= p.converts_video;
        for why in &p.why {
            if !o.v.why.contains(why) {
                o.v.why.push(why.clone());
            }
        }
        o.v.height = p.height.unwrap_or(o.v.height);
        if let Some(cpu) = server.cpu {
            o.v.most_cpu = Some(o.v.most_cpu.map_or(cpu, |m| m.max(cpu)));
        }
        if let Some(f) = feed {
            if let Some(login) = logins.get(&f.login_id) {
                o.v.login.clone_from(login);
            }
            // The first moments are never a fair measure.
            if let Some(speed) = f.speed.filter(|_| f.up > 30.0) {
                o.v.slow += u32::from(speed < 0.95);
                o.v.slowest = Some(o.v.slowest.map_or(speed, |s| s.min(speed)));
            }
            if p.converts_video && o.v.seconds > 30 && p.fps.zip(f.fps).is_some_and(|(made, real)| made < real * 0.9) {
                o.v.behind += 1;
            }
        }
        json!({"who": who, "app": p.app, "channel": p.viewer.channel, "method": p.method, "why": p.why,
            "video": p.video, "audio": p.audio, "converts_video": p.converts_video, "height": p.height,
            "fps": p.fps, "kbps": p.kbps, "hardware": p.hardware, "paused": p.paused,
            "position": p.position.round(), "late": late.round(), "silent": p.viewer.quiet})
    }

    fn close(&self, mut o: Open, end: &str) {
        o.v.end = end.into();
        let v = &o.v;
        // It was only seen for a moment, between two restarts.
        if v.seconds < 5 && end == RESTARTED {
            return;
        }
        if let Some(cause) = v.cause() {
            log::info!(
                "viewing | {} | trouble, probably {cause:?} | {}s, stalled {}s, slow {} times, {} drops",
                v.opened,
                v.seconds,
                v.stalled,
                v.slow,
                v.drops.len()
            );
        }
        self.save(VIEWINGS, v, SMALL_LIMIT);
    }

    /// Ends the ones that aren't there anymore.
    fn finish(&self, state: &mut State, all: bool) {
        let gone: Vec<String> =
            state.open.iter().filter(|(_, o)| all || o.seen.elapsed() > WATCHING * 2).map(|(k, _)| k.clone()).collect();
        for key in gone {
            if let Some(o) = state.open.remove(&key) {
                self.close(o, if all { RESTARTED } else { "Stopped" });
            }
        }
    }

    /// Dispatcharr only keeps its latest 100 events or so, so they're saved here.
    async fn read_events(&self, state: &mut State, watched: &HashSet<String>) {
        state.events_read = Some(Instant::now());
        let Ok(events) = self.api.events(1000).await else { return };
        let newest = events.iter().filter_map(|e| e["id"].as_i64()).max().unwrap_or(0);
        if newest < state.last_event {
            // It started counting over.
            state.last_event = 0;
        }
        for e in events.iter().rev().filter(|e| e["id"].as_i64().is_some_and(|n| n > state.last_event)) {
            let Some(kept) = event(e, watched) else { continue };
            let kind = kept["kind"].as_str().unwrap_or("");
            if is_trouble(kind) {
                let at = e["timestamp"].as_str().and_then(|t| DateTime::parse_from_rfc3339(t).ok());
                let ago = at.map_or(0, |t| (Utc::now() - t.to_utc()).num_seconds().max(0)) as u64;
                for o in state.open.values_mut().filter(|o| kept["id"] == o.v.id.as_str()) {
                    if o.began.elapsed().as_secs() >= ago && o.v.drops.len() < 50 {
                        o.v.drops.push(kind.into());
                    }
                }
            }
            self.save(EVENTS, &kept, SMALL_LIMIT);
        }
        state.last_event = newest;
    }

    fn save_timings(&self) {
        let now = std::mem::take(&mut *TIMED.lock().unwrap());
        if !now.is_empty() {
            self.save(TIMINGS, &json!({"time": stamp(), "asked": now}), SMALL_LIMIT);
        }
    }

    pub async fn run(self: Arc<Self>, app: Arc<App>) {
        if !self.cfg.record_playback {
            return;
        }
        let mut quiet = Quiet::default();
        loop {
            let wait = match self.look(&app).await {
                Ok(wait) => {
                    quiet.worked();
                    wait
                }
                Err(e) => {
                    if quiet.failed(&e, Instant::now()) {
                        log::warn!("couldn't see how streams are playing: {e}");
                    }
                    NOBODY
                }
            };
            tokio::select! { _ = tokio::time::sleep(wait) => {}, _ = self.wake.notified() => {
                // Give the stream a moment to show up.
                tokio::time::sleep(STARTING).await;
            } }
        }
    }

    /// Saves what's still playing, before a restart.
    pub async fn stop(&self) {
        let mut state = self.state.lock().await;
        self.finish(&mut state, true);
        self.save_timings();
    }

    /// The people watching now.
    pub async fn now(&self) -> Vec<Viewing> {
        self.state.lock().await.open.values().map(|o| o.v.clone()).collect()
    }

    /// Someone said something went wrong, so keep everything from around now.
    pub async fn report(&self, app: &App, note: &str) -> Result<(), String> {
        if let Err(e) = self.look(app).await {
            log::warn!("couldn't look at what's playing for the report: {e}");
        }
        {
            // The next look would be up to a minute away.
            let mut state = self.state.lock().await;
            let watched = state.open.values().map(|o| o.v.id.clone()).collect();
            self.read_events(&mut state, &watched).await;
        }
        let since = Utc::now() - chrono::Duration::minutes(20);
        let (server, playback, dispatcharr) = tokio::join!(
            crate::logs::jellyfin(&self.jellyfin, since, 100_000),
            crate::logs::playback(&self.jellyfin, since, 4),
            crate::logs::dispatcharr(&self.api, 60_000),
        );
        let mut events: Vec<Value> = lines(&self.cfg.data_dir, EVENTS);
        events.drain(..events.len().saturating_sub(40));
        let id = Utc::now().format("%Y%m%d-%H%M%S").to_string();
        let mut all = json!({
            "time": stamp(),
            "note": note.chars().take(500).collect::<String>(),
            "playing": self.now().await,
            "samples": self.recent.lock().unwrap().iter().collect::<Vec<_>>(),
            "streams": app.cleaner.rows().into_iter().take(10).collect::<Vec<_>>(),
            "decisions": app.steerer.history().iter().take(10).collect::<Vec<_>>(),
            "events": events,
            "timings": timings(),
            "log": crate::export::latest_log(100),
            "jellyfin_log": server.unwrap_or_else(|e| e),
            "playback_logs": playback.unwrap_or_default().into_iter().map(|(name, text)| json!({"name": name, "text": text})).collect::<Vec<_>>(),
            "dispatcharr_log": dispatcharr.unwrap_or_else(|e| e),
        });
        // The logs are the only parts that could be huge.
        for part in ["playback_logs", "dispatcharr_log", "jellyfin_log", "samples"] {
            if all.to_string().len() > MOST_REPORT_BYTES {
                all[part] = "too big to keep".into();
            }
        }
        let dir = self.reports_dir();
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(&dir)?;
            std::fs::write(dir.join(format!("{id}.json")), all.to_string())?;
            let mut names = self.report_files();
            names.truncate(names.len().saturating_sub(MOST_REPORTS));
            names.iter().try_for_each(|n| std::fs::remove_file(dir.join(n)))
        };
        write().map_err(|e| format!("couldn't save the report: {e}"))?;
        log::info!("someone reported a problem: {}", if note.is_empty() { "no note" } else { note });
        Ok(())
    }

    fn reports_dir(&self) -> PathBuf {
        Path::new(&self.cfg.data_dir).join(REPORTS)
    }

    /// Oldest first.
    fn report_files(&self) -> Vec<String> {
        let files = std::fs::read_dir(self.reports_dir()).into_iter().flatten().flatten();
        let mut names: Vec<String> = files.filter_map(|f| f.file_name().into_string().ok()).collect();
        names.retain(|n| n.ends_with(".json"));
        names.sort();
        names
    }

    /// Every report and its name, newest first.
    pub fn reports(&self) -> Vec<(String, String)> {
        let read = |n: String| Some((n.clone(), std::fs::read_to_string(self.reports_dir().join(n)).ok()?));
        self.report_files().into_iter().rev().filter_map(read).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_stay_under_their_limits() {
        let dir = std::env::temp_dir().join("channel-steer-watch");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.to_str().unwrap();
        for i in 0..5000 {
            append(dir, "x.jsonl", &format!("{{\"n\":{i},\"pad\":\"{}\"}}", "x".repeat(80)), 50_000).unwrap();
        }
        let size = |n: &str| std::fs::metadata(Path::new(dir).join(n)).unwrap().len();
        assert!(size("x.jsonl") <= 50_200 && size("x.jsonl.1") <= 50_200);
        assert_eq!(std::fs::read_dir(dir).unwrap().count(), 2);
        let back: Vec<Value> = lines(dir, "x.jsonl");
        assert!(back.last().unwrap()["n"] == 4999 && back.len() > 500);
        assert!(back.windows(2).all(|w| w[0]["n"].as_i64() < w[1]["n"].as_i64()));
    }

    #[test]
    fn addresses_are_grouped_without_their_ids() {
        assert_eq!(plain("/api/epg/programs/123/"), "/api/epg/programs/*");
        assert_eq!(plain("/proxy/ts/stop/0000000a-0000-4000-8000-000000000001"), "/proxy/ts/stop/*");
        assert_eq!(plain("/System/Logs/Log?name=log_1.log"), "/System/Logs/Log");
    }

    #[test]
    fn the_processor_is_read_between_two_looks() {
        let a = cpu_times("cpu  100 0 100 700 100 0 0 0 50 0\ncpu0 1 1 1 1 1").unwrap();
        let b = cpu_times("cpu  160 0 120 710 110 0 0 0 90 0\n").unwrap();
        assert_eq!((a, b), ([200, 100, 1000], [280, 110, 1100]));
        assert_eq!((a, b).into_pair(0), ((200, 280), 100));
        assert!(cpu_times("nothing").is_none());
    }

    #[test]
    fn events_lose_what_is_private() {
        let e = |kind: &str, details: Value| {
            json!({"id": 5, "event_type": kind, "timestamp": "2027-01-02T01:00:00+00:00", "channel_id": "ABC",
                "channel_name": "Harbor TV", "details": details})
        };
        let private = json!({"user_agent": "Jellyfin/1", "client_ip": "10.0.0.5", "username": "pat", "duration": 12.5,
            "url": "http://tv/live/user/pass/1", "previous_provider_name": "Somebody"});
        let watched = HashSet::from(["abc".to_string()]);
        let got = event(&e("client_disconnect", private.clone()), &watched).unwrap();
        assert_eq!(got["details"], json!({"duration": 12.5}));
        assert!(got["watched"] == true && got["id"] == "abc");
        assert_eq!(event(&e("channel_error", private), &HashSet::new()).unwrap()["watched"], false);
        // The checks open and close channels all day.
        assert!(event(&e("channel_start", json!({})), &watched).is_none());
        assert!(event(&e("client_connect", json!({"user_agent": "channel-steer"})), &watched).is_none());
        assert!(event(&e("login_failed", json!({"username": "pat"})), &watched).is_none());
    }

    #[test]
    fn trouble_has_a_likely_cause() {
        let v = Viewing::default();
        assert_eq!(v.cause(), None);
        assert_eq!(Viewing { stalled: 20, ..v.clone() }.cause(), Some(Cause::Player));
        assert_eq!(Viewing { stalled: 20, behind: 3, ..v.clone() }.cause(), Some(Cause::Server));
        let drops = vec!["channel_reconnect".to_string()];
        assert_eq!(Viewing { stalled: 20, behind: 3, drops, ..v }.cause(), Some(Cause::Provider));
    }
}
