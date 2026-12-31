//! Confirms "likely" matches by comparing the channels' picture and sound.
//!
//! This opens the second channel for under a minute, which uses a provider stream,
//! so it's off by default, only runs when enough streams are free, and stops the
//! moment someone opens a channel.

use crate::config::Config;
use crate::dispatcharr::{Dispatcharr, Error, USER_AGENT};
use crate::fingerprint::{self, AUDIO_RATE, HEIGHT, Recording, Score, VIDEO_FPS, WIDTH};
use crate::listing::Listing;
use crate::matcher::{Verdict, compare};
use crate::quiet::Quiet;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::process::Command;
use tokio::sync::Notify;

const NEEDED: usize = 2;
const MAX_MISSES: u32 = 4;
const MAX_PARTNERS: usize = 4;

/// Two channels during two particular programs, in a fixed order.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Pair([(String, i64); 2]);

impl Pair {
    pub fn new(a: (&str, &Listing), b: (&str, &Listing)) -> Self {
        let mut p = [(a.0.to_string(), a.1.program_id), (b.0.to_string(), b.1.program_id)];
        p.sort();
        Self(p)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    Unknown,
    Confirmed,
    Rejected,
}

#[derive(Default)]
struct History {
    matches: Vec<Instant>,
    misses: u32,
    last: Option<Instant>,
}

/// Results so far. One match isn't enough, because two channels can air the same ad
/// or theme song. Matches have to be minutes apart.
#[derive(Default)]
pub struct Ledger(HashMap<Pair, History>);

impl Ledger {
    pub fn standing(&self, pair: &Pair) -> Standing {
        match self.0.get(pair) {
            Some(h) if h.matches.len() >= NEEDED => Standing::Confirmed,
            // An ad break can hide a match, so give up only after several tries.
            Some(h) if h.misses >= MAX_MISSES => Standing::Rejected,
            _ => Standing::Unknown,
        }
    }

    pub fn due(&self, pair: &Pair, gap: Duration, now: Instant) -> bool {
        self.standing(pair) == Standing::Unknown
            && self.0.get(pair).and_then(|h| h.last).is_none_or(|t| now.duration_since(t) >= gap)
    }

    /// A check that couldn't finish isn't a miss, but it waits its turn before the next try.
    pub fn postpone(&mut self, pair: Pair, now: Instant) {
        self.0.entry(pair).or_default().last = Some(now);
    }

    pub fn record(&mut self, pair: Pair, matched: bool, now: Instant) {
        self.0.retain(|_, h| h.last.is_none_or(|t| now.duration_since(t) < Duration::from_secs(12 * 3600)));
        let h = self.0.entry(pair).or_default();
        h.last = Some(now);
        if matched {
            h.matches.push(now);
            h.misses = 0;
        } else {
            h.misses += 1;
        }
    }
}

/// A temporary folder that's deleted when a check ends, even if it's cut short.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> std::io::Result<Self> {
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Partner {
    pair: Pair,
    id: String,
    name: String,
}

pub struct Checker {
    cfg: Arc<Config>,
    api: Arc<Dispatcharr>,
    ledger: Mutex<Ledger>,
    stop: Notify,
    picked: Mutex<HashMap<String, u32>>,
}

impl Checker {
    pub fn new(cfg: Arc<Config>, api: Arc<Dispatcharr>) -> Self {
        Self { cfg, api, ledger: Mutex::default(), stop: Notify::new(), picked: Mutex::default() }
    }

    pub fn standing(&self, pair: &Pair) -> Standing {
        self.ledger.lock().unwrap().standing(pair)
    }

    /// Someone is opening a channel, so free up the stream a check is using.
    pub fn make_way(&self, channel: &str) {
        self.stop.notify_waiters();
        if self.api.name(channel).is_some() {
            *self.picked.lock().unwrap().entry(channel.to_string()).or_default() += 1;
        }
    }

    pub async fn run(self: Arc<Self>) {
        let mut partners: HashMap<(String, i64), Vec<Partner>> = HashMap::new();
        let mut quiet = Quiet::default();
        loop {
            tokio::time::sleep(Duration::from_secs(20)).await;
            match self.round(&mut partners).await {
                Err(e) if quiet.failed(&e, Instant::now()) => log::warn!("couldn't check for matching channels: {e}"),
                Ok(()) if quiet.worked() => log::info!("checking for matching channels works again"),
                _ => {}
            }
        }
    }

