//! Tries every channel with provider streams nobody is using, to learn which ones work, how fast
//! they start, and how good they look. It always leaves some free, and gives them back at once
//! when someone picks a channel. It only keeps results. Nothing is changed because of them.
//!
//! What people are about to need comes first: channels that just let someone down, games, and the
//! program's own decisions.

use crate::config::Config;
use crate::copies::{Finder, Sign, Target};
use crate::dispatcharr::{Dispatcharr, Error, Stream};
use crate::listing::{Listing, norm};
use crate::matcher::{named_uhd, nothing_on};
use crate::order::{REGIONAL, SPORTS, is_empty, section_of};
use crate::pairs::{Pair, Purpose, Standing};
use crate::quiet::Quiet;
use crate::verify::Checker;
use crate::web::App;
use chrono::{DateTime, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::Semaphore;
use tokio::task::AbortHandle;

/// How long to wait for video. Most people have given up by then.
const PATIENCE: Duration = Duration::from_secs(25);
/// How long to watch once it arrives.
const WATCH: Duration = Duration::from_secs(12);
/// The start comes in a burst, so its speed is measured after this.
const BURST: Duration = Duration::from_secs(3);
/// Kept in memory only. At this size the check ends early.
const MOST_BYTES: usize = 40_000_000;
/// Less than this isn't a picture.
const LEAST_BYTES: usize = 100_000;
/// After someone picks a channel, start nothing new until the dust settles.
const SETTLE: Duration = Duration::from_secs(8);
/// Between checks, so a provider login isn't still closing when it's used again.
const REST: Duration = Duration::from_secs(2);
/// How long a pick has to reach Dispatcharr.
const ARRIVE: Duration = Duration::from_secs(5);
const KEEP: usize = 12;
const AGAIN: i64 = 4 * 3600;
const AGAIN_FAILED: i64 = 3600;
/// Games are about to be watched, so what a channel was doing hours ago doesn't help.
const AGAIN_GAME: i64 = 45 * 60;
const AGAIN_GAME_FAILED: i64 = 15 * 60;
/// Check a game's channels this long before it starts.
const BEFORE_GAME: i64 = 90;
/// People get the first channel, and the next ones if they pick the game again.
const PER_GAME: usize = 4;
const COMPARE_AGAIN: i64 = 20 * 60;
/// It has to be a different program before another match counts.
const COMPARE_NEXT: i64 = 2 * 3600;
/// A steered pair is only worth comparing while the program is on.
const DOUBT_LASTS: Duration = Duration::from_secs(40 * 60);
const DOUBT_AGAIN: Duration = Duration::from_secs(240);
const MOST_DOUBTS: usize = 20;
/// A failure this recent says a channel probably still does not work.
const JUST: i64 = 3 * 3600;
/// How long a channel has to keep failing before it is dead, and how many times.
const DEAD_AFTER: i64 = 3 * 24 * 3600;
const DEAD_FAILS: u32 = 12;
/// How long a channel has to be 4K every time, or never, to settle it. Then how long that stays.
const SIZE_AFTER: i64 = 14 * 24 * 3600;
const SIZE_CHECKS: u32 = 20;
const SIZE_AGAIN: i64 = 30 * 24 * 3600;
const RECENT: usize = 40;
const CHECKS: &str = "checks.json";
const SAVE_EVERY: Duration = Duration::from_secs(120);
const GROUPS_LAST: Duration = Duration::from_secs(3600);
const PIXELS: usize = 32 * 18;

/// What one check found.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub at: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub login: String,
    /// Seconds until the first video. None if it never came.
    pub start: Option<f32>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub height: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fps: u32,
    /// Megabits a second.
    #[serde(default)]
    pub rate: f32,
    /// HEVC looks as good with much less video than H.264.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hevc: bool,
    /// Seconds of video received each second. Below 1, it stops to load.
    #[serde(default)]
    pub speed: Option<f32>,
    #[serde(default)]
    pub black: bool,
    #[serde(default)]
    pub still: bool,
    #[serde(default)]
    pub silent: bool,
    /// Whether the guide had a real program on. Only looked up when something seems wrong.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aired: Option<bool>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl Found {
    pub fn works(&self) -> bool {
        self.start.is_some() && self.height > 0 && !self.offline()
    }

    pub fn is_uhd(&self) -> bool {
        self.height + 40 >= 2160
    }

    /// The provider's "this channel is offline" screen: a black picture with no sound, which takes
    /// almost no data. A dark scene in a film has sound, or moves.
    pub fn offline(&self) -> bool {
        self.black && self.silent && (self.still || self.rate < 1.0)
    }

    /// It should have worked. A team's channel with no game today, or no season, didn't fail.
    pub fn failed(&self) -> bool {
        !self.works() && self.aired == Some(true)
    }

    /// Nothing to see, but the guide has nothing on either.
    pub fn off_air(&self) -> bool {
        self.aired == Some(false) && (!self.works() || self.black || self.still)
    }

    /// Everything wrong with it, in words.
    pub fn problems(&self) -> Vec<&'static str> {
        if self.off_air() {
            return vec![];
        }
        if self.start.is_none() {
            return vec!["No video"];
        }
        if self.height == 0 {
            return vec!["Couldn't read the video"];
        }
        if self.offline() {
            return vec!["Offline screen"];
        }
        [
            (self.start.is_some_and(|s| s > 10.0), "Slow to start"),
            (self.speed.is_some_and(|s| s < 0.9), "Too slow to keep up"),
            (self.black && self.still, "Black screen"),
            (self.still && !self.black, "Picture doesn't move"),
            (self.silent, "No sound"),
        ]
        .into_iter()
        .filter_map(|(on, what)| on.then_some(what))
        .collect()
    }
}

/// One channel's results, newest first.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct History {
    pub name: String,
    #[serde(default)]
    pub group: String,
    pub found: VecDeque<Found>,
    /// When it started failing, if it hasn't worked since, and how many times it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failing: Option<i64>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fails: u32,
    /// Whether it has been 4K, for longer than the results are kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<Size>,
}

/// How long a channel has always been 4K, or never, and what that settled.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Size {
    pub uhd: bool,
    pub since: i64,
    pub checks: u32,
    /// What it was settled as, and when.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled: Option<(bool, i64)>,
}

impl Size {
    fn add(&mut self, uhd: bool, at: i64) {
        if self.checks == 0 || self.uhd != uhd {
            (self.uhd, self.since, self.checks) = (uhd, at, 0);
        }
        self.checks = self.checks.saturating_add(1);
        let sure = self.checks >= SIZE_CHECKS && at - self.since >= SIZE_AFTER;
        // Moving costs a channel its favorites, so it doesn't happen often.
        if sure && self.settled.is_none_or(|(was, when)| was != uhd && at - when >= SIZE_AGAIN) {
            self.settled = Some((uhd, at));
        }
    }
}

impl History {
    /// Takes in a result. Ones with nothing on say nothing either way.
    pub fn add(&mut self, found: Found) {
        if found.works() {
            (self.failing, self.fails) = (None, 0);
        } else if found.failed() {
            self.failing.get_or_insert(found.at);
            self.fails += 1;
        }
        if found.works() && found.aired != Some(false) {
            self.size.get_or_insert_default().add(found.is_uhd(), found.at);
        }
        self.found.push_front(found);
        self.found.truncate(KEEP);
    }

