//! Finds streams Jellyfin left open with nobody watching, and closes them.
//!
//! Jellyfin opens a channel before the player starts, and closes it when the player says it
//! stopped. Someone who backs out while it's loading never started, so nothing closes it.

use crate::config::{Close, Config};
use crate::dispatcharr::{Dispatcharr, Stream};
use crate::events;
use crate::jellyfin::{Jellyfin, Viewer};
use crate::listing::norm;
use crate::steer::append_capped;
use crate::web::App;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Wait this long after someone who was watching stops.
const LEFT: Duration = Duration::from_secs(10);
/// With every provider stream in use, wait only this long after the video arrives.
const FULL: Duration = Duration::from_secs(10);
/// A channel that was picked has this long to show up in Dispatcharr.
const PICKED: Duration = Duration::from_secs(90);
/// How long to wait for Dispatcharr to close one before opening the next.
const CLOSING: Duration = Duration::from_secs(3);
const NAMES_LAST: Duration = Duration::from_secs(600);
const KEEP: usize = 200;
/// Bytes in the stream log before it starts a new file.
const LOG_LIMIT: u64 = 1_000_000;

/// One line of the Streams page.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub time: String,
    /// The channel's ID. Missing from rows saved before it was kept.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// True for a stream that was closed, or would have been.
    pub closed: bool,
    pub channel: String,
    pub device: String,
    pub login: String,
    /// Seconds from the pick to the first video, and to playing.
    pub video: Option<u64>,
    pub playing: Option<u64>,
    pub note: String,
}

struct Pick {
    /// The channel in Jellyfin.
    picked: String,
    /// The channel it was sent to.
    opened: String,
    at: Instant,
    /// Whether the stream has shown up.
    seen: bool,
}

#[derive(Clone, Debug)]
struct Track {
    stream: Stream,
    /// When it was picked. None if it was open before this service started.
    picked: Option<Instant>,
    video: Option<Instant>,
    /// The last time someone new came to it.
    renewed: Instant,
    /// The last time someone was watching it.
    watched: Option<Instant>,
    /// Who's watching it now.
    devices: Vec<String>,
    /// Someone is on it, but their player stopped answering.
    quiet: bool,
    /// Already reported as abandoned.
    noted: bool,
}

/// What's open, who's watching it, and for how long nobody has.
#[derive(Default)]
struct Board {
    picks: Vec<Pick>,
    open: HashMap<String, Track>,
    /// Someone is watching a channel that can't be tied to a stream, so nothing is safe to close.
    unsure: bool,
    /// Someone started watching before this service did, so it doesn't know where they were sent.
    before: bool,
}

/// Who's watching, with the channels in Jellyfin it could be.
struct Seat {
    device: String,
    quiet: bool,
    channels: Vec<String>,
}

fn since(from: Option<Instant>, to: Option<Instant>) -> Option<u64> {
    Some(to?.saturating_duration_since(from?).as_secs_f64().round() as u64)
}

impl Track {
    fn row(&self, note: &str) -> Row {
        Row {
            id: self.stream.id.clone(),
            channel: self.stream.name.clone(),
            login: self.stream.login.clone(),
            video: since(self.picked, self.video),
            note: note.into(),
            ..Default::default()
        }
    }

    /// How long nobody has been watching, and how long that's allowed to last.
    fn alone(&self, now: Instant, early: Duration, full: bool) -> Option<(Duration, Duration)> {
        let video = self.video?;
        if self.stream.others || self.stream.clients.is_empty() || !self.devices.is_empty() || (self.quiet && !full) {
            return None;
        }
        let start = video.max(self.renewed);
        let (from, limit) = match self.watched {
            Some(at) if at >= start => (at, LEFT.min(early)),
            _ => (start, if full { FULL.min(early) } else { early }),
        };
        Some((now.saturating_duration_since(from), limit))
    }
}

impl Board {
    fn pick(&mut self, picked: &str, opened: &str, now: Instant) {
        let again = self.picks.iter_mut().find(|p| p.picked == picked && p.opened == opened);
        let seen = self.open.contains_key(opened);
        if let Some(t) = self.open.get_mut(opened) {
            t.renewed = now;
            t.noted = false;
        }
        match again {
            Some(p) if p.seen => p.at = now,
            // Another try at one that hasn't opened counts from the first.
            Some(_) => {}
            None => self.picks.push(Pick { picked: picked.into(), opened: opened.into(), at: now, seen }),
        }
    }

