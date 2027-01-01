//! Finds channels that are copies of each other, from what they show all day.
//!
//! Names can't settle it. Two stations can share one, and one channel can have several. So two
//! channels have to have the same schedule first. Names can only rule a match out, or say that
//! the picture has to be compared before anyone believes it.

use crate::config::Config;
use crate::guide::{attribute, decode, element, find, time};
use crate::listing::{Listing, norm};
use crate::locals::{is_station, network_of};
use crate::matcher::named_uhd;
use crate::order::{REGIONAL, SPORTS, copy_of, is_over, section_of};
use crate::pairs::{Compared, HITS, MISSES, pair_key};
use crate::probe::History;
use crate::web::App;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How much of the guide to compare. Two channels can share a day, or a big event, but not a week.
const HOURS: i64 = 7 * 24;
/// Guides reach different distances ahead. This much has to overlap.
const OVERLAP: i64 = 24;
/// With fewer listings, or fewer different ones, a schedule is too vague to compare.
const LISTINGS: usize = 12;
const TITLES: usize = 8;
/// Guides of the same channel can differ a little.
const ALIKE: f64 = 0.9;
/// Close enough to compare the pictures, for a channel whose guide is in doubt.
const CLOSE: f64 = 0.5;
/// A pair that's missing from the guide keeps its history this long.
const REMEMBER: i64 = 3 * 24 * 3600;
/// The most pairs to remember.
const PAIRS: usize = 5000;
/// A program on more channels than this is something like paid programming.
const COMMON: usize = 80;

/// A channel that could have copies.
#[derive(Clone, Debug, Default)]
pub struct Target {
    pub id: String,
    pub name: String,
    /// In a section near the top of the guide, where people look first.
    pub main: bool,
}

/// How sure the guide is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sign {
    /// The same schedule and the same name.
    Same,
    /// The same schedule, but only the picture can say whether it's the same channel.
    Look,
}

#[derive(Clone, Debug)]
pub struct Member {
    pub id: String,
    pub name: String,
    pub sign: Sign,
}

/// Copies of one channel, in lineup order.
pub type Group = Vec<Member>;

/// When each program starts, in minutes, and what it is.
pub type Schedule = Vec<(i64, u64)>;

/// True if it reaches far enough ahead that not matching means something. Guides run short just before
/// they refresh, and that shouldn't erase what's known.
fn far(s: &Schedule) -> bool {
    s.last().map_or(0, |x| x.0) - s.first().map_or(0, |x| x.0) >= (OVERLAP + 6) * 60
}

fn alike(a: &Schedule, b: &Schedule) -> bool {
    likeness(a, b) >= ALIKE
}

/// How much of two schedules is the same, from 0 to 1. Short ones say nothing, so they get 0.
fn likeness(a: &Schedule, b: &Schedule) -> f64 {
    let ends = |s: &Schedule| (s.first().map_or(0, |x| x.0), s.last().map_or(0, |x| x.0));
    let ((a0, a1), (b0, b1)) = (ends(a), ends(b));
    let (from, to) = (a0.max(b0), a1.min(b1));
    if to - from < OVERLAP * 60 {
        return 0.0;
    }
    // Only the part both guides cover.
    let part = |s: &Schedule| {
        let i = s.partition_point(|x| x.0 < from);
        let j = s.partition_point(|x| x.0 <= to);
        (i, j)
    };
    let ((i, j), (k, l)) = (part(a), part(b));
    let (a, b) = (&a[i..j], &b[k..l]);
    let (mut i, mut j, mut both) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => (i, j, both) = (i + 1, j + 1, both + 1),
        }
    }
    both as f64 / (a.len() + b.len() - both).max(1) as f64
}

