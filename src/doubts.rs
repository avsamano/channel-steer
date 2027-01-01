//! Notices channels that probably have another channel's guide in Dispatcharr. Everything here goes
//! by what the guide says is on, so those channels aren't trusted. Nothing in Dispatcharr changes.

use crate::config::Config;
use crate::copies::{self, Group, Picture};
use crate::listing::norm;
use crate::locals::{is_station, network_of};
use crate::order::{copy_of, is_empty};
use crate::pairs::{Compared, pair_key};
use crate::probe::is_for_a_game;
use crate::teams;
use crate::web::App;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

const FILE: &str = "guides.json";
/// Answers are kept for this many channels.
const ANSWERS: usize = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// Something doesn't add up, so other channels are used first.
    Unsure,
    /// It's another channel's guide, so it isn't used at all.
    Wrong,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Doubt {
    pub level: Level,
    pub why: String,
    /// The channel it really is, if the pictures matched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub real: Option<String>,
}

impl Doubt {
    fn new(level: Level, why: impl Into<String>) -> Self {
        Self { level, why: why.into(), real: None }
    }
}

/// Someone's answer, and the guide entry it was about.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    pub right: bool,
    entry: String,
}

/// A channel's entry in Dispatcharr's guide.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Entry {
    id: String,
    name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct State {
    /// By channel ID, like the rest.
    #[serde(default)]
    answers: HashMap<String, Answer>,
    #[serde(default)]
    found: HashMap<String, Doubt>,
    /// Channels whose guide turned out to be right, and the one whose picture showed it.
    #[serde(default)]
    cleared: HashMap<String, String>,
    #[serde(skip)]
    entries: HashMap<String, Entry>,
    /// Pairs to compare: a channel that may be the real one, and the one in doubt.
    #[serde(skip)]
    suspects: Vec<(String, String)>,
}

pub struct Doubts {
    file: PathBuf,
    state: Mutex<State>,
}

/// How many channels to compare one with, for its name and for its guide.
const TRIES: usize = 3;
const SUSPECTS: usize = 200;

/// A channel and the guide it has.
struct Known<'a> {
    id: &'a str,
    name: &'a str,
    /// What copies of it are called too.
    same: String,
    /// The one team it's named after, if that's all it is.
    team: Option<String>,
    entry: &'a Entry,
}

/// The team a channel like "Los Angeles Lakers" or "NBA - Los Angeles Lakers" is for.
fn team_of(name: &str) -> Option<String> {
    let named = teams::named(&norm(name)).filter(|n| n.full && n.teams.len() == 1)?;
    let team = named.teams.into_iter().next()?;
    let (league, full) = team.split_once(':')?;
    let rest = norm(name).replace("la ", "los angeles ").replace("ny ", "new york ").replace(full, " ");
    rest.split(' ').all(|w| w.is_empty() || w == league || is_vague(w)).then(|| team.clone())
}

/// A name without words like "Network" and "HD", which are often left out.
fn gist(name: &str) -> String {
    copy_of(name).split(' ').filter(|w| !is_vague(w)).collect::<Vec<_>>().join(" ")
}

impl<'a> Known<'a> {
    fn new(id: &'a str, name: &'a str, entry: &'a Entry) -> Self {
        Self { id, name, same: gist(name), team: team_of(name), entry }
    }

    /// The channels this one may be, going by its name and by its guide.
    fn candidates<'b>(&self, all: &'b [Known<'b>]) -> (Vec<&'b Known<'b>>, Vec<&'b Known<'b>>) {
        // Stations in different cities can have one name.
        let local = is_station(self.name) || network_of(self.name).is_some();
        let named = |k: &&Known| {
            !local && !self.same.is_empty() && k.same == self.same || self.team.is_some() && k.team == self.team
        };
        let (guide, team) = (gist(&self.entry.name), team_of(&self.entry.name));
        let guided = |k: &&Known| {
            !self.entry.id.is_empty() && k.entry.id == self.entry.id
                || !guide.is_empty() && network_of(&self.entry.name).is_none() && k.same == guide
                || team.is_some() && k.team == team
        };
        (all.iter().filter(named).take(TRIES).collect(), all.iter().filter(guided).take(TRIES).collect())
    }
}

/// Channels that go by another name than their guide does.
const RENAMED: &[(&str, &str)] = &[("ms now", "msnbc")];