    /// How likely it is to let someone down: 0 if it's fine or unknown, 1 if it had problems,
    /// 2 if it just failed, and 3 if it usually does.
    pub fn trouble(&self, now: i64) -> u8 {
        let mut found = self.found.iter().filter(|f| !f.off_air() && (f.works() || f.failed()));
        let worked = found.clone().filter(|f| f.works()).count();
        let failed = found.clone().count() - worked;
        match found.next() {
            _ if worked + failed >= 2 && failed > worked => 3,
            Some(f) if !f.works() && now - f.at < JUST => 2,
            Some(f) if f.works() && !f.problems().is_empty() => 1,
            _ => 0,
        }
    }

    /// It works, but not steadily: it often fails, or often has something wrong with it.
    pub fn is_shaky(&self) -> bool {
        let found = || self.found.iter().filter(|f| !f.off_air() && (f.works() || f.failed()));
        let failed = found().filter(|f| !f.works()).count();
        let latest: Vec<&Found> = found().filter(|f| f.works()).take(4).collect();
        let troubled = latest.iter().filter(|f| !f.problems().is_empty()).count();
        failed >= 2 && failed * 4 > found().count() || troubled > 0 && troubled * 2 >= latest.len()
    }

    /// Whether it's 4K lately. None if the checks don't say.
    pub fn is_uhd(&self) -> Option<bool> {
        let mut latest = self.found.iter().filter(|f| f.works() && f.aired != Some(false)).take(4).peekable();
        latest.peek()?;
        Some(latest.any(Found::is_uhd))
    }

    /// How good it looks, from the checks that worked: its size, whether motion is smooth, and how
    /// much video it sends. Bigger is better. All zeros when nothing is known.
    pub fn picture(&self) -> (u32, bool, i32) {
        let latest: Vec<&Found> = self.found.iter().filter(|f| f.works() && !f.off_air()).take(4).collect();
        let Some(last) = latest.first() else { return (0, false, i32::MIN) };
        // Some 1080p video is really 1072 or 1088 lines.
        let size = [2160, 1440, 1080, 720, 576, 480].into_iter().find(|s| last.height + 40 >= *s).unwrap_or(1);
        // It changes with what's on, so it takes about half again as much to count as better.
        let sent = |f: &&Found| if f.hevc { f.rate * 1.7 } else { f.rate };
        let rate = latest.iter().map(sent).sum::<f32>() / latest.len() as f32;
        (size, last.fps >= 45, (rate.max(0.01).ln() / 1.5f32.ln()).round() as i32)
    }

    /// It has kept failing for days while the guide had something on.
    pub fn is_dead(&self, now: i64) -> bool {
        let current = self.found.front().is_some_and(|f| now - f.at < 24 * 3600);
        current && self.fails >= DEAD_FAILS && self.failing.is_some_and(|t| now - t >= DEAD_AFTER)
    }

    fn due(&self, now: i64, again: (i64, i64)) -> bool {
        let Some(last) = self.found.front() else { return true };
        now - last.at >= if last.works() && !last.off_air() { again.0 } else { again.1 }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Job {
    Try(String),
    Compare { a: String, b: String, steered: bool },
}

impl Job {
    fn ids(&self) -> Vec<String> {
        match self {
            Job::Try(id) => vec![id.clone()],
            Job::Compare { a, b, .. } => vec![a.clone(), b.clone()],
        }
    }
}

/// Why channels are checked, most urgent first.
pub const REASONS: [&str; 8] = [
    "picked again or asked for",
    "let someone down today",
    "steering decisions",
    "games on now or soon",
    "picked by people",
    "possible copies",
    "main channels",
    "everything else",
];

/// How many checks may run, given how many streams there are and how many other people use.
fn allowed(limit: i64, keep: i64, others: usize) -> usize {
    (limit - keep.max(1) - others as i64).max(0) as usize
}

/// Counts bytes of real packets. While a channel loads, Dispatcharr sends empty ones.
#[derive(Default)]
struct Packets {
    offset: usize,
    header: [u8; 3],
    real: usize,
}

impl Packets {
    fn push(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if self.offset < 3 {
                self.header[self.offset] = b;
            }
            self.offset += 1;
            if self.offset == 188 {
                let id = (u16::from(self.header[1]) << 8 | u16::from(self.header[2])) & 0x1FFF;
                self.real += if self.header[0] == 0x47 && id == 0x1FFF { 0 } else { 188 };
                self.offset = 0;
            }
        }
    }
}

struct Sample {
    start: f32,
    data: Vec<u8>,
    /// Bytes after the opening burst, and how many seconds they took.
    steady: (usize, f32),
}

enum Tried {
    Video(Sample),
    Nothing,
    /// No stream was free after all, so it says nothing about the channel.
    Busy,
}

async fn watch(api: &Dispatcharr, id: &str) -> Result<Tried, Error> {
    let begun = Instant::now();
    let mut res = match tokio::time::timeout(PATIENCE, api.open(id)).await {
        Err(_) => return Ok(Tried::Nothing),
        Ok(Err(e)) => return Err(e),
        Ok(Ok(res)) => match res.status().as_u16() {
            200..=299 => res,
            503 => return Ok(Tried::Busy),
            500 | 502 => return Ok(Tried::Nothing),
            code => return Err(format!("Dispatcharr answered a check with error {code}")),
        },
    };
    let (mut packets, mut data) = (Packets::default(), vec![]);
    let mut first: Option<Instant> = None;
    let mut steady: Option<(usize, Instant)> = None;
    loop {
        let until = first.map_or(begun + PATIENCE, |f| f + WATCH);
        let piece = match tokio::time::timeout_at(until.into(), res.chunk()).await {
            Err(_) | Ok(Ok(None) | Err(_)) => break,
            Ok(Ok(Some(piece))) => piece,
        };
        let before = packets.real;
        packets.push(&piece);
        if packets.real == before {
            continue;
        }
        let first = *first.get_or_insert_with(Instant::now);
        data.extend_from_slice(&piece);
        if steady.is_none() && first.elapsed() >= BURST {
            steady = Some((data.len(), Instant::now()));
        }
        if data.len() > MOST_BYTES {
            break;
        }
    }
    let Some(first) = first.filter(|_| data.len() >= LEAST_BYTES) else { return Ok(Tried::Nothing) };
    let steady = steady.map_or((0, 0.0), |(from, at)| (data.len() - from, at.elapsed().as_secs_f32()));
    Ok(Tried::Video(Sample { start: (first - begun).as_secs_f32(), data, steady }))
}

/// Looks at a sample with ffmpeg. Only whole pictures are decoded, which takes little work.
async fn look(sample: Sample) -> Result<Found, Error> {
    let mut child = Command::new("ffmpeg")
        .args(["-hide_banner", "-nostats", "-threads", "1", "-skip_frame", "nokey", "-i", "pipe:0"])
        .args(["-map", "0:v:0?", "-vf", "scale=32:18:flags=area,format=gray", "-fps_mode", "passthrough"])
        .args(["-f", "rawvideo", "pipe:1"])
        .args(["-map", "0:a:0?", "-af", "aresample=48000,aformat=channel_layouts=mono,volumedetect", "-f", "null", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("couldn't run ffmpeg: {e}"))?;
    let mut input = child.stdin.take().ok_or("ffmpeg has no input")?;
    let Sample { start, data, steady } = sample;
    let bytes = data.len();
    let feed = async move {
        // It stops reading early if it can't make sense of the data.
        let _ = input.write_all(&data).await;
    };
    let work = async { tokio::join!(feed, child.wait_with_output()).1 };
    let out = tokio::time::timeout(Duration::from_secs(60), work).await;
    let out = out.map_err(|_| "ffmpeg took too long".to_string())?.map_err(|e| e.to_string())?;
    let mut found = read(&String::from_utf8_lossy(&out.stderr), &out.stdout, bytes, steady);
    found.start = Some((start * 10.0).round() / 10.0);
    Ok(found)
}

/// Makes sense of what ffmpeg said, and of its small gray pictures.
fn read(text: &str, pictures: &[u8], bytes: usize, steady: (usize, f32)) -> Found {
    static VIDEO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"Video: .*?\b\d{2,5}x(\d{2,5})\b").unwrap());
    static FPS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"Video: .*?\b([\d.]+) fps").unwrap());
    static LOUD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"mean_volume: (-?[\d.]+|-inf) dB").unwrap());
    static SAMPLES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"n_samples: (\d+)").unwrap());
    let number = |r: &Regex| r.captures(text).and_then(|c| c[1].parse::<f64>().ok());
    // The sound's length says how much time the sample covers.
    let secs = SAMPLES.captures_iter(text).filter_map(|c| c[1].parse::<f64>().ok()).fold(0.0, f64::max) / 48000.0;
    let frames: Vec<&[u8]> = pictures.as_chunks::<PIXELS>().0.iter().map(|f| f.as_slice()).collect();
    let mean = |f: &[u8]| f.iter().map(|&p| u32::from(p)).sum::<u32>() / PIXELS as u32;
    let moved = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > 3).count();
    let loud = LOUD.captures(text).map(|c| c[1].parse::<f64>().unwrap_or(-99.0));
    let rate = if secs > 2.0 { bytes as f64 * 8.0 / secs / 1e6 } else { 0.0 };
    let speed = (secs > 2.0 && steady.1 > 4.0)
        .then(|| secs * steady.0 as f64 / bytes as f64 / f64::from(steady.1))
        .map(|s| (s * 100.0).round() as f32 / 100.0);
    Found {
        height: number(&VIDEO).filter(|_| !frames.is_empty()).unwrap_or(0.0) as u32,
        fps: number(&FPS).unwrap_or(0.0).round() as u32,
        rate: (rate * 10.0).round() as f32 / 10.0,
        hevc: text.contains("Video: hevc"),
        speed,
        black: !frames.is_empty() && frames.iter().all(|f| mean(f) < 20),
        still: frames.len() >= 3 && frames.iter().all(|f| moved(frames[0], f) < 4),
        silent: loud.is_none_or(|db| db < -70.0),
        ..Default::default()
    }
}