    /// Takes in what's open and who's watching. None means Jellyfin didn't say.
    /// Returns how each new channel's start went.
    fn update(&mut self, now: Instant, streams: Vec<Stream>, seats: Option<&[Seat]>) -> Vec<Row> {
        let mut rows = vec![];
        let ids: HashSet<String> = streams.iter().map(|s| s.id.clone()).collect();
        self.open.retain(|id, t| {
            if !ids.contains(id) && t.picked.is_some() && t.watched.is_none() && !t.noted {
                rows.push(t.row(if t.video.is_some() { "Closed before it played" } else { "No video arrived" }));
            }
            ids.contains(id)
        });
        for stream in streams {
            let picked = self.picks.iter_mut().filter(|p| p.opened == stream.id).fold(None, |first, p| {
                p.seen = true;
                Some(first.map_or(p.at, |f: Instant| f.min(p.at)))
            });
            let t = self.open.entry(stream.id.clone()).or_insert_with(|| Track {
                stream: Stream::default(),
                picked,
                video: None,
                renewed: now,
                watched: None,
                devices: vec![],
                quiet: false,
                noted: false,
            });
            if stream.clients.iter().any(|c| !t.stream.clients.contains(c)) {
                t.renewed = now;
                t.noted = false;
            }
            if stream.has_video && t.video.is_none() {
                t.video = Some(now);
            }
            t.stream = stream;
        }
        self.picks.retain(|p| {
            if !p.seen && now - p.at > PICKED {
                rows.push(Row {
                    id: p.opened.clone(),
                    channel: p.opened.clone(),
                    note: "Never opened".into(),
                    ..Default::default()
                });
            }
            if p.seen { ids.contains(&p.opened) } else { now - p.at <= PICKED }
        });

        self.unsure = seats.is_none();
        self.before = false;
        for t in self.open.values_mut() {
            t.devices.clear();
            t.quiet = false;
        }
        for seat in seats.unwrap_or_default() {
            let sent: Vec<&str> =
                self.picks.iter().filter(|p| seat.channels.contains(&p.picked)).map(|p| p.opened.as_str()).collect();
            self.before |= sent.is_empty() && !seat.quiet;
            let mut found = false;
            for (id, t) in &mut self.open {
                if !sent.contains(&id.as_str()) && !seat.channels.contains(id) {
                    continue;
                }
                found = true;
                if seat.quiet {
                    t.quiet = true;
                    // Someone was watching, so it isn't a channel that never started.
                    t.watched = t.watched.or(Some(now));
                    continue;
                }
                if t.watched.is_none() && t.picked.is_some() {
                    let playing = since(t.picked, Some(now));
                    rows.push(Row { playing, device: seat.device.clone(), ..t.row("Played") });
                }
                t.watched = Some(now);
                t.noted = false;
                t.devices.push(seat.device.clone());
            }
            self.unsure |= !found && !seat.quiet;
        }
        rows
    }

    /// Streams nobody is watching anymore, longest first.
    fn abandoned(&self, now: Instant, early: Duration, full: bool) -> Vec<(String, u64)> {
        if self.unsure {
            return vec![];
        }
        let mut out: Vec<(String, Duration)> = self
            .open
            .iter()
            .filter(|(_, t)| t.picked.is_some() || !self.before)
            .filter_map(|(id, t)| {
                t.alone(now, early, full).filter(|(alone, limit)| alone >= limit).map(|(a, _)| (id.clone(), a))
            })
            .collect();
        out.sort_by_key(|(id, alone)| (std::cmp::Reverse(*alone), id.clone()));
        out.into_iter().map(|(id, alone)| (id, alone.as_secs())).collect()
    }

    /// Something is loading, or may be abandoned, so look again soon.
    fn busy(&self) -> bool {
        self.picks.iter().any(|p| !p.seen) || self.open.values().any(|t| t.devices.is_empty())
    }
}

/// The channels Jellyfin knows, to tie what someone's watching to a stream.
#[derive(Default)]
pub(crate) struct Names {
    numbers: HashMap<String, (String, String)>,
    names: HashMap<String, Vec<String>>,
    loaded: Option<Instant>,
}

impl Names {
    pub(crate) fn new(rows: Vec<events::Row>) -> Self {
        let mut out = Self { loaded: Some(Instant::now()), ..Default::default() };
        for (number, id, name) in rows {
            let name = norm(&name);
            if !name.is_empty() {
                out.names.entry(name.clone()).or_default().push(id.clone());
            }
            out.numbers.insert(number, (id, name));
        }
        out
    }

