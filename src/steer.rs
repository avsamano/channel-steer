//! Chooses which channel to open when someone picks one.

use crate::config::{Confidence, Config, Mode};
use crate::dispatcharr::{Dispatcharr, Error};
use crate::matcher::{Verdict, compare};
use crate::verify::{Checker, Pair, Standing};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A channel someone was just sent to may not show up in the status yet.
const PENDING: Duration = Duration::from_secs(15);
/// Requests this close together are one person tuning, since players retry.
const SAME_TUNE: Duration = Duration::from_secs(10);
const KEEP: usize = 200;
const FAILED: &str = "lookup failed";
/// Bytes in the decision log before it starts a new file.
const LOG_LIMIT: u64 = 5_000_000;

#[derive(Clone, Debug, Serialize)]
pub struct Decision {
    pub time: String,
    pub mode: &'static str,
    pub picked: String,
    pub matched: bool,
    pub active_channel: Option<String>,
    pub reason: String,
}

#[derive(Default)]
struct State {
    pending: HashMap<String, Instant>,
    last: HashMap<String, (Instant, String)>,
}

pub struct Steerer {
    cfg: Arc<Config>,
    api: Arc<Dispatcharr>,
    checker: Arc<Checker>,
    state: tokio::sync::Mutex<State>,
    history: Mutex<VecDeque<Decision>>,
}

/// Adds a line, keeping one older file, so the two together stay under about twice the limit.
pub fn append_capped(path: &Path, line: &str, limit: u64) -> std::io::Result<()> {
    if std::fs::metadata(path).is_ok_and(|m| m.len() > limit) {
        std::fs::rename(path, path.with_extension("jsonl.1"))?;
    }
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{line}")
}

impl Steerer {
    pub fn new(cfg: Arc<Config>, api: Arc<Dispatcharr>, checker: Arc<Checker>) -> Self {
        Self { cfg, api, checker, state: Default::default(), history: Mutex::default() }
    }

    pub fn history(&self) -> Vec<Decision> {
        self.history.lock().unwrap().iter().cloned().collect()
    }

    /// The channel to open. If anything goes wrong, that's the one asked for.
    pub async fn choose(&self, wanted: &str) -> String {
        self.checker.make_way(wanted);
        // One at a time, so two people tuning in together can share.
        let mut state = self.state.lock().await;
        let limit = Duration::from_secs_f64(self.cfg.lookup_secs);
        let (target, reason) = match tokio::time::timeout(limit, self.decide(wanted, &mut state)).await {
            Ok(Ok(found)) => found,
            Ok(Err(e)) => self.failed(wanted, &e),
            Err(_) => self.failed(wanted, "Dispatcharr took too long"),
        };
        let now = Instant::now();
        // Only recent picks matter, so forget the rest.
        let recent = SAME_TUNE.max(Duration::from_secs(self.cfg.override_secs));
        state.last.retain(|_, (at, _)| now - *at < recent);
        let opened = if self.cfg.mode == Mode::Steer { target.clone() } else { wanted.to_string() };
        let repeat = state.last.get(wanted).is_some_and(|(at, t)| now - *at < SAME_TUNE && *t == target);
        if !repeat {
            state.last.insert(wanted.to_string(), (now, target.clone()));
            self.record(wanted, &target, reason);
        }
        state.pending.insert(opened.clone(), now);
        opened
    }

    fn failed(&self, wanted: &str, why: &str) -> (String, String) {
        (wanted.to_string(), format!("{FAILED}, so opened as picked ({why})"))
    }