/// What two names say about channels with the same schedule. None rules them out.
fn sign(a: &str, b: &str) -> Option<Sign> {
    let (x, y) = (norm(a), norm(b));
    let has = |text: &str, any: &[&str]| text.split(' ').any(|w| any.contains(&w));
    // A 4K channel is worth keeping next to the ordinary one.
    let sharp = |t: &str| has(t, &["4k", "uhd", "3840p"]);
    let feed = |t: &str| (has(t, &["west", "pacific"]), has(t, &["mountain"]));
    let english = |n: &str| Listing { channel: n.to_string(), ..Default::default() }.is_english();
    if sharp(&x) != sharp(&y) || feed(&x) != feed(&y) || english(a) != english(b) {
        return None;
    }
    let (p, q) = (copy_of(a), copy_of(b));
    // "HGTV US" is HGTV, and "SundanceTV" is Sundance TV. "A&E Canada" may not be A&E.
    let bare = |t: &str| t.split(' ').filter(|w| !matches!(*w, "us" | "usa")).collect::<String>();
    if bare(&p) == bare(&q) && !bare(&p).is_empty() {
        return Some(Sign::Same);
    }
    // Out of season, sports channels can share everything for weeks and still have different games
    // later. So can a team's channel and its neighbor's.
    let sports = |n: &str| matches!(section_of(n).0, SPORTS | REGIONAL);
    if sports(a) || sports(b) {
        return None;
    }
    // Stations of one network share most of a day.
    let local = |n: &str| is_station(n) || network_of(n).is_some();
    if local(a) || local(b) {
        return None;
    }
    let numbers = |t: &str| -> BTreeSet<String> {
        t.split(|c: char| !c.is_ascii_digit()).filter(|n| !n.is_empty()).map(str::to_string).collect()
    };
    let (m, n) = (numbers(&p), numbers(&q));
    (m.is_empty() || n.is_empty() || m == n).then_some(Sign::Look)
}

/// Reads schedules out of a guide as it arrives.
pub struct Reader {
    from: i64,
    held: Vec<u8>,
    searched: usize,
    names: HashMap<String, String>,
    shows: HashMap<String, Schedule>,
    /// How many of a channel's programs in the next day are dated in the past, and how many it has.
    past: HashMap<String, (usize, usize)>,
    /// How many of the words in its descriptions are English, are another language's, and there are.
    words: HashMap<String, (usize, usize, usize)>,
}

/// Whether a word is a common one in another language, or in another alphabet. Leaves out the ones in
/// American names, like "los" and "las".
fn is_foreign(word: &str) -> bool {
    const COMMON: &str = " de el la que y en un una uno del con por para su sus se es al lo como mas \
        le les des du et est dans une pour qui sur avec au \
        der und das ist den von mit ein eine auf zu dem sich im \
        van het een op met voor zijn \
        il di che per della sono nel gli \
        o os um uma do da dos em com nao no na \
        i og att som med och av pa til w z ";
    COMMON.contains(&format!(" {word} ")) || word.chars().any(|c| c.is_alphabetic() && c > '\u{24f}')
}

/// What a guide says about its channels as a whole, by the channels' IDs in the lineup.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Learned {
    /// Channels for one event that's over.
    pub finished: HashSet<String>,
    /// Channels whose guide isn't in English.
    pub foreign: HashSet<String>,
}

impl Reader {
    pub fn new(now: i64) -> Self {
        Self {
            from: now,
            held: vec![],
            searched: 0,
            names: HashMap::new(),
            shows: HashMap::new(),
            past: HashMap::new(),
            words: HashMap::new(),
        }
    }

    pub fn push(&mut self, piece: &[u8]) {
        const END: &[u8] = b"</programme>";
        self.held.extend_from_slice(piece);
        let (mut done, mut from) = (0, self.searched);
        while let Some(at) = find(&self.held[from..], END) {
            let end = from + at + END.len();
            let block = String::from_utf8_lossy(&self.held[done..end]).into_owned();
            self.block(&block);
            (done, from) = (end, end);
        }
        self.held.drain(..done);
        self.searched = self.held.len().saturating_sub(END.len());
    }

    fn block(&mut self, text: &str) {
        let start = text.find("<programme").unwrap_or(0);
        for channel in text[..start].split("<channel ").skip(1) {
            let channel = format!("<channel {channel}");
            if let (Some(id), Some((name, _))) = (attribute(&channel, "id"), element(&channel, "display-name")) {
                self.names.insert(id, decode(&channel[name]));
            }
        }
        let show = &text[start..];
        let Some(at) = time(attribute(show, "start")).map(|t| t.timestamp()) else { return };
        let soon = at < self.from + 24 * 3600;
        if soon && time(attribute(show, "stop")).is_some_and(|t| t.timestamp() > self.from) {
            self.learn(show);
        }
        if at < self.from || at >= self.from + HOURS * 3600 {
            return;
        }
        if let (Some(id), Some((title, _))) = (attribute(show, "channel"), element(show, "title")) {
            let mut hash = DefaultHasher::new();
            norm(&decode(&show[title])).hash(&mut hash);
            self.shows.entry(id).or_default().push((at / 60, hash.finish()));
        }
    }

