//! Puts channels in the order of a cable lineup, and gives each one a number that stays its own.
//!
//! A new channel goes on the next open number in its section, so adding, renaming, or
//! removing one never moves the others. Jellyfin ties favorites and recordings to the number.

use crate::config::Config;
use crate::events::Row;
use crate::listing::{Listing, norm};
use crate::locals::{Locals, is_regional_news, is_station, network_of};
use crate::matcher::{COPY_WORDS, matchup, named_uhd, nothing_on};
use crate::teams;
use crate::zones::mismatch;
use chrono::{Datelike, Duration, NaiveDate, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

/// Channels numbered this high keep the number they have in Dispatcharr, unless they're a network.
pub const KEPT_FROM: u32 = 1000;
/// Where channels go once their section and "Not Sorted" are both full.
const EXTRA: std::ops::RangeInclusive<u32> = 9000..=9999;
/// How long a channel that's gone keeps its number.
const HELD_DAYS: i64 = 60;

pub struct Section {
    pub name: &'static str,
    pub first: u32,
    pub last: u32,
    /// Channels in order. A name covers everything that starts with it, unless it starts with "=".
    channels: &'static str,
}

/// Below 60 is left for the viewer's own stations, which only they can name.
pub const SECTIONS: &[Section] = &[
    Section {
        name: "Locals",
        first: 60,
        last: 99,
        channels: "=nbc|=cbs|=abc|=fox|=cw|=the cw|=pbs|=mynetworktv|=telemundo|=univision",
    },
    Section {
        name: "National Sports",
        first: 100,
        last: 199,
        channels: "espn|espnews|espnu|espn8|fs1|fox sports 1|fs2|fox sports 2|cbs sports network|nbc sports now|=nbc sports|sec network|\
            acc network|acc extra|big ten network|btn|big 12|pac 12|longhorn network|nfl network|nfl channel|nfl redzone|nfl|\
            nba tv|nba|mlb network|mlb|nhl network|nhl|golf channel|golfpass|golf|tennis channel|wwe network|nascar|racer|mav tv|\
            motorsport|ufc|wwe|cbs sports golazo|fox soccer plus|fubo sports|fanduel tv|afn sports|pickleball|billiard|\
            stadium|outdoor channel|pursuit channel|sportsman channel|world fishing network|spectrum sports",
    },
    Section {
        name: "News and Weather",
        first: 200,
        last: 299,
        channels: "fox news|cnn|ms now|msnbc|hln|cnbc|fox business|bloomberg|newsmax|cheddar|news nation|newsnation|bbc news|\
            bbc world news|nbc news|abc news|cbs news|fox live now|livenow|scripps news|one american news|oan|blaze tv|the first|\
            c span|cspan|i24|sky news|al jazeera|euronews|france 24|trt world|rt news|=necn|the weather channel|fox weather|accuweather|weathernation|spectrum news|news 12",
    },
    Section {
        name: "Entertainment",
        first: 300,
        last: 399,
        channels: "tnt|tbs|trutv|tru tv|usa network|=usa|fx|fxx|amc|amc plus|a and e|=ae|bravo|syfy|paramount|comedy central|=e|\
            e entertainment|oxygen|hallmark|lifetime|=own|oprah winfrey network|tv land|=pop|=pop tv|=bet|bet her|tv one|bounce|\
            bbc america|=ion|ion television|ion plus|ion mystery|we tv|metv|me tv|antenna tv|cozi tv|=cozi|rewind tv|heroes and icons|=ifc|sundance|\
            reelz|court tv|crime and investigation|id investigation|investigation discovery|true crime|start tv|charge|comet|\
            game show|buzzr|gsn|always funny|comedy tv|comedy dynamics|laff|family guy|=cops|dabl|catchy comedy|getv|get tv|\
            grit|insp|great american family|up tv|uptv|adult swim|vice|=fetv|=aspire|cleo tv|=ovation|el rey|great american country|\
            cowboy channel|rfd tv|circle tv|circle country|=nosey|=logo|dateline 24 7|law and crime network",
    },
    Section {
        name: "Home and Learning",
        first: 400,
        last: 499,
        channels: "hgtv|food network|cooking channel|magnolia|tlc|discovery channel|=discovery|discovery family|discovery life|\
            discovery turbo|=history|history channel|national geographic|nat geo|animal planet|love nature|travel channel|\
            destination america|=fyi|motortrend|motor trend|science channel|=science|discovery science|nasa tv|american heroes|ahc|smithsonian|military history|\
            tastemade|=create|qvc|hsn",
    },
    Section {
        name: "Kids and Family",
        first: 500,
        last: 599,
        channels: "disney channel|disney xd|disney jr|disney junior|=disney|bluey|freeform|cartoon network|nickelodeon|nick jr|\
            teen nick|teennick|nick toons|nicktoons|=nick|pbs kids|boomerang|metv toons|baby first|baby tv|babyfirst|babytv|\
            3abn kids|universal kids|sprout|qubo|kidoodle|kartoon",
    },
    Section {
        name: "Movies and Premiums",
        first: 600,
        last: 699,
        channels: "hbo|cinemax|showtime|shoxbet|sho x bet|starz|starz encore|encore|mgm plus|epix|=tcm|turner classic movies|fx movie|fxm|\
            hallmark movies|hallmark m and m|hallmark mystery|lifetime movie|lmn|screenpix|amazon movies|the movies|movieplex|indieplex|retroplex|\
            sony movie|the movie channel|=tmc|flix|hdnet movies|adam sandler|sports movies|outermax|action max|thrillermax|moremax|pure flix|sky cinema",
    },
    Section {
        name: "Music and Faith",
        first: 700,
        last: 799,
        channels: "mtv|vh1|cmt|fuse|axs tv|revolt|bet jams|bet soul|vevo|stingray|bet gospel|the victory channel|tbn|ewtn|daystar|\
            hillsong|god tv|3abn|the word network",
    },
    Section {
        name: "Regional Sports",
        first: 800,
        last: 899,
        channels: "sportsnet pittsburgh|nesn|chicago sports network|nbc sports boston|nbc sports|yes network|msg|sportsnet new york|sny|monumental|\
            marquee|space city|masn|sportsnet la|spectrum sportsnet|altitude|fanduel sports|bally sports|root sports|rock entertainment|\
            victory plus",
    },
    Section {
        name: "Canadian, UK, and Spanish Sports",
        first: 900,
        last: 949,
        channels: "tsn|rds|sportsnet|sky sports|tnt sports|bt sport|premier sports|viaplay|dazn|eurosport|willow|bein|\
            espn deportes|fox deportes|tudn|universo",
    },
    Section { name: "Not Sorted", first: 950, last: 969, channels: "" },
    // By what the name says, until the checks know better.
    Section { name: "4K", first: 970, last: 999, channels: "" },
];
pub const NOT_SORTED: usize = SECTIONS.len() - 2;
pub const UHD: usize = SECTIONS.len() - 1;
const LOCALS: usize = 0;
pub const SPORTS: usize = 1;
pub const REGIONAL: usize = 8;

/// A name, whether it has to match completely, its section, and its place there.
type Known = HashMap<&'static str, (bool, usize, usize)>;

static KNOWN: LazyLock<Known> = LazyLock::new(|| {
    let mut known = Known::new();
    for (s, section) in SECTIONS.iter().enumerate() {
        for (place, name) in section.channels.split('|').map(str::trim).filter(|n| !n.is_empty()).enumerate() {
            let whole = name.starts_with('=');
            known.insert(name.trim_start_matches('='), (whole, s, place));
        }
    }
    known
});

/// Its place in the section, then the network's main channel before its West Coast feed and its others.
type Spot = (usize, u8);
const LAST: Spot = (usize::MAX, 0);

/// The name to go by: no accents, and no words about where it's from or its picture quality.
fn clean(channel: &str) -> String {
    static SOURCE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[A-Z]{2,5}(?: [A-Z]{2})?\s*[:|]\s|\((?:A|D|F|H|S|PC)\)").unwrap());
    // "AMC+" and "AMC" are two channels.
    let full = norm(&SOURCE.replace_all(channel, " ").replace('+', " plus "));
    COPY_WORDS.replace_all(&full, " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The same for two copies of one channel. The East Coast feed is the ordinary one.
pub(crate) fn copy_of(channel: &str) -> String {
    clean(channel).split(' ').filter(|w| *w != "east").collect::<Vec<_>>().join(" ")
}

fn plain(name: &str) -> String {
    static FEED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(east|west|us|usa|uk|canada|hdr)\b").unwrap());
    FEED.replace_all(name, " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The network a channel's name starts with, its section, and where it goes there.
fn known(channel: &str) -> Option<(&'static str, usize, Spot)> {
    let name = clean(channel);
    let plain = plain(&name);
    for name in [&name, &plain].map(String::as_str) {
        let words: Vec<&str> = name.split(' ').collect();
        for n in (1..=words.len()).rev() {
            let start = words[..n].join(" ");
            if let Some((key, (whole, section, place))) = KNOWN.get_key_value(start.as_str())
                && (!whole || n == words.len())
            {
                let feed = match () {
                    () if name == start => 0,
                    () if plain != start => 3,
                    () if norm(channel).split(' ').any(|w| w == "west") => 1,
                    () => 2,
                };
                return Some((key, *section, (*place, feed)));
            }
        }
    }
    None
}

/// True for a network's channel, and not for a game or show named after one.
/// It decides whether a channel numbered 1000 or more gets sorted.
fn is_network(channel: &str) -> bool {
    // On their own these are channels. With more after them they're usually games or shows.
    const LEAGUES: &[&str] =
        &["nfl", "nba", "mlb", "nhl", "golf", "ufc", "wwe", "nascar", "pickleball", "billiard", "espn"];
    static SHOW: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d:\d\d|\s@\s").unwrap());
    let item = Listing { title: channel.to_string(), ..Default::default() };
    known(channel).is_some_and(|(key, _, (_, feed))| feed != 3 || !LEAGUES.contains(&key))
        && !SHOW.is_match(channel)
        && matchup(&item).is_none()
}

/// The section a channel belongs in, and where it goes there.
pub fn section_of(channel: &str) -> (usize, Spot) {
    if is_station(channel) {
        return (LOCALS, LAST);
    }
    if let Some((_, section, spot)) = known(channel) {
        return (section, spot);
    }
    let plain = plain(&clean(channel));
    let item = Listing { title: channel.to_string(), ..Default::default() };
    if teams::INDEX.contains_key(plain.as_str()) || matchup(&item).is_some() {
        return (REGIONAL, LAST);
    }
    // A name it doesn't know may still say what it is.
    let says = |list: &[&str]| plain.split(' ').any(|w| list.contains(&w));
    let section = if says(&["sports", "sport", "racing", "football", "soccer"]) {
        1
    } else if says(&["news", "weather"]) {
        2
    } else if says(&["movie", "movies", "cinema", "film", "films"]) {
        6
    } else if says(&["kids", "cartoon", "cartoons", "toons", "baby", "junior"]) {
        5
    } else if says(&["music", "gospel", "church", "faith", "christian", "catholic"]) {
        7
    } else {
        NOT_SORTED
    };
    (section, LAST)
}

/// Dividers like "### SPORTS ###", and game channels waiting for a game.
pub fn is_empty(channel: &str) -> bool {
    static DIVIDER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[^\p{L}\p{N}]{2,}.*[^\p{L}\p{N}]{2,}$").unwrap());
    static SLOT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^((ppv|pay per view|live|special) )*events? \d+$").unwrap());
    static NOTHING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\bno (game|event|match|matche|fight|race)s? (scheduled|streaming|today|tonight)\b|\bno events?$|\bschedule pending$")
            .unwrap()
    });
    let name = channel.trim();
    // Some slots put the colon first, like ":Golf  03".
    DIVIDER.is_match(name)
        || name.ends_with(':')
        || name.starts_with(':')
        || NOTHING.is_match(&norm(name))
        || SLOT.is_match(&norm(name))
        || nothing_on(&Listing { channel: name.to_string(), ..Default::default() })
}

/// True if the name has a date and it's gone by, like "Iowa vs. Drake @ Nov 19 19:00".
pub fn is_over(channel: &str, today: NaiveDate) -> bool {
    static SHORT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)@\s*(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]* (\d{1,2}),? \d{1,2}:\d\d").unwrap()
    });
    static FULL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b20\d\d-\d\d-\d\d\b").unwrap());
    const MONTHS: &str = "janfebmaraprmayjunjulaugsepoctnovdec";
    let short = SHORT.captures(channel).and_then(|c| {
        let month = MONTHS.find(&c[1].to_lowercase())? as u32 / 3 + 1;
        let day = c[2].parse().ok()?;
        // It has no year, so take the nearest one.
        (-1..=1)
            .filter_map(|n| NaiveDate::from_ymd_opt(today.year() + n, month, day))
            .min_by_key(|d| (*d - today).num_days().abs())
    });
    let full = FULL.find_iter(channel).filter_map(|m| m.as_str().parse().ok());
    // A day to spare, for late games and other time zones.
    full.chain(short).max().is_some_and(|last| (today - last).num_days() > 1)
}