/// Words that don't say which channel it is.
fn is_vague(word: &str) -> bool {
    const VAGUE: &str = " hd fhd uhd sd 4k 1080p 720p raw hevc h d a us usa uk ca the tv channel channels network \
        networks local locals east west backup alt feed and of ";
    VAGUE.contains(&format!(" {word} "))
}

/// Whether a guide with this name and ID can belong to a channel with this name.
pub fn judge(channel: &str, guide: &str, guide_id: &str) -> Option<Doubt> {
    // A game's channel and its guide change names from one day to the next, and not always together.
    if is_empty(channel) || is_empty(guide) || is_for_a_game(channel) || is_for_a_game(guide) {
        return None;
    }
    let (a, b, id) = (norm(channel), norm(guide), norm(guide_id));
    if let (Some(x), Some(y)) = (teams::named(&a), teams::named(&b))
        && (x.full || y.full)
        && x.teams.is_disjoint(&y.teams)
    {
        return Some(Doubt::new(Level::Wrong, format!("The guide is for another team, {guide}")));
    }
    let words = |s: &str| s.split(' ').filter(|w| !w.is_empty() && !is_vague(w)).map(String::from).collect();
    let (x, y): (HashSet<String>, HashSet<String>) = (words(&a), words(&b));
    // With nothing to go on, it gets the benefit of the doubt.
    if x.is_empty() || b.is_empty() || !x.is_disjoint(&y) {
        return None;
    }
    let joined = |s: &str| s.replace(' ', "");
    // "FS1" for "Fox Sports 1".
    let initials = |s: &str| -> String {
        s.split(' ')
            .map(|w| if w.starts_with(|c: char| c.is_ascii_digit()) { w } else { w.get(..1).unwrap_or(w) })
            .collect()
    };
    let (all_a, all_b) = (joined(&a), joined(&b) + &joined(&id));
    let inside =
        |words: &HashSet<String>, all: &str| words.iter().any(|w| w.chars().count() > 2 && all.contains(w.as_str()));
    // With and without words like "HD".
    let plain = |s: &str| s.split(' ').filter(|w| !is_vague(w)).collect::<Vec<_>>().join(" ");
    let short =
        |s: &str, of: &str| s.split(' ').any(|w| w.len() > 1 && (w == initials(of) || w == initials(&plain(of))));
    // A station's guide often goes by its call letters, which say nothing about the name.
    let station = || {
        static CALL_LETTERS: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\b[KW][A-Z]{2,3}(DT\d?|TV|LD|CD)?\b").unwrap());
        let network =
            |words: &HashSet<String>| ["abc", "cbs", "nbc", "fox", "cw", "pbs"].iter().any(|n| words.contains(*n));
        CALL_LETTERS.is_match(guide) && !(network(&x) && network(&y))
    };
    let renamed = RENAMED.iter().any(|(m, n)| a.contains(m) && b.contains(n) || a.contains(n) && b.contains(m));
    if inside(&x, &all_b) || inside(&y, &all_a) || short(&a, &b) || short(&b, &a) || renamed || station() {
        return None;
    }
    Some(Doubt::new(Level::Unsure, format!("Its guide is called {guide}, which doesn't look like its name")))
}

/// Channels whose picture doesn't match the others with their guide, when some of those do match
/// each other. Also says which ones match, since their guides have to be right.
fn by_picture(
    groups: &[Group],
    compared: &HashMap<String, Compared>,
) -> (HashSet<String>, HashMap<String, Vec<String>>) {
    let (mut odd, mut matching) = (HashSet::new(), HashMap::<String, Vec<String>>::new());
    for g in groups {
        let look = |a: &str, b: &str| copies::picture(compared.get(&pair_key(a, b)));
        for a in g {
            let with = |want: Picture| -> Vec<&str> {
                g.iter().map(|b| b.id.as_str()).filter(|b| *b != a.id && look(&a.id, b) == want).collect()
            };
            let same = with(Picture::Matches);
            if !same.is_empty() {
                matching.insert(a.id.clone(), same.iter().map(|s| s.to_string()).collect());
                continue;
            }
            let settled = |b: &str| g.iter().any(|c| c.id != b && look(b, &c.id) == Picture::Matches);
            if with(Picture::Differs).into_iter().any(settled) {
                odd.insert(a.id.clone());
            }
        }
    }
    (odd, matching)
}

impl Doubts {
    pub fn load(cfg: &Config) -> Self {
        let file = PathBuf::from(&cfg.data_dir).join(FILE);
        let state = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { file, state: Mutex::new(state) }
    }