    fn learn(&mut self, show: &str) {
        let Some(id) = attribute(show, "channel") else { return };
        let text = |name: &str| element(show, name).map(|(r, _)| decode(&show[r])).unwrap_or_default();
        let today = chrono::DateTime::from_timestamp(self.from, 0).unwrap_or_default().date_naive();
        let (past, all) = self.past.entry(id.clone()).or_default();
        *past += usize::from(is_over(&text("title"), today));
        *all += 1;
        let (english, other, words) = self.words.entry(id).or_default();
        if *words < 2000 {
            for word in norm(&text("desc")).split(' ').filter(|w| w.chars().all(char::is_alphabetic) && !w.is_empty()) {
                *words += 1;
                *english += usize::from(matches!(
                    word,
                    "the"
                        | "and"
                        | "of"
                        | "to"
                        | "is"
                        | "with"
                        | "for"
                        | "his"
                        | "her"
                        | "from"
                        | "their"
                        | "that"
                        | "as"
                        | "at"
                        | "by"
                        | "an"
                ));
                *other += usize::from(is_foreign(word));
            }
        }
    }

    /// Which lineup row each of the guide's channels is. Several can have one name, so the number
    /// comes first.
    fn rows<'a>(&self, lineup: &'a [(String, String, String)]) -> HashMap<String, &'a str> {
        let mut by_number: HashMap<&str, usize> = HashMap::new();
        let mut by_name: HashMap<String, usize> = HashMap::new();
        for (i, (number, _, name)) in lineup.iter().enumerate() {
            by_number.insert(number, i);
            by_name.entry(norm(name)).or_insert(i);
        }
        let mut out = HashMap::new();
        for guide_id in self.shows.keys().chain(self.past.keys()) {
            let name = self.names.get(guide_id).map(|n| norm(n)).unwrap_or_default();
            let number = by_number.get(guide_id.as_str()).filter(|i| name.is_empty() || norm(&lineup[**i].2) == name);
            if let Some(row) = number.or_else(|| by_name.get(&name)) {
                out.insert(guide_id.clone(), lineup[*row].1.as_str());
            }
        }
        out
    }

    /// Each lineup row's schedule, and what the guide says about it as a whole.
    pub fn finish(self, lineup: &[(String, String, String)]) -> (HashMap<String, Schedule>, Learned) {
        let rows = self.rows(lineup);
        let named = |ids: Vec<&String>| ids.into_iter().filter_map(|id| Some(rows.get(id)?.to_string())).collect();
        let finished = self.past.iter().filter(|(_, (past, all))| past == all).map(|(id, _)| id).collect();
        // Ordinary English is about one of its common words in five. A guide of names and times has
        // few of them, so it also takes signs of another language.
        let foreign = |(english, other, words): &(usize, usize, usize)| {
            *words >= 100 && english * 25 < *words && other * 12 > *words
        };
        let foreign = self.words.iter().filter(|(_, w)| foreign(w)).map(|(id, _)| id).collect();
        let learned = Learned { finished: named(finished), foreign: named(foreign) };
        (self.schedules(lineup), learned)
    }

    /// Each lineup row's schedule.
    fn schedules(mut self, lineup: &[(String, String, String)]) -> HashMap<String, Schedule> {
        let rows = self.rows(lineup);
        let mut out = HashMap::new();
        for (guide_id, mut shows) in std::mem::take(&mut self.shows) {
            let Some(row) = rows.get(&guide_id) else { continue };
            shows.sort_unstable();
            shows.dedup();
            let titles: HashSet<u64> = shows.iter().map(|(_, t)| *t).collect();
            if shows.len() >= LISTINGS && titles.len() >= TITLES {
                out.insert(row.to_string(), shows);
            }
        }
        out
    }
}