fn is_backup(channel: &str) -> bool {
    norm(channel).split(' ').any(|w| matches!(w, "backup" | "bkup"))
}

/// A number given to a channel. No two channels in the file share one, which limits its size.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Place {
    number: u32,
    name: String,
    pinned: bool,
    seen: NaiveDate,
    /// It has this number because it's 4K.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    uhd: bool,
}
type Places = BTreeMap<String, Place>;

/// One channel as Jellyfin gets it.
#[derive(Clone, Debug, PartialEq)]
pub struct Channel {
    pub id: String,
    pub name: String,
    pub old: String,
    pub number: String,
    pub hidden: bool,
    /// Hidden for being another city's station, not for being empty.
    pub away: bool,
    /// None for a channel that keeps its own number.
    pub section: Option<usize>,
}

pub struct Order {
    file: PathBuf,
    places: Mutex<Places>,
}

impl Order {
    pub fn load(cfg: &Config) -> Self {
        let file = PathBuf::from(&cfg.data_dir).join("channels.json");
        let places = match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                log::error!("couldn't read the saved channel numbers, so they start over: {e}");
                Places::new()
            }),
            Err(_) => Places::new(),
        };
        Self { file, places: Mutex::new(places) }
    }

    /// Numbers for every channel, remembered for next time.
    pub fn apply(&self, cfg: &Config, locals: Option<&Locals>, lineup: &[Row], sizes: &Sizes) -> Vec<Channel> {
        let mut places = self.places.lock().unwrap();
        let before = places.clone();
        let channels = arrange_by(cfg, locals, lineup, sizes, &mut places, Utc::now().date_naive());
        if *places != before {
            let part = self.file.with_extension("part");
            let saved = serde_json::to_vec_pretty(&*places)
                .map_err(std::io::Error::other)
                .and_then(|b| std::fs::write(&part, b))
                .and_then(|()| std::fs::rename(&part, &self.file));
            if let Err(e) = saved {
                log::error!("couldn't save the channel numbers, so they may change after a restart: {e}");
            }
        }
        channels
    }

    /// The same, without remembering anything.
    pub fn preview(&self, cfg: &Config, locals: Option<&Locals>, lineup: &[Row], sizes: &Sizes) -> Vec<Channel> {
        arrange_by(cfg, locals, lineup, sizes, &mut self.places.lock().unwrap().clone(), Utc::now().date_naive())
    }
}