    pub fn of(&self, id: &str) -> Option<Doubt> {
        self.state.lock().unwrap().found.get(id).cloned()
    }

    pub fn answer(&self, id: &str) -> Option<Answer> {
        self.state.lock().unwrap().answers.get(id).cloned()
    }

    pub fn all(&self) -> HashMap<String, Doubt> {
        self.state.lock().unwrap().found.clone()
    }

    /// The channel whose picture showed that this one's guide is right, though its name is off.
    pub fn cleared_by(&self, id: &str) -> Option<String> {
        self.state.lock().unwrap().cleared.get(id).cloned()
    }

    #[doc(hidden)]
    pub fn set_real(&self, id: &str, real: &str) {
        let doubt = Doubt { real: Some(real.into()), ..Doubt::new(Level::Wrong, "Its picture matches") };
        self.state.lock().unwrap().found.insert(id.into(), doubt);
    }

    /// Pairs to compare, to find out what channels really are. The one in doubt is last.
    pub fn suspects(&self) -> Vec<(String, String)> {
        self.state.lock().unwrap().suspects.clone()
    }

    /// Channels that turned out to be another one, by the one they really are.
    pub fn backups(&self) -> HashMap<String, Vec<String>> {
        let mut out: HashMap<String, Vec<String>> = HashMap::new();
        for (id, d) in &self.state.lock().unwrap().found {
            if let Some(real) = &d.real {
                out.entry(real.clone()).or_default().push(id.clone());
            }
        }
        out.values_mut().for_each(|ids| ids.sort());
        out
    }

    pub fn is_wrong(&self, id: &str) -> bool {
        self.state.lock().unwrap().found.get(id).is_some_and(|d| d.level == Level::Wrong)
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state.lock().unwrap();
        let now = |s: &State| (s.answers.clone(), s.found.clone(), s.cleared.clone());
        let before = now(&state);
        change(&mut state);
        if before != now(&state) {
            let text = serde_json::to_vec(&*state).unwrap_or_default();
            if let Err(e) = std::fs::write(&self.file, text) {
                log::warn!("couldn't save which guides look wrong: {e}");
            }
        }
    }

    /// Reads which guide entry each channel has now.
    pub async fn read(&self, app: &App) -> Result<(), String> {
        let sources = app.api.guide_sources().await?;
        let text = |v: &serde_json::Value| v.as_str().unwrap_or("").to_string();
        let entries: HashMap<String, Entry> = sources
            .channels
            .iter()
            .map(|(id, e)| (id.clone(), Entry { id: text(&e["id"]), name: text(&e["name"]) }))
            .collect();
        self.change(|s| {
            // An answer is about one guide. If Dispatcharr has given the channel another, it's over.
            s.answers.retain(|id, a| entries.get(id).is_some_and(|e| e.id == a.entry));
            s.entries = entries;
        });
        self.update(app).await
    }

    /// Someone looked. None takes it back.
    pub async fn say(&self, app: &App, id: &str, right: Option<bool>) -> Result<(), String> {
        if self.state.lock().unwrap().entries.is_empty() {
            self.read(app).await?;
        }
        self.change(|s| {
            s.answers.remove(id);
            if let (Some(right), Some(e)) = (right, s.entries.get(id))
                && s.answers.len() < ANSWERS
            {
                s.answers.insert(id.into(), Answer { right, entry: e.id.clone() });
            }
        });
        self.update(app).await
    }