    /// One channel if the number and name agree. If not, every channel either one could mean.
    pub(crate) fn find(&self, v: &Viewer) -> Vec<String> {
        let name = norm(&v.channel);
        let number = self.numbers.get(&v.number);
        if let Some((id, n)) = number
            && *n == name
        {
            return vec![id.clone()];
        }
        let mut out = self.names.get(&name).cloned().unwrap_or_default();
        out.extend(number.map(|(id, _)| id.clone()));
        out
    }
}

/// What the Streams page shows about one open stream.
pub struct Now {
    pub channel: String,
    pub login: String,
    pub video: bool,
    pub state: String,
}

#[derive(Default)]
struct Work {
    board: Board,
    names: Names,
    logins: HashMap<i64, String>,
    logins_loaded: Option<Instant>,
}

pub struct Cleaner {
    cfg: Arc<Config>,
    api: Arc<Dispatcharr>,
    jellyfin: Jellyfin,
    work: tokio::sync::Mutex<Work>,
    /// Picks since the last look. Kept apart so a pick never waits.
    picked: Mutex<Vec<(String, String, Instant)>>,
    wake: tokio::sync::Notify,
    rows: Mutex<VecDeque<Row>>,
    problem: Mutex<Option<String>>,
}

impl Cleaner {
    pub fn new(cfg: Arc<Config>, api: Arc<Dispatcharr>) -> Self {
        let jellyfin = Jellyfin::new(&cfg);
        let saved = std::fs::read_to_string(Self::path(&cfg)).unwrap_or_default();
        let rows = saved.lines().rev().filter_map(|l| serde_json::from_str(l).ok()).take(KEEP).collect();
        Self {
            cfg,
            api,
            jellyfin,
            work: Default::default(),
            picked: Default::default(),
            wake: Default::default(),
            rows: Mutex::new(rows),
            problem: Default::default(),
        }
    }

    fn path(cfg: &Config) -> PathBuf {
        PathBuf::from(&cfg.data_dir).join("streams.jsonl")
    }

    fn on(&self) -> bool {
        self.cfg.close_abandoned != Close::Off
    }

    pub fn rows(&self) -> Vec<Row> {
        self.rows.lock().unwrap().iter().cloned().collect()
    }

    pub fn problem(&self) -> Option<String> {
        self.problem.lock().unwrap().clone()
    }

    pub async fn check(&self) -> Result<String, String> {
        self.jellyfin.watching().await.map(|v| format!(" ({} watching live TV)", v.len()))
    }

    fn keep(&self, mut row: Row) {
        row.time = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let secs = |n: Option<u64>| n.map_or("-".into(), |n| format!("{n}s"));
        log::info!(
            "stream | {} | {} | login={} device={} video={} playing={}",
            row.channel,
            row.note,
            row.login,
            row.device,
            secs(row.video),
            secs(row.playing)
        );
        let saved = serde_json::to_string(&row)
            .map_err(|e| e.to_string())
            .and_then(|line| append_capped(&Self::path(&self.cfg), &line, LOG_LIMIT).map_err(|e| e.to_string()));
        if let Err(e) = saved {
            log::warn!("couldn't write the stream log: {e}");
        }
        let mut rows = self.rows.lock().unwrap();
        rows.push_front(row);
        rows.truncate(KEEP);
    }

    /// Looks at what's open and who's watching. Says how many provider streams are in use.
    async fn look(&self, app: &App, work: &mut Work) -> Result<usize, String> {
        // This service gives up its own streams when someone picks a channel, so they don't count.
        let (mut streams, in_use, _) = self.api.streams().await?;
        streams.retain(|s| s.others || !s.clients.is_empty());
        // After the status, so a pick made during it isn't mistaken for one that never opened.
        for (picked, opened, at) in std::mem::take(&mut *self.picked.lock().unwrap()) {
            work.board.pick(&picked, &opened, at);
        }
        if work.logins_loaded.is_none_or(|t| t.elapsed() > NAMES_LAST) {
            work.logins_loaded = Some(Instant::now());
            work.logins = self.api.logins().await.unwrap_or_default();
        }
        // Loads the names, which are only for show.
        let _ = self.api.lineup(None).await;
        for s in &mut streams {
            s.name = self.api.name(&s.id).unwrap_or_else(|| std::mem::take(&mut s.name));
            s.login = work.logins.get(&s.login_id).cloned().unwrap_or_default();
        }
        let watching = match streams.iter().any(|s| !s.clients.is_empty()) {
            true => self.jellyfin.watching().await.map(Some),
            // Nothing of Jellyfin's is open, so there's nothing to ask about.
            false => Ok(None),
        };
        let seats = match &watching {
            Ok(Some(viewers)) => Some(self.seats(app, work, viewers).await?),
            Ok(None) => Some(vec![]),
            Err(_) => None,
        };
        let failed = watching.err();
        let mut problem = self.problem.lock().unwrap();
        if let Some(e) = failed.as_ref().filter(|e| problem.as_ref() != Some(*e)) {
            log::warn!("not closing any streams: {e}");
        }
        *problem = failed;
        drop(problem);
        for mut row in work.board.update(Instant::now(), streams, seats.as_deref()) {
            if let Some(name) = self.api.name(&row.channel) {
                row.channel = name;
            }
            self.keep(row);
        }
        Ok(in_use)
    }