struct Running {
    ids: Vec<String>,
    begun: Instant,
    /// Set once the task is spawned, which is after it's counted.
    handle: Option<AbortHandle>,
    login: String,
}

struct Doubt {
    a: String,
    b: String,
    begun: Instant,
    last: Option<Instant>,
}

#[derive(Default)]
struct State {
    /// By the first channel each one uses.
    running: HashMap<String, Running>,
    /// What people picked lately, newest first.
    recent: VecDeque<String>,
    /// Pairs from steering that may not really match.
    doubts: Vec<Doubt>,
    /// Pairs being compared to find out what the second one is.
    suspects: HashSet<(String, String)>,
    /// Channels to check next, and when someone asked.
    asked: VecDeque<(String, i64)>,
    /// All streams, the ones kept free, and the most that checks may use.
    math: (i64, i64, usize),
    /// How many are due for each reason.
    waiting: [usize; REASONS.len()],
    quiet_until: Option<Instant>,
    /// Channels whose samples are still being looked at. Their streams are closed.
    looking: HashSet<String>,
    /// Channels people just picked, which may not have opened yet.
    coming: Vec<(String, Instant)>,
    /// Streams other people were using at the last look.
    using: usize,
}

pub struct Prober {
    cfg: Arc<Config>,
    api: Arc<Dispatcharr>,
    state: Mutex<State>,
    checker: Arc<Checker>,
    results: Mutex<HashMap<String, History>>,
    wake: tokio::sync::Notify,
    /// Looking at samples takes some work, so one at a time.
    looking: Semaphore,
}

/// What the Checks page says about right now.
pub struct Progress {
    pub running: Vec<String>,
    pub others: usize,
    pub waiting: [usize; REASONS.len()],
    /// All streams, the ones kept free, and the most that checks may use.
    pub math: (i64, i64, usize),
}

impl State {
    fn streams(&self) -> usize {
        self.running.values().map(|r| r.ids.len()).sum()
    }

    fn uses(&self, id: &str) -> bool {
        self.running.values().any(|r| r.ids.iter().any(|i| i == id))
    }

    /// How many picks are still on their way.
    fn coming(&mut self, open: &[Stream]) -> usize {
        self.coming.retain(|(id, at)| at.elapsed() < ARRIVE && !open.iter().any(|s| s.id == *id && !s.unlisted));
        self.coming.iter().filter(|(id, _)| !open.iter().any(|s| s.id == *id)).count()
    }
}

impl Prober {
    pub fn new(cfg: Arc<Config>, api: Arc<Dispatcharr>, checker: Arc<Checker>) -> Self {
        let read = |file: &str| std::fs::read(Self::path(&cfg, file)).ok();
        let results = read(CHECKS).and_then(|b| serde_json::from_slice(&b).ok());
        Self {
            cfg,
            api,
            checker,
            state: Default::default(),
            results: Mutex::new(results.unwrap_or_default()),
            wake: Default::default(),
            looking: Semaphore::new(1),
        }
    }

    fn path(cfg: &Config, file: &str) -> PathBuf {
        PathBuf::from(&cfg.data_dir).join(file)
    }

    /// Someone wasn't happy with a channel, or wants to know about it, so it's checked next.
    pub fn ask(&self, id: &str) {
        let mut state = self.state.lock().unwrap();
        state.asked.retain(|(i, _)| i != id);
        state.asked.push_front((id.to_string(), Utc::now().timestamp()));
        state.asked.truncate(RECENT);
        drop(state);
        self.wake.notify_one();
    }

    /// Channels to leave out because they've kept failing for days.
    pub fn dead(&self) -> HashSet<String> {
        let results = self.results.lock().unwrap();
        let now = Utc::now().timestamp();
        let checked = results.values().filter(|h| !h.found.is_empty()).count();
        // A team's channel, or one for a single game, may only work during games, whatever its guide says.
        let seasonal = |name: &str| matches!(section_of(name).0, SPORTS | REGIONAL) || is_for_a_game(name);
        let dead: HashSet<String> =
            results.iter().filter(|(_, h)| h.is_dead(now) && !seasonal(&h.name)).map(|(id, _)| id.clone()).collect();
        // With this many, it's the provider that's down.
        if dead.len() * 4 > checked { HashSet::new() } else { dead }
    }