/// What the checks have settled about channels: whether they're always 4K, or never.
pub type Sizes = HashMap<String, bool>;

/// Whether a channel belongs in the 4K section. Its name decides until the checks have settled it.
/// A city's station stays with the local ones.
fn goes_in_4k(id: &str, name: &str, sizes: &Sizes) -> bool {
    !is_empty(name) && !is_station(name) && sizes.get(id).copied().unwrap_or_else(|| named_uhd(name))
}

/// Every channel as Dispatcharr has it.
pub fn unchanged(lineup: &[Row]) -> Vec<Channel> {
    let same = |(old, id, name): &Row| Channel {
        id: id.clone(),
        name: name.clone(),
        old: old.clone(),
        number: old.clone(),
        hidden: false,
        away: false,
        section: None,
    };
    lineup.iter().map(same).collect()
}

fn arrange_by(
    cfg: &Config,
    locals: Option<&Locals>,
    lineup: &[Row],
    sizes: &Sizes,
    places: &mut Places,
    today: NaiveDate,
) -> Vec<Channel> {
    let mut hidden: Vec<bool> =
        lineup.iter().map(|(_, _, name)| cfg.hide_empty && (is_empty(name) || is_over(name, today))).collect();
    let empty = hidden.clone();
    if cfg.channel_order {
        number_channels(cfg, locals, lineup, sizes, &mut hidden, places, today);
    }
    lineup
        .iter()
        .zip(hidden.into_iter().zip(empty))
        .map(|((old, id, name), (hidden, empty))| {
            let place = places.get(id).filter(|_| cfg.channel_order);
            Channel {
                id: id.clone(),
                name: name.clone(),
                old: old.clone(),
                number: place.map_or_else(|| old.clone(), |p| p.number.to_string()),
                hidden,
                away: hidden && !empty,
                section: place.map(|p| {
                    let own = SECTIONS.iter().position(|s| (s.first..=s.last).contains(&p.number));
                    // Before there was a 4K section, its numbers were for channels that weren't sorted.
                    let own = own.map(|s| if s == UHD && !p.uhd { NOT_SORTED } else { s });
                    own.unwrap_or(if p.number < KEPT_FROM { LOCALS } else { NOT_SORTED })
                }),
            }
        })
        .collect()
}