    /// The channel to open for an event: one that's already playing, or else the best one.
    /// Picking the event again soon after gives the next channel, in case the first one is bad.
    pub async fn choose_for_event(
        &self,
        picked: &str,
        name: &str,
        channels: &[(String, String)],
        started: bool,
    ) -> Option<String> {
        let mut state = self.state.lock().await;
        let now = Instant::now();
        let place = |id: &str| channels.iter().position(|(c, _)| c == id);
        let last = state.last.get(picked).map(|(at, id)| (now - *at, id.clone()));
        let best = channels.first()?;
        let ((id, channel), joined, reason) = match last.and_then(|(age, id)| Some((age, place(&id)?))) {
            Some((age, i)) if age < SAME_TUNE => (channels[i].clone(), false, "retry"),
            Some((age, i)) if age.as_secs() < self.cfg.override_secs && channels.len() > 1 => {
                (channels[(i + 1) % channels.len()].clone(), false, "picked again, so trying the next channel")
            }
            _ => {
                let limit = Duration::from_secs_f64(self.cfg.lookup_secs);
                state.pending.retain(|_, at| now - *at < PENDING);
                let pending: Vec<String> = state.pending.keys().cloned().collect();
                let look = async {
                    let mut active = self.api.playing().await.map(|p| p.channels).unwrap_or_default();
                    active.extend(pending.into_iter().map(|id| (id, 0)));
                    let known = channels.iter().find(|(id, _)| active.contains_key(id)).cloned();
                    // The guide may have changed since the event was planned, or missed a channel.
                    match known {
                        None if started && !active.is_empty() => {
                            self.showing_the_same(best, &active).await.unwrap_or_else(|e| {
                                log::warn!("event | {name} | couldn't compare it with what's playing: {e}");
                                None
                            })
                        }
                        _ => known,
                    }
                };
                match tokio::time::timeout(limit, look).await.ok().flatten() {
                    Some(found) => (found, true, "someone is already watching this event"),
                    None => (best.clone(), false, "the best channel for this event"),
                }
            }
        };
        self.checker.make_way(&id);
        if reason != "retry" {
            state.last.insert(picked.to_string(), (now, id.clone()));
            // Name a channel as already playing only when it was.
            let reason = if joined { reason.to_string() } else { format!("opened {channel}: {reason}") };
            log::info!("event | {name} -> {channel} | {reason}");
            self.keep(Decision {
                time: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                mode: "event",
                picked: name.to_string(),
                matched: joined,
                active_channel: joined.then_some(channel),
                reason,
            });
        }
        state.pending.insert(id.clone(), now);
        Some(id)
    }

    /// A playing channel that has the same program as this one, for certain.
    async fn showing_the_same(
        &self,
        channel: &(String, String),
        active: &HashMap<String, i64>,
    ) -> Result<Option<(String, String)>, Error> {
        let lineup = self.api.lineup(Some(&channel.0)).await?;
        let mut channels = vec![channel.clone()];
        channels
            .extend(lineup.iter().filter(|(id, name)| active.contains_key(id) && !self.cfg.never_steer(name)).cloned());
        channels[1..].sort_by_key(|(id, _)| std::cmp::Reverse(active[id]));
        let rules = self.cfg.rules();
        let mut listings = self.api.listings(&channels).await?;
        let (first, rest) = listings.split_first_mut().ok_or("no listings")?;
        let mut close: Vec<_> =
            rest.iter_mut().filter(|(_, item)| compare(&first.1, item, rules).verdict != Verdict::No).collect();
        if close.is_empty() {
            return Ok(None);
        }
        let mut all: Vec<_> = close.iter_mut().map(|(_, l)| l).collect();
        all.push(&mut first.1);
        self.api.add_details(all).await?;
        let same = close.iter().find(|(_, item)| compare(&first.1, item, rules).verdict == Verdict::Same);
        Ok(same.and_then(|(id, _)| channels.iter().find(|(c, _)| c == id).cloned()))
    }