    /// Looks again, with the entries from the last time they were read.
    pub async fn update(&self, app: &App) -> Result<(), String> {
        let lineup = app.api.lineup(None).await?;
        let (hidden, lookalikes) = (app.combined.would_hide(), app.finder.lookalikes());
        let (odd, matching) = by_picture(&app.finder.known(), &app.checker.pairs.all());
        let compared = app.checker.pairs.all();
        self.change(|s| {
            if s.entries.is_empty() {
                return;
            }
            let named: HashMap<&str, Option<Doubt>> = lineup
                .iter()
                .filter_map(|(id, name)| s.entries.get(id).map(|e| (id.as_str(), judge(name, &e.name, &e.id))))
                .collect();
            let fine = |id: &String| named.get(id.as_str()).is_some_and(|d| d.is_none());
            let judged = |id: &str| -> Option<Doubt> {
                let by_name = named.get(id)?;
                match (s.answers.get(id), by_name) {
                    (Some(a), _) if a.right => None,
                    (Some(_), _) => Some(Doubt::new(Level::Wrong, "You said its guide is wrong")),
                    (_, Some(d)) if d.level == Level::Wrong => Some(d.clone()),
                    // A channel that's sure to have this guide shows the same thing.
                    (_, Some(_)) if matching.get(id).is_some_and(|m| m.iter().any(fine)) => None,
                    (_, Some(d)) => Some(d.clone()),
                    (_, None) if odd.contains(id) => {
                        Some(Doubt::new(Level::Unsure, "Its picture doesn't match other channels with the same guide"))
                    }
                    _ => None,
                }
            };
            let mut found: HashMap<String, Doubt> =
                lineup.iter().filter_map(|(id, _)| Some((id.clone(), judged(id)?))).collect();
            let trusted: Vec<Known> = lineup
                .iter()
                .filter(|(id, name)| !found.contains_key(id) && !is_empty(name) && !is_for_a_game(name))
                // One that stands in for its copies is enough.
                .filter(|(id, _)| !hidden.contains_key(id))
                .filter_map(|(id, name)| Some(Known::new(id, name, s.entries.get(id)?)))
                .collect();
            let names: HashMap<&str, &str> = lineup.iter().map(|(id, n)| (id.as_str(), n.as_str())).collect();
            let (mut suspects, mut cleared) = (vec![], HashMap::new());
            // The ones that a copy with the same schedule already vouched for.
            for (id, with) in matching.iter().filter(|(id, _)| !found.contains_key(*id) && !fine(id)) {
                if let Some(name) = with.iter().find(|w| fine(w)).and_then(|w| names.get(w.as_str())) {
                    cleared.insert(id.clone(), name.to_string());
                }
            }
            let mut doubted: Vec<String> = found.keys().cloned().collect();
            doubted.sort();
            for id in doubted {
                let Some(me) = names.get(id.as_str()).zip(s.entries.get(&id)).map(|(n, e)| Known::new(&id, n, e))
                else {
                    continue;
                };
                if is_empty(me.name) || is_for_a_game(me.name) {
                    continue;
                }
                let (by_name, mut by_guide) = me.candidates(&trusted);
                // Much the same schedule can be the same guide, even if it goes by another name.
                for like in lookalikes.get(&id).into_iter().flatten() {
                    let known = trusted.iter().find(|k| k.id == like);
                    if let Some(k) = known.filter(|k| by_guide.len() < TRIES && !by_guide.iter().any(|g| g.id == k.id))
                    {
                        by_guide.push(k);
                    }
                }
                let real = |list: &[&Known]| {
                    let same = |k: &&&Known| copies::picture(compared.get(&pair_key(k.id, &id))) == Picture::Matches;
                    list.iter().find(same).map(|k| (k.id.to_string(), k.name.to_string()))
                };
                let said = s.answers.contains_key(&id);
                match (real(&by_name), real(&by_guide)) {
                    (Some((real, name)), None) => {
                        let start = if said { "You said its guide is wrong, and its" } else { "Its" };
                        let why = format!("{start} picture matches {name}");
                        found.insert(id.clone(), Doubt { level: Level::Wrong, why, real: Some(real) });
                    }
                    // Only its name is off.
                    (None, Some((_, name))) if !said => {
                        found.remove(&id);
                        cleared.insert(id.clone(), name);
                    }
                    _ => {}
                }
                suspects.extend(by_name.iter().chain(&by_guide).map(|k| (k.id.to_string(), id.clone())));
            }
            suspects.truncate(SUSPECTS);
            (s.found, s.cleared, s.suspects) = (found, cleared, suspects);
        });
        Ok(())
    }

