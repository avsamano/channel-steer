//! Tries every channel with provider streams nobody is using, to learn which ones work, how fast
//! they start, and how good they look. It always leaves some free, and gives them back at once
//! when someone picks a channel. It only keeps results. Nothing is changed because of them.

use crate::config::Config;
use crate::dispatcharr::{Dispatcharr, Error, Stream};
use crate::quiet::Quiet;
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
    /// Seconds of video received each second. Below 1, it stops to load.
    #[serde(default)]
    pub speed: Option<f32>,
    #[serde(default)]
    pub black: bool,
    #[serde(default)]
    pub still: bool,
    #[serde(default)]
    pub silent: bool,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl Found {
    pub fn works(&self) -> bool {
        self.start.is_some() && self.height > 0
    }

    /// Everything wrong with it, in words.
    pub fn problems(&self) -> Vec<&'static str> {
        if self.start.is_none() {
            return vec!["No video"];
        }
        if self.height == 0 {
            return vec!["Couldn't read the video"];
        }
        [
            (self.start.is_some_and(|s| s > 10.0), "Slow to start"),
            (self.speed.is_some_and(|s| s < 0.9), "Too slow to keep up"),
            (self.black, "Black screen"),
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
}

impl History {
    fn due(&self, now: i64) -> bool {
        let Some(last) = self.found.front() else { return true };
        now - last.at >= if last.works() { AGAIN } else { AGAIN_FAILED }
    }
}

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
        speed,
        black: !frames.is_empty() && frames.iter().all(|f| mean(f) < 20),
        still: frames.len() >= 3 && frames.iter().all(|f| moved(frames[0], f) < 4),
        silent: loud.is_none_or(|db| db < -70.0),
        ..Default::default()
    }
}

struct Running {
    begun: Instant,
    /// Set once the task is spawned, which is after it's counted.
    handle: Option<AbortHandle>,
    login: String,
}

#[derive(Default)]
struct State {
    running: HashMap<String, Running>,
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
    results: Mutex<HashMap<String, History>>,
    wake: tokio::sync::Notify,
    /// Looking at samples takes some work, so one at a time.
    looking: Semaphore,
}

/// What the Checks page says about right now.
pub struct Progress {
    pub running: Vec<String>,
    pub others: usize,
}

impl State {
    /// How many picks are still on their way.
    fn coming(&mut self, open: &[Stream]) -> usize {
        self.coming.retain(|(id, at)| at.elapsed() < ARRIVE && !open.iter().any(|s| s.id == *id && !s.unlisted));
        self.coming.iter().filter(|(id, _)| !open.iter().any(|s| s.id == *id)).count()
    }
}

impl Prober {
    pub fn new(cfg: Arc<Config>, api: Arc<Dispatcharr>) -> Self {
        let results = std::fs::read(Self::path(&cfg)).ok().and_then(|b| serde_json::from_slice(&b).ok());
        Self {
            cfg,
            api,
            state: Default::default(),
            results: Mutex::new(results.unwrap_or_default()),
            wake: Default::default(),
            looking: Semaphore::new(1),
        }
    }

    fn path(cfg: &Config) -> PathBuf {
        PathBuf::from(&cfg.data_dir).join("checks.json")
    }

    pub fn results(&self) -> HashMap<String, History> {
        self.results.lock().unwrap().clone()
    }

    pub fn progress(&self) -> Progress {
        let state = self.state.lock().unwrap();
        let mut running: Vec<String> = state.running.keys().filter_map(|id| self.api.name(id)).collect();
        running.sort();
        Progress { running, others: state.using }
    }

    fn save(&self) {
        let path = Self::path(&self.cfg);
        let part = path.with_extension("part");
        let saved = serde_json::to_vec(&*self.results.lock().unwrap())
            .map_err(std::io::Error::other)
            .and_then(|b| std::fs::write(&part, b))
            .and_then(|()| std::fs::rename(&part, &path));
        if let Err(e) = saved {
            log::warn!("couldn't save the channel checks: {e}");
        }
    }

    /// Stops the newest checks until this many are left. Says how many it stopped.
    fn cut(state: &mut State, most: usize, spare: &str) -> usize {
        let mut order: Vec<(Instant, String)> =
            state.running.iter().filter(|(id, _)| *id != spare).map(|(id, r)| (r.begun, id.clone())).collect();
        order.sort();
        let extra = state.running.len().saturating_sub(most).min(order.len());
        for (_, id) in order.iter().rev().take(extra) {
            if let Some(Running { handle: Some(handle), .. }) = state.running.remove(id) {
                handle.abort();
            }
        }
        extra
    }