/// Puts copies together. Every channel in a group has to match all the others.
fn group(targets: &[Target], schedules: &HashMap<String, Schedule>) -> Vec<Group> {
    let mut on: HashMap<(i64, u64), Vec<usize>> = HashMap::new();
    for (i, t) in targets.iter().enumerate() {
        for show in schedules.get(&t.id).into_iter().flatten() {
            on.entry(*show).or_default().push(i);
        }
    }
    let mut groups: Vec<Vec<usize>> = vec![];
    let mut group_of: HashMap<usize, usize> = HashMap::new();
    for (i, t) in targets.iter().enumerate() {
        let Some(mine) = schedules.get(&t.id) else { continue };
        let shared = |show| on.get(show).filter(|c| c.len() <= COMMON).into_iter().flatten();
        let near: BTreeSet<usize> = mine.iter().flat_map(shared).filter_map(|j| group_of.get(j)).copied().collect();
        let fits = |g: &&usize| {
            groups[**g]
                .iter()
                .all(|j| alike(mine, &schedules[&targets[*j].id]) && sign(&targets[*j].name, &t.name).is_some())
        };
        let g = near.iter().find(fits).copied().unwrap_or_else(|| {
            groups.push(vec![]);
            groups.len() - 1
        });
        groups[g].push(i);
        group_of.insert(i, g);
    }
    groups
        .into_iter()
        .filter(|g| g.len() > 1)
        .map(|g| {
            let first = &targets[g[0]].name;
            let member = |i: usize| {
                let t = &targets[i];
                Member { id: t.id.clone(), name: t.name.clone(), sign: sign(first, &t.name).unwrap_or(Sign::Look) }
            };
            g.into_iter().map(member).collect()
        })
        .collect()
}

/// What the pictures said about a copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picture {
    NotYet,
    Matches,
    Differs,
}

pub fn picture(compared: Option<&Compared>) -> Picture {
    match compared {
        Some(Compared { said: Some(same), .. }) => {
            if *same {
                Picture::Matches
            } else {
                Picture::Differs
            }
        }
        Some(c) if c.hits >= HITS => Picture::Matches,
        Some(c) if c.misses >= MISSES => Picture::Differs,
        _ => Picture::NotYet,
    }
}

/// A group's place in PREFERRED_GROUPS. Smaller is better.
pub fn liked(cfg: &Config, group: &str) -> usize {
    let group = norm(group);
    cfg.preferred_groups.iter().position(|g| *g == group).unwrap_or(usize::MAX)
}

/// How a channel compares with others that show the same thing. Smaller is better.
pub type Rank = (bool, u8, bool, bool, Reverse<(u32, bool, i32)>, usize);

/// The ones that work come first, then the steady ones, and then the ones with the best picture.
/// PREFERRED_GROUPS settles ties. For something hours away, one failure just now says little.
/// One that may have the wrong guide is only used when nothing else is left.
/// 4K that's kept apart comes after the rest that work, since some players can't show it.
pub fn rank(cfg: &Config, name: &str, group: &str, history: Option<&History>, doubted: bool, now: bool) -> Rank {
    let none = History::default();
    let h = history.unwrap_or(&none);
    let least = if now { 1 } else { 2 };
    let trouble = Some(h.trouble(Utc::now().timestamp())).filter(|t| *t > least).unwrap_or(0);
    let picture = h.picture();
    // Some don't say so in their names.
    let uhd = cfg.separate_4k && (named_uhd(name) || picture.0 >= 2160);
    (doubted, trouble, uhd, h.is_shaky(), Reverse(picture), liked(cfg, group))
}

/// How long two channels have been showing the same things.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Together {
    since: i64,
    last: i64,
}