    async fn decide(&self, wanted: &str, state: &mut State) -> Result<(String, String), Error> {
        let stay = |why: &str| Ok((wanted.to_string(), why.to_string()));
        let now = Instant::now();
        if let Some((at, target)) = state.last.get(wanted) {
            let age = now - *at;
            if target == wanted && age < SAME_TUNE {
                return stay("retry");
            }
            if target != wanted && age >= SAME_TUNE && age.as_secs() < self.cfg.override_secs {
                return stay("picked twice, so giving the exact channel");
            }
        }

        let mut active = self.api.playing().await?.channels;
        state.pending.retain(|_, at| now - *at < PENDING);
        for id in state.pending.keys() {
            active.entry(id.clone()).or_insert(0);
        }
        if active.contains_key(wanted) {
            return stay("already playing, so the stream is shared");
        }
        if active.is_empty() {
            return stay("nothing else is playing");
        }

        let lineup = self.api.lineup(Some(wanted)).await?;
        let Some(me) = lineup.iter().find(|(id, _)| id == wanted) else {
            return stay("channel isn't in the lineup");
        };
        if self.cfg.never_steer(&me.1) {
            return stay("channel is in NEVER_STEER");
        }
        let mut channels = vec![me.clone()];
        channels
            .extend(lineup.iter().filter(|(id, name)| active.contains_key(id) && !self.cfg.never_steer(name)).cloned());
        channels[1..].sort_by_key(|(id, _)| std::cmp::Reverse(active[id]));
        if channels.len() == 1 {
            return stay("no other channel in the lineup is playing");
        }

        // Compare on the basics first, then get details only for channels still in the running.
        let rules = self.cfg.rules();
        let mut listings = self.api.listings(&channels).await?;
        let mut why = vec![];
        let (first, rest) = listings.split_first_mut().ok_or("no listings")?;
        let mut close = vec![];
        for (id, item) in rest {
            let m = compare(&first.1, item, rules);
            if m.verdict == Verdict::No {
                why.push(format!("{}: {}", item.channel, m.why))
            } else {
                close.push((id, item))
            }
        }
        if !close.is_empty() {
            let mut all: Vec<_> = close.iter_mut().map(|(_, l)| &mut **l).collect();
            all.push(&mut first.1);
            self.api.add_details(all).await?;
        }
        for (id, item) in close {
            let m = compare(&first.1, item, rules);
            let proof = match m.verdict {
                Verdict::Same => Some(m.why.clone()),
                Verdict::No => None,
                Verdict::Likely => match self.checker.standing(&Pair::new((wanted, &first.1), (id, item))) {
                    Standing::Confirmed => Some(format!("{}, confirmed by comparing the video", m.why)),
                    Standing::Rejected => None,
                    Standing::Unknown => (self.cfg.confidence == Confidence::Likely).then(|| m.why.clone()),
                },
            };
            if let Some(proof) = proof {
                return Ok((id.clone(), proof));
            }
            why.insert(
                0,
                match m.verdict {
                    Verdict::Likely => format!("{}: probably the same, but not confirmed ({})", item.channel, m.why),
                    _ => format!("{}: {}", item.channel, m.why),
                },
            );
        }
        why.truncate(6);
        stay(&why.join("; "))
    }

    fn record(&self, wanted: &str, target: &str, reason: String) {
        let name = |id: &str| self.api.name(id).unwrap_or_else(|| id.to_string());
        let matched = wanted != target;
        let steering = self.cfg.mode == Mode::Steer;
        let row = Decision {
            time: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            mode: if steering { "steer" } else { "log" },
            picked: name(wanted),
            matched,
            active_channel: matched.then(|| name(target)),
            reason,
        };
        match &row.active_channel {
            Some(to) => log::info!(
                "{} | {} -> {to} | {}",
                if steering { "STEERED" } else { "WOULD STEER" },
                row.picked,
                row.reason
            ),
            None if row.reason.starts_with(FAILED) => log::warn!("normal | {} | {}", row.picked, row.reason),
            None => log::info!("normal | {} | {}", row.picked, row.reason),
        }
        self.keep(row);
    }

    fn keep(&self, row: Decision) {
        if let Err(e) = self.save(&row) {
            log::warn!("couldn't write the decision log: {e}");
        }
        let mut history = self.history.lock().unwrap();
        history.push_front(row);
        history.truncate(KEEP);
    }

    fn save(&self, row: &Decision) -> std::io::Result<()> {
        let path = Path::new(&self.cfg.data_dir).join("decisions.jsonl");
        append_capped(&path, &serde_json::to_string(row)?, LOG_LIMIT)
    }

    /// Makes earlier tunes look older, for tests.
    #[doc(hidden)]
    pub async fn age(&self, by: Duration) {
        let mut state = self.state.lock().await;
        state.last.values_mut().for_each(|(at, _)| *at -= by);
        state.pending.values_mut().for_each(|at| *at -= by);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_decision_log_stops_growing() {
        let dir = std::env::temp_dir().join("channel-steer-log-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..5000 {
            append_capped(&dir.join("decisions.jsonl"), &format!("line {i}"), 1000).unwrap();
        }
        let sizes: Vec<u64> = std::fs::read_dir(&dir).unwrap().map(|f| f.unwrap().metadata().unwrap().len()).collect();
        assert!(sizes.len() == 2 && sizes.iter().all(|s| *s < 1100), "{sizes:?}");
        assert!(std::fs::read_to_string(dir.join("decisions.jsonl")).unwrap().ends_with("line 4999\n"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