    pub async fn run(self: Arc<Self>, app: Arc<App>) {
        let mut quiet = crate::quiet::Quiet::default();
        let mut last: Option<(String, Instant)> = None;
        loop {
            let work = async {
                let guide = app.api.guide_updated().await?;
                let old = |(g, at): &(String, Instant)| {
                    guide.as_ref().is_some_and(|now| now != g) || at.elapsed() > Duration::from_secs(3600)
                };
                if last.as_ref().is_none_or(old) {
                    self.read(&app).await?;
                    last = Some((guide.unwrap_or_default(), Instant::now()));
                } else {
                    self.update(&app).await?;
                }
                Ok::<_, String>(())
            };
            match work.await {
                Err(e) if quiet.failed(&e, Instant::now()) => log::warn!("couldn't look for wrong guides: {e}"),
                Ok(()) if quiet.worked() => log::info!("looking for wrong guides works again"),
                _ => {}
            }
            tokio::time::sleep(Duration::from_secs(600)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copies::{Member, Sign};

    #[test]
    fn whether_a_guide_fits_its_channel() {
        let level = |c, g, id| judge(c, g, id).map(|d| d.level);
        for (channel, guide, id) in [
            ("Los Angeles Clippers", "NBA - Los Angeles Lakers", "LosAngelesLakers.nba"),
            ("LA Kings", "Sacramento Kings", ""),
            ("New York Jets", "Winnipeg Jets", ""),
        ] {
            assert_eq!(level(channel, guide, id), Some(Level::Wrong), "{channel} | {guide}");
        }
        for (channel, guide, id) in [
            ("Harbor Racing Network", "Network", "network.us"),
            ("SPRINGFIELD", "Local Networks", "local.x"),
            ("Dusk", "DUST", "dust.us"),
            ("CW Springfield", "PBS KXYZ", "kxyz.us"),
        ] {
            assert_eq!(level(channel, guide, id), Some(Level::Unsure), "{channel} | {guide}");
        }
        for (channel, guide, id) in [
            ("FS1", "Fox Sports 1", "foxsports1.us"),
            ("TCM", "Turner Classic Movies", ""),
            ("Turner Classic Movies HD", "TCM", ""),
            ("MS NOW", "MSNBC", "msnbc.us"),
            ("US: HBO", "HBO East", ""),
            ("ActionMax", "Action Max", ""),
            ("Clippers @ Hornets", "LA Clippers @ Charlotte Hornets", ""),
            ("Sportsnet LA Lakers", "Spectrum Sportsnet Lakers", ""),
            ("LA Clippers", "Los Angeles Clippers", ""),
            ("Atlanta Hawks", "FanDuel Sports Atlanta", ""),
            ("NBC (Springfield)", "WXYZ NBC 4", ""),
            ("Channel", "Anything", ""),
            ("FOX 13 (Springfield)", "WXYZDT2", ""),
            ("No Event Scheduled", ":Harbor+ 45", ""),
            ("Hawks @ Bears", "Los Angeles Lakers", ""),
            ("PPV EVENT 02", "Lakes vs Rivers", ""),
            ("HGTV", "", ""),
        ] {
            assert_eq!(level(channel, guide, id), None, "{channel} | {guide}");
        }
    }

    #[test]
    fn the_odd_one_out_has_the_wrong_guide() {
        let group: Group =
            ["a", "b", "c", "d"].map(|i| Member { id: i.into(), name: i.into(), sign: Sign::Same }).into();
        let said = |same| Compared { said: Some(same), ..Default::default() };
        let mut compared = HashMap::from([(pair_key("a", "c"), said(false))]);
        // With only two that differ, it could be either one.
        assert!(by_picture(std::slice::from_ref(&group), &compared).0.is_empty());
        compared.insert(pair_key("a", "b"), said(true));
        let (odd, matching) = by_picture(&[group], &compared);
        assert_eq!(odd, HashSet::from(["c".to_string()]));
        assert_eq!(matching["b"], ["a"]);
    }

    #[test]
    fn who_a_channel_may_really_be() {
        let entry = |id: &str, name: &str| Entry { id: id.into(), name: name.into() };
        let (lakers, clippers, network, harbor) = (
            entry("lal", "NBA - Los Angeles Lakers"),
            entry("lac", "LA Clippers"),
            entry("net", "Lake Network"),
            entry("harbor", "Harbor Racing"),
        );
        let all = [
            Known::new("1", "LA Clippers HD", &clippers),
            Known::new("2", "Los Angeles Lakers", &lakers),
            Known::new("3", "Sportsnet LA Lakers", &lakers),
            Known::new("4", "Harbor Racing HD", &harbor),
            Known::new("5", "Lake Network", &network),
            Known::new("6", "NBC (Springfield)", &network),
        ];
        let of = |name: &str, entry: &Entry| {
            let me = Known::new("x", name, entry);
            let (a, b) = me.candidates(&all);
            (a.iter().map(|k| k.id).collect::<String>(), b.iter().map(|k| k.id).collect::<String>())
        };
        assert_eq!(of("Los Angeles Clippers", &lakers), ("1".into(), "23".into()));
        assert_eq!(of("Harbor Racing Network", &network), ("4".into(), "56".into()));
        // A station could be from anywhere.
        assert_eq!(of("NBC (Springfield)", &entry("", "Else")).0, "");
        assert_eq!(team_of("Sportsnet LA Lakers"), None);
    }
}