    async fn round(&self, partners: &mut HashMap<(String, i64), Vec<Partner>>) -> Result<(), Error> {
        let playing = self.api.playing().await?;
        if playing.channels.is_empty() {
            return Ok(());
        }
        let lineup = self.api.lineup(None).await?;
        let watched: Vec<(String, String)> = lineup
            .iter()
            .filter(|(id, n)| playing.channels.contains_key(id) && !self.cfg.never_steer(n))
            .cloned()
            .collect();
        let now = self.api.listings(&watched).await?;
        let current: HashSet<(String, i64)> = now.iter().map(|(id, l)| (id.clone(), l.program_id)).collect();
        partners.retain(|k, _| current.contains(k));

        for (id, mut item) in now {
            let key = (id.clone(), item.program_id);
            if !partners.contains_key(&key) {
                let found = self.find_partners(&lineup, &id, &mut item).await?;
                if !found.is_empty() {
                    let names: Vec<&str> = found.iter().map(|p| p.name.as_str()).collect();
                    log::info!("check: {} may be the same as {}", item.channel, names.join(", "));
                }
                partners.insert(key.clone(), found);
            }
            let gap = Duration::from_secs(self.cfg.verify_gap_secs);
            let due = partners[&key].iter().find(|p| self.ledger.lock().unwrap().due(&p.pair, gap, Instant::now()));
            let Some(partner) = due else { continue };

            let extra = i64::from(!playing.open.contains(&partner.id));
            let free = self.api.stream_limit().await? - playing.open.len() as i64 - extra;
            if extra == 1 && free < self.cfg.keep_free {
                log::debug!("check: waiting for a free stream");
                return Ok(());
            }
            let score = tokio::select! {
                s = self.compare_live(&id, &partner.id, "watching") => match s {
                    Ok(score) => score,
                    Err(e) => {
                        self.ledger.lock().unwrap().postpone(partner.pair.clone(), Instant::now());
                        return Err(format!("{} and {}: {e}", item.channel, partner.name));
                    }
                },
                _ = self.stop.notified() => {
                    log::info!("check: stopped because someone opened a channel");
                    return Ok(());
                }
            };
            let mut ledger = self.ledger.lock().unwrap();
            ledger.record(partner.pair.clone(), score.is_match(), Instant::now());
            log::info!(
                "check: {} and {}: {:.0}s of matching sound, {:.0}s of matching video. {}",
                item.channel,
                partner.name,
                score.audio_secs,
                score.video_secs,
                match ledger.standing(&partner.pair) {
                    Standing::Confirmed => "Confirmed the same",
                    Standing::Rejected => "Not the same",
                    Standing::Unknown => "Will check again",
                }
            );
            return Ok(());
        }
        Ok(())
    }

    /// Channels that look like this one but need proof. Ones people use come first.
    async fn find_partners(
        &self,
        lineup: &[(String, String)],
        id: &str,
        item: &mut Listing,
    ) -> Result<Vec<Partner>, Error> {
        let rules = self.cfg.rules();
        let mut close: Vec<(String, Listing)> = self
            .api
            .listings(lineup)
            .await?
            .into_iter()
            .filter(|(other, l)| {
                other != id && !self.cfg.never_steer(&l.channel) && compare(item, l, rules).verdict != Verdict::No
            })
            .collect();
        {
            let picked = self.picked.lock().unwrap();
            close.sort_by_key(|(c, _)| std::cmp::Reverse(picked.get(c).copied().unwrap_or(0)));
        }
        close.truncate(40);
        let mut all: Vec<&mut Listing> = close.iter_mut().map(|(_, l)| l).collect();
        all.push(item);
        self.api.add_details(all).await?;
        Ok(close
            .into_iter()
            .filter(|(_, l)| compare(item, l, rules).verdict == Verdict::Likely)
            .take(MAX_PARTNERS)
            .map(|(c, l)| Partner { pair: Pair::new((id, item), (&c, &l)), id: c, name: l.channel })
            .collect())
    }

    /// `job` names the folder. It stays the same, so anything left by a crash is replaced later.
    pub async fn compare_live(&self, a: &str, b: &str, job: &str) -> Result<Score, Error> {
        let dir = Scratch::new(&format!("channel-steer-{}-{job}", self.cfg.port)).map_err(|e| e.to_string())?;
        let (a, b) = tokio::try_join!(self.record(a, &dir.0, "a"), self.record(b, &dir.0, "b"))?;
        drop(dir);
        tokio::task::spawn_blocking(move || fingerprint::compare(&a, &b)).await.map_err(|e| e.to_string())
    }

