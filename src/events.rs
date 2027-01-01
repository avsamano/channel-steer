//! Event channels: a few extra channels at the top of the guide that list each live game once.
//!
//! The guide says which channels carry a game and when. Each game gets a place on one of the
//! event channels, and opening that channel redirects to a real one that has the game.

use crate::config::Config;
use crate::listing::{Freshness, Listing, norm};
use crate::matcher::{Rules, Sides, Verdict, compare, is_backup, is_main_feed, is_uhd, sides};
use crate::sport::sport_of;
use chrono::{DateTime, Duration, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

/// Channels kept for one event. Nobody picks again this many times.
pub const MAX_CHANNELS: usize = 30;
/// Games run late, and people tune in early.
const LATE: i64 = 60;
const EARLY: i64 = 30;
/// How long the guide keeps listing a game after its listed end, if nothing else starts.
const OVERTIME: i64 = 30;
/// The first of the event channels for games in 4K. They only ever have those.
pub const UHD: usize = 500;
const PREFIX: &str = "00000000-e7e4-4000-8000-";

/// A listing that might be a live game.
#[derive(Clone, Debug)]
pub struct Candidate {
    /// The guide's ID for the channel.
    pub guide_id: String,
    pub item: Listing,
    pub icon: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub slot: usize,
    pub start: DateTime<Utc>,
    pub stop: DateTime<Utc>,
    pub title: String,
    /// What kind of game it is, like "NHL Hockey".
    pub label: String,
    /// A short name and symbol for the sport, like "NHL". Schedules saved before this don't have it.
    #[serde(default)]
    pub sport: String,
    #[serde(default)]
    pub symbol: String,
    pub about: String,
    pub icon: Option<String>,
    /// The teams, for finding the same game after the guide changes.
    pub key: String,
    /// Channel IDs and names, best first.
    pub channels: Vec<(String, String)>,
}

impl Event {
    /// The title with its sport, like "NHL: Rangers at Bruins". Jellyfin's TV guide shows nothing
    /// else. The symbol stays out, because some TV apps, like Roku's, show a square for it.
    pub fn full_title(&self) -> String {
        let named =
            self.sport.is_empty() || format!(" {} ", norm(&self.title)).contains(&format!(" {} ", norm(&self.sport)));
        let title = if named { self.title.clone() } else { format!("{}: {}", self.sport, self.title) };
        if self.slot >= UHD { format!("{title} (4K)") } else { title }
    }
}

/// A channel in the lineup: its number, ID, and name.
pub type Row = (String, String, String);

pub fn channel_id(slot: usize) -> String {
    format!("{PREFIX}{:012}", slot + 1)
}

pub fn slot_of(channel: &str) -> Option<usize> {
    channel.strip_prefix(PREFIX)?.parse::<usize>().ok()?.checked_sub(1)
}

pub fn channel_name(slot: usize) -> String {
    if slot >= UHD { format!("4K Event {}", slot - UHD + 1) } else { format!("Live Event {}", slot + 1) }
}

/// True for a live game worth listing, not a replay or the pregame show.
pub fn wanted(item: &Listing, now: DateTime<Utc>) -> bool {
    let (Some(start), Some(end)) = (item.start, item.end) else { return false };
    end > now
        && end - start <= Duration::hours(8)
        && is_main_feed(item)
        && item.says_live()
        && item.freshness() == Freshness::Live
}

struct Member {
    item: Listing,
    icon: Option<String>,
    id: String,
    /// Lower is better.
    order: (bool, bool, usize),
}

struct Game {
    sides: Sides,
    members: Vec<Member>,
}

impl Game {
    fn start(&self) -> DateTime<Utc> {
        self.members[0].item.start.unwrap_or_default()
    }

    fn end(&self) -> DateTime<Utc> {
        self.members[0].item.end.unwrap_or_default()
    }

    /// The times most channels agree on, since some include the pregame show.
    fn times(&self) -> (DateTime<Utc>, DateTime<Utc>) {
        let mut count: HashMap<_, usize> = HashMap::new();
        for m in &self.members {
            *count.entry((m.item.start.unwrap_or_default(), m.item.end.unwrap_or_default())).or_default() += 1;
        }
        count.into_iter().max_by_key(|(t, n)| (*n, std::cmp::Reverse(*t))).map(|(t, _)| t).unwrap_or_default()
    }
}

/// The game's name, and what's left of the title: "Rangers at Bruins" and "NHL Hockey".
fn names(item: &Listing, sides: &Sides) -> (String, String) {
    if sides.is_titled() {
        // "WWE NXT", or "UFC 330" with "Main Card" after it.
        let more = if item.sub_title.is_empty() { String::new() } else { format!(" - {}", item.sub_title) };
        (format!("{}{more}", item.title), String::new())
    } else if sides.named_in(&item.sub_title) {
        (item.sub_title.clone(), item.title.clone())
    } else if sides.named_in(&item.title) {
        (item.title.clone(), item.sub_title.clone())
    } else {
        (sides.to_string(), item.title.clone())
    }
}

/// "Live: College Basketball" and "🔴 LIVE: Basketball".
static LIVE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\W*live\W+").unwrap());

fn games(candidates: Vec<Candidate>, lineup: &[Row], rules: Rules) -> Vec<Game> {
    let by_number: HashMap<&str, usize> = lineup.iter().enumerate().map(|(i, r)| (r.0.as_str(), i)).collect();
    let mut by_name: HashMap<String, usize> = HashMap::new();
    for (i, r) in lineup.iter().enumerate() {
        by_name.entry(norm(&r.2)).or_insert(i);
    }
    let mut found: Vec<Game> = vec![];
    for c in candidates {
        // The guide uses channel numbers for its IDs unless its address asks for something else.
        // Several channels can have one name, so the number comes first when the name agrees.
        let (name, number) = (norm(&c.item.channel), by_number.get(c.guide_id.as_str()));
        let row = number.filter(|i| norm(&lineup[**i].2) == name).or_else(|| by_name.get(&name)).or(number);
        let (Some(&row), Some(sides)) = (row, sides(&c.item)) else { continue };
        let member = Member {
            id: lineup[row].1.clone(),
            order: (is_uhd(&c.item), is_backup(&c.item), row),
            icon: c.icon,
            item: c.item,
        };
        let near =
            |g: &Game| (g.start() - member.item.start.unwrap_or_default()).num_minutes().abs() <= rules.tolerance_min;
        // Comparing listings is slow, so only do it when the teams already match.
        let home = found.iter_mut().find(|g| {
            near(g)
                && g.sides.same(&sides)
                && (sides.is_titled() || compare(&g.members[0].item, &member.item, rules).verdict == Verdict::Same)
        });
        match home {
            Some(g) => g.members.push(member),
            None => found.push(Game { sides, members: vec![member] }),
        }
    }

    // A Spanish or 4K version of a game is still the same game, so list only the main one.
    found.sort_by_key(|g| (!g.members[0].item.is_english(), std::cmp::Reverse(g.members.len()), g.start()));
    let mut games: Vec<Game> = vec![];
    for g in found {
        // Some West Coast stations show an evening game hours later and still call it live.
        let delayed = |k: &Game| {
            let gap = g.start() - k.end();
            g.sides.plays_once_a_day() && k.sides.same(&g.sides) && gap >= Duration::zero() && gap < Duration::hours(12)
        };
        if games.iter().any(delayed) {
            continue;
        }
        let twin = games.iter_mut().find(
            |k| // Two teams can't be in two games at once, so overlapping listings are one game.
            k.sides.same(&g.sides)
                && ((k.start() - g.start()).num_minutes().abs() <= rules.tolerance_min
                    || (k.start() < g.end() && g.start() < k.end())),
        );
        match twin {
            // In the same language, it can still be a fallback.
            Some(k) if k.members[0].item.is_english() == g.members[0].item.is_english() => k.members.extend(g.members),
            Some(_) => {}
            None => games.push(g),
        }
    }
    games
}

/// A game, whether it's a favorite, whether it's in a big league, and how many channels have it.
pub type Found = (bool, bool, usize, Event);

/// The games in the guide, with the ones that matter most first. None has a place yet.
pub fn found(candidates: Vec<Candidate>, lineup: &[Row], favorites: &[String], rules: Rules) -> Vec<Found> {
    let mut found: Vec<Found> = games(candidates, lineup, rules)
        .into_iter()
        .map(|mut g| {
            let (start, stop) = g.times();
            g.members.sort_by_key(|m| m.order);
            let best = &g.members[0];
            let (title, label) = names(&best.item, &g.sides);
            let mut channels: Vec<(String, String)> = vec![];
            for m in &g.members {
                if !channels.iter().any(|(id, _)| *id == m.id) {
                    channels.push((m.id.clone(), m.item.channel.clone()));
                }
            }
            let carried = channels.len();
            let text = norm(&format!("{title} {}", g.sides));
            // What the listings say it is, then their categories and descriptions.
            let each = |text: fn(&Listing) -> String| {
                g.members.iter().take(MAX_CHANNELS).map(|m| text(&m.item)).collect::<Vec<_>>().join(" | ")
            };
            let texts = [
                label.clone(),
                title.clone(),
                each(|i| format!("{} {}", i.title, i.sub_title)),
                each(|i| i.categories.join(" ")),
                each(|i| i.description.clone()),
            ];
            let sport = sport_of(g.sides.league(), &texts);
            let label = LIVE.replace(&label, "").into_owned();
            let favorite = favorites.iter().any(|f| format!(" {text} ").contains(&format!(" {f} ")));
            let event = Event {
                slot: 0,
                start,
                stop,
                title,
                label,
                symbol: sport.as_ref().map_or("", |s| s.symbol).into(),
                sport: sport.map(|s| s.name).unwrap_or_default(),
                about: g
                    .members
                    .iter()
                    .map(|m| &m.item.description)
                    .find(|d| !d.is_empty())
                    .cloned()
                    .unwrap_or_default(),
                icon: g.members.iter().find_map(|m| m.icon.clone()),
                key: g.sides.key(),
                channels,
            };
            (favorite, g.sides.is_pro(), carried, event)
        })
        .collect();
    // Favorites, then the big leagues, then whatever the most channels carry.
    found.sort_by(|a, b| (b.0, b.1, b.2).cmp(&(a.0, a.1, a.2)).then_with(|| a.3.start.cmp(&b.3.start)));
    found
}

/// Lays games out on these event channels, keeping earlier places so recordings stay right.
pub fn place(found: Vec<Found>, before: &[Event], slots: Range<usize>, now: DateTime<Utc>) -> Vec<Event> {
    // A game that may be in overtime. Guides stop listing it at its scheduled end, unless they
    // were updated with a later one.
    let over = |b: &&Event| {
        let same = |e: &Event| e.key == b.key && (e.start - b.start).num_minutes().abs() < 240;
        b.stop <= now
            && now - b.stop < Duration::minutes(LATE)
            && slots.contains(&b.slot)
            && !found.iter().any(|(_, _, _, e)| same(e))
    };
    let mut placed: Vec<Event> = before.iter().filter(over).cloned().collect();
    let free = |placed: &[Event], slot: usize, e: &Event| {
        !placed.iter().any(|p| p.slot == slot && p.start < e.stop && e.start < p.stop)
    };
    // Games that shouldn't lose their place to anything smaller.
    let mut major: HashSet<_> = placed.iter().map(|e| (e.key.clone(), e.start)).collect();
    let mut waiting = vec![];
    // How badly an event would crowd its neighbors, starting with the games that matter most.
    let crowding = |placed: &[Event], major: &HashSet<(String, DateTime<Utc>)>, slot: usize, e: &Event| {
        let (mut big, mut small) = (0, 0);
        for p in placed.iter().filter(|p| p.slot == slot) {
            let (first, next) = if p.start < e.start { (p, e) } else { (e, p) };
            let short = LATE - (next.start - first.stop).num_minutes();
            if short > 0 && major.contains(&(first.key.clone(), first.start)) {
                big += short;
            } else if short > 0 {
                small += short;
            }
        }
        (big, small)
    };
    for (favorite, pro, _, event) in found {
        if favorite || pro {
            major.insert((event.key.clone(), event.start));
        }
        let gap = |b: &Event| (b.start - event.start).num_minutes().abs();
        let old = before
            .iter()
            .filter(|b| b.key == event.key && gap(b) < 240 && slots.contains(&b.slot))
            .min_by_key(|b| gap(b))
            .map(|b| b.slot)
            .filter(|s| free(&placed, *s, &event))
            // Once it has started, it stays where people found it.
            .filter(|s| event.start <= now || crowding(&placed, &major, *s, &event) == (0, 0));
        match old {
            Some(slot) => placed.push(Event { slot, ..event }),
            None => waiting.push(event),
        }
    }
    for event in waiting {
        let room = slots.clone().filter(|s| free(&placed, *s, &event));
        if let Some(slot) = room.min_by_key(|s| (crowding(&placed, &major, *s, &event), *s)) {
            placed.push(Event { slot, ..event });
            continue;
        }
        // Full. A big game takes the place of smaller ones, but not of one that already started
        // unless there's no other way.
        let is_major = |e: &Event| major.contains(&(e.key.clone(), e.start));
        if !is_major(&event) {
            continue;
        }
        let in_the_way = |slot: usize| {
            placed.iter().filter(|p| p.slot == slot && p.start < event.stop && event.start < p.stop).collect::<Vec<_>>()
        };
        let slot = slots
            .clone()
            .filter(|s| !in_the_way(*s).iter().any(|e| is_major(e)))
            .min_by_key(|s| (in_the_way(*s).iter().any(|e| e.start <= now), in_the_way(*s).len(), *s));
        if let Some(slot) = slot {
            placed.retain(|p| p.slot != slot || p.start >= event.stop || event.start >= p.stop);
            placed.push(Event { slot, ..event });
        }
    }
    placed.sort_by_key(|e| (e.start, e.slot));
    placed
}

/// When a game leaves the guide: a while after its listed end, or when the next one starts.
fn listed_until(events: &[Event], e: &Event) -> DateTime<Utc> {
    let next = events.iter().filter(|n| n.slot == e.slot && n.start > e.start).map(|n| n.start).min();
    let late = e.stop + Duration::minutes(OVERTIME);
    next.map_or(late, |n| n.min(late)).max(e.stop)
}

/// What an event channel is for right now, allowing for early viewers and games that run late.
pub fn current(events: &[Event], slot: usize, now: DateTime<Utc>) -> Option<&Event> {
    let mine = || events.iter().filter(|e| e.slot == slot);
    mine()
        .find(|e| e.start <= now && now < e.stop)
        // The guide still lists this one, so it's what people expect.
        .or_else(|| mine().find(|e| e.stop <= now && now < listed_until(events, e)))
        .or_else(|| {
            mine().filter(|e| e.start > now && e.start - now <= Duration::minutes(EARLY)).min_by_key(|e| e.start)
        })
        .or_else(|| mine().filter(|e| e.stop <= now && now - e.stop <= Duration::minutes(LATE)).max_by_key(|e| e.stop))
}

/// Without emoji, which some TV apps show as squares.
fn plain(text: &str) -> String {
    static EMOJI: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"[\x{1F000}-\x{1FAFF}\x{2600}-\x{27BF}\x{2B00}-\x{2BFF}\x{FE0F}\x{200D}\x{20E3}\x{E0020}-\x{E007F}]",
        )
        .unwrap()
    });
    EMOJI.replace_all(text, "").split_whitespace().collect::<Vec<_>>().join(" ")
}