fn number_channels(
    cfg: &Config,
    locals: Option<&Locals>,
    lineup: &[Row],
    sizes: &Sizes,
    hidden: &mut [bool],
    places: &mut Places,
    today: NaiveDate,
) {
    let here: HashSet<&str> = lineup.iter().map(|(_, id, _)| id.as_str()).collect();

    // The viewer's own choices come first. Whoever had that number gets another.
    let mut pinned: HashSet<&str> = HashSet::new();
    for (number, wanted) in &cfg.channel_numbers {
        let found = lineup.iter().find(|(_, id, name)| norm(name) == *wanted && !pinned.contains(id.as_str()));
        if let Some((_, id, name)) = found {
            places.retain(|other, p| p.number != *number || other == id);
            places.insert(
                id.clone(),
                Place { number: *number, name: name.clone(), pinned: true, seen: today, uhd: false },
            );
            pinned.insert(id);
        } else if let Some((_, id, _)) =
            lineup.iter().find(|(_, id, _)| places.get(id).is_some_and(|p| p.pinned && p.number == *number))
        {
            // The channel was renamed since the viewer chose its number.
            pinned.insert(id);
        }
    }
    // Then the local stations' numbers, for networks the viewer didn't choose one for.
    let zone = locals.and_then(Locals::zone);
    let mut taken: HashSet<u32> = cfg.channel_numbers.iter().map(|(n, _)| *n).collect();
    let chosen: HashSet<String> =
        lineup.iter().filter(|(_, id, _)| pinned.contains(id.as_str())).filter_map(|(.., n)| network_of(n)).collect();
    for station in locals.iter().flat_map(|l| &l.stations) {
        if chosen.contains(&station.network) || station.number >= KEPT_FROM || !taken.insert(station.number) {
            continue;
        }
        // The station itself if it's in the lineup. If not, the same network from another city,
        // in the same time zone if there is one.
        let own = |name: &str| locals.is_some_and(|l| l.is_own(name, station));
        let holds = |id: &str| places.get(id).is_some_and(|p| p.pinned && p.number == station.number);
        let best = lineup
            .iter()
            .enumerate()
            .filter(|(i, (_, id, name))| {
                !hidden[*i]
                    && !pinned.contains(id.as_str())
                    && !is_backup(name)
                    && (own(name) || network_of(name).as_ref() == Some(&station.network))
            })
            .min_by_key(|(i, (_, id, name))| (!own(name), mismatch(zone, name), !holds(id), *i));
        if let Some((_, (_, id, name))) = best {
            places.retain(|other, p| p.number != station.number || other == id);
            places.insert(
                id.clone(),
                Place { number: station.number, name: name.clone(), pinned: true, seen: today, uhd: false },
            );
            pinned.insert(id);
        }
    }
    let ours = |name: &str| locals.is_some_and(|l| l.is_ours(name));
    if cfg.hide_other_locals && locals.is_some() {
        for (hidden, (_, id, name)) in hidden.iter_mut().zip(lineup) {
            *hidden |= (is_station(name) || is_regional_news(name)) && !ours(name) && !pinned.contains(id.as_str());
        }
    }
    places.retain(|id, p| !p.pinned || pinned.contains(id.as_str()) || !here.contains(id.as_str()));
    places.retain(|_, p| today - p.seen <= Duration::days(HELD_DAYS));

    let high = |old: &str| old.parse::<f64>().is_ok_and(|n| n >= f64::from(KEPT_FROM));
    // Asked again each time, because these channels often change from one game to another.
    let keeps = |old: &str, id: &str, name: &str| {
        high(old)
            && !pinned.contains(id)
            && !is_network(name)
            && !(is_station(name) && ours(name))
            && !goes_in_4k(id, name, sizes)
    };
    let kept: HashSet<u32> =
        lineup.iter().filter_map(|(old, ..)| old.parse().ok()).filter(|n| *n >= KEPT_FROM).collect();
    places.retain(|_, p| !kept.contains(&p.number));

    let mut gone: HashMap<String, String> = places
        .iter()
        .filter(|(id, p)| !p.pinned && !here.contains(id.as_str()))
        .map(|(id, p)| (norm(&p.name), id.clone()))
        .collect();

    // The 4K version of a channel isn't another copy of the ordinary one.
    let one_of = |id: &str, name: &str| (goes_in_4k(id, name, sizes), copy_of(name));

    // Channels that belong in the 4K section, or don't any more, get a new number.
    let s = &SECTIONS[UHD];
    let used = places.values().filter(|p| (s.first..=s.last).contains(&p.number)).count();
    let mut room = ((s.last - s.first + 1) as usize).saturating_sub(used);
    for (_, id, name) in lineup.iter().filter(|(_, id, name)| !pinned.contains(id.as_str()) && !is_empty(name)) {
        let Some(p) = places.get(id) else { continue };
        let wants = goes_in_4k(id, name, sizes);
        if p.uhd && !wants {
            places.remove(id);
        } else if wants && !p.uhd && room > 0 {
            room -= 1;
            places.remove(id);
        }
    }

    // Which copy of a channel got sorted, so another one doesn't take its place.
    let mut names: HashSet<(bool, String)> = lineup
        .iter()
        .zip(&*hidden)
        .filter(|((old, id, name), hidden)| !**hidden && places.contains_key(id) && !keeps(old, id, name))
        .map(|((_, id, name), _)| one_of(id, name))
        .collect();
    let mut new = vec![];
    for (i, (old, id, name)) in lineup.iter().enumerate() {
        if keeps(old, id, name) {
            places.remove(id);
            continue;
        }
        // Dispatcharr may have made the channel again, with the same name and a new ID.
        if !places.contains_key(id)
            && !hidden[i]
            && let Some(place) = gone.remove(&norm(name)).and_then(|gone| places.remove(&gone))
        {
            places.insert(id.clone(), place);
        }
        match places.get_mut(id) {
            Some(p) => {
                p.name.clone_from(name);
                p.seen = today;
            }
            None if hidden[i] => {}
            None => {
                let again = !names.insert(one_of(id, name));
                if again && high(old) && !goes_in_4k(id, name, sizes) {
                    continue;
                }
                let (section, place) = if goes_in_4k(id, name, sizes) { (UHD, LAST) } else { section_of(name) };
                new.push(((section, is_backup(name) || again, place, i), old, id, name));
            }
        }
    }
    new.sort();

    let events: HashSet<u32> = cfg.event_slots().filter_map(|s| cfg.event_number(s).parse().ok()).collect();
    for ((section, ..), old, id, name) in new {
        let mut own = open_number(section, places, &events, &here);
        let uhd = section == UHD && own.is_some();
        if section == UHD && own.is_none() && !high(old) {
            own = open_number(section_of(name).0, places, &events, &here);
        }
        if own.is_none() && high(old) {
            // It already has a number, so it doesn't need a spare one.
            continue;
        }
        let number = own.or_else(|| open_number(NOT_SORTED, places, &events, &here)).or_else(|| {
            let used: HashSet<u32> = places.values().map(|p| p.number).chain(events.iter().copied()).collect();
            EXTRA.into_iter().find(|n| !used.contains(n) && !kept.contains(n))
        });
        let Some(number) = number else {
            log::warn!("{name} keeps its own number, because there are none left to give");
            continue;
        };
        places.insert(id.clone(), Place { number, name: name.clone(), pinned: false, seen: today, uhd });
    }
}

