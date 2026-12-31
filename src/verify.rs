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
use crate::pairs::{Pair, Pairs, Purpose, Standing};
use crate::quiet::Quiet;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::process::Command;
use tokio::sync::Notify;

const MAX_PARTNERS: usize = 4;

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
    item: Listing,
}

pub struct Checker {
    cfg: Arc<Config>,
    api: Arc<Dispatcharr>,
    pub pairs: Arc<Pairs>,
    stop: Notify,
    picked: Mutex<HashMap<String, u32>>,
}

impl Checker {
    pub fn new(cfg: Arc<Config>, api: Arc<Dispatcharr>, pairs: Arc<Pairs>) -> Self {
        Self { cfg, api, pairs, stop: Notify::new(), picked: Mutex::default() }
    }

    pub fn standing(&self, pair: &Pair) -> Standing {
        self.pairs.ledger().standing(pair)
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
            let due = partners[&key].iter().find(|p| self.pairs.ledger().due(&p.pair, gap, Instant::now()));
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
                        self.note(&id, &item, partner, None);
                        return Err(format!("{} and {}: {e}", item.channel, partner.name));
                    }
                },
                _ = self.stop.notified() => {
                    log::info!("check: stopped because someone opened a channel");
                    return Ok(());
                }
            };
            self.note(&id, &item, partner, Some(score.is_match()));
            log::info!(
                "check: {} and {}: {:.0}s of matching sound, {:.0}s of matching video. {}",
                item.channel,
                partner.name,
                score.audio_secs,
                score.video_secs,
                match self.standing(&partner.pair) {
                    Standing::Confirmed => "Confirmed the same",
                    Standing::Rejected => "Not the same",
                    Standing::Unknown => "Will check again",
                }
            );
            return Ok(());
        }
        Ok(())
    }

    fn note(&self, id: &str, item: &Listing, partner: &Partner, matched: Option<bool>) {
        let other = (partner.id.as_str(), &partner.item);
        self.pairs.note((id, item), other, matched, Purpose::Watching, chrono::Utc::now().timestamp());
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
            .map(|(c, l)| Partner { pair: Pair::new((id, item), (&c, &l)), id: c, name: l.channel.clone(), item: l })
            .collect())
    }

    /// `job` names the folder. It stays the same, so anything left by a crash is replaced later.
    pub async fn compare_live(&self, a: &str, b: &str, job: &str) -> Result<Score, Error> {
        let dir = Scratch::new(&format!("channel-steer-{}-{job}", self.cfg.port)).map_err(|e| e.to_string())?;
        let (a, b) = tokio::try_join!(self.record(a, &dir.0, "a"), self.record(b, &dir.0, "b"))?;
        drop(dir);
        // It would match another blank one, and nothing else.
        if a.blank || b.blank {
            return Err("a channel is showing an offline screen".into());
        }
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
}