    /// Ends every check and saves, so another copy of this can take over.
    pub fn stop(&self) {
        Self::cut(&mut self.state.lock().unwrap(), 0, "");
        if self.cfg.check_channels {
            self.save();
        }
    }

    /// Someone picked `a` and was sent to `b`, so see whether they really show the same thing.
    pub fn doubt(&self, a: &str, b: &str) {
        if self.cfg.check_channels && a != b {
            let mut state = self.state.lock().unwrap();
            state.doubts.retain(|d| (d.a.as_str(), d.b.as_str()) != (a, b));
            state.doubts.push(Doubt { a: a.into(), b: b.into(), begun: Instant::now(), last: None });
            if state.doubts.len() > MOST_DOUBTS {
                state.doubts.remove(0);
            }
        }
    }

    #[doc(hidden)]
    pub fn set(&self, id: &str, history: History) {
        self.results.lock().unwrap().insert(id.into(), history);
    }

    pub fn results(&self) -> HashMap<String, History> {
        self.results.lock().unwrap().clone()
    }

    /// Whether a channel is 4K, by its checks, or by its name if there aren't any.
    pub fn is_uhd(&self, id: &str, name: &str) -> bool {
        let checked = self.results.lock().unwrap().get(id).and_then(History::is_uhd);
        checked.unwrap_or_else(|| named_uhd(name))
    }

    /// Channels that have always been 4K for a while, or never. Ones for a game change too often.
    pub fn sizes(&self) -> crate::order::Sizes {
        let results = self.results.lock().unwrap();
        let settled = |h: &History| h.size.as_ref()?.settled.map(|(uhd, _)| uhd).filter(|_| !is_for_a_game(&h.name));
        results.iter().filter_map(|(id, h)| Some((id.clone(), settled(h)?))).collect()
    }

    pub fn progress(&self) -> Progress {
        let state = self.state.lock().unwrap();
        let name = |id: &String| self.api.name(id).unwrap_or_default();
        let mut running: Vec<String> =
            state.running.values().map(|r| r.ids.iter().map(name).collect::<Vec<_>>().join(" with ")).collect();
        running.sort();
        Progress { running, others: state.using, waiting: state.waiting, math: state.math }
    }

    fn save(&self) {
        let checks = serde_json::to_vec(&*self.results.lock().unwrap());
        let path = Self::path(&self.cfg, CHECKS);
        let part = path.with_extension("part");
        let saved = checks
            .map_err(std::io::Error::other)
            .and_then(|b| std::fs::write(&part, b))
            .and_then(|()| std::fs::rename(&part, &path));
        if let Err(e) = saved {
            log::warn!("couldn't save {CHECKS}: {e}");
        }
        self.checker.pairs.save();
    }

    /// Stops the newest checks until they use no more streams than this. Says how many it freed.
    fn cut(state: &mut State, most: usize, spare: &str) -> usize {
        let mut order: Vec<(Instant, String)> = state
            .running
            .iter()
            .filter(|(_, r)| !r.ids.iter().any(|i| i == spare))
            .map(|(id, r)| (r.begun, id.clone()))
            .collect();
        order.sort();
        let before = state.streams();
        while state.streams() > most {
            let Some((_, id)) = order.pop() else { break };
            if let Some(Running { handle: Some(handle), .. }) = state.running.remove(&id) {
                handle.abort();
            }
        }
        before - state.streams()
    }

