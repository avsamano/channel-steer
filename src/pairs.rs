//! What comparing two channels' picture and sound has shown.
//!
//! There are two different questions. Whether they show the same thing right now is what steering
//! needs, and it's forgotten when the program ends. Whether they're the same channel takes matches
//! during different programs, because two channels can share one game and nothing else.

use crate::config::Config;
use crate::listing::{Listing, norm};
use crate::matcher::{is_sport, matchup};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

const NEEDED: usize = 2;
const MAX_MISSES: u32 = 4;
/// Ads can hide a match, so one miss proves nothing.
pub const MISSES: u32 = 3;
/// Different programs that have to match before two channels count as one.
pub const HITS: u32 = 2;
const MOST: usize = 3000;
const FILE: &str = "compared.json";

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
struct Tries {
    matches: Vec<Instant>,
    misses: u32,
    last: Option<Instant>,
}

/// Results for the programs that are on. One match isn't enough, because two channels can air
/// the same ad or theme song. Matches have to be minutes apart.
#[derive(Default)]
pub struct Ledger(HashMap<Pair, Tries>);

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

/// How two channels' pictures compare over time.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Compared {
    pub a: String,
    pub b: String,
    /// Different programs that matched, and tries that didn't.
    pub hits: u32,
    pub misses: u32,
    /// The last program that matched.
    #[serde(default)]
    pub show: u64,
    /// The last try, even one that failed.
    pub at: i64,
    /// Someone picked `a` and was sent to `b`. This is only about the program that was on.
    #[serde(default)]
    pub steered: bool,
    #[serde(default)]
    pub steer_hits: u32,
    #[serde(default)]
    pub steer_misses: u32,
    /// What someone said on the Copies page. It settles the matter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<bool>,
    /// 0 for results saved when one match during a steered game also counted as a copy, and 1 for
    /// ones saved when an offline screen counted as a different picture.
    #[serde(default)]
    pub version: u8,
}

impl Compared {
    pub fn settled(&self) -> bool {
        self.said.is_some() || self.hits >= HITS || self.misses >= MISSES
    }

    fn upgrade(mut self) -> Self {
        if self.version == 0 && self.steered {
            (self.steer_hits, self.steer_misses, self.hits, self.misses) = (self.hits, self.misses, 0, 0);
        }
        if self.version < 2 {
            self.misses = 0;
        }
        self.version = 2;
        self
    }
}

/// The same for both orders.
pub fn pair_key(a: &str, b: &str) -> String {
    if a < b { format!("{a}|{b}") } else { format!("{b}|{a}") }
}

/// Why two channels were compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// They may be copies of one channel.
    Copies,
    /// Someone picked one and was sent to the other.
    Steered,
    /// They may be showing the same thing to people watching now.
    Watching,
}

/// True for a game or another event, which channels that have nothing else in common can share.
pub fn is_event(item: &Listing) -> bool {
    matchup(item).is_some() || is_sport(item)
}

pub struct Pairs {
    file: PathBuf,
    ledger: Mutex<Ledger>,
    all: Mutex<HashMap<String, Compared>>,
}

impl Pairs {
    pub fn load(cfg: &Config) -> Self {
        let file = PathBuf::from(&cfg.data_dir).join(FILE);
        let all: HashMap<String, Compared> =
            std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let all = all.into_iter().map(|(k, c)| (k, c.upgrade())).collect();
        Self { file, ledger: Mutex::default(), all: Mutex::new(all) }
    }

