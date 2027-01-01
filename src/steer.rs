//! Chooses which channel to open when someone picks one.

use crate::config::{Confidence, Config, Mode};
use crate::copies;
use crate::dispatcharr::{Dispatcharr, Error};
use crate::doubts::Doubts;
use crate::matcher::{Verdict, compare};
use crate::pairs::{Pair, Pairs, Standing, is_event};
use crate::probe::Prober;
use crate::verify::Checker;
use serde::{Deserialize, Serialize};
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
const LOG: &str = "decisions.jsonl";
/// Bytes in the decision log before it starts a new file.
const LOG_LIMIT: u64 = 5_000_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Decision {
    pub time: String,
    pub mode: String,
    pub picked: String,
    pub matched: bool,
    pub active_channel: Option<String>,
    pub reason: String,
}

#[derive(Default)]
struct State {
    pending: HashMap<String, Instant>,
    last: HashMap<String, (Instant, String)>,
    /// Channels already tried for something with several, when it's picked again and again.
    tried: HashMap<String, Vec<String>>,
}

/// Something with several channels to choose from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An event channel, and whether the game has started. People watching in 4K only share with
    /// each other if it's `Some(true)`, and the rest only with the rest if it's `Some(false)`.
    Event { started: bool, uhd: Option<bool> },
    /// Copies of one channel.
    Copies,
}

pub struct Steerer {
    cfg: Arc<Config>,
    api: Arc<Dispatcharr>,
    checker: Arc<Checker>,
    prober: Arc<Prober>,
    doubts: Arc<Doubts>,
    state: tokio::sync::Mutex<State>,
    history: Mutex<VecDeque<Decision>>,
    /// Channels someone was sent to and didn't want.
    unwanted: Mutex<Vec<String>>,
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
    pub fn new(
        cfg: Arc<Config>,
        api: Arc<Dispatcharr>,
        checker: Arc<Checker>,
        prober: Arc<Prober>,
        doubts: Arc<Doubts>,
    ) -> Self {
        let saved = std::fs::read_to_string(Path::new(&cfg.data_dir).join(LOG)).unwrap_or_default();
        let history = saved.lines().rev().filter_map(|l| serde_json::from_str(l).ok()).take(KEEP).collect();
        Self {
            cfg,
            api,
            checker,
            prober,
            doubts,
            state: Default::default(),
            history: Mutex::new(history),
            unwanted: Default::default(),
        }
    }

    pub fn pairs(&self) -> &Pairs {
        &self.checker.pairs
    }