    /// Someone picked a channel, so give a stream back now, before the pick goes through.
    pub async fn make_way(&self, id: &str) {
        if !self.cfg.check_channels {
            return;
        }
        {
            let mut state = self.state.lock().unwrap();
            state.quiet_until = Some(Instant::now() + SETTLE);
            state.recent.retain(|r| r != id);
            state.recent.push_front(id.to_string());
            state.recent.truncate(RECENT);
            let most = state.streams().saturating_sub(1);
            // If it's the channel being checked, they can share it until the check ends.
            Self::cut(&mut state, most, id);
        }
        self.wake.notify_one();
        // Usually one is free already. If not, wait for the check to finish closing.
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            let (used, limit) = tokio::join!(self.api.streams(), self.api.stream_limit());
            let (Ok((open, others, ours)), Ok(limit)) = (used, limit) else { break };
            {
                let mut state = self.state.lock().unwrap();
                let taken = others + ours + state.coming(&open);
                // With none of ours left to close, waiting wouldn't help.
                if (taken as i64) < limit || ours == 0 && state.running.is_empty() || open.iter().any(|s| s.id == id) {
                    state.coming.push((id.to_string(), Instant::now()));
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        self.state.lock().unwrap().coming.push((id.to_string(), Instant::now()));
    }

    /// Keeps the number of checks right. Says how many more streams they could use, and the most.
    async fn balance(&self) -> Result<(usize, usize), Error> {
        let limit = self.api.stream_limit().await?;
        let (streams, others, ours) = self.api.streams().await?;
        let mut state = self.state.lock().unwrap();
        // A check that just opened isn't a viewer.
        let opening = streams.iter().filter(|s| s.unlisted && state.uses(&s.id)).count();
        let others = others.saturating_sub(opening) + state.coming(&streams);
        for s in &streams {
            if let Some(r) = state.running.get_mut(&s.id) {
                r.login = self.api.login_name(s.login_id);
            }
        }
        // The video check needs one of its own, but it only works while someone is watching.
        let keep = self.cfg.check_keep_free.max(1) + i64::from(self.cfg.verify && others > 0);
        let most = allowed(limit, keep, others);
        state.math = (limit, keep, most);
        let stopped = Self::cut(&mut state, most, "");
        if stopped > 0 {
            log::debug!("checks: stopped {stopped} to keep a stream free");
        }
        state.using = others;
        if state.quiet_until.is_some_and(|t| t > Instant::now()) {
            return Ok((0, most));
        }
        // One that was stopped may still be closing.
        Ok((most.saturating_sub(state.streams().max(ours + opening)), most))
    }

    /// Channels to check for each reason, most urgent first, with how soon to check them again.
    fn wanted(&self, app: &App, targets: &[Target], finder: &Finder) -> [(Vec<Job>, (i64, i64)); REASONS.len()] {
        let usual = (AGAIN, AGAIN_FAILED);
        let soon = (AGAIN_GAME, AGAIN_GAME_FAILED);
        let one = |id: &str| Job::Try(id.to_string());
        let now = Utc::now();

        let day = now.timestamp() - 24 * 3600;
        let sad: HashSet<(String, String)> = app
            .cleaner
            .rows()
            .into_iter()
            .filter(|r| !r.closed && r.playing.is_none())
            .filter(|r| DateTime::parse_from_rfc3339(&r.time).is_ok_and(|t| t.timestamp() > day))
            // Rows saved before the ID was kept have only the name.
            .map(|r| if r.id.is_empty() { (String::new(), r.channel) } else { (r.id, String::new()) })
            .collect();
        let let_down = |t: &&Target| {
            sad.contains(&(t.id.clone(), String::new())) || sad.contains(&(String::new(), t.name.clone()))
        };
        let sad = targets.iter().filter(let_down).map(|t| one(&t.id)).collect();

        let asked = {
            let results = self.results.lock().unwrap();
            let state = self.state.lock().unwrap();
            let done = |id: &str, at: i64| results.get(id).and_then(|h| h.found.front()).is_some_and(|f| f.at >= at);
            state.asked.iter().filter(|(id, at)| !done(id, *at)).map(|(id, _)| one(id)).collect()
        };

        let steered = {
            let mut state = self.state.lock().unwrap();
            state.doubts.retain(|d| d.begun.elapsed() < DOUBT_LASTS);
            let due = state.doubts.iter().filter(|d| d.last.is_none_or(|t| t.elapsed() >= DOUBT_AGAIN));
            due.map(|d| Job::Compare { a: d.a.clone(), b: d.b.clone(), steered: true }).collect()
        };

        let mut events = if self.cfg.has_events() { app.schedule.events() } else { vec![] };
        events.retain(|e| {
            e.stop + chrono::Duration::hours(1) > now && e.start < now + chrono::Duration::minutes(BEFORE_GAME)
        });
        events.sort_by_key(|e| (e.start > now, e.slot));
        // Every game's first choice comes before any game's second.
        let games = (0..PER_GAME)
            .flat_map(|n| events.iter().filter_map(move |e| e.channels.get(n)))
            .map(|(id, _)| one(id))
            .collect();

        let recent = self.state.lock().unwrap().recent.iter().map(|id| one(id)).collect();

        // Ones that say they're 4K and have a game coming, so it isn't listed in 4K by mistake.
        let claims: HashSet<String> = {
            let results = self.results.lock().unwrap();
            let known = |id: &str| results.get(id).is_some_and(|h| !h.found.is_empty());
            let in_4k = app.schedule.events().into_iter().filter(|e| e.slot >= crate::events::UHD);
            in_4k.flat_map(|e| e.channels).filter(|(id, name)| named_uhd(name) && !known(id)).map(|c| c.0).collect()
        };
        let suspects = app.doubts.suspects();
        self.state.lock().unwrap().suspects = suspects.iter().cloned().collect();
        let mut copies: Vec<Job> = claims.iter().map(|id| one(id)).collect();
        copies.extend(suspects.into_iter().map(|(a, b)| Job::Compare { a, b, steered: false }));
        for group in finder.known().iter() {
            copies.extend(group.iter().map(|m| one(&m.id)));
            // The ones whose names don't settle it.
            let first = app.combined.reference(group);
            for m in group.iter().filter(|m| m.id != first && m.sign == Sign::Look) {
                copies.push(Job::Compare { a: m.id.clone(), b: first.to_string(), steered: false });
            }
        }
        // Then the rest, to catch a channel with the wrong guide.
        for group in finder.known().iter() {
            let first = app.combined.reference(group);
            for m in group.iter().filter(|m| m.id != first && m.sign == Sign::Same) {
                copies.push(Job::Compare { a: m.id.clone(), b: first.to_string(), steered: false });
            }
        }
        let some = |main: bool| targets.iter().filter(|t| t.main == main).map(|t| one(&t.id)).collect();
        [
            (asked, (0, 0)),
            (sad, soon),
            (steered, usual),
            (games, soon),
            (recent, usual),
            (copies, usual),
            (some(true), usual),
            (some(false), usual),
        ]
    }

    fn is_due(&self, job: &Job, again: (i64, i64), now: i64) -> bool {
        match job {
            Job::Try(id) => self.results.lock().unwrap().get(id).is_none_or(|h| h.due(now, again)),
            // These keep their own time, because they only matter while the program is on.
            Job::Compare { steered: true, .. } => true,
            Job::Compare { a, b, .. } => {
                // It needs two channels that work.
                let results = self.results.lock().unwrap();
                let works = |id: &str| results.get(id).and_then(|h| h.found.front()).is_none_or(Found::works);
                works(a)
                    && works(b)
                    && self.checker.pairs.get(a, b).is_none_or(|c| {
                        !c.settled() && now - c.at >= if c.hits > 0 { COMPARE_NEXT } else { COMPARE_AGAIN }
                    })
            }
        }
    }

    /// The next jobs that fit in this many streams.
    fn next(&self, wanted: &[(Vec<Job>, (i64, i64))], room: usize, most: usize) -> Vec<Job> {
        let now = Utc::now().timestamp();
        let mut waiting = [0; REASONS.len()];
        let mut seen: HashSet<String> = HashSet::new();
        let mut due: Vec<&Job> = vec![];
        for (n, (jobs, again)) in wanted.iter().enumerate() {
            let before = due.len();
            for job in jobs {
                if seen.insert(job.ids().join("|")) && self.is_due(job, *again, now) {
                    due.push(job);
                }
            }
            waiting[n] = due.len() - before;
            // Ones that were never checked go first, and then the oldest results.
            let results = self.results.lock().unwrap();
            if !matches!(REASONS[n], "possible copies" | "games on now or soon") {
                due[before..].sort_by_cached_key(|j| {
                    j.ids().iter().filter_map(|id| results.get(id)?.found.front()).map(|f| f.at).max().unwrap_or(0)
                });
            }
        }
        let mut state = self.state.lock().unwrap();
        state.waiting = waiting;
        let comparing = |s: &State| s.running.values().any(|r| r.ids.len() > 1);
        let (mut left, mut out): (usize, Vec<Job>) = (room, vec![]);
        for job in due {
            let ids = job.ids();
            if left == 0 {
                break;
            }
            if ids
                .iter()
                .any(|id| state.uses(id) || state.looking.contains(id) || out.iter().any(|j| j.ids().contains(id)))
            {
                continue;
            }
            if ids.len() > 1 {
                // One comparison at a time, and only if two streams could ever be free.
                if most < 2 || comparing(&state) || out.iter().any(|j| j.ids().len() > 1) {
                    continue;
                }
                if left < 2 {
                    // Hold this stream until another is free, or it would never get a turn.
                    break;
                }
            }
            left -= ids.len();
            out.push(job.clone());
        }
        out
    }

    /// Whether the guide has a real program on. None if Dispatcharr didn't say.
    async fn aired(&self, id: &str) -> Option<bool> {
        let name = self.api.name(id).unwrap_or_default();
        let found = self.api.listings(&[(id.to_string(), name)]).await.ok()?;
        Some(has_program(&found.first()?.1))
    }

    async fn compare(self: Arc<Self>, a: String, b: String, steered: bool) {
        let purpose = if steered { Purpose::Steered } else { Purpose::Copies };
        let names = [&a, &b].map(|id| (id.clone(), self.api.name(id).unwrap_or_default()));
        let items: Vec<Listing> = match self.api.listings(&names).await {
            Ok(found) => found.into_iter().map(|(_, item)| item).collect(),
            Err(_) => vec![Listing::default(); 2],
        };
        // Two channels with nothing on can show the same filler.
        let known = self.checker.standing(&Pair::new((&a, &items[0]), (&b, &items[1])));
        // The guide of a channel in doubt says nothing about what it's showing.
        let in_doubt = self.state.lock().unwrap().suspects.contains(&(a.clone(), b.clone()));
        let on = has_program(&items[0]) && (in_doubt || has_program(&items[1]));
        let matched = if !on || steered && known != Standing::Unknown {
            None
        } else {
            match self.checker.compare_live(&a, &b, "checks").await {
                Ok(score) => Some(score.is_match()),
                Err(e) => {
                    log::debug!("checks: couldn't compare two channels: {e}");
                    None
                }
            }
        };
        self.state.lock().unwrap().running.remove(&a);
        self.checker.pairs.note((&a, &items[0]), (&b, &items[1]), matched, purpose, Utc::now().timestamp());
        if !steered {
            return;
        }
        // Once it matches, or it's clear that it doesn't, there's nothing left to doubt.
        let settled = matched == Some(true)
            || self.checker.standing(&Pair::new((&a, &items[0]), (&b, &items[1]))) != Standing::Unknown;
        self.state.lock().unwrap().doubts.retain_mut(|d| {
            if (&d.a, &d.b) != (&a, &b) {
                return true;
            }
            d.last = Some(Instant::now());
            !settled
        });
    }

    async fn check(self: Arc<Self>, id: String) {
        let tried = watch(&self.api, &id).await;
        // The stream is closed by now, so someone else can have it.
        let login = {
            let mut state = self.state.lock().unwrap();
            state.looking.insert(id.clone());
            state.running.remove(&id).map(|r| r.login).unwrap_or_default()
        };
        let found = match tried {
            Ok(Tried::Video(sample)) => {
                let _one = self.looking.acquire().await;
                look(sample).await
            }
            Ok(Tried::Nothing) => Ok(Found::default()),
            Ok(Tried::Busy) => {
                self.state.lock().unwrap().looking.remove(&id);
                return;
            }
            Err(e) => Err(e),
        };
        match found {
            Ok(found) => {
                let name = self.api.name(&id).unwrap_or_default();
                // One that says it's 4K may only be while something's on.
                let short = named_uhd(&name) && !found.is_uhd();
                let bad = !found.works() || found.black || found.still || found.silent || short;
                let aired = if bad { self.aired(&id).await } else { None };
                let found = Found { at: Utc::now().timestamp(), login, aired, ..found };
                let mut results = self.results.lock().unwrap();
                let h = results.entry(id.clone()).or_default();
                log::debug!("checks: {}: {:?}", h.name, found);
                h.add(found);
            }
            Err(e) => log::warn!("checks: {e}"),
        }
        self.state.lock().unwrap().looking.remove(&id);
    }

    /// Keeps names and groups current, and forgets channels that are gone.
    fn learn(&self, targets: &[Target], lineup: &[(String, String)], groups: &HashMap<String, String>) {
        let here: HashSet<&String> = lineup.iter().map(|(id, _)| id).collect();
        let mut results = self.results.lock().unwrap();
        results.retain(|id, _| here.contains(id));
        for t in targets {
            results.entry(t.id.clone()).or_default();
        }
        // An event channel can use one that's hidden from the guide.
        for (id, name) in lineup {
            if let Some(h) = results.get_mut(id) {
                if named_uhd(&h.name) != named_uhd(name) {
                    h.size = None;
                }
                h.name.clone_from(name);
                h.group = groups.get(id).cloned().unwrap_or_default();
            }
        }
    }

    pub async fn run(self: Arc<Self>, app: Arc<App>) {
        if !self.cfg.check_channels {
            return;
        }
        let mut quiet = Quiet::default();
        let mut targets: Vec<Target> = vec![];
        let mut loaded: Option<Instant> = None;
        let mut saved = Instant::now();
        loop {
            let work = async {
                if loaded.is_none_or(|t| t.elapsed() > GROUPS_LAST) {
                    targets = crate::web::worth_checking(&app).await?;
                    // Only for the page, so it isn't worth stopping for.
                    let groups = self.api.groups().await.unwrap_or_default();
                    self.api.load_logins().await;
                    self.learn(&targets, &self.api.lineup(None).await?, &groups);
                    loaded = Some(Instant::now());
                }
                let (room, most) = self.balance().await?;
                if room == 0 {
                    return Ok(());
                }
                for job in self.next(&self.wanted(&app, &targets, &app.finder), room, most) {
                    let key = job.ids()[0].clone();
                    let running = Running { ids: job.ids(), begun: Instant::now(), handle: None, login: String::new() };
                    self.state.lock().unwrap().running.insert(key.clone(), running);
                    let task = match job {
                        Job::Try(id) => tokio::spawn(self.clone().check(id)),
                        Job::Compare { a, b, steered } => tokio::spawn(self.clone().compare(a, b, steered)),
                    };
                    if let Some(r) = self.state.lock().unwrap().running.get_mut(&key) {
                        r.handle = Some(task.abort_handle());
                    }
                }
                Ok::<_, Error>(())
            };
            match work.await {
                Err(e) => {
                    // Without knowing who else is on, the safe number is none.
                    Self::cut(&mut self.state.lock().unwrap(), 0, "");
                    if quiet.failed(&e, Instant::now()) {
                        log::warn!("couldn't check channels: {e}");
                    }
                }
                Ok(()) if quiet.worked() => log::info!("checking channels works again"),
                Ok(()) => {}
            }
            if saved.elapsed() > SAVE_EVERY {
                self.save();
                saved = Instant::now();
            }
            tokio::select! { _ = tokio::time::sleep(REST) => {}, _ = self.wake.notified() => {} }
        }
    }
}

/// True for a channel named after a game, like "Hawks @ Bears" or "Vikings vs. Lions".
pub fn is_for_a_game(name: &str) -> bool {
    static GAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\S\s+(?:@|vs?\.?|at)\s+\S").unwrap());
    GAME.is_match(name)
}

/// True for a real program, not a gap, "No game today", or the channel's own name all day.
fn has_program(item: &Listing) -> bool {
    let title = norm(&item.title);
    !title.is_empty()
        && item.start.is_some()
        && title != norm(&item.channel)
        && !nothing_on(item)
        // "Hawks vs. Bears (2027-01-19 19:00)" is listed for weeks before it's on.
        && !item.titled_for_another_day()
        && !is_empty(&item.title)
        && item.minutes().is_none_or(|m| m <= 8 * 60)
}

/// One line of a summary table.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tally {
    pub name: String,
    pub channels: usize,
    pub checks: usize,
    pub worked: usize,
    /// The middle start time, in seconds.
    pub start: Option<f32>,
    pub hd: usize,
    pub troubled: usize,
}

fn tally<'a>(name: &str, found: impl Iterator<Item = &'a Found>, channels: usize) -> Tally {
    let found: Vec<&Found> = found.filter(|f| !f.off_air()).collect();
    let mut starts: Vec<f32> = found.iter().filter_map(|f| f.start).collect();
    starts.sort_by(f32::total_cmp);
    Tally {
        name: name.into(),
        channels,
        checks: found.len(),
        worked: found.iter().filter(|f| f.works()).count(),
        start: starts.get(starts.len() / 2).copied(),
        hd: found.iter().filter(|f| f.height >= 720).count(),
        troubled: found.iter().filter(|f| f.works() && !f.problems().is_empty()).count(),
    }
}