/// Starts counting for new pairs, and forgets the ones that went their own ways.
fn remember(all: &mut HashMap<String, Together>, groups: &[Group], here: &HashSet<String>, now: i64) {
    for g in groups {
        for (i, a) in g.iter().enumerate() {
            for b in &g[i + 1..] {
                all.entry(pair_key(&a.id, &b.id)).or_insert(Together { since: now, last: now }).last = now;
            }
        }
    }
    all.retain(|key, t| {
        // If both have enough guide to compare and they aren't together, they really are different.
        let apart = key.split('|').all(|id| here.contains(id));
        t.last == now || !apart && now - t.last < REMEMBER
    });
    if all.len() > PAIRS {
        // Keep the ones that have matched longest.
        let mut since: Vec<i64> = all.values().map(|t| t.since).collect();
        since.sort_unstable();
        let mut room = PAIRS;
        all.retain(|_, t| {
            let keep = room > 0 && t.since <= since[PAIRS];
            room -= usize::from(keep);
            keep
        });
    }
}

pub struct Finder {
    together: Mutex<HashMap<String, Together>>,
    found: Mutex<Option<Arc<Vec<Group>>>>,
    reading: tokio::sync::Mutex<()>,
    /// Channels with much the same schedule as one whose guide is in doubt, the closest first.
    lookalikes: Mutex<HashMap<String, Vec<String>>>,
}

impl Finder {
    pub fn load(cfg: &Config) -> Self {
        let together = std::fs::read(Self::path(cfg)).ok().and_then(|b| serde_json::from_slice(&b).ok());
        Self {
            together: Mutex::new(together.unwrap_or_default()),
            found: Mutex::new(None),
            reading: Default::default(),
            lookalikes: Mutex::default(),
        }
    }

    fn path(cfg: &Config) -> PathBuf {
        PathBuf::from(&cfg.data_dir).join("copies.json")
    }

    /// How many days two channels have had the same schedule.
    pub fn days(&self, a: &str, b: &str) -> i64 {
        self.together.lock().unwrap().get(&pair_key(a, b)).map_or(0, |t| (t.last - t.since) / 86_400)
    }

    /// The same, or None if their schedules don't match.
    pub fn matched(&self, a: &str, b: &str) -> Option<i64> {
        let together = self.together.lock().unwrap();
        together.get(&pair_key(a, b)).map(|t| (t.last - t.since) / 86_400)
    }

    /// The copies found last.
    pub fn known(&self) -> Arc<Vec<Group>> {
        self.found.lock().unwrap().clone().unwrap_or_default()
    }

    pub fn lookalikes(&self) -> HashMap<String, Vec<String>> {
        self.lookalikes.lock().unwrap().clone()
    }

    /// The copies, reading the guide first if that hasn't been done.
    pub async fn get(&self, app: &App) -> Result<Arc<Vec<Group>>, String> {
        let _one_at_a_time = self.reading.lock().await;
        if let Some(found) = self.found.lock().unwrap().clone() {
            return Ok(found);
        }
        self.read(app).await
    }

    async fn read(&self, app: &App) -> Result<Arc<Vec<Group>>, String> {
        let targets = crate::web::worth_checking(app).await?;
        let digest = app.guide.get(app).await?;
        let doubted: Vec<String> = app.doubts.all().into_keys().collect();
        let work = move || {
            let schedules = &digest.schedules;
            let like = |id: &String| -> Option<(String, Vec<String>)> {
                let mine = schedules.get(id)?;
                let others = targets.iter().filter(|t| t.id != *id);
                let mut like: Vec<(f64, &str)> = others
                    .filter_map(|t| Some((likeness(mine, schedules.get(&t.id)?), t.id.as_str())))
                    .filter(|(how, _)| *how >= CLOSE)
                    .collect();
                like.sort_by(|a, b| b.0.total_cmp(&a.0));
                like.truncate(20);
                Some((id.clone(), like.into_iter().map(|(_, id)| id.to_string()).collect()))
            };
            let lookalikes: HashMap<_, _> = doubted.iter().filter_map(like).collect();
            let here = schedules.iter().filter(|(_, s)| far(s)).map(|(id, _)| id.clone()).collect::<HashSet<_>>();
            (group(&targets, schedules), here, lookalikes)
        };
        let (found, here, lookalikes) = tokio::task::spawn_blocking(work).await.map_err(|e| e.to_string())?;
        let found = Arc::new(found);
        *self.lookalikes.lock().unwrap() = lookalikes;
        {
            let mut together = self.together.lock().unwrap();
            remember(&mut together, &found, &here, Utc::now().timestamp());
            let text = serde_json::to_vec(&*together).unwrap_or_default();
            if let Err(e) = std::fs::write(Self::path(&app.cfg), text) {
                log::warn!("couldn't save how long copies have matched: {e}");
            }
        }
        log::info!("copies: {} channels have at least one", found.len());
        *self.found.lock().unwrap() = Some(found.clone());
        Ok(found)
    }