fn encode(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The event channels and their listings, to go before the guide's last line.
pub fn xml(events: &[Event], numbers: &[(usize, Option<String>)]) -> String {
    let mut out = String::new();
    for (slot, number) in numbers {
        if let Some(number) = number {
            let _ = write!(
                out,
                "  <channel id=\"{number}\">\n    <display-name>{}</display-name>\n  </channel>\n",
                channel_name(*slot)
            );
        }
    }
    let time = |t: DateTime<Utc>| t.format("%Y%m%d%H%M%S +0000");
    for e in events {
        let number = numbers.iter().find(|(slot, _)| *slot == e.slot).and_then(|(_, n)| n.as_ref());
        let Some(number) = number else { continue };
        let on: Vec<&str> = e.channels.iter().take(4).map(|(_, n)| n.as_str()).collect();
        let more = if e.channels.len() > 4 { format!(", and {} more", e.channels.len() - 4) } else { String::new() };
        let label = if e.label.is_empty() { String::new() } else { format!("{}. ", e.label) };
        let about = format!("{label}{} On {}{more}.", e.about.trim(), on.join(", "));
        let _ = write!(
            out,
            "  <programme start=\"{}\" stop=\"{}\" channel=\"{number}\">\n    <title>{}</title>\n    <desc>{}</desc>\n    <category>Sports</category>\n",
            time(e.start),
            time(listed_until(events, e)),
            encode(&plain(&e.full_title())),
            encode(&plain(&about))
        );
        if let Some(icon) = &e.icon {
            let _ = writeln!(out, "    <icon src=\"{}\" />", encode(icon));
        }
        out.push_str("    <live />\n  </programme>\n");
    }
    out
}

/// The schedule Jellyfin was last given. It's kept in a file so a restart doesn't lose it.
pub struct Schedule {
    file: PathBuf,
    events: Mutex<Vec<Event>>,
}

impl Schedule {
    pub fn load(cfg: &Config) -> Self {
        let file = PathBuf::from(&cfg.data_dir).join("events.json");
        let events = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { file, events: Mutex::new(events) }
    }

    pub fn events(&self) -> Vec<Event> {
        self.events.lock().unwrap().clone()
    }

    /// Replaces the schedule, so the file only ever holds one guide's worth.
    pub fn save(&self, events: Vec<Event>) {
        let part = self.file.with_extension("part");
        let saved = serde_json::to_vec(&events)
            .map_err(std::io::Error::other)
            .and_then(|b| std::fs::write(&part, b))
            .and_then(|()| std::fs::rename(&part, &self.file));
        if let Err(e) = saved {
            log::warn!("couldn't save the event schedule: {e}");
        }
        *self.events.lock().unwrap() = events;
    }
}

/// Whether an event channel has to be in the lineup. The 4K ones are often empty, so they're only
/// there when they have a game.
pub fn is_needed(slot: usize, events: &[Event], now: DateTime<Utc>) -> bool {
    slot < UHD || events.iter().any(|e| e.slot == slot && now < e.stop + Duration::minutes(LATE))
}

/// The event channels' numbers. One that a real channel already uses is left out.
pub fn numbers(cfg: &Config, lineup: &[Row]) -> Vec<(usize, Option<String>)> {
    let same = |a: &str, b: &str| match (a.parse::<f64>(), b.parse::<f64>()) {
        (Ok(a), Ok(b)) => (a - b).abs() < 1e-9,
        _ => a == b,
    };
    cfg.event_slots()
        .map(|slot| {
            let number = cfg.event_number(slot);
            (slot, (!lineup.iter().any(|r| same(&r.0, &number))).then_some(number))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn plan(
        candidates: Vec<Candidate>,
        lineup: &[Row],
        before: &[Event],
        slots: usize,
        favorites: &[String],
        rules: Rules,
        now: DateTime<Utc>,
    ) -> Vec<Event> {
        place(found(candidates, lineup, favorites, rules), before, 0..slots, now)
    }

    fn at(minutes: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000, 0).unwrap() + Duration::minutes(minutes)
    }

    fn lineup(names: &[&str]) -> Vec<Row> {
        names.iter().enumerate().map(|(i, n)| (format!("{}", i + 1), format!("id-{n}"), n.to_string())).collect()
    }

    fn listing(channel: &str, title: &str, start: i64, live: bool) -> Candidate {
        let p = json!({"id": 1, "title": title, "description": "A game.", "is_live": live,
            "start_time": at(start).to_rfc3339(), "end_time": at(start + 150).to_rfc3339()});
        Candidate { guide_id: String::new(), item: Listing::new(channel, &p), icon: None }
    }

    const RULES: Rules = Rules { tolerance_min: 75, separate_4k: true };

    fn planned(items: Vec<Candidate>, before: &[Event], slots: usize, favorites: &[&str]) -> Vec<Event> {
        let names: Vec<String> = items.iter().map(|c| c.item.channel.clone()).collect();
        let items = items.into_iter().filter(|c| wanted(&c.item, at(0))).collect();
        let favorites: Vec<String> = favorites.iter().map(|f| norm(f)).collect();
        plan(
            items,
            &lineup(&names.iter().map(String::as_str).collect::<Vec<_>>()),
            before,
            slots,
            &favorites,
            RULES,
            at(0),
        )
    }

    fn titles(events: &[Event]) -> Vec<(usize, &str)> {
        events.iter().map(|e| (e.slot, e.title.as_str())).collect()
    }

    #[test]
    fn each_game_is_listed_once_with_every_channel() {
        let events = planned(
            vec![
                listing("ABC Backup", "NBA Basketball - Miami Heat at Dallas Mavericks", 60, true),
                listing("ABC 4K", "NBA Basketball - Miami Heat at Dallas Mavericks", 60, true),
                listing("ABC", "NBA Basketball - Miami Heat at Dallas Mavericks", 60, true),
                listing("Heat TV", "Miami Heat @ Dallas Mavericks", 45, true),
                listing("Deportes", "NBA Basketball - Miami Heat at Dallas Mavericks", 60, true),
                listing("Classics", "NBA Classics - Miami Heat at Dallas Mavericks", 60, false),
                listing("ABC West", "NBA Pregame - Miami Heat at Dallas Mavericks", 30, true),
            ],
            &[],
            5,
            &[],
        );
        assert_eq!(titles(&events), [(0, "Miami Heat at Dallas Mavericks")]);
        assert_eq!((events[0].label.as_str(), events[0].start), ("NBA Basketball", at(60)));
        let on: Vec<&str> = events[0].channels.iter().map(|(_, n)| n.as_str()).collect();
        assert_eq!(on, ["ABC", "Heat TV", "ABC Backup", "ABC 4K"]);
    }

    fn evening() -> Vec<Candidate> {
        vec![
            listing("Campus", "College Basketball - Radford at Maryland", 0, true),
            listing("Ice", "NHL Hockey - Dallas Stars at Ottawa Senators", 0, true),
            listing("Ice", "NHL Hockey - Toronto Maple Leafs at Anaheim Ducks", 160, true),
            listing("Hoops", "NBA Basketball - Boston Celtics at Cleveland Cavaliers", 0, true),
        ]
    }

    #[test]
    fn favorites_come_first_and_channels_are_reused() {
        let events = planned(evening(), &[], 2, &["Cavaliers"]);
        assert_eq!(
            titles(&events),
            [
                (0, "Boston Celtics at Cleveland Cavaliers"),
                (1, "Dallas Stars at Ottawa Senators"),
                (0, "Toronto Maple Leafs at Anaheim Ducks")
            ]
        );
    }

    #[test]
    fn a_game_keeps_its_place_when_the_guide_changes() {
        let before = planned(evening(), &[], 3, &[]);
        let place = |events: &[Event], t: &str| events.iter().find(|e| e.title.contains(t)).unwrap().slot;
        let mut later = evening();
        later.insert(0, listing("Big", "NBA Basketball - Miami Heat at Dallas Mavericks", 0, true));
        later.insert(0, listing("Big 2", "NBA Basketball - Miami Heat at Dallas Mavericks", 0, true));
        let after = planned(later, &before, 4, &["Heat"]);
        for team in ["Cavaliers", "Ottawa", "Anaheim", "Maryland"] {
            assert_eq!(place(&before, team), place(&after, team), "{team}");
        }
        assert_eq!(place(&after, "Heat"), 3);
    }

    #[test]
    fn only_things_marked_live() {
        let events = planned(
            vec![
                // Shown again overnight, with yesterday's date and no live label.
                listing("Replay", "College Football - Birmingham Bowl: East Carolina vs. South Carolina", 60, false),
                listing("Hub", "Stream is live at event time only.", 60, true),
                listing("Hoops", "NBA Playback - A Look Back vs. One of Best Games", 60, true),
                listing("Fights", "UFC 330 - Main Card", 60, true),
                listing("Fights 2", "UFC 330 - Main Card", 60, true),
                listing("Talk", "UFC 330 Countdown", 60, true),
                listing("Sports Talk", "The Quick Snap", 60, true),
            ],
            &[],
            5,
            &[],
        );
        assert_eq!(titles(&events), [(0, "UFC 330 - Main Card")]);
        assert_eq!(events[0].channels.len(), 2);
    }

    #[test]
    fn overlapping_and_ranked_listings_are_one_game() {
        let one = |titles: [(&str, i64); 3]| {
            let items = titles.iter().enumerate().map(|(i, (t, at))| listing(&format!("Ch {i}"), t, *at, true));
            planned(items.collect(), &[], 5, &[]).len()
        };
        assert_eq!(
            one([
                ("College Football Playoff: Miami vs. Utah", 0),
                ("CFP Quarterfinal: Utah (Quarterfinal #1) vs. Miami", 20),
                ("Miami vs. Utah - College Football", 120)
            ]),
            1
        );
        assert_eq!(
            one([
                ("College Basketball - San Diego State at UCLA", 0),
                ("San Diego State Aztecs @ No. 11 UCLA Bruins", 0),
                ("#20 San Diego State @ #11 UCLA", 0)
            ]),
            1
        );
    }

    #[test]
    fn a_tape_delay_is_not_a_second_game() {
        let game = "NBA Basketball - Houston Rockets at Los Angeles Lakers";
        let events = planned(
            vec![
                listing("East", game, 0, true),
                listing("Johnstown Altoona State College", game, 0, true),
                listing("Seattle", game, 180, true),
                listing("Baseball", "MLB Baseball - Chicago Cubs at Milwaukee Brewers", 0, true),
                listing("Baseball", "MLB Baseball - Chicago Cubs at Milwaukee Brewers", 300, true),
            ],
            &[],
            5,
            &[],
        );
        let count = |team: &str| events.iter().filter(|e| e.title.contains(team)).count();
        assert_eq!((count("Lakers"), count("Cubs")), (1, 2));
        assert_eq!(events.iter().find(|e| e.title.contains("Lakers")).unwrap().channels.len(), 2);
    }

    #[test]
    fn early_and_late_viewers() {
        let events = planned(evening(), &[], 1, &["Cavaliers"]);
        let on = |m: i64| current(&events, 0, at(m)).map(|e| e.title.split(' ').next().unwrap());
        assert_eq!(on(-20), Some("Boston"));
        assert_eq!(on(-40), None);
        assert_eq!(on(100), Some("Boston"));
        assert_eq!(on(155), Some("Boston"));
        assert_eq!(on(160), Some("Toronto"));
        assert_eq!(on(350), Some("Toronto"));
        assert_eq!(on(400), None);
    }

    #[test]
    fn a_big_game_takes_a_small_ones_place() {
        let small = || {
            vec![
                listing("Campus 1", "College Basketball - Radford at Maryland", -30, true),
                listing("Campus 2", "College Basketball - Maine at Brown", 60, true),
                listing("Campus 3", "College Basketball - Samford at Alabama", 60, true),
            ]
        };
        let before = planned(small(), &[], 3, &[]);
        assert_eq!(before.len(), 3, "{before:?}");
        let mut later = small();
        later.push(listing("MSG", "NHL Hockey - Detroit Red Wings at New York Rangers", 60, true));
        let after = planned(later, &before, 3, &[]);
        assert_eq!(after.len(), 3);
        assert!(after.iter().any(|e| e.title.contains("Rangers")), "{after:?}");
        // The game that's already on keeps its place.
        assert!(after.iter().any(|e| e.title.contains("Radford")), "{after:?}");
    }

    #[test]
    fn ids_round_trip() {
        assert_eq!(slot_of(&channel_id(0)), Some(0));
        assert_eq!(slot_of(&channel_id(19)), Some(19));
        assert_eq!(slot_of("0000000a-0000-4000-8000-000000000001"), None);
    }

    #[test]
    fn numbers_never_take_a_real_channels_place() {
        let cfg = |first: &str| {
            Config::from_lookup(|n| match n {
                "DISPATCHARR_URL" => Some("http://tv".into()),
                "EVENT_CHANNELS" => Some("12".into()),
                "EVENT_FIRST_NUMBER" => Some(first.into()),
                _ => None,
            })
            .unwrap()
        };
        let rows = lineup(&["A", "B"]);
        let decimals: Vec<String> = numbers(&cfg(""), &rows).into_iter().filter_map(|n| n.1).collect();
        assert_eq!((decimals.len(), decimals[0].as_str(), decimals[11].as_str()), (12, "0.01", "0.12"));
        let whole = numbers(&cfg("2"), &rows);
        assert_eq!((whole[0].1.clone(), whole[1].1.as_deref()), (None, Some("3")));
    }

    #[test]
    fn the_saved_schedule_is_replaced_not_added_to() {
        let dir = std::env::temp_dir().join("channel-steer-events-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = Config::from_lookup(|n| match n {
            "DISPATCHARR_URL" => Some("http://tv".into()),
            "DATA_DIR" => Some(dir.display().to_string()),
            _ => None,
        })
        .unwrap();
        let events = planned(evening(), &[], 3, &[]);
        let s = Schedule::load(&cfg);
        s.save(events.clone());
        let size = std::fs::metadata(dir.join("events.json")).unwrap().len();
        for _ in 0..50 {
            s.save(events.clone());
        }
        assert_eq!(std::fs::metadata(dir.join("events.json")).unwrap().len(), size);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        assert_eq!(Schedule::load(&cfg).events(), events);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn listings_are_valid_xml_text() {
        let mut events = planned(evening(), &[], 1, &["Cavaliers"]);
        events[0].title = "Q&A <Live>".into();
        let out = xml(&events, &[(0, Some("0.01".into()))]);
        assert!(out.contains("<title>NBA: Q&amp;A &lt;Live&gt;</title>") && out.contains("channel=\"0.01\""), "{out}");
        assert!(out.contains("NBA Basketball. A game. On Hoops."), "{out}");
    }

    #[test]
    fn emoji_stay_out_of_the_guide() {
        assert_eq!(
            plain("🏀 College basketball • Women | 🏟️ Harbor Coliseum | 📺 ESPN+"),
            "College basketball • Women | Harbor Coliseum | ESPN+"
        );
        assert_eq!(plain("Montréal at Atlético – 7½ points"), "Montréal at Atlético – 7½ points");
    }

    #[test]
    fn channels_with_one_name_stay_apart() {
        let game = |guide_id: &str| Candidate {
            guide_id: guide_id.into(),
            ..listing("Harbor TV", "NHL Hockey - Dallas Stars at Ottawa Senators", 0, true)
        };
        let row = |n: &str, id: &str| (n.to_string(), id.to_string(), "Harbor TV".to_string());
        let rows = [row("5", "first"), row("6", "second"), row("7", "third")];
        let ids = |guide_id: &str| -> Vec<String> {
            plan(vec![game(guide_id)], &rows, &[], 1, &[], RULES, at(0))[0]
                .channels
                .iter()
                .map(|c| c.0.clone())
                .collect()
        };
        assert_eq!(ids("6"), ["second"]);
        // Some guides have no numbers.
        assert_eq!(ids("harbor.tv"), ["first"]);
    }

    #[test]
    fn where_a_game_is_does_not_hide_the_teams() {
        let events = planned(
            vec![
                listing("One", "CFP Quarterfinal at the Harbor Bowl - Radford vs. Maryland", 0, true),
                listing("Two", "College Football Playoff - Maryland (Quarterfinal #1) vs. Radford", 20, true),
            ],
            &[],
            3,
            &[],
        );
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(events[0].channels.len(), 2);
    }

    #[test]
    fn games_get_room_for_overtime() {
        let day = || {
            vec![
                listing("Ice", "NHL Hockey - Dallas Stars at Ottawa Senators", 0, true),
                listing("Campus", "College Basketball - Radford at Maryland", 0, true),
                listing("Ice", "NHL Hockey - Toronto Maple Leafs at Anaheim Ducks", 160, true),
            ]
        };
        let slot = |events: &[Event], name: &str| events.iter().find(|e| e.title.contains(name)).unwrap().slot;
        // A third channel is free, so nothing follows closely.
        let three = planned(day(), &[], 3, &[]);
        let used: HashSet<usize> = three.iter().map(|e| e.slot).collect();
        assert_eq!((three.len(), used.len()), (3, 3));
        // Without one, it follows the smaller game.
        let two = planned(day(), &[], 2, &[]);
        assert_eq!((slot(&two, "Dallas"), slot(&two, "Radford"), slot(&two, "Toronto")), (0, 1, 1));
        // Listed a while longer, but not past the next game.
        let numbers = [(0, Some("1".to_string())), (1, Some("2".to_string()))];
        let text = xml(&two, &numbers);
        let until = |m: i64| text.contains(&format!("stop=\"{}\"", at(m).format("%Y%m%d%H%M%S +0000")));
        assert!(until(180) && until(160) && !until(150), "{text}");
    }

    #[test]
    fn a_new_guide_keeps_a_game_in_overtime() {
        let game = |start| listing("Ice", "NHL Hockey - Dallas Stars at Ottawa Senators", start, true);
        let mut before = planned(vec![game(0)], &[], 3, &[]);
        before[0].slot = 2;
        let again = |now: i64, items: Vec<Candidate>| {
            let items = items.into_iter().filter(|c| wanted(&c.item, at(now))).collect();
            plan(items, &lineup(&["Ice"]), &before, 3, &[], RULES, at(now))
        };
        assert_eq!(titles(&again(170, vec![game(0)])), [(2, "Dallas Stars at Ottawa Senators")]);
        assert!(again(215, vec![game(0)]).is_empty());
        // The guide moved the end, so that's the one to keep.
        let later = again(170, vec![game(60)]);
        assert_eq!((later.len(), later[0].slot, later[0].stop), (1, 2, at(210)));
    }
}