/// The results by group, and by provider login.
pub fn tallies(results: &HashMap<String, History>) -> (Vec<Tally>, Vec<Tally>) {
    let mut groups: HashMap<&str, Vec<&History>> = HashMap::new();
    let mut logins: HashMap<&str, Vec<&Found>> = HashMap::new();
    for h in results.values().filter(|h| !h.found.is_empty()) {
        groups.entry(&h.group).or_default().push(h);
        for f in &h.found {
            logins.entry(&f.login).or_default().push(f);
        }
    }
    let mut by_group: Vec<Tally> =
        groups.into_iter().map(|(g, hs)| tally(g, hs.iter().flat_map(|h| &h.found), hs.len())).collect();
    by_group.sort_by(|a, b| b.channels.cmp(&a.channels).then_with(|| a.name.cmp(&b.name)));
    let mut by_login: Vec<Tally> = logins.into_iter().map(|(l, fs)| tally(l, fs.into_iter(), 0)).collect();
    by_login.sort_by(|a, b| a.name.cmp(&b.name));
    (by_group, by_login)
}

pub fn when(at: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(at, 0).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_stream_is_always_left() {
        assert_eq!(allowed(4, 1, 0), 3);
        assert_eq!(allowed(4, 1, 2), 1);
        assert_eq!(allowed(4, 1, 3), 0);
        assert_eq!(allowed(4, 1, 5), 0);
        assert_eq!(allowed(4, 0, 0), 3);
        assert_eq!(allowed(1, 1, 0), 0);
    }

    #[test]
    fn filler_is_not_video() {
        let packet = |id: u16| {
            let mut p = [0u8; 188];
            (p[0], p[1], p[2]) = (0x47, (id >> 8) as u8, id as u8);
            p
        };
        let mut p = Packets::default();
        // It arrives in pieces that don't line up with the packets.
        let filler = [packet(0x1FFF), packet(0x1FFF)].concat();
        p.push(&filler[..100]);
        p.push(&filler[100..]);
        assert_eq!(p.real, 0);
        p.push(&packet(256));
        assert_eq!(p.real, 188);
    }

    #[tokio::test]
    async fn looks_at_real_video() {
        let make = |video: &str, audio: &str| {
            let out = std::process::Command::new("ffmpeg")
                .args(["-v", "error", "-f", "lavfi", "-i", video, "-f", "lavfi", "-i", audio, "-t", "8"])
                .args(["-c:v", "mpeg2video", "-g", "30", "-b:v", "3M", "-c:a", "mp2", "-f", "mpegts", "-"])
                .output();
            out.expect("ffmpeg").stdout
        };
        let check = async |video: &str, audio: &str| {
            let data = make(video, audio);
            let half = data.len() / 2;
            look(Sample { start: 2.04, data, steady: (half, 8.0) }).await.unwrap()
        };
        let good = check("testsrc=size=1280x720:rate=30", "sine=frequency=440").await;
        assert_eq!((good.start, good.height, good.fps), (Some(2.0), 720, 30));
        assert!(good.rate > 0.5 && !good.black && !good.still && !good.silent, "{good:?}");
        // Four of its eight seconds took eight seconds to arrive.
        assert!(good.speed.is_some_and(|s| (0.45..0.55).contains(&s)), "{good:?}");
        assert_eq!(good.problems(), ["Too slow to keep up"]);
        let black = check("color=black:size=640x360:rate=30", "anullsrc").await;
        assert!(black.black && black.silent, "{black:?}");
        let card = check("smptebars=size=640x360:rate=30", "sine=frequency=440").await;
        assert!(card.still && !card.black, "{card:?}");
        let junk = look(Sample { start: 1.0, data: vec![7; 200_000], steady: (0, 0.0) }).await.unwrap();
        assert_eq!(junk.problems(), ["Couldn't read the video"]);
    }

    #[test]
    fn newest_checks_stop_first() {
        let begun = Instant::now();
        let mut state = State::default();
        for (i, id) in ["a", "b", "c"].iter().enumerate() {
            let begun = begun + Duration::from_secs(i as u64);
            state.running.insert(
                id.to_string(),
                Running { ids: vec![id.to_string()], begun, handle: None, login: String::new() },
            );
        }
        assert_eq!(Prober::cut(&mut state, 2, "c"), 1);
        assert!(state.running.contains_key("c") && !state.running.contains_key("b"));
        assert_eq!(Prober::cut(&mut state, 0, ""), 2);
        // A comparison needs both of its streams, so losing one ends it.
        let ids = vec!["d".to_string(), "e".to_string()];
        state.running.insert("d".into(), Running { ids, begun, handle: None, login: String::new() });
        assert_eq!((state.streams(), Prober::cut(&mut state, 1, "")), (2, 2));
    }

    #[test]
    fn failures_are_tried_again_sooner() {
        let h = |at, start| History {
            found: [Found { at, start, height: 720, ..Default::default() }].into(),
            ..Default::default()
        };
        let (usual, game) = ((AGAIN, AGAIN_FAILED), (AGAIN_GAME, AGAIN_GAME_FAILED));
        assert!(History::default().due(0, usual));
        assert!(!h(0, Some(1.0)).due(3700, usual) && h(0, None).due(3700, usual));
        assert!(h(0, Some(1.0)).due(AGAIN, usual) && h(0, Some(1.0)).due(3700, game));
    }

    #[test]
    fn groups_are_compared() {
        let h = |group: &str, starts: &[Option<f32>]| History {
            group: group.into(),
            found: starts
                .iter()
                .map(|s| Found { start: *s, height: 1080, login: "One".into(), ..Default::default() })
                .collect(),
            ..Default::default()
        };
        let results = HashMap::from([
            ("a".to_string(), h("Best", &[Some(2.0), Some(3.0)])),
            ("b".to_string(), h("Rest", &[None, Some(12.0)])),
            ("c".to_string(), h("Best", &[Some(1.0)])),
            ("d".to_string(), h("Rest", &[])),
        ]);
        let (groups, logins) = tallies(&results);
        assert_eq!(
            (groups[0].name.as_str(), groups[0].channels, groups[0].checks, groups[0].worked),
            ("Best", 2, 3, 3)
        );
        assert_eq!((groups[0].start, groups[1].worked, groups[1].troubled), (Some(2.0), 1, 1));
        assert_eq!((logins.len(), logins[0].checks, logins[0].worked), (1, 5, 4));
    }

    #[test]
    fn urgent_checks_come_first() {
        let cfg = Config::from_lookup(|n| match n {
            "DISPATCHARR_URL" => Some("http://tv".into()),
            "DATA_DIR" => Some("/nonexistent".into()),
            _ => None,
        });
        let cfg = Arc::new(cfg.unwrap());
        let api = Arc::new(Dispatcharr::new(cfg.clone()));
        let pairs = Arc::new(crate::pairs::Pairs::load(&cfg));
        let p = Prober::new(cfg.clone(), api.clone(), Arc::new(Checker::new(cfg, api, pairs)));
        let one = |id: &str| Job::Try(id.into());
        let two = |a: &str, b: &str| Job::Compare { a: a.into(), b: b.into(), steered: false };
        let (usual, soon) = ((AGAIN, AGAIN_FAILED), (AGAIN_GAME, AGAIN_GAME_FAILED));
        let wanted = [
            (vec![], (0, 0)),
            (vec![], soon),
            (vec![], usual),
            (vec![one("game")], soon),
            (vec![], usual),
            (vec![two("a", "b")], usual),
            (vec![], usual),
            (vec![one("game"), one("old"), one("new")], usual),
        ];
        let now = Utc::now().timestamp();
        let good = |at| History {
            found: [Found { at, start: Some(1.0), height: 720, ..Default::default() }].into(),
            ..Default::default()
        };
        p.results.lock().unwrap().insert("old".into(), good(now - AGAIN - 10));
        assert_eq!(p.next(&wanted, 3, 3), [one("game"), two("a", "b")]);
        assert_eq!(p.state.lock().unwrap().waiting, [0, 0, 0, 1, 0, 1, 0, 2]);
        // An hour later the game's channel is due again, but others aren't.
        p.results.lock().unwrap().insert("game".into(), good(now - 3600));
        assert_eq!(p.next(&wanted, 1, 3), [one("game")]);
        p.results.lock().unwrap().insert("game".into(), good(now));
        // One stream isn't enough to compare, so it's held until there are two.
        assert!(p.next(&wanted, 1, 3).is_empty());
        // With only one to use at all, comparing never blocks the rest.
        assert_eq!(p.next(&wanted, 1, 1), [one("new")]);
        // Once settled, it isn't compared again.
        for id in [1, 2] {
            let item = Listing { title: format!("Show {id}"), ..Default::default() };
            p.checker.pairs.note(("b", &item), ("a", &item), Some(true), Purpose::Copies, 0);
        }
        assert_eq!(p.next(&wanted, 3, 3), [one("new"), one("old")]);
    }

    #[test]
    fn nothing_on_is_not_a_failure() {
        let item = |channel: &str, title: &str, hours: i64| {
            let start = Utc::now();
            let p = serde_json::json!({"id": 1, "title": title, "start_time": start.to_rfc3339(),
                "end_time": (start + chrono::Duration::hours(hours)).to_rfc3339()});
            Listing::new(channel, &p)
        };
        assert!(has_program(&item("Harbor Hawks TV", "Hawks at Bears", 3)));
        assert!(!has_program(&item("Harbor Hawks TV", "No Game Today", 3)));
        assert!(!has_program(&item("Harbor Hawks TV", "Harbor Hawks TV", 3)));
        assert!(!has_program(&item("Harbor Hawks TV", "Hawks Hockey", 24)));
        assert!(!has_program(&Listing::new("Harbor Hawks TV", &serde_json::Value::Null)));
        let dark = |aired| Found { aired, ..Default::default() };
        assert!(dark(Some(true)).failed() && !dark(Some(false)).failed() && !dark(None).failed());
        assert!(dark(Some(false)).problems().is_empty());
        let card = Found { start: Some(1.0), height: 720, still: true, aired: Some(false), ..Default::default() };
        assert!(card.off_air() && card.problems().is_empty());
        // They don't count against a group or a login either.
        let h = History { found: [dark(Some(false)), dark(Some(true))].into(), ..Default::default() };
        assert_eq!(tallies(&HashMap::from([("a".to_string(), h)])).0[0].checks, 1);
    }

    #[test]
    fn only_days_of_failures_make_a_channel_dead() {
        let day = 24 * 3600;
        let fail = |at| Found { at, aired: Some(true), ..Default::default() };
        let work = |at| Found { at, start: Some(1.0), height: 720, ..Default::default() };
        let mut h = History::default();
        h.add(work(0));
        for hour in 1..=71 {
            h.add(fail(hour * 3600));
        }
        assert!(!h.is_dead(71 * 3600) && h.trouble(71 * 3600) == 3);
        // An off day doesn't count for or against it.
        h.add(Found { at: 72 * 3600, aired: Some(false), ..Default::default() });
        h.add(fail(73 * 3600));
        assert!(h.is_dead(73 * 3600));
        // Old news isn't enough, and working once clears it.
        assert!(!h.is_dead(73 * 3600 + day));
        h.add(work(74 * 3600));
        assert!(!h.is_dead(74 * 3600) && h.fails == 0);
        // One failure matters for a few hours, and only if something was on.
        let mut h = History::default();
        h.add(work(0));
        h.add(work(10));
        h.add(fail(20));
        assert_eq!((h.trouble(30), h.trouble(20 + JUST)), (2, 0));
        let slow = Found { start: Some(15.0), ..work(40) };
        h.add(slow);
        assert_eq!(h.trouble(50), 1);
        assert_eq!(History::default().trouble(0), 0);
    }

    #[test]
    fn an_offline_screen_is_not_a_picture() {
        let f = |black, still, silent, rate| Found {
            start: Some(2.8),
            height: 1080,
            aired: Some(true),
            black,
            still,
            silent,
            rate,
            ..Default::default()
        };
        let screen = f(true, true, true, 0.3);
        assert!(!screen.works() && screen.failed() && screen.problems() == ["Offline screen"]);
        assert!(!f(true, false, true, 0.3).works());
        // Waiting for a game isn't failing.
        assert!(Found { aired: Some(false), ..screen }.off_air());
        // A dark scene has sound, or moves.
        for dark in [f(true, false, false, 4.2), f(true, false, true, 5.4), f(true, false, false, 0.5)] {
            assert!(dark.works() && !dark.problems().contains(&"Black screen"), "{dark:?}");
        }
        assert!(["Hawks @ Bears", "Vikings vs. Lions (Backup)", "Lakers at Kings"].iter().all(|n| is_for_a_game(n)));
        assert!(!["Nickelodeon", "HGTV", "Court TV", "V", "A&E"].iter().any(|n| is_for_a_game(n)));
    }

    #[test]
    fn being_4k_takes_a_while_to_settle() {
        const DAY: i64 = 24 * 3600;
        let found = |at: i64, height| Found { at, start: Some(1.0), height, ..Default::default() };
        let settled = |h: &History| h.size.as_ref().and_then(|s| s.settled).map(|(uhd, _)| uhd);
        let mut h = History::default();
        // Twenty checks in a day say little, and so does one a day.
        (0..25).for_each(|i| h.add(found(i * 600, 2160)));
        assert_eq!(settled(&h), None);
        h.add(Found { aired: Some(false), ..found(13 * DAY, 1080) });
        h.add(Found { at: 13 * DAY, aired: Some(true), ..Default::default() });
        h.add(found(14 * DAY, 2160));
        assert_eq!(settled(&h), Some(true));
        // Sometimes isn't never, so it stays.
        h.add(found(15 * DAY, 1080));
        h.add(found(16 * DAY, 2160));
        (17..31).for_each(|d| (0..2).for_each(|i| h.add(found(d * DAY + i, 1080))));
        assert_eq!(settled(&h), Some(true));
        // Two weeks of ordinary video, but it only changes once a month.
        (31..44).for_each(|d| h.add(found(d * DAY, 1080)));
        assert_eq!(settled(&h), Some(true));
        h.add(found(44 * DAY, 1080));
        assert_eq!(settled(&h), Some(false));
        assert!(serde_json::to_string(&h.size).unwrap().len() < 120);
    }
}