    async fn seats(&self, app: &App, work: &mut Work, viewers: &[Viewer]) -> Result<Vec<Seat>, String> {
        let old = |names: &Names, limit: Duration| names.loaded.is_none_or(|t| t.elapsed() > limit);
        let lost = viewers.iter().any(|v| work.names.find(v).is_empty());
        if old(&work.names, NAMES_LAST) || lost && old(&work.names, Duration::from_secs(60)) {
            work.names = Names::new(crate::web::known_channels(app).await?);
        }
        Ok(viewers
            .iter()
            .map(|v| Seat { device: v.device.clone(), quiet: v.quiet, channels: work.names.find(v) })
            .collect())
    }

    /// Closes a stream, or in log mode says it would.
    async fn close(&self, work: &mut Work, id: &str, alone: u64, why: &str) -> bool {
        let Some(track) = work.board.open.get_mut(id) else { return false };
        let doing = self.cfg.close_abandoned == Close::Close;
        if track.noted && !doing {
            return false;
        }
        let started = if track.watched.is_some() { "nobody watching" } else { "nobody started watching" };
        let what = if doing { "Closed" } else { "Would close" };
        let row = Row { closed: true, ..track.row(&format!("{what}: {started} for {alone} seconds{why}")) };
        if doing && let Err(e) = self.api.stop(id).await {
            log::error!("couldn't close {}: {e}", row.channel);
            return false;
        }
        track.noted = true;
        self.keep(row);
        doing
    }

    /// Notes a pick, and if every provider stream is in use, closes an abandoned one first.
    pub async fn picked(&self, app: &App, picked: &str, opened: &str) {
        if !self.on() {
            return;
        }
        self.picked.lock().unwrap().push((picked.into(), opened.into(), Instant::now()));
        self.wake.notify_one();
        let limit = Duration::from_secs_f64(self.cfg.lookup_secs) + CLOSING;
        if tokio::time::timeout(limit, self.make_room(app, opened)).await.is_err() {
            log::warn!("took too long to look for an abandoned stream");
        }
    }

    async fn make_room(&self, app: &App, opened: &str) {
        let mut work = self.work.lock().await;
        let room = async {
            let in_use = self.look(app, &mut work).await?;
            Ok::<_, String>(work.board.open.contains_key(opened) || (in_use as i64) < self.api.stream_limit().await?)
        };
        match room.await {
            Ok(false) => {}
            Ok(true) => return,
            Err(e) => return log::warn!("couldn't look for an abandoned stream: {e}"),
        }
        let early = Duration::from_secs(self.cfg.abandoned_secs);
        let Some((id, alone)) = work.board.abandoned(Instant::now(), early, true).into_iter().next() else {
            return log::info!("every provider stream is in use, and none is abandoned");
        };
        if self.close(&mut work, &id, alone, ", to make room").await {
            let until = Instant::now() + CLOSING;
            while Instant::now() < until {
                tokio::time::sleep(Duration::from_millis(250)).await;
                if self.api.streams().await.is_ok_and(|(open, _, _)| open.iter().all(|s| s.id != id)) {
                    break;
                }
            }
        }
    }

    /// One look, closing anything abandoned.
    pub async fn sweep(&self, app: &App) -> Result<(), String> {
        let mut work = self.work.lock().await;
        self.look(app, &mut work).await?;
        let early = Duration::from_secs(self.cfg.abandoned_secs);
        for (id, alone) in work.board.abandoned(Instant::now(), early, false) {
            self.close(&mut work, &id, alone, "").await;
        }
        Ok(())
    }