    /// Someone picked a channel, so give a stream back now, before the pick goes through.
    pub async fn make_way(&self, id: &str) {
        if !self.cfg.check_channels {
            return;
        }
        {
            let mut state = self.state.lock().unwrap();
            state.quiet_until = Some(Instant::now() + SETTLE);
            let most = state.running.len().saturating_sub(1);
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

    /// Keeps the number of checks right. Says how many more could start.
    async fn balance(&self) -> Result<usize, Error> {
        let limit = self.api.stream_limit().await?;
        // The video check needs one of its own when it's on.
        let keep = self.cfg.check_keep_free.max(1) + i64::from(self.cfg.verify);
        let (streams, others, ours) = self.api.streams().await?;
        let mut state = self.state.lock().unwrap();
        // A check that just opened isn't a viewer.
        let opening = streams.iter().filter(|s| s.unlisted && state.running.contains_key(&s.id)).count();
        let others = others.saturating_sub(opening) + state.coming(&streams);
        for s in &streams {
            if let Some(r) = state.running.get_mut(&s.id) {
                r.login = self.api.login_name(s.login_id);
            }
        }
        let most = allowed(limit, keep, others);
        let stopped = Self::cut(&mut state, most, "");
        if stopped > 0 {
            log::debug!("checks: stopped {stopped} to keep a stream free");
        }
        state.using = others;
        if state.quiet_until.is_some_and(|t| t > Instant::now()) {
            return Ok(0);
        }
        // One that was stopped may still be closing.
        Ok(most.saturating_sub(state.running.len().max(ours + opening)))
    }

    /// The channels worth checking next: new ones first, then failures, then the oldest results.
    fn next(&self, channels: &[(String, String)], groups: &HashMap<String, String>, n: usize) -> Vec<String> {
        let now = Utc::now().timestamp();
        let state = self.state.lock().unwrap();
        let mut results = self.results.lock().unwrap();
        let mut due: Vec<(bool, i64, usize, &String)> = vec![];
        for (i, (id, name)) in channels.iter().enumerate() {
            let h = results.entry(id.clone()).or_default();
            h.name.clone_from(name);
            if let Some(group) = groups.get(id) {
                h.group.clone_from(group);
            }
            if !state.running.contains_key(id) && !state.looking.contains(id) && h.due(now) {
                due.push((!h.found.is_empty(), h.found.front().map_or(0, |f| f.at), i, id));
            }
        }
        due.sort();
        due.into_iter().take(n).map(|(_, _, _, id)| id.clone()).collect()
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
                let found = Found { at: Utc::now().timestamp(), login, ..found };
                let mut results = self.results.lock().unwrap();
                let h = results.entry(id.clone()).or_default();
                log::debug!("checks: {}: {:?}", h.name, found);
                h.found.push_front(found);
                h.found.truncate(KEEP);
            }
            Err(e) => log::warn!("checks: {e}"),
        }
        self.state.lock().unwrap().looking.remove(&id);
    }

    pub async fn run(self: Arc<Self>, app: Arc<App>) {
        if !self.cfg.check_channels {
            return;
        }
        let mut quiet = Quiet::default();
        let (mut channels, mut groups): (Vec<(String, String)>, HashMap<String, String>) = Default::default();
        let mut loaded: Option<Instant> = None;
        let mut saved = Instant::now();
        loop {
            let work = async {
                if loaded.is_none_or(|t| t.elapsed() > GROUPS_LAST) {
                    channels = crate::web::worth_checking(&app).await?;
                    // Only for the page, so it isn't worth stopping for.
                    groups = self.api.groups().await.unwrap_or_default();
                    let _ = self.api.lineup(None).await;
                    self.api.load_logins().await;
                    let ids: HashSet<&String> = channels.iter().map(|(id, _)| id).collect();
                    self.results.lock().unwrap().retain(|id, _| ids.contains(id));
                    loaded = Some(Instant::now());
                }
                let room = self.balance().await?;
                for id in self.next(&channels, &groups, room) {
                    let running = Running { begun: Instant::now(), handle: None, login: String::new() };
                    self.state.lock().unwrap().running.insert(id.clone(), running);
                    let task = tokio::spawn(self.clone().check(id.clone()));
                    if let Some(r) = self.state.lock().unwrap().running.get_mut(&id) {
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
    let found: Vec<&Found> = found.collect();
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
            state.running.insert(id.to_string(), Running { begun, handle: None, login: String::new() });
        }
        assert_eq!(Prober::cut(&mut state, 2, "c"), 1);
        assert!(state.running.contains_key("c") && !state.running.contains_key("b"));
        assert_eq!(Prober::cut(&mut state, 0, ""), 2);
    }

    #[test]
    fn failures_are_tried_again_sooner() {
        let h = |at, start| History {
            found: [Found { at, start, height: 720, ..Default::default() }].into(),
            ..Default::default()
        };
        assert!(History::default().due(0));
        assert!(!h(0, Some(1.0)).due(3700) && h(0, None).due(3700));
        assert!(h(0, Some(1.0)).due(AGAIN));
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
}