    pub fn ledger(&self) -> MutexGuard<'_, Ledger> {
        self.ledger.lock().unwrap()
    }

    pub fn all(&self) -> HashMap<String, Compared> {
        self.all.lock().unwrap().clone()
    }

    pub fn get(&self, a: &str, b: &str) -> Option<Compared> {
        self.all.lock().unwrap().get(&pair_key(a, b)).cloned()
    }

    pub fn save(&self) {
        let text = serde_json::to_vec(&*self.all.lock().unwrap());
        let part = self.file.with_extension("part");
        let saved = text
            .map_err(std::io::Error::other)
            .and_then(|b| std::fs::write(&part, b))
            .and_then(|()| std::fs::rename(&part, &self.file));
        if let Err(e) = saved {
            log::warn!("couldn't save {FILE}: {e}");
        }
    }

    /// Keeps someone's answer about two channels, or forgets it.
    pub fn say(&self, a: &str, b: &str, same: Option<bool>) {
        let mut all = self.all.lock().unwrap();
        let c = all.entry(pair_key(a, b)).or_default();
        if c.a.is_empty() {
            (c.a, c.b, c.version) = (a.into(), b.into(), 2);
        }
        c.said = same;
        // It gets another look if there's no answer to go by.
        if same.is_none() {
            c.misses = 0;
        }
        drop(all);
        self.save();
    }

    /// Takes in one comparison, for both questions. None for one that couldn't finish.
    pub fn note(&self, a: (&str, &Listing), b: (&str, &Listing), matched: Option<bool>, purpose: Purpose, at: i64) {
        let pair = Pair::new(a, b);
        match matched {
            Some(matched) => self.ledger().record(pair, matched, Instant::now()),
            None => self.ledger().postpone(pair, Instant::now()),
        }
        let mut all = self.all.lock().unwrap();
        let c = all.entry(pair_key(a.0, b.0)).or_default();
        if c.a.is_empty() || purpose == Purpose::Steered {
            (c.a, c.b) = (a.0.into(), b.0.into());
        }
        (c.at, c.version) = (at, 2);
        if purpose == Purpose::Steered {
            c.steered = true;
            match matched {
                Some(true) => c.steer_hits += 1,
                Some(false) => c.steer_misses += 1,
                None => {}
            }
        }
        // A shared game says nothing about the rest of the week. Neither does a different camera.
        if purpose == Purpose::Copies || !is_event(a.1) && !is_event(b.1) {
            match matched {
                Some(true) => {
                    let mut hash = DefaultHasher::new();
                    (norm(&a.1.title), a.1.start).hash(&mut hash);
                    let show = hash.finish();
                    if show != c.show {
                        (c.hits, c.show) = (c.hits + 1, show);
                    }
                }
                Some(false) => c.misses += 1,
                None => {}
            }
        }
        if all.len() > MOST {
            let old = all.iter().filter(|(_, c)| c.said.is_none());
            let mut ages: Vec<(i64, String)> = old.map(|(k, c)| (c.at, k.clone())).collect();
            ages.sort();
            for (_, k) in ages.into_iter().take(MOST / 10) {
                all.remove(&k);
            }
        }
    }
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

    #[test]
    fn one_shared_game_does_not_make_copies() {
        let cfg = Config::from_lookup(|n| match n {
            "DISPATCHARR_URL" => Some("http://tv".into()),
            "DATA_DIR" => Some("/nonexistent".into()),
            _ => None,
        });
        let p = Pairs::load(&cfg.unwrap());
        let show = |id: i64, title: &str, sub: &str| Listing {
            program_id: id,
            title: title.into(),
            sub_title: sub.into(),
            ..Default::default()
        };
        let game = show(1, "NFL Football", "Buffalo Bills at New England Patriots");
        for purpose in [Purpose::Steered, Purpose::Watching] {
            p.note(("a", &game), ("b", &game), Some(true), purpose, 5);
        }
        let c = p.get("b", "a").unwrap();
        assert_eq!((c.hits, c.steer_hits, c.steered), (0, 1, true));
        // One program counts once, however often it matches.
        for (id, title) in [(2, "Harbor Lights"), (2, "Harbor Lights"), (3, "Tiny Trains")] {
            assert!(!p.get("a", "b").unwrap().settled());
            let item = show(id, title, "");
            p.note(("a", &item), ("b", &item), Some(true), Purpose::Copies, 6);
        }
        assert!(p.get("a", "b").unwrap().settled());
    }

    #[test]
    fn old_results_are_sorted_out() {
        let read = |text: &str| serde_json::from_str::<Compared>(text).unwrap().upgrade();
        let c = read(r#"{"a":"x","b":"y","steered":true,"hits":1,"misses":0,"at":5}"#);
        assert_eq!((c.hits, c.steer_hits, c.version), (0, 1, 2));
        let c = read(r#"{"a":"x","b":"y","hits":1,"misses":0,"at":5}"#);
        assert_eq!((c.hits, c.steer_hits), (1, 0));
        // Those tries may have been against an offline screen.
        assert_eq!(read(r#"{"a":"x","b":"y","hits":0,"misses":3,"at":5,"version":1}"#).misses, 0);
        assert_eq!(c.clone().upgrade(), c);
    }
}