    pub async fn run(self: Arc<Self>, app: Arc<App>) {
        if !self.on() {
            return;
        }
        let mut failing = false;
        loop {
            let result = self.sweep(&app).await;
            if let Err(e) = &result
                && !failing
            {
                log::warn!("couldn't check for abandoned streams: {e}");
            }
            failing = result.is_err();
            let wait = {
                let board = &self.work.lock().await.board;
                match (board.busy(), board.open.is_empty()) {
                    (true, _) => 2,
                    (false, false) => 5,
                    (false, true) => 30,
                }
            };
            let wait = Duration::from_secs(if failing { 30 } else { wait });
            tokio::select! { _ = tokio::time::sleep(wait) => {}, _ = self.wake.notified() => {} }
        }
    }

    /// What's open now, for the page.
    pub async fn now(&self) -> Vec<Now> {
        let work = self.work.lock().await;
        let early = Duration::from_secs(self.cfg.abandoned_secs);
        let mut out: Vec<Now> = work
            .board
            .open
            .values()
            .map(|t| {
                let state = if !t.devices.is_empty() {
                    format!("Watching: {}", t.devices.join(", "))
                } else if t.quiet {
                    "The player stopped answering".into()
                } else if t.stream.others {
                    "In use by another app".into()
                } else if let Some((alone, _)) = t.alone(Instant::now(), early, false) {
                    format!("Nobody watching for {} seconds", alone.as_secs())
                } else {
                    "Loading".into()
                };
                Now { channel: t.stream.name.clone(), login: t.stream.login.clone(), video: t.video.is_some(), state }
            })
            .collect();
        out.sort_by(|a, b| a.channel.cmp(&b.channel));
        out
    }