    /// Channels that someone was sent to and then picked again to get away from, since last asked.
    pub fn unwanted(&self) -> Vec<String> {
        std::mem::take(&mut *self.unwanted.lock().unwrap())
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

    /// The channel to open for an event, or a channel with copies: one that's already playing, or
    /// else the best one. `channels` has the best first. Picking it again soon after gives the
    /// next one, in case the first is bad.
    pub async fn choose_from(
        &self,
        picked: &str,
        name: &str,
        channels: &[(String, String)],
        kind: Kind,
    ) -> Option<String> {
        let mut state = self.state.lock().await;
        let now = Instant::now();
        let last = state.last.get(picked).map(|(at, id)| (now - *at, id.clone()));
        let best = channels.first()?;
        let is_one = |id: &str| channels.iter().find(|(c, _)| c == id);
        let again = Duration::from_secs(self.cfg.override_secs);
        // The channel, whether it was already playing, and why.
        let (id, channel, joined, reason) = match last {
            Some((age, id)) if age < SAME_TUNE => (id, String::new(), false, "retry".to_string()),
            Some((age, id)) if age < again && (channels.len() > 1 || is_one(&id).is_none()) => {
                self.unwanted.lock().unwrap().push(id.clone());
                let tried = state.tried.entry(picked.to_string()).or_default();
                tried.push(id.clone());
                let next = channels.iter().find(|(c, _)| !tried.contains(c)).cloned().unwrap_or_else(|| {
                    // Every one has had a turn, so start over.
                    *tried = vec![id.clone()];
                    channels.iter().find(|(c, _)| *c != id).unwrap_or(best).clone()
                });
                let reason = match is_one(&id) {
                    Some(_) => "picked again, so trying the next channel",
                    None => "picked again, so giving the exact channel",
                };
                (next.0, next.1, false, reason.into())
            }
            _ => {
                state.tried.remove(picked);
                let limit = Duration::from_secs_f64(self.cfg.lookup_secs);
                let found = tokio::time::timeout(limit, self.find_playing(name, channels, kind, &mut state)).await;
                match (found.ok().flatten(), kind) {
                    (Some((id, channel, reason)), _) => (id, channel, true, reason),
                    (None, Kind::Event { .. }) => {
                        (best.0.clone(), best.1.clone(), false, "the best channel for this event".into())
                    }
                    (None, Kind::Copies) => {
                        let why = format!("the best of {} copies", channels.len());
                        (best.0.clone(), best.1.clone(), false, why)
                    }
                }
            }
        };
        self.checker.make_way(&id);
        if reason != "retry" {
            let recent = SAME_TUNE.max(again);
            state.last.retain(|_, (at, _)| now - *at < recent);
            let State { last, tried, .. } = &mut *state;
            last.insert(picked.to_string(), (now, id.clone()));
            tried.retain(|k, _| last.contains_key(k));
            // Name a channel as already playing only when it was.
            let reason = if joined { reason } else { format!("opened {channel}: {reason}") };
            let mode = if kind == Kind::Copies { "copies" } else { "event" };
            log::info!("{mode} | {name} -> {channel} | {reason}");
            self.keep(Decision {
                time: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                mode: mode.into(),
                picked: name.to_string(),
                matched: joined,
                active_channel: joined.then_some(channel),
                reason,
            });
        }
        state.pending.insert(id.clone(), now);
        Some(id)
    }

    /// Something already playing that would do, with its name and why.
    async fn find_playing(
        &self,
        name: &str,
        channels: &[(String, String)],
        kind: Kind,
        state: &mut State,
    ) -> Option<(String, String, String)> {
        let now = Instant::now();
        state.pending.retain(|_, at| now - *at < PENDING);
        let mut active = self.api.playing().await.map(|p| p.channels).unwrap_or_default();
        active.extend(state.pending.keys().map(|id| (id.clone(), 0)));
        let what = if kind == Kind::Copies { "channel" } else { "event" };
        // One that may have the wrong guide only counts if they all do.
        let trusted = |id: &str| self.doubts.of(id).is_none();
        let uhd = if let Kind::Event { uhd, .. } = kind { uhd } else { None };
        let fits = |id: &str, name: &str| uhd.is_none_or(|u| self.prober.is_uhd(id, name) == u);
        let any = channels.iter().any(|(id, _)| trusted(id));
        if let Some((id, channel)) =
            channels.iter().find(|(id, name)| active.contains_key(id) && (!any || trusted(id)) && fits(id, name))
        {
            return Some((id.clone(), channel.clone(), format!("someone is already watching this {what}")));
        }
        if active.is_empty() {
            return None;
        }
        let best = &channels[0];
        match kind {
            Kind::Event { started: false, .. } => None,
            // The guide may have changed since the event was planned, or missed a channel.
            Kind::Event { .. } => match self.showing_the_same(best, &active).await {
                Ok(found) => found
                    .filter(|(id, c)| fits(id, c))
                    .map(|(id, c)| (id, c, format!("someone is already watching this {what}"))),
                Err(e) => {
                    log::warn!("event | {name} | couldn't compare it with what's playing: {e}");
                    None
                }
            },
            // A different channel may have the same program.
            Kind::Copies if self.cfg.mode == Mode::Steer => {
                let (id, reason) = self.decide(&best.0, state).await.ok()?;
                let channel = self.api.name(&id).unwrap_or_default();
                (id != best.0).then_some((id, channel, reason))
            }
            Kind::Copies => None,
        }
    }

    /// Whether people can be sent to this channel. What it's showing has to be certain.
    fn may_join(&self, id: &str, name: &str) -> bool {
        !self.cfg.never_steer(name) && self.doubts.of(id).is_none()
    }

    /// Puts the playing channels that work and look best first, and then the ones with the most viewers.
    fn best_first(&self, playing: &mut [(String, String)], active: &HashMap<String, i64>) {
        let (results, groups) = (self.prober.results(), self.api.known_groups());
        playing.sort_by_cached_key(|(id, name)| {
            let group = groups.get(id).map_or("", String::as_str);
            (copies::rank(&self.cfg, name, group, results.get(id), false, true), std::cmp::Reverse(active[id]))
        });
    }

    /// A playing channel that has the same program as this one, for certain.
    async fn showing_the_same(
        &self,
        channel: &(String, String),
        active: &HashMap<String, i64>,
    ) -> Result<Option<(String, String)>, Error> {
        let lineup = self.api.lineup(Some(&channel.0)).await?;
        let mut channels = vec![channel.clone()];
        channels.extend(lineup.iter().filter(|(id, name)| active.contains_key(id) && self.may_join(id, name)).cloned());
        self.best_first(&mut channels[1..], active);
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
                self.unwanted.lock().unwrap().push(target.clone());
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
        if self.doubts.of(wanted).is_some() {
            return stay("its guide may be for another channel");
        }
        let mut channels = vec![me.clone()];
        channels.extend(lineup.iter().filter(|(id, name)| active.contains_key(id) && self.may_join(id, name)).cloned());
        self.best_first(&mut channels[1..], &active);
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
            let standing = self.checker.standing(&Pair::new((wanted, &first.1), (id, item)));
            // Two broadcasts of one game can have different cameras, so that isn't a mistake.
            let wrong =
                m.verdict == Verdict::Same && standing == Standing::Rejected && !is_event(&first.1) && !is_event(item);
            let proof = match m.verdict {
                _ if wrong => None,
                Verdict::Same => Some(m.why.clone()),
                Verdict::No => None,
                Verdict::Likely => match standing {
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
                    _ if wrong => format!("{}: the guide says it's the same, but the picture isn't", item.channel),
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
            mode: if steering { "steer" } else { "log" }.into(),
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
        let path = Path::new(&self.cfg.data_dir).join(LOG);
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