    async fn record(&self, channel: &str, dir: &Path, name: &str) -> Result<Recording, Error> {
        let (gray, pcm) = (dir.join(format!("{name}.gray")), dir.join(format!("{name}.pcm")));
        let url = format!("{}/proxy/ts/stream/{channel}?output_format=mpegts", self.cfg.internal);
        let job = capture(&url, self.cfg.verify_secs, &gray, &pcm);
        tokio::time::timeout(Duration::from_secs(self.cfg.verify_secs + 30), job)
            .await
            .map_err(|_| "a channel took too long to record".to_string())??;
        let video = tokio::fs::read(&gray).await.map_err(|e| e.to_string())?;
        let audio: Vec<i16> = tokio::fs::read(&pcm)
            .await
            .map_err(|e| e.to_string())?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect();
        let recording =
            tokio::task::spawn_blocking(move || Recording::new(&audio, &video)).await.map_err(|e| e.to_string())?;
        // A stream that never got going says nothing about whether they match.
        let (sound, picture) = recording.secs();
        if sound.max(picture) < self.cfg.verify_secs as f64 / 2.0 {
            return Err("a channel sent too little video to compare".into());
        }
        Ok(recording)
    }
}

async fn capture(url: &str, secs: u64, gray: &PathBuf, pcm: &PathBuf) -> Result<(), Error> {
    let secs = secs.to_string();
    let filter = format!("fps={VIDEO_FPS},scale={WIDTH}:{HEIGHT}:flags=area,format=gray");
    let out = Command::new("ffmpeg")
        .args(["-nostdin", "-y", "-v", "error", "-user_agent", USER_AGENT, "-i", url])
        .args(["-map", "0:v:0", "-t", &secs, "-vf", &filter, "-f", "rawvideo"])
        .arg(gray)
        .args(["-map", "0:a:0", "-t", &secs, "-ac", "1", "-ar", &AUDIO_RATE.to_string(), "-f", "s16le"])
        .arg(pcm)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| format!("couldn't run ffmpeg: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&out.stderr);
    Err(format!("ffmpeg failed: {}", text.lines().last().unwrap_or("no details")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_two_matches_apart_and_forgives_ad_breaks() {
        let (gap, t) = (Duration::from_secs(240), Instant::now());
        let item = |id| Listing { program_id: id, ..Default::default() };
        let pair = Pair::new(("a", &item(1)), ("b", &item(2)));
        assert_eq!(pair, Pair::new(("b", &item(2)), ("a", &item(1))));
        let mut l = Ledger::default();
        assert!(l.due(&pair, gap, t));
        l.record(pair.clone(), true, t);
        assert_eq!(l.standing(&pair), Standing::Unknown);
        assert!(!l.due(&pair, gap, t + Duration::from_secs(60)));
        l.record(pair.clone(), false, t + gap);
        l.record(pair.clone(), true, t + gap * 2);
        assert_eq!(l.standing(&pair), Standing::Confirmed);
        // The next program starts over.
        assert_eq!(l.standing(&Pair::new(("a", &item(3)), ("b", &item(2)))), Standing::Unknown);
    }

    #[tokio::test]
    async fn a_check_cut_short_leaves_no_files() {
        let path = std::env::temp_dir().join("channel-steer-scratch-test");
        let check = async {
            let dir = Scratch::new("channel-steer-scratch-test").unwrap();
            std::fs::write(dir.0.join("a.gray"), b"video").unwrap();
            std::future::pending::<()>().await;
        };
        assert!(tokio::time::timeout(Duration::from_millis(20), check).await.is_err());
        assert!(!path.exists());
    }

    #[test]
    fn a_failed_check_waits_before_trying_again() {
        let (gap, t) = (Duration::from_secs(240), Instant::now());
        let pair = Pair::new(("a", &Listing::default()), ("b", &Listing::default()));
        let mut l = Ledger::default();
        for i in 0..10 {
            l.postpone(pair.clone(), t + gap * i);
            assert!(!l.due(&pair, gap, t + gap * i + Duration::from_secs(20)));
            assert!(l.due(&pair, gap, t + gap * (i + 1)));
        }
        assert_eq!(l.standing(&pair), Standing::Unknown);
    }

    #[test]
    fn gives_up_after_repeated_misses() {
        let pair = Pair::new(("a", &Listing::default()), ("b", &Listing::default()));
        let mut l = Ledger::default();
        for _ in 0..MAX_MISSES {
            assert_eq!(l.standing(&pair), Standing::Unknown);
            l.record(pair.clone(), false, Instant::now());
        }
        assert_eq!(l.standing(&pair), Standing::Rejected);
    }
}