    /// Makes everything look older, for tests.
    #[doc(hidden)]
    pub async fn age(&self, by: Duration) {
        let mut work = self.work.lock().await;
        work.board.picks.iter_mut().for_each(|p| p.at -= by);
        for t in work.board.open.values_mut() {
            t.renewed -= by;
            for at in [&mut t.picked, &mut t.video, &mut t.watched].into_iter().flatten() {
                *at -= by;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EARLY: Duration = Duration::from_secs(20);

    fn stream(id: &str, client: &str, has_video: bool) -> Stream {
        Stream { id: id.into(), name: id.into(), has_video, clients: vec![client.into()], ..Default::default() }
    }

    fn seat(channel: &str) -> Seat {
        Seat { device: "Roku".into(), quiet: false, channels: vec![channel.into()] }
    }

    struct Clock {
        board: Board,
        start: Instant,
    }

    impl Clock {
        fn new() -> Self {
            Self { board: Board::default(), start: Instant::now() }
        }
        fn at(&self, secs: u64) -> Instant {
            self.start + Duration::from_secs(secs)
        }
        fn pick(&mut self, secs: u64, picked: &str, opened: &str) {
            let now = self.at(secs);
            self.board.pick(picked, opened, now);
        }
        fn look(&mut self, secs: u64, streams: &[Stream], seats: &[Seat]) -> Vec<Row> {
            let now = self.at(secs);
            self.board.update(now, streams.to_vec(), Some(seats))
        }
        fn gone(&self, secs: u64, full: bool) -> Vec<String> {
            self.board.abandoned(self.at(secs), EARLY, full).into_iter().map(|(id, _)| id).collect()
        }
    }

    #[test]
    fn backing_out_while_it_loads() {
        let mut c = Clock::new();
        c.pick(0, "fox", "fox");
        c.look(2, &[stream("fox", "a", false)], &[]);
        // No video yet. Dispatcharr gives up on those itself.
        assert!(c.gone(50, true).is_empty());
        c.look(50, &[stream("fox", "a", true)], &[]);
        assert!(c.gone(59, true).is_empty());
        assert_eq!(c.gone(60, true), ["fox"]);
        assert!(c.gone(69, false).is_empty());
        assert_eq!(c.gone(70, false), ["fox"]);
        // Another try starts the wait again.
        c.look(69, &[stream("fox", "b", true)], &[]);
        assert!(c.gone(80, false).is_empty());
    }

    #[test]
    fn leaving_after_watching() {
        let mut c = Clock::new();
        c.pick(0, "fox", "fox");
        c.look(4, &[stream("fox", "a", true)], &[]);
        let rows = c.look(10, &[stream("fox", "a", true)], &[seat("fox")]);
        assert_eq!((rows[0].video, rows[0].playing, rows[0].device.as_str()), (Some(4), Some(10), "Roku"));
        assert!(c.look(100, &[stream("fox", "a", true)], &[seat("fox")]).is_empty());
        c.look(105, &[stream("fox", "a", true)], &[]);
        assert!(c.gone(109, false).is_empty());
        assert_eq!(c.gone(110, false), ["fox"]);
    }

    #[test]
    fn steered_viewers_count_as_watching() {
        let mut c = Clock::new();
        c.pick(0, "event", "tnt");
        c.pick(1, "fox", "fox");
        let open = [stream("tnt", "a", true), stream("fox", "b", true)];
        c.look(5, &open, &[seat("event")]);
        c.look(60, &open, &[seat("event")]);
        assert_eq!(c.gone(60, false), ["fox"]);
    }

    #[test]
    fn channel_hopping_closes_the_oldest_first() {
        let mut c = Clock::new();
        let names = ["one", "two", "three", "four"];
        let mut open = vec![];
        for (i, n) in names.iter().enumerate() {
            let at = i as u64 * 8;
            c.pick(at, n, n);
            open.push(stream(n, n, true));
            c.look(at + 3, &open, &[]);
        }
        // The fourth just arrived, and someone else may be waiting for it.
        assert_eq!(c.gone(30, true), ["one", "two", "three"]);
    }

    #[test]
    fn crashed_players() {
        let mut c = Clock::new();
        c.pick(0, "fox", "fox");
        c.look(5, &[stream("fox", "a", true)], &[seat("fox")]);
        let quiet = || [Seat { quiet: true, ..seat("fox") }];
        c.look(70, &[stream("fox", "a", true)], &quiet());
        // Jellyfin will notice on its own, unless the stream is needed now.
        assert!(c.gone(70, false).is_empty());
        assert_eq!(c.gone(70, true), ["fox"]);
    }

    #[test]
    fn when_in_doubt_nothing_closes() {
        let open = || [stream("fox", "a", true), stream("tnt", "b", true)];
        // Someone is on a channel that isn't open under any name it knows.
        let mut c = Clock::new();
        c.pick(0, "fox", "fox");
        c.pick(0, "tnt", "tnt");
        c.look(1, &open(), &[seat("cbs")]);
        assert!(c.gone(500, true).is_empty());
        // Jellyfin didn't answer.
        c.look(2, &open(), &[]);
        assert_eq!(c.gone(500, false).len(), 2);
        let now = c.at(3);
        c.board.update(now, open().to_vec(), None);
        assert!(c.gone(500, true).is_empty());
        // Both were open before a restart, so the person on Fox may have been sent to TNT.
        let mut c = Clock::new();
        c.look(1, &open(), &[seat("fox")]);
        assert!(c.gone(500, true).is_empty());
        c.look(2, &open(), &[]);
        assert_eq!(c.gone(500, false).len(), 2);
        // Another app is using it too.
        let mut c = Clock::new();
        c.look(1, &[Stream { others: true, ..stream("fox", "a", true) }], &[]);
        assert!(c.gone(500, true).is_empty());
    }

    #[test]
    fn channels_that_never_start() {
        let mut c = Clock::new();
        c.pick(0, "fox", "fox");
        c.look(2, &[stream("fox", "a", false)], &[]);
        assert_eq!(c.look(62, &[], &[])[0].note, "No video arrived");
        assert!(c.board.picks.is_empty());
        c.pick(70, "cbs", "cbs");
        assert!(c.look(100, &[], &[]).is_empty());
        assert_eq!(c.look(170, &[], &[])[0].note, "Never opened");
        assert!(c.board.picks.is_empty() && !c.board.busy());
    }

    #[test]
    fn names_and_numbers() {
        let row = |n: &str, id: &str, name: &str| (n.to_string(), id.to_string(), name.to_string());
        let names = Names::new(vec![row("5", "a", "Harbor TV"), row("6", "b", "Harbor TV"), row("7", "c", "Lake TV")]);
        let find = |number: &str, channel: &str| {
            names.find(&Viewer { number: number.into(), channel: channel.into(), ..Default::default() })
        };
        assert_eq!(find("6", "Harbor TV"), ["b"]);
        assert_eq!(find("", "Harbor TV"), ["a", "b"]);
        // Jellyfin may still have the old number.
        assert_eq!(find("7", "Harbor TV"), ["a", "b", "c"]);
        assert!(find("", "").is_empty());
    }
}