/// The number after the last one in use, so a gap is only filled once the section is full.
fn open_number(section: usize, places: &mut Places, events: &HashSet<u32>, here: &HashSet<&str>) -> Option<u32> {
    let s = &SECTIONS[section];
    let used: HashSet<u32> = places.values().map(|p| p.number).chain(events.iter().copied()).collect();
    let next = (s.first..=s.last).filter(|n| used.contains(n)).max().map_or(s.first, |n| n + 1);
    if let Some(n) = (next..=s.last).chain(s.first..=s.last).find(|n| !used.contains(n)) {
        return Some(n);
    }
    // Full, so take the number of whichever missing channel has been gone longest.
    let gone = places
        .iter()
        .filter(|(id, p)| (s.first..=s.last).contains(&p.number) && !here.contains(id.as_str()))
        .min_by_key(|(_, p)| (p.seen, p.number))
        .map(|(id, _)| id.clone())?;
    places.remove(&gone).map(|p| p.number)
}

/// How the guide's channel numbers change, to match the lineup.
#[derive(Debug, Default)]
pub struct Renumber {
    /// None for a hidden channel.
    changes: HashMap<String, Option<String>>,
    used: HashSet<String>,
}

pub enum Change<'a> {
    Keep,
    To(&'a str),
    Drop,
}

impl Renumber {
    pub fn new(channels: &[Channel]) -> Self {
        let mut out = Self::default();
        for c in channels {
            let to = (!c.hidden).then(|| c.number.clone());
            out.used.extend(to.clone());
            out.changes.entry(c.old.clone()).or_insert(to);
        }
        out
    }