    /// Reads the guide again whenever Dispatcharr has a new one.
    pub async fn run(self: Arc<Self>, app: Arc<App>) {
        if !(app.cfg.check_channels || app.cfg.hide_empty || app.cfg.tidy_rows) {
            return;
        }
        let mut quiet = crate::quiet::Quiet::default();
        let mut last: Option<(String, Instant)> = None;
        loop {
            let work = async {
                let Some(guide) = app.api.guide_updated().await? else { return Ok(()) };
                let old = |(g, at): &(String, Instant)| *g != guide || at.elapsed() > Duration::from_secs(6 * 3600);
                if last.as_ref().is_none_or(old) {
                    let _one_at_a_time = self.reading.lock().await;
                    self.read(&app).await?;
                    last = Some((guide, Instant::now()));
                }
                app.combined.update(&app).await?;
                Ok::<_, String>(())
            };
            match work.await {
                Err(e) if quiet.failed(&e, Instant::now()) => log::warn!("couldn't look for copies: {e}"),
                Ok(()) if quiet.worked() => log::info!("looking for copies works again"),
                _ => {}
            }
            tokio::time::sleep(Duration::from_secs(600)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::Found;

    #[test]
    fn what_names_can_say() {
        assert_eq!(sign("HBO", "US: HBO HD"), Some(Sign::Same));
        assert_eq!(sign("HGTV US", "HGTV"), Some(Sign::Same));
        assert_eq!(sign("SundanceTV", "US - Sundance TV"), Some(Sign::Same));
        assert_eq!(sign("A&E", "A&E Canada"), Some(Sign::Look));
        assert_eq!(sign("ActionMax", "Cinemax Action"), Some(Sign::Look));
        assert_eq!(sign("TCM", "Turner Classic Movies"), Some(Sign::Look));
        for (a, b) in [
            ("HBO", "HBO West"),
            ("ESPN", "ESPN 4K"),
            ("Sky Sports 1", "Sky Sports 2"),
            ("FOX (Springfield)", "FOX (Shelbyville)"),
            ("FOX", "FOX (Springfield)"),
            ("CNN", "CNN en Español"),
            // Out of season they may show the same things.
            ("Dallas Stars", "Ottawa Senators"),
            ("Harbor Sports", "Lakeside Sports Plus"),
        ] {
            assert_eq!(sign(a, b), None, "{a} and {b}");
        }
        assert_eq!(sign("FOX (Springfield)", "FOX (Springfield) HD"), Some(Sign::Same));
    }

    /// A number, a name, and what's on each hour.
    type Shown<'a> = (&'a str, &'a str, &'a dyn Fn(i64) -> String);

    fn guide(channels: &[Shown]) -> Reader {
        let now = 1_800_000_000;
        let at = |h: i64| {
            chrono::DateTime::from_timestamp(now + h * 3600, 0).unwrap().format("%Y%m%d%H%M%S +0000").to_string()
        };
        let mut text = "<tv>".to_string();
        for (id, name, _) in channels {
            text += &format!("<channel id=\"{id}\"><display-name>{name}</display-name></channel>\n");
        }
        for (id, _, title) in channels {
            for h in 0..48 {
                let title = title(h);
                text += &format!(
                    "<programme start=\"{}\" stop=\"{}\" channel=\"{id}\"><title>{title}</title></programme>\n",
                    at(h),
                    at(h + 1)
                );
            }
        }
        text += "</tv>";
        let mut reader = Reader::new(now);
        // Pieces that end anywhere.
        text.as_bytes().chunks(97).for_each(|p| reader.push(p));
        reader
    }

    #[test]
    fn copies_have_the_same_day() {
        let drama = |h: i64| format!("Drama {h}");
        let shifted = |h: i64| format!("Drama {}", h - 3);
        let close = |h: i64| if h == 5 { "Special".into() } else { format!("Drama {h}") };
        let news = |_: i64| "News".to_string();
        let channels: &[Shown] = &[
            ("1", "Harbor TV", &drama),
            ("2", "Harbor TV", &close),
            ("3", "Harbor TV", &shifted),
            ("4", "HTV Classics", &drama),
            ("5", "All News", &news),
            ("6", "All News", &news),
            ("7", "FOX (Springfield)", &drama),
        ];
        let lineup: Vec<_> =
            channels.iter().map(|(n, name, _)| (n.to_string(), format!("id{n}"), name.to_string())).collect();
        let targets: Vec<Target> =
            lineup.iter().map(|(_, id, name)| Target { id: id.clone(), name: name.clone(), main: true }).collect();
        let found = group(&targets, &guide(channels).schedules(&lineup));
        let ids: Vec<Vec<(&str, Sign)>> =
            found.iter().map(|g| g.iter().map(|m| (m.id.as_str(), m.sign)).collect()).collect();
        // The third is another feed, the news is too vague, and the station could be from anywhere.
        assert_eq!(ids, [[("id1", Sign::Same), ("id2", Sign::Same), ("id4", Sign::Look)]]);
    }

    #[test]
    fn the_best_copy_is_the_main_one() {
        let cfg = Config::from_lookup(|n| match n {
            "DISPATCHARR_URL" => Some("http://tv".into()),
            "PREFERRED_GROUPS" => Some("Hand Picked, Sports".into()),
            _ => None,
        })
        .unwrap();
        let h = |works: &[bool], height: u32| History {
            found: works
                .iter()
                .map(|w| Found {
                    start: w.then_some(2.0),
                    height: if *w { height } else { 0 },
                    aired: Some(true),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let rank = |group, h: Option<History>| super::rank(&cfg, "HGTV", group, h.as_ref(), false, true);
        // The picture comes before the group.
        let known = |height, fps, rate| {
            let mut h = h(&[true, true], height);
            h.found.iter_mut().for_each(|f| (f.fps, f.rate) = (fps, rate));
            Some(h)
        };
        assert!(rank("Other", known(1080, 30, 4.0)) < rank("Hand Picked", known(720, 60, 8.0)));
        assert!(rank("Other", known(720, 60, 4.0)) < rank("Hand Picked", known(720, 30, 4.0)));
        assert!(rank("Other", known(1080, 30, 9.0)) < rank("Hand Picked", known(1080, 30, 4.0)));
        // When they look about the same, the group decides.
        assert!(rank("hand picked", known(1080, 30, 4.5)) < rank("Sports", known(1088, 30, 5.0)));
        assert!(rank("Sports", None) < rank("Other", None));
        // One that's known to work beats one that hasn't been checked.
        assert!(rank("Other", Some(h(&[true], 720))) < rank("Sports", None));
        // Working comes before everything. One old failure isn't enough to lose its place.
        assert!(rank("Hand Picked", Some(h(&[false], 0))) < rank("Other", None));
        assert!(rank("Hand Picked", Some(h(&[false, false, true], 1080))) > rank("Other", None));
        // So does working steadily.
        let often = Some(h(&[true, false, true, true, false], 1080));
        assert!(rank("Hand Picked", often) > rank("Other", Some(h(&[true], 720))));
        let mut slow = known(1080, 30, 9.0);
        slow.as_mut().unwrap().found.iter_mut().for_each(|f| f.speed = Some(0.7));
        assert!(rank("Hand Picked", slow) > rank("Other", known(720, 30, 3.0)));
        // 4K is last of the ones that work, even if its name doesn't say so.
        assert!(rank("Hand Picked", known(2160, 60, 20.0)) > rank("Other", known(720, 30, 3.0)));
        assert!(rank("Hand Picked", known(2160, 60, 20.0)) < rank("Other", Some(h(&[false, false], 0))));
        // The wrong guide is worse than anything.
        let best = known(1080, 60, 9.0);
        assert!(super::rank(&cfg, "HGTV", "", best.as_ref(), true, true) > rank("", Some(h(&[false, false], 0))));
        // HEVC needs less video for the same picture.
        let mut hevc = known(1080, 30, 4.0);
        hevc.as_mut().unwrap().found.iter_mut().for_each(|f| f.hevc = true);
        assert!(rank("Other", hevc) < rank("Other", known(1080, 30, 4.0)));
    }

    #[test]
    fn a_shared_day_is_not_enough() {
        let day = |from: i64, to: i64, what: u64| (from..to).map(move |h| (h * 60, h as u64 + what));
        let a: Schedule = day(0, 160, 0).collect();
        // The same event all day, and then their own programs.
        let b: Schedule = day(0, 24, 0).chain(day(24, 160, 5000)).collect();
        assert!(!alike(&a, &b));
        // A guide that ends sooner can still be compared, unless it's too short.
        assert!(alike(&a, &day(0, 60, 0).collect()));
        assert!(!alike(&a, &day(0, 20, 0).collect()));
        assert!(far(&a) && !far(&day(0, 20, 0).collect()));
    }

    #[test]
    fn matching_for_days() {
        let member = |id: &str| Member { id: id.into(), name: id.into(), sign: Sign::Same };
        let pair = vec![vec![member("a"), member("b")]];
        let here = HashSet::from(["a".to_string(), "b".to_string()]);
        let mut all = HashMap::new();
        remember(&mut all, &pair, &here, 1000);
        remember(&mut all, &pair, &here, 90_000);
        assert_eq!(all["a|b"], Together { since: 1000, last: 90_000 });
        // One lost its guide for a while.
        remember(&mut all, &[], &HashSet::from(["a".to_string()]), 100_000);
        assert_eq!(all.len(), 1);
        // Now they show different things.
        remember(&mut all, &[], &here, 110_000);
        assert!(all.is_empty());
        // It never holds more than the limit.
        all = (0..PAIRS as i64 * 2).map(|n| (format!("x|{n}"), Together { since: n, last: 110_000 })).collect();
        all.insert("y|z".into(), Together { since: -1, last: 110_000 });
        remember(&mut all, &pair, &here, 110_001);
        assert_eq!(all.len(), PAIRS);
    }

    #[test]
    fn what_a_guide_says_about_a_channel() {
        let now = 1_800_000_000;
        let day = chrono::DateTime::from_timestamp(now, 0).unwrap();
        let old = (day - chrono::Duration::days(40)).format("%b %-d");
        let at = |h: i64| (day + chrono::Duration::hours(h)).format("%Y%m%d%H%M%S +0000").to_string();
        let show = |id: &str, h: i64, title: &str, about: &str| {
            format!(
                "<programme start=\"{}\" stop=\"{}\" channel=\"{id}\"><title>{title}</title><desc>{about}</desc></programme>",
                at(h),
                at(h + 2)
            )
        };
        let mut text = "<tv>".to_string();
        for (id, name) in [("1", "Hawks vs Bears"), ("2", "Cine Uno"), ("3", "Harbor TV"), ("4", "Springfield Hawks")] {
            text += &format!("<channel id=\"{id}\"><display-name>{name}</display-name></channel>");
        }
        for h in -1..20 {
            text += &show("1", h, &format!("Hawks vs Bears @ {old} 7:00 PM"), "");
            text += &show("2", h, "La casa", "Una familia busca un lugar para vivir cerca del puerto con sus hijos.");
            text += &show("3", h, "The House", "A family looks for a place to live by the harbor with their children.");
            // Names and times aren't another language.
            text += &show(
                "4",
                h,
                "Hawks",
                "Hawks (21-16-3) at San Diego Bears. ESPN+, MSGSN. Thu Dec 31: 9:00 PM ET, 8:00 PM CT, 7:00 PM MT.",
            );
        }
        let mut reader = Reader::new(now);
        reader.push(text.as_bytes());
        let lineup: Vec<_> =
            [("1", "Hawks vs Bears"), ("2", "Cine Uno"), ("3", "Harbor TV"), ("4", "Springfield Hawks")]
                .map(|(n, name)| (n.to_string(), format!("id{n}"), name.to_string()))
                .into();
        let (_, learned) = reader.finish(&lineup);
        assert_eq!(learned.finished, HashSet::from(["id1".to_string()]));
        assert_eq!(learned.foreign, HashSet::from(["id2".to_string()]));
    }
}