    pub fn of(&self, id: &str) -> Change<'_> {
        match self.changes.get(id) {
            Some(Some(to)) if to == id => Change::Keep,
            Some(Some(to)) => Change::To(to),
            Some(None) => Change::Drop,
            // It isn't in the lineup, and another channel has this number now.
            None if self.used.contains(id) => Change::Drop,
            None => Change::Keep,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arrange(
        cfg: &Config,
        locals: Option<&Locals>,
        lineup: &[Row],
        places: &mut Places,
        today: NaiveDate,
    ) -> Vec<Channel> {
        arrange_by(cfg, locals, lineup, &Sizes::new(), places, today)
    }

    fn cfg(vars: &[(&str, &str)]) -> Config {
        Config::from_lookup(|n| {
            let given = vars.iter().find(|(k, _)| *k == n).map(|(_, v)| v.to_string());
            given.or(match n {
                "DISPATCHARR_URL" => Some("http://tv".into()),
                "CHANNEL_ORDER" | "HIDE_EMPTY" => Some("true".into()),
                _ => None,
            })
        })
        .unwrap()
    }

    fn day(n: i64) -> NaiveDate {
        NaiveDate::from_ymd_opt(2027, 1, 1).unwrap() + Duration::days(n)
    }

    /// Channels with an ID made from the name, unless one is given as "id|name".
    fn rows(names: &[&str]) -> Vec<Row> {
        names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let (id, name) = n.split_once('|').unwrap_or((n, n));
                ((i + 1).to_string(), id.to_string(), name.to_string())
            })
            .collect()
    }

    fn numbers(channels: &[Channel]) -> Vec<(&str, &str)> {
        channels.iter().map(|c| (c.name.as_str(), if c.hidden { "hidden" } else { c.number.as_str() })).collect()
    }

    #[test]
    fn channels_go_in_their_sections() {
        let names = [
            "### NETWORKS ###",
            "HBO West",
            "TBS",
            "CNN",
            "ESPN (Backup)",
            "ESPN 2",
            "TNT Sports 1",
            "TNT",
            "NBC [Springfield] 1080p",
            "Something Odd",
            "Bluey 24/7",
            "AMC+",
            "Sportsnet Pittsburgh",
            "Sportsnet One",
            "Hallmark Movies & Mysteries",
            "Hallmark",
            "Boston Bruins",
        ];
        let got = arrange(&cfg(&[]), None, &rows(&names), &mut Places::new(), day(0));
        assert_eq!(
            numbers(&got),
            [
                ("### NETWORKS ###", "hidden"),
                ("HBO West", "600"),
                ("TBS", "301"),
                ("CNN", "200"),
                ("ESPN (Backup)", "101"),
                ("ESPN 2", "100"),
                ("TNT Sports 1", "901"),
                ("TNT", "300"),
                ("NBC [Springfield] 1080p", "60"),
                ("Something Odd", "950"),
                ("Bluey 24/7", "500"),
                ("AMC+", "302"),
                ("Sportsnet Pittsburgh", "800"),
                ("Sportsnet One", "900"),
                ("Hallmark Movies & Mysteries", "601"),
                ("Hallmark", "303"),
                ("Boston Bruins", "801"),
            ]
        );
    }

    #[test]
    fn nothing_else_moves_when_channels_change() {
        let (c, mut places) = (cfg(&[]), Places::new());
        arrange(&c, None, &rows(&["TNT", "TBS", "FX"]), &mut places, day(0));
        // One is added first in the list, one is gone, and one has a new name.
        let got = arrange(&c, None, &rows(&["USA Network", "FX|FX HD (US)", "TNT"]), &mut places, day(1));
        assert_eq!(numbers(&got), [("USA Network", "303"), ("FX HD (US)", "302"), ("TNT", "300")]);
        // It comes back, made again with another ID.
        let got = arrange(&c, None, &rows(&["new-id|TBS", "TNT"]), &mut places, day(30));
        assert_eq!(numbers(&got), [("TBS", "301"), ("TNT", "300")]);
        // A renamed channel stays put even if the name fits somewhere else.
        let got = arrange(&c, None, &rows(&["TNT|CNN"]), &mut places, day(31));
        assert_eq!(numbers(&got), [("CNN", "300")]);
        // After long enough, a missing channel's number is let go.
        arrange(&c, None, &rows(&["TNT"]), &mut places, day(200));
        assert_eq!(places.len(), 1);
    }

    #[test]
    fn chosen_numbers_win() {
        let mut places = Places::new();
        let names = ["TNT", "FOX (Springfield)", "TBS"];
        arrange(&cfg(&[]), None, &rows(&names), &mut places, day(0));
        let chosen = cfg(&[("CHANNEL_NUMBERS", "8=FOX (Springfield), 300 = tbs")]);
        let got = arrange(&chosen, None, &rows(&names), &mut places, day(0));
        assert_eq!(numbers(&got), [("TNT", "301"), ("FOX (Springfield)", "8"), ("TBS", "300")]);
        assert_eq!(got[1].section, Some(LOCALS));
        // It keeps the number through a new name.
        let renamed = ["TNT", "FOX (Springfield)|FOX (Springfield) FHD", "TBS"];
        let got = arrange(&chosen, None, &rows(&renamed), &mut places, day(0));
        assert_eq!(numbers(&got), [("TNT", "301"), ("FOX (Springfield) FHD", "8"), ("TBS", "300")]);
        // Without the setting, only those two move back.
        let got = arrange(&cfg(&[]), None, &rows(&names), &mut places, day(0));
        assert_eq!(numbers(&got), [("TNT", "301"), ("FOX (Springfield)", "60"), ("TBS", "302")]);
    }

    #[test]
    fn local_stations_get_the_numbers_people_know() {
        let l = crate::locals::tests::springfield();
        let (c, mut places) = (cfg(&[]), Places::new());
        let mut lineup =
            rows(&["NBC [Chicago]", "NBC (Springfield) (Backup)", "NBC [Boston]", "PBS", "CBS (Springfield)", "TNT"]);
        lineup.push(("2019".into(), "ABC (Maple Falls)".into(), "ABC (Maple Falls)".into()));
        let got = arrange(&c, Some(&l), &lineup, &mut places, day(0));
        assert_eq!(numbers(&got).iter().map(|n| n.1).collect::<Vec<_>>(), ["4", "61", "60", "21", "12", "300", "7"]);
        // The stand-in keeps its place when another one is listed first.
        lineup.rotate_left(2);
        let got = arrange(&c, Some(&l), &lineup, &mut places, day(1));
        assert_eq!(got.iter().find(|c| c.name == "NBC [Chicago]").unwrap().number, "4");
        // The real one takes over once it's there, and nothing else moves.
        lineup.push(("9".into(), "new".into(), "NBC (Springfield)".into()));
        let got = arrange(&c, Some(&l), &lineup, &mut places, day(2));
        let number = |name: &str| got.iter().find(|c| c.name == name).unwrap().number.clone();
        assert_eq!((number("NBC (Springfield)"), number("NBC [Chicago]")), ("4".into(), "62".into()));
        assert_eq!((number("NBC [Boston]"), number("TNT")), ("60".into(), "300".into()));
        // The viewer's own choice beats the lookup.
        let own = cfg(&[("CHANNEL_NUMBERS", "25=PBS,7=NBC [Boston]")]);
        let got = arrange(&own, Some(&l), &lineup, &mut places, day(2));
        let number = |name: &str| got.iter().find(|c| c.name == name).unwrap().number.clone();
        assert_eq!((number("PBS"), number("NBC [Boston]")), ("25".into(), "7".into()));
        assert_ne!(number("NBC (Springfield)"), "4");
    }

    #[test]
    fn high_numbers_are_kept() {
        let lineup = vec![
            ("1000".to_string(), "a".to_string(), "MLB Replay 4".to_string()),
            ("2019".to_string(), "b".to_string(), "FOX (Springfield)".to_string()),
            ("1001".to_string(), "c".to_string(), "MLB 01: No Game Today".to_string()),
        ];
        let got =
            arrange(&cfg(&[("CHANNEL_NUMBERS", "8=FOX (Springfield)")]), None, &lineup, &mut Places::new(), day(0));
        assert_eq!(numbers(&got).iter().map(|n| n.1).collect::<Vec<_>>(), ["1000", "8", "hidden"]);
        assert_eq!(got[0].section, None);
    }

    #[test]
    fn networks_are_sorted_from_any_number() {
        let high = |names: &[&str]| -> Vec<Row> {
            rows(names)
                .into_iter()
                .map(|(n, id, name)| ((n.parse::<u32>().unwrap() + 9999).to_string(), id, name))
                .collect()
        };
        let mut places = Places::new();
        let names = [
            "HBO",
            "2nd|HBO HD",
            "CNN",
            "NBA Replay 3",
            "ESPN on ABC: Studio Show",
            "CNN Today @ Jan 2 06:00",
            "FOX 7 (WQAB)",
        ];
        let got = arrange(&cfg(&[]), None, &high(&names), &mut places, day(0));
        let want = ["600", "10001", "200", "10003", "10004", "10005", "10006"];
        assert_eq!(numbers(&got).iter().map(|n| n.1).collect::<Vec<_>>(), want);
        // The other copy doesn't take over when the order changes, or when one becomes a game.
        let names = ["2nd|HBO HD", "HBO", "CNN|Bills vs. Patriots"];
        let got = arrange(&cfg(&[]), None, &high(&names), &mut places, day(1));
        assert_eq!(numbers(&got).iter().map(|n| n.1).collect::<Vec<_>>(), ["10000", "600", "10002"]);
    }

    #[test]
    fn other_cities_can_be_hidden() {
        let l = crate::locals::tests::springfield();
        let c = cfg(&[("HIDE_OTHER_LOCALS", "true")]);
        let names = [
            "NBC 5 (WMAQ) Chicago",
            "NBC 4 (KQNB) Springfield",
            "FOX (Boston)",
            "CW [Boston]",
            "CW [Detroit]",
            "News 12 The Bronx",
            "TNT",
        ];
        let got = arrange(&c, Some(&l), &rows(&names), &mut Places::new(), day(0));
        // The CW stays as a stand-in, because Springfield's isn't here.
        let want = ["hidden", "4", "hidden", "33", "hidden", "hidden", "300"];
        assert_eq!(numbers(&got).iter().map(|n| n.1).collect::<Vec<_>>(), want);
        assert!(got[0].away && !got[1].away);
        // It's Springfield, IL, so the stand-in is on Central time if it can be.
        let names = ["CW [Boston]", "Cw (wkbd)", "CW [Seattle]", "Cw 26[chicago]"];
        let got = arrange(&c, Some(&l), &rows(&names), &mut Places::new(), day(0));
        assert_eq!(numbers(&got).iter().map(|n| n.1).collect::<Vec<_>>(), ["hidden", "hidden", "hidden", "33"]);
        // Without a lookup there's no telling which are the viewer's, so none are hidden.
        let got = arrange(&c, None, &rows(&names), &mut Places::new(), day(0));
        assert!(!got.iter().any(|c| c.hidden));
    }

    #[test]
    fn a_full_section_never_spills_into_another() {
        let many = |id: &str, count: usize| -> Vec<Row> {
            (0..count).map(|i| ("5".into(), format!("{id}{i}"), format!("Mystery {id} {i}"))).collect()
        };
        let mut lineup = many("a", 200);
        lineup.push(("9000".into(), "kept".into(), "MLB 01: Boston Red Sox".into()));
        let mut places = Places::new();
        let got = arrange(&cfg(&[]), None, &lineup, &mut places, day(0));
        assert_eq!((got[19].number.as_str(), got[20].number.as_str()), ("969", "9001"));
        assert_eq!(got[20].section, Some(NOT_SORTED));
        assert_eq!(got.iter().map(|c| &c.number).collect::<HashSet<_>>().len(), 201);
        // New channels every day, each gone the next. The file still can't outgrow the numbers.
        for n in 1..=30 {
            arrange(&cfg(&[]), None, &many(&format!("b{n}-"), 200), &mut places, day(n));
        }
        let numbers: HashSet<u32> = places.values().map(|p| p.number).collect();
        assert_eq!(numbers.len(), places.len());
        assert!(places.len() <= 1050, "{}", places.len());
    }

    #[test]
    fn event_channels_keep_their_numbers() {
        let c = cfg(&[("EVENT_CHANNELS", "3"), ("EVENT_FIRST_NUMBER", "300")]);
        let got = arrange(&c, None, &rows(&["TNT"]), &mut Places::new(), day(0));
        assert_eq!(numbers(&got), [("TNT", "303")]);
    }

    #[test]
    fn empty_channels() {
        for name in [
            "### LOCAL NETWORKS ###",
            "###### PPV EVENT ⁽ᴮᴷ⁾ ######",
            "MLB 01: No Game Today",
            "NHL VIAPLAY 07: No Game Today",
            "PPV EVENT 02",
            "UFC 03:",
            "No Event Scheduled",
            "NO EVENT STREAMING NOW - | 8K | US: PPV 7",
            "LIVE EVENT 12 - NO EVENT",
            ":Golf  03",
            "Next Race: Schedule pending",
        ] {
            assert!(is_empty(name), "{name}");
        }
        for name in [
            "🔥 Miami @ Utah",
            "PPV EVENT 01: Tulsa Shootout (12.30 9:00 AM ET)",
            "TSN 1",
            "ESPN 8 The Ocho",
            "NFL Replay 3",
            "E!",
            "MGM+",
            "Sky Sports +",
            "Sportsnet Event ᵁᴴᴰ",
            "Celtics @ Bulls (Backup)",
        ] {
            assert!(!is_empty(name), "{name}");
        }
    }

    #[test]
    fn events_that_are_over() {
        let today = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        for name in [
            "Iowa vs. Drake @ Nov 19 19:00 :FOX ONE  13",
            "TBD vs TBD @ Dec 13 17:30 PM - Tennis",
            "Final | 2026-12-30 | PPV 7",
        ] {
            assert!(is_over(name, today), "{name}");
        }
        for name in [
            "Iowa vs. Drake @ Jan 2 19:00",
            "Iowa vs. Drake @ Jan 1 23:00",
            "Iowa vs. Drake @ Feb 3 19:00",
            "Fight start:2026-12-30 16:25 stop:2027-01-01 02:30",
            "Show @ 10AM",
            "PPV EVENT 01: Race (12.30 9:00 AM ET)",
            "Festival 2026",
        ] {
            assert!(!is_over(name, today), "{name}");
        }
    }

    #[test]
    fn off_changes_nothing() {
        let c = cfg(&[("CHANNEL_ORDER", "false"), ("HIDE_EMPTY", "false")]);
        let mut places = Places::new();
        let got = arrange(&c, None, &rows(&["### A ###", "TNT"]), &mut places, day(0));
        assert_eq!(numbers(&got), [("### A ###", "1"), ("TNT", "2")]);
        assert!(places.is_empty());
    }

    #[test]
    fn channels_in_4k_have_their_own_section() {
        let (c, mut places) = (cfg(&[]), Places::new());
        let mut lineup = rows(&[
            "Harbor Sports",
            "Harbor Sports \u{1d41}\u{1d34}\u{1d30}",
            "Lake Movies 4K",
            "NBC (Springfield) 4K",
            "##### PPV HD/4K #####",
            "Plain Sports",
        ]);
        lineup.push(("2078".into(), "game".into(), "[4K] Hawks @ Bears".into()));
        lineup.push(("2079".into(), "other".into(), "Hawks @ Lions".into()));
        let number = |got: &[Channel], id: &str| got.iter().find(|c| c.id == id).unwrap().number.clone();
        let uhd = "Harbor Sports \u{1d41}\u{1d34}\u{1d30}";
        let got = arrange(&c, None, &lineup, &mut places, day(0));
        assert_eq!(
            [uhd, "Lake Movies 4K", "game", "other", "NBC (Springfield) 4K"].map(|n| number(&got, n)),
            ["970", "971", "972", "2079", "60"]
        );
        assert_eq!(got[1].section, Some(UHD));
        let plain = number(&got, "Plain Sports");

        // The checks settle that one never is, and that another always is.
        let sizes = Sizes::from([("Lake Movies 4K".into(), false), ("Plain Sports".into(), true)]);
        let got = arrange_by(&c, None, &lineup, &sizes, &mut places, day(15));
        assert_eq!(["Lake Movies 4K", "Plain Sports", uhd].map(|n| number(&got, n)), ["600", "973", "970"]);
        assert_ne!(plain, "973");
        // Nothing moves again after that, and the game's number is its own again with another name.
        lineup[6].2 = "Hawks @ Bears".into();
        let got = arrange_by(&c, None, &lineup, &sizes, &mut places, day(16));
        assert_eq!(
            ["Lake Movies 4K", "Plain Sports", uhd, "game"].map(|n| number(&got, n)),
            ["600", "973", "970", "2078"]
        );
        // A number someone chose stays.
        let own = cfg(&[("CHANNEL_NUMBERS", "5=Plain Sports")]);
        assert_eq!(number(&arrange_by(&own, None, &lineup, &sizes, &mut places, day(16)), "Plain Sports"), "5");
    }

    #[test]
    fn a_full_4k_section_leaves_the_rest_where_they_are() {
        let (c, mut places) = (cfg(&[]), Places::new());
        // From before there was a 4K section.
        places.insert(
            "old".into(),
            Place { number: 985, name: "Odd One".into(), pinned: false, seen: day(0), uhd: false },
        );
        let mut names: Vec<String> = (0..40).map(|i| format!("Lake Sports {i} 4K")).collect();
        names.push("old|Odd One".into());
        let lineup = rows(&names.iter().map(String::as_str).collect::<Vec<_>>());
        let got = arrange(&c, None, &lineup, &mut places, day(0));
        assert_eq!(got.iter().filter(|c| c.section == Some(UHD)).count(), 29);
        assert_eq!(got.iter().filter(|c| c.section == Some(SPORTS)).count(), 11);
        assert_eq!((got[40].number.as_str(), got[40].section), ("985", Some(NOT_SORTED)));
        assert_eq!(arrange(&c, None, &lineup, &mut places, day(1)), got);
    }
}
