//! Decides whether two guide entries are the same broadcast.
//!
//! When unsure, the answer leans away from a match. A missed match costs one extra
//! stream. A wrong match puts someone on something they didn't choose.

use crate::listing::{Freshness, Listing, norm};
use crate::teams;
use regex::Regex;
use std::collections::BTreeSet;
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    /// Something in the guide rules it out, or there's nothing to go on.
    No,
    /// Looks the same, but the guide can't prove it.
    Likely,
    /// The guide has enough to be sure.
    Same,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub verdict: Verdict,
    pub why: String,
}

fn no(why: impl Into<String>) -> Match {
    Match { verdict: Verdict::No, why: why.into() }
}
fn likely(why: impl Into<String>) -> Match {
    Match { verdict: Verdict::Likely, why: why.into() }
}
fn same(why: impl Into<String>) -> Match {
    Match { verdict: Verdict::Same, why: why.into() }
}

#[derive(Clone, Copy, Debug)]
pub struct Rules {
    pub tolerance_min: i64,
    pub separate_4k: bool,
}

macro_rules! rx {
    ($name:ident, $pattern:expr) => {
        pub(crate) static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pattern).unwrap());
    };
}

rx!(UHD, r"\b(4k|uhd|2160p?)\b");
rx!(WOMEN, r"\b(women|womens|ladies|wsl|nwsl|wnba|pwhl|uwcl|lpga|wta)\b");
rx!(
    SHOULDER,
    r"\b(pre ?game|post ?game|pre ?match|post ?match|pre ?show|post ?show|countdown|preview|warm ?up|kickoff show|tailgate|press conference|red carpet)\b"
);
// The same event with a different presentation, which someone picks on purpose.
rx!(
    ALTERNATE,
    r"\b(manningcast|peyton|megacast|alternate|alt ?cast|skycam|all 22|command center|data ?cast|stat ?cast|bet ?cast|kids ?cast|nickelodeon|nick|toy story|funday|red ?zone|goal ?zone|goal rush|whip ?around|multi ?view|quad ?box|mosaic|audio descri\w+|described video|sign language|asl|commentary|watch ?along|watch party)\b"
);
rx!(NEWS, r"\b(news|newscast|newsroom|noticias|noticiero|weather|forecast|traffic|headlines)\b");
rx!(
    GENERIC,
    r"^(paid program(ming)?|infomercials?|teleshopping|shopping|to be announced|tba|tbd|no (information|info|data|program|programme|listing|guide|epg).*|public affairs( events?| programming)?|not available|unavailable|programming|programme|program|off ?air|sign off|local (program(ming)?|origination|content)|movies?|feature film|film|cinema|sports?|series|show|live|live (tv|event|stream|sports?)|event|special|various|music|music videos?|close|channel \w+|(college |nfl |nba |nhl |mlb |ncaa |mens |womens |live |high school |minor league )*(football|basketball|hockey|baseball|softball|soccer|golf|tennis|racing|boxing|wrestling|mma|cricket|rugby|volleyball|lacrosse)|nfl|nba|nhl|mlb|ncaa|ufc|wwe|premier league|la liga|bundesliga|serie a|sportscenter)$"
);
rx!(
    SPORT,
    r"\b(sports?|football|basketball|hockey|baseball|softball|soccer|nfl|nba|nhl|mlb|ncaa\w*|cfb|cbb|mls|premier league|la liga|serie a|bundesliga|ligue 1|champions league|rugby|cricket|lacrosse|volleyball|afl|cfl|bowl|ufc|mma|boxing|wwe|aew|nascar|formula 1|f1|motogp|indycar|grand prix|golf|pga|tennis|atp|olympics?)\b"
);
// Seen with these, the pro-team table can't be trusted. Houston at Cincinnati
// in college basketball isn't Texans at Bengals.
rx!(
    NOT_PRO,
    r"\b(college|ncaa\w*|cfb|cfp|cbb|wnba|mls|nwsl|soccer|ahl|pwhl|ufl|cfl|minor league|milb|high school|g league|lacrosse|rugby|cricket)\b"
);
rx!(LEAGUE, r"\b(nfl|nba|nhl|mlb)\b");
rx!(
    CLOCK,
    r"(?i)(@|\bat\b)?\s*\b\d{1,2}(:\d\d)?\s*([ap]\.?m\b\.?)(\s*(et|est|edt|ct|pt|pst|gmt|utc|bst)\b)?|(@|\bat\b)\s*\d{1,2}:\d\d"
);
rx!(SPLIT, r"(?i)\s+(vs?\.?|versus|at|@)\s+");
rx!(RANK, r"(?i)(\bno\.? ?|#)\d{1,2}\s+");
rx!(PARENS, r"\([^)]*\)|\[[^\]]*\]");
rx!(LEFT_CUT, r"[:|]|\.\s|\s[-\u{2013}\u{2014}]\s");
rx!(RIGHT_CUT, r"(?i)[:|,;]|\.\s|\.$|\s[-\u{2013}\u{2014}]\s|\s@\s|\s(from|in|on|live|at|for|as|with)\s");
rx!(DASH, r"\s+[-\u{2013}\u{2014}]\s+");
rx!(
    COUNTER,
    r"\b(game|week|round|day|part|night|stage|leg|heat|episode|ep|chapter|volume|vol|match|session|matchday|race|lap|set|hour) (\d+|one|two|three|four|five|six|seven)\b"
);
rx!(
    SESSION,
    r"\b(practice|qualifying|qualifiers?|sprint|race|prelims|early prelims|preliminary|main card|undercard|weigh in|semi ?finals?|quarter ?finals?|finals?|opening ceremony|closing ceremony|draft|shootout|heats?)\b"
);

// Big events with no two sides to look for.
rx!(
    BIG_EVENT,
    r"\b(ufc|bellator|pfl|boxing|fight night|wwe|aew|nascar|cup series|formula 1|formula one|f1|grand prix|indycar|indy 500|daytona 500|motogp|supercross|motocross|pga|lpga|liv golf|the masters|(us|british|french|australian) open|open championship|wimbledon|roland garros|ryder cup|presidents cup|kentucky derby|preakness|belmont stakes|olympics?|x games|world series of|tour de france)\b"
);

// Filler that guides use when a channel has nothing on.
rx!(
    NOTHING_ON,
    r"^(no (games?|events?|match(es)?|fights?|races?|broadcasts?)( (today|tonight|tomorrow|scheduled|available|currently|at this time|right now|on)\b.*)?|(next|upcoming) (game|event|match|fight|race|broadcast)s?\b.*|(event|game|match|broadcast|stream) (has )?(ended|over|finished|not started)\b.*|stream is live\b.*|(starts|starting|begins|coming) (at|in|soon|up)\b.*|off season|offseason|tonight \d{1,2} \d\d( [ap]m)?\b.*|(to be|will be) announced|tba|off (the )?air|offline|sign(ing)? off|no (program|programs|programming|information|info|data)( available)?|every (sun|mon|tues|wednes|thurs|fri|satur)day( morning| afternoon| evening| night)?)$"
);
rx!(
    NEXT_GAME,
    r"^next\b.*\b(mon|tue|wed|thu|fri|sat|sun)\w* \d{1,2} (jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)\b|\bnext (mon|tue|wed|thu|fri|sat|sun)\w* (jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)\w* \d"
);
// Shows that air more than one new episode a day, which stations schedule differently.
rx!(
    SEVERAL_A_DAY,
    r"\b(family feud|hot bench|judge|court|justice|paternity|divorce|cops|dateline|forensic files|maury|jerry springer|steve wilkos|25 words or less|pictionary|game show)\b"
);
rx!(COPY_WORDS, r"\b(backup|bkup|alt|hd|fhd|uhd|sd|4k|hevc|h ?26[45]|raw|(2160|1080|720|576|480)[pi]?\d*)\b");
rx!(AFFILIATE, r"(?i)^\s*(?:us\s*[:|-]\s*)?(cbs|nbc|abc|fox|cw|the cw|pbs|ion|mynetworktv|mytv)\s*[(\[]");

/// Known team names next to each other in a sentence: "the Buffalo Bills visit the Patriots".
static PROSE: LazyLock<Regex> = LazyLock::new(|| {
    let mut names: Vec<&str> = teams::INDEX.keys().map(String::as_str).filter(|n| n.len() > 3).collect();
    names.sort_by_key(|n| (std::cmp::Reverse(n.len()), *n));
    let names = names.join("|");
    Regex::new(&format!(
        r"\b({names}) (?:v|vs|versus|at|visit|visits|host|hosts|face|faces|against|take on|takes on|battle|meet) (?:the )?({names})\b"
    ))
    .unwrap()
});

const LANGUAGES: &[(&str, &str)] = &[
    (
        "es",
        r"\b(es|esp|spanish|espanol|deportes|telemundo|univision|unimas|tudn|universo|latino|latin|mx|galavision)\b",
    ),
    ("fr", r"\b(fr|french|francais|rds\d?|tva|ici)\b"),
    ("pt", r"\b(pt|portuguese|br)\b"),
    ("de", r"\b(de|german|deutsch)\b"),
    ("it", r"\b(it|italian|italia|italiano)\b"),
    ("ar", r"\b(ar|arabic)\b"),
    ("nordic", r"\b(viaplay|swedish|norwegian|danish|finnish|svenska|norsk|dansk)\b"),
];
static LANGUAGE_RX: LazyLock<Vec<(&str, Regex)>> =
    LazyLock::new(|| LANGUAGES.iter().map(|(code, p)| (*code, Regex::new(p).unwrap())).collect());

pub(crate) fn language(item: &Listing) -> &'static str {
    let name = norm(&item.channel);
    rx!(ENGLISH, r"\b(eng|english)\b");
    if ENGLISH.is_match(&name) {
        return "en";
    }
    if let Some((code, _)) = LANGUAGE_RX.iter().find(|(_, rx)| rx.is_match(&name)) {
        return code;
    }
    rx!(SPANISH, r"\b(en espanol|futbol|partido|en vivo|noticias)\b");
    if SPANISH.is_match(&norm(&format!("{} {}", item.title, item.sub_title))) { "es" } else { "en" }
}

fn clean_side(raw: &str, left: bool) -> String {
    let raw = PARENS.replace_all(raw, " ");
    // That period doesn't end a sentence.
    rx!(SAINT, r"\b(S[Tt]|F[Tt])\.\s");
    let raw = SAINT.replace_all(&raw, "$1 ");
    // Keep the piece nearest the separator, as in "NFL Football: Buffalo Bills".
    let piece = if left { LEFT_CUT.split(&raw).last() } else { RIGHT_CUT.split(&raw).next() }.unwrap_or("");
    let text = norm(piece);
    let mut words: Vec<&str> = text
        .split(' ')
        .filter(|w| {
            !matches!(
                *w,
                "" | "fc" | "afc" | "cf" | "sc" | "ac" | "the" | "club" | "live" | "hd" | "fhd" | "uhd" | "4k"
            )
        })
        .collect();
    let league = |w: &str| {
        matches!(
            w,
            "nfl"
                | "nba"
                | "nhl"
                | "mlb"
                | "ncaa"
                | "football"
                | "basketball"
                | "hockey"
                | "baseball"
                | "soccer"
                | "college"
                | "no"
                | "womens"
                | "mens"
        )
    };
    // Drop rankings, and league words that run into the first name.
    while words.len() > 1 && (words[0].chars().all(|c| c.is_ascii_digit()) || (left && league(words[0]))) {
        words.remove(0);
    }
    teams::full_school_name(teams::alias(&words.join(" ")))
}

/// The two sides of a game or fight, from the most trustworthy text first.
pub fn matchup(item: &Listing) -> Option<(String, String)> {
    let context = item.context();
    let blurb = item.blurb();
    let known = |n: &str| teams::INDEX.contains_key(n);
    if nothing_on(item) || NEWS.is_match(&norm(&item.title)) {
        return None;
    }
    if !NOT_PRO.is_match(&context) {
        for text in [&item.title, &item.sub_title, &item.channel, &blurb] {
            let text = norm(text);
            if let Some(c) = PROSE.captures(&text)
                && c[1] != c[2]
            {
                return Some((c[1].to_string(), c[2].to_string()));
            }
        }
    }
    let first_sentence: String = blurb.split(['.', ';']).next().unwrap_or("").chars().take(90).collect();
    for (i, text) in [&item.title, &item.sub_title, &item.channel, &first_sentence].into_iter().enumerate() {
        let prose = i == 3;
        let text: String =
            RANK.replace_all(&CLOCK.replace_all(text, " "), "").nfkd().collect::<String>().replace('@', " @ ");
        let splits: Vec<_> = SPLIT.captures_iter(&text).collect();
        // In "Quarterfinal at the Harbor Bowl - Lakeside vs. Hilltop", "at" says where it is.
        let versus = |c: &&regex::Captures| c[1].to_lowercase().starts_with('v');
        let Some(found) = splits.iter().find(versus).or(splits.first()) else {
            continue;
        };
        let whole = found.get(0).unwrap();
        let (a, b) = (clean_side(&text[..whole.start()], true), clean_side(&text[whole.end()..], false));
        let word = |s: &str| s.chars().any(char::is_alphabetic);
        if !word(&a) || !word(&b) || a == b || a.split(' ').count() > 5 || b.split(' ').count() > 5 {
            continue;
        }
        // A title is often split from its teams, as in "Quarterfinal at the Harbor Bowl" and then
        // "Lakeside vs. Hilltop".
        let teams_follow = i == 0 && SPLIT.captures_iter(&item.sub_title).any(|c| versus(&&c));
        if teams_follow && !versus(&found) && !(known(&a) && known(&b)) {
            continue;
        }
        // "X at Y" is ordinary English ("Breakfast at Tiffany's"), so it needs a sign of sport.
        if matches!(found[1].to_lowercase().as_str(), "at" | "@")
            && !(known(&a) && known(&b))
            // A description has too many other uses for it, like "an inside look at the league".
            && (prose || !SPORT.is_match(&context))
        {
            continue;
        }
        return Some((a, b));
    }
    // Event channels: "LIVE | NHL MINNESOTA - VEGAS (ENG) | Mon 28 Dec".
    for part in item.channel.split('|') {
        let sides: Vec<&str> = DASH.split(part).collect();
        if let [a, b] = sides.as_slice() {
            let (a, b) = (clean_side(a, true), clean_side(b, false));
            if a != b && known(&a) && known(&b) {
                return Some((a, b));
            }
        }
    }
    // "Bruins - Leafs" only counts when the text is nothing but two known teams.
    for text in [&item.sub_title, &item.title] {
        let tail = text.split_once(':').map_or(text.as_str(), |(_, t)| t);
        let parts: Vec<String> = DASH.split(tail).map(norm).collect();
        if let [a, b] = parts.as_slice()
            && known(a)
            && known(b)
        {
            return Some((a.clone(), b.clone()));
        }
    }
    None
}

type Game = (String, BTreeSet<String>);

/// Every pro game these two names could mean.
fn pro_games(item: &Listing, sides: &(String, String)) -> BTreeSet<Game> {
    let context = item.context();
    let mut games = BTreeSet::new();
    if NOT_PRO.is_match(&context) {
        return games;
    }
    let (Some(a), Some(b)) = (teams::INDEX.get(&sides.0), teams::INDEX.get(&sides.1)) else {
        return games;
    };
    for x in a {
        for y in b {
            let (league, other) = (x.split(':').next().unwrap(), y.split(':').next().unwrap());
            if league == other && x != y {
                games.insert((league.to_string(), BTreeSet::from([x.clone(), y.clone()])));
            }
        }
    }
    let hint = |league: &str| {
        LEAGUE.find_iter(&context).any(|m| m.as_str() == league)
            || match league {
                "nfl" => context.contains("night football"),
                "nba" => context.contains("basketball"),
                "nhl" => context.contains("hockey"),
                _ => context.contains("baseball"),
            }
    };
    if games.iter().any(|g| hint(&g.0)) {
        games.retain(|g| hint(&g.0));
    }
    games
}

/// "Michigan" and "Michigan Wolverines" are one team. "Michigan State" is another.
fn same_name(a: &str, b: &str) -> bool {
    const DIFFERENT_TEAM: &[&str] = &[
        "state",
        "st",
        "tech",
        "united",
        "city",
        "am",
        "southern",
        "northern",
        "eastern",
        "western",
        "central",
        "north",
        "south",
        "east",
        "west",
        "christian",
        "international",
        "ii",
        "b",
        "u23",
        "u21",
        "u20",
        "u19",
        "u18",
        "u17",
        "reserves",
        "women",
        "womens",
        "academy",
        "wednesday",
        "county",
        "rovers",
        "athletic",
        "real",
        "sporting",
        "inter",
        "new",
        "jr",
        "a",
    ];
    if a == b {
        return true;
    }
    let (x, y): (BTreeSet<&str>, BTreeSet<&str>) = (a.split(' ').collect(), b.split(' ').collect());
    (x.is_subset(&y) || y.is_subset(&x)) && !x.symmetric_difference(&y).any(|w| DIFFERENT_TEAM.contains(w))
}

/// Who's playing, worked out once so many listings can be compared quickly.
pub struct Sides {
    names: (String, String),
    pro: BTreeSet<Game>,
    women: bool,
    /// The title of an event that isn't one side against another.
    titled: Option<String>,
}

pub fn sides(item: &Listing) -> Option<Sides> {
    let women = WOMEN.is_match(&item.context());
    let Some(names) = matchup(item) else {
        let title = norm(&format!("{} {}", core_title(item), item.sub_title));
        let big = BIG_EVENT.is_match(&title);
        return big.then(|| Sides { names: Default::default(), pro: BTreeSet::new(), women, titled: Some(title) });
    };
    Some(Sides { pro: pro_games(item, &names), women, names, titled: None })
}

impl Sides {
    pub fn same(&self, other: &Self) -> bool {
        if self.titled.is_some() || other.titled.is_some() {
            return self.titled == other.titled;
        }
        let (a, b) = (&self.names, &other.names);
        if self.women != other.women || self.pro.is_empty() != other.pro.is_empty() {
            return false;
        }
        if !self.pro.is_empty() {
            return self.pro.intersection(&other.pro).next().is_some();
        }
        (same_name(&a.0, &b.0) && same_name(&a.1, &b.1)) || (same_name(&a.0, &b.1) && same_name(&a.1, &b.0))
    }

    /// "nhl", if that's the only league both teams could be in.
    pub fn league(&self) -> Option<&str> {
        let (league, _) = self.pro.first()?;
        self.pro.iter().all(|(l, _)| l == league).then_some(league)
    }

    pub fn is_pro(&self) -> bool {
        !self.pro.is_empty()
    }

    /// Teams in these leagues never play each other twice in a day, so a later one is a repeat.
    pub fn plays_once_a_day(&self) -> bool {
        !self.pro.is_empty() && self.pro.iter().all(|(league, _)| league != "mlb")
    }

    /// An event with its own name, like a fight card or a race.
    pub fn is_titled(&self) -> bool {
        self.titled.is_some()
    }

    /// The same for every listing of a game, as far as the names allow.
    pub fn key(&self) -> String {
        if let Some(title) = &self.titled {
            return title.clone();
        }
        if let (1, Some((_, teams))) = (self.pro.len(), self.pro.first()) {
            return teams.iter().cloned().collect::<Vec<_>>().join(" / ");
        }
        let mut names = [self.names.0.as_str(), self.names.1.as_str()];
        names.sort();
        format!("{}{}", names.join(" / "), if self.women { " / women" } else { "" })
    }

    /// True when this text names a matchup, like "Rangers at Bruins".
    pub fn named_in(&self, text: &str) -> bool {
        SPLIT.is_match(text) || PROSE.is_match(&norm(text))
    }
}

impl std::fmt::Display for Sides {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        if let Some(title) = &self.titled {
            return write!(f, "{}", capitalize(title));
        }
        write!(f, "{} vs. {}", capitalize(&self.names.0), capitalize(&self.names.1))
    }
}

/// Not a pregame show, and not a version someone picks on purpose.
pub fn is_main_feed(item: &Listing) -> bool {
    let head = norm(&format!("{} {}", item.title, item.sub_title));
    !nothing_on(item)
        && !SHOULDER.is_match(&head)
        && !ALTERNATE.is_match(&head)
        && !ALTERNATE.is_match(&norm(&item.channel))
}

pub fn is_uhd(item: &Listing) -> bool {
    named_uhd(&item.channel)
}

pub fn named_uhd(channel: &str) -> bool {
    UHD.is_match(&norm(channel))
}

pub fn is_backup(item: &Listing) -> bool {
    norm(&item.channel).split(' ').any(|w| matches!(w, "backup" | "bkup" | "alt"))
}

/// "Game 3" in one listing and "Game 5" in the other means different events.
fn counters_conflict(a: &Listing, b: &Listing) -> Option<String> {
    let find = |i: &Listing| -> Vec<(String, String)> {
        let text = norm(&format!("{} {} {}", i.title, i.sub_title, i.blurb()));
        COUNTER
            .captures_iter(&text)
            .map(|c| {
                let n =
                    ["zero", "one", "two", "three", "four", "five", "six", "seven"].iter().position(|w| *w == &c[2]);
                (c[1].to_string(), n.map_or(c[2].trim_start_matches('0').to_string(), |n| n.to_string()))
            })
            .collect()
    };
    let (x, y) = (find(a), find(b));
    x.iter().find_map(|(word, n)| {
        let others: Vec<&String> = y.iter().filter(|(w, _)| w == word).map(|(_, n)| n).collect();
        let mine = x.iter().filter(|(w, _)| w == word).any(|(_, n)| others.contains(&n));
        (!others.is_empty() && !mine).then(|| format!("{word} {n} and {word} {}", others[0]))
    })
}

fn dates_conflict(a: &Listing, b: &Listing) -> bool {
    let (x, y) = (a.written_dates(), b.written_dates());
    !x.is_empty() && !y.is_empty() && !x.iter().any(|d| y.iter().any(|e| (*d - *e).num_days().abs() <= 1))
}

fn capitalize(name: &str) -> String {
    let word = |w: &str| w[..1].to_uppercase() + &w[1..];
    name.split(' ')
        .map(|w| if w.is_ascii() && !w.is_empty() { word(w) } else { w.to_string() })
        .collect::<Vec<_>>()
        .join(" ")
}

fn compare_games(
    a: &Listing,
    b: &Listing,
    ma: &(String, String),
    mb: &(String, String),
    rules: Rules,
    gap: Option<i64>,
) -> Match {
    if WOMEN.is_match(&a.context()) != WOMEN.is_match(&b.context()) {
        return no("men's and women's events");
    }
    let (ga, gb) = (pro_games(a, ma), pro_games(b, mb));
    let sure;
    let what = if !ga.is_empty() && !gb.is_empty() {
        let shared: Vec<&Game> = ga.intersection(&gb).collect();
        let Some((league, sides)) = shared.first() else {
            return no("different games");
        };
        sure = ga.len() == 1 && gb.len() == 1;
        let names: Vec<String> = sides.iter().map(|t| capitalize(t.split(':').nth(1).unwrap())).collect();
        if sure {
            format!("{} game, {}", league.to_uppercase(), names.join(" and "))
        } else {
            format!("possibly {}", names.join(" and "))
        }
    } else if (same_name(&ma.0, &mb.0) && same_name(&ma.1, &mb.1))
        || (same_name(&ma.0, &mb.1) && same_name(&ma.1, &mb.0))
    {
        // One listing fits a pro game and the other doesn't, so the sport may differ.
        sure = ga.is_empty() == gb.is_empty();
        format!("{} and {}", capitalize(&ma.0), capitalize(&ma.1))
    } else {
        return no("different matchups");
    };

    // From here the teams match. The danger is an earlier game between them.
    let Some(gap) = gap else {
        // One is an event channel named after the game, with no guide of its own.
        return match (a.freshness(), b.freshness()) {
            (Freshness::Replay, _) | (_, Freshness::Replay) => no("same teams, but one is a replay"),
            (Freshness::Live, _) | (_, Freshness::Live) if sure => same(format!("same live event ({what})")),
            (Freshness::Live, _) | (_, Freshness::Live) => {
                likely(format!("same teams, but the listings are vague ({what})"))
            }
            _ if a.title.is_empty() && b.title.is_empty() => {
                likely(format!("channels named for the same game ({what})"))
            }
            _ => no("same teams, but nothing says the game is on now"),
        };
    };
    if gap > rules.tolerance_min {
        return no(format!("same teams, but the start times are {gap} minutes apart"));
    }
    match (a.freshness(), b.freshness()) {
        (Freshness::Replay, Freshness::Replay) => {
            let one_airing = gap <= 3 && a.first_aired.is_some() && a.first_aired == b.first_aired;
            if one_airing && sure {
                same(format!("same replay ({what})"))
            } else {
                no("same teams, but these are replays that may be of different games")
            }
        }
        (Freshness::Replay, _) | (_, Freshness::Replay) => no("same teams, but one is a replay"),
        _ if !sure => likely(format!("same teams, but the listings are vague ({what})")),
        (Freshness::Live, Freshness::Live) => same(format!("same live event ({what})")),
        _ => likely(format!("same teams ({what}), but the guide doesn't say both are live")),
    }
}

/// The title without words that vary between channels.
pub fn core_title(item: &Listing) -> String {
    let text = norm(&PARENS.replace_all(&item.title, " "));
    let mut words: Vec<&str> = text.split(' ').collect();
    while words.len() > 1 && matches!(words[0], "new" | "live" | "the" | "movie" | "film" | "premiere") {
        words.remove(0);
    }
    while words.len() > 1 && matches!(words[words.len() - 1], "new" | "live" | "hd") {
        words.pop();
    }
    words.join(" ")
}

pub fn is_sport(item: &Listing) -> bool {
    SPORT.is_match(&norm(&format!("{} {} {}", item.title, item.sub_title, item.categories.join(" "))))
}

/// Titles that say nothing about what's on, or that every station uses for its own show.
fn too_generic(item: &Listing) -> bool {
    let title = core_title(item);
    title.is_empty()
        || GENERIC.is_match(&title)
        || (NEWS.is_match(&title) && !(item.is_live && title.split(' ').count() > 5))
}

fn same_event_title(a: &str, b: &str) -> bool {
    const FILLER: &[&str] =
        &["the", "live", "of", "and", "on", "at", "from", "coverage", "tv", "new", "a", "presents", "f1"];
    let words = |t: &str| -> BTreeSet<String> {
        t.replace("formula 1", "f1").split(' ').filter(|w| !FILLER.contains(w)).map(String::from).collect()
    };
    let (x, y) = (words(a), words(b));
    let number =
        |s: &BTreeSet<String>| s.iter().filter(|w| w.chars().all(|c| c.is_ascii_digit())).cloned().collect::<Vec<_>>();
    let shared = x.intersection(&y).count();
    shared >= 2
        && number(&x) == number(&y)
        && shared * 10 >= x.len().min(y.len()) * 8
        && shared * 2 >= x.len().max(y.len())
}

fn compare_shows(a: &Listing, b: &Listing, rules: Rules, gap: Option<i64>) -> Match {
    if too_generic(a) || too_generic(b) {
        let differ = core_title(a) != core_title(b);
        return no(if differ { "different titles" } else { "the title is too general to compare" });
    }
    let Some(gap) = gap else {
        return no("no guide times to compare");
    };
    let (ta, tb) = (core_title(a), core_title(b));
    let event = is_sport(a) && is_sport(b);
    if ta != tb {
        // Races, fight nights, and tournaments are worded differently by each channel.
        if !event || !same_event_title(&ta, &tb) {
            return no("different titles");
        }
        let session = |i: &Listing| -> BTreeSet<String> {
            SESSION.find_iter(&norm(&format!("{} {}", i.title, i.sub_title))).map(|m| m.as_str().to_string()).collect()
        };
        if session(a) != session(b) {
            return no("different parts of an event");
        }
    }
    if event {
        if gap > rules.tolerance_min {
            return no(format!("same event name, but the start times are {gap} minutes apart"));
        }
        if (a.freshness() == Freshness::Replay) != (b.freshness() == Freshness::Replay) {
            return no("same event name, but one is a replay");
        }
        if ta != tb || gap > 3 {
            return likely("similar event names");
        }
    }
    if gap > 3 {
        return no(format!("same title, but the start times are {gap} minutes apart"));
    }

    // Same title at the same time. Now it has to be the same episode.
    let (sa, sb) = (norm(&a.sub_title), norm(&b.sub_title));
    let named = |s: &str, t: &str| !s.is_empty() && s != t && !COUNTER.find(s).is_some_and(|m| m.as_str() == s);
    let both_named = named(&sa, &ta) && named(&sb, &tb);
    let numbers = |i: &Listing| Some((i.season?, i.episode?)).filter(|(_, e)| *e > 0);
    let result = if let (Some(x), Some(y)) = (numbers(a), numbers(b)) {
        if x != y {
            return no(format!("different episodes (S{}E{} and S{}E{})", x.0, x.1, y.0, y.1));
        }
        if both_named && sa != sb {
            likely("same episode number, but different episode names")
        } else {
            same(format!("same episode (S{}E{})", x.0, x.1))
        }
    } else if both_named {
        if sa != sb {
            return no("different episode names");
        }
        // Game shows give a whole week of episodes one name, so the dates have to agree too.
        let undated = |i: &Listing| !i.is_new && i.first_aired.is_none();
        match (a.first_aired, b.first_aired) {
            (Some(x), Some(y)) if x != y && recent(a) && recent(b) => {
                return no("same episode name, but first aired on different days");
            }
            _ if (a.is_new && undated(b)) || (b.is_new && undated(a)) => {
                likely("same episode name, but only one is marked new")
            }
            _ => same("same episode name"),
        }
    } else if new_on_network(a, b, &ta) {
        same("same new episode on one network")
    } else if let (Some(x), Some(y)) = (a.first_aired, b.first_aired) {
        if x != y {
            return no("first aired on different days");
        }
        if is_movie(a) && is_movie(b) {
            same("same movie and release date")
        } else if new_everywhere(a, b, &ta) {
            same("same new episode")
        } else {
            // Some guides give every episode the date the series began.
            likely("same title and first air date, but that could be the whole series' date")
        }
    } else if !a.movie_id.is_empty() && a.movie_id == b.movie_id && is_movie(a) && is_movie(b) {
        same("same movie")
    } else if let (Some(x), Some(y), true) = (a.year, b.year, is_movie(a) && is_movie(b)) {
        if x != y {
            return no("movies from different years");
        }
        same("same movie and year")
    } else if a.is_live && b.is_live && norm(&a.description).len() >= 40 && norm(&a.description) == norm(&b.description)
    {
        same("same live event")
    } else {
        likely("same title and time, but the guide doesn't say which episode")
    };
    // Same start but very different lengths suggests a different cut or a marathon block.
    if let (Some(x), Some(y)) = (a.minutes(), b.minutes())
        && (x - y).abs() > 10.max(x.max(y) / 5)
        && result.verdict == Verdict::Same
    {
        return likely(format!("{}, but one runs {} minutes longer", result.why, (x - y).abs()));
    }
    result
}

/// Stations of one network airing a new episode at the same moment. The descriptions
/// have to match too, since stations also buy shows on their own.
fn recent(item: &Listing) -> bool {
    item.start.zip(item.first_aired).is_some_and(|(start, aired)| (start.date_naive() - aired).num_days() <= 30)
}

fn new_on_network(a: &Listing, b: &Listing, title: &str) -> bool {
    let network = |i: &Listing| AFFILIATE.captures(&i.channel).map(|c| c[1].to_lowercase());
    network(a).is_some() && network(a) == network(b) && same_new_description(a, b, title)
}

/// The same, on any channel, when both listings are also dated today.
fn new_everywhere(a: &Listing, b: &Listing, title: &str) -> bool {
    a.freshness() == Freshness::Live && b.freshness() == Freshness::Live && same_new_description(a, b, title)
}

fn same_new_description(a: &Listing, b: &Listing, title: &str) -> bool {
    let about = norm(&a.description);
    // Some guides date an episode today without marking it new.
    let fresh = |i: &Listing| i.is_new || i.start.is_some_and(|s| i.first_aired == Some(s.date_naive()));
    (a.is_new || b.is_new)
        && fresh(a)
        && fresh(b)
        && about.len() >= 40
        && about == norm(&b.description)
        && !SEVERAL_A_DAY.is_match(title)
}

/// "NFL Network", "NFL Network (Backup)", and "NFL Network 1080p" are one channel.
fn one_channel(a: &Listing, b: &Listing, gap: Option<i64>) -> bool {
    let full = |i: &Listing| norm(&i.channel);
    let base = base_name(a);
    if base.is_empty() || base != base_name(b) {
        return false;
    }
    let (ta, tb) = (core_title(a), core_title(b));
    if ta.is_empty() || tb.is_empty() {
        // Numbered channels like "NBA 05" can repeat across lists with different games.
        return full(a) != full(b) || (matchup(a).is_some() && ta == tb);
    }
    let (sa, sb) = (norm(&a.sub_title), norm(&b.sub_title));
    ta == tb && gap.is_some_and(|g| g <= 3) && (sa == sb || sa.is_empty() || sb.is_empty())
}

/// What rules out most pairs, worked out once for each listing. A full scan has far too many
/// pairs to compare them all from scratch.
pub struct Outline {
    base: String,
    untitled: bool,
    shoulder: bool,
    game: Option<((String, String), BTreeSet<Game>)>,
}

impl Outline {
    pub fn new(item: &Listing) -> Self {
        let game = matchup(item).map(|names| {
            let pro = pro_games(item, &names);
            (names, pro)
        });
        Self {
            base: base_name(item),
            untitled: core_title(item).is_empty(),
            shoulder: SHOULDER.is_match(&norm(&format!("{} {}", item.title, item.sub_title))),
            game,
        }
    }

    /// False only if `compare` is sure to say no.
    pub fn may_match(&self, other: &Self) -> bool {
        if self.base == other.base {
            return true;
        }
        match (&self.game, &other.game) {
            (Some((a, x)), Some((b, y))) if !self.shoulder && !other.shoulder => {
                if !x.is_empty() && !y.is_empty() {
                    return x.intersection(y).next().is_some();
                }
                (same_name(&a.0, &b.0) && same_name(&a.1, &b.1)) || (same_name(&a.0, &b.1) && same_name(&a.1, &b.0))
            }
            (None, None) => !(self.untitled || other.untitled),
            _ => true,
        }
    }
}

/// The channel's name without words like "Backup" and "1080p".
fn base_name(item: &Listing) -> String {
    COPY_WORDS.replace_all(&norm(&item.channel), " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The channel's filler text, like "No Game Today", if that's all it has.
pub(crate) fn nothing_on(item: &Listing) -> bool {
    let text = if item.title.is_empty() { item.channel.split_once(':').map_or("", |(_, t)| t) } else { &item.title };
    // Team channels name their next game in the title: "Athletics - Next: Thu Mar 25, 4:12 PM".
    NOTHING_ON.is_match(&norm(text)) || NEXT_GAME.is_match(&norm(&format!("{} {}", item.title, item.sub_title)))
}

fn is_movie(item: &Listing) -> bool {
    item.categories.iter().any(|c| c.split(' ').any(|w| matches!(w, "movie" | "movies" | "film" | "films" | "cinema")))
}

/// Compare two current listings. This doesn't depend on their order.
pub fn compare(a: &Listing, b: &Listing, rules: Rules) -> Match {
    if language(a) != language(b) || (!a.language.is_empty() && !b.language.is_empty() && a.language != b.language) {
        return no("different languages");
    }
    if rules.separate_4k && UHD.is_match(&norm(&a.channel)) != UHD.is_match(&norm(&b.channel)) {
        return no("one is 4K and the other isn't");
    }
    if nothing_on(a) || nothing_on(b) {
        return no("one has nothing on right now");
    }
    let gap = a.start.zip(b.start).map(|(x, y)| (x - y).num_minutes().abs());
    if one_channel(a, b, gap) {
        return same("copies of one channel");
    }
    let head = |i: &Listing| norm(&format!("{} {} {}", i.channel, i.title, i.sub_title));
    let special = |i: &Listing| ALTERNATE.find(&head(i)).map(|m| m.as_str().to_string());
    if special(a) != special(b) {
        return no(format!("one is a special version ({})", special(a).or(special(b)).unwrap_or_default()));
    }
    let shoulder = |i: &Listing| SHOULDER.is_match(&norm(&format!("{} {}", i.title, i.sub_title)));
    if shoulder(a) != shoulder(b) {
        return no("one is a pregame or postgame show");
    }
    if let Some(what) = counters_conflict(a, b) {
        return no(format!("different installments ({what})"));
    }
    if dates_conflict(a, b) {
        return no("different dates in the listings");
    }
    match (matchup(a), matchup(b)) {
        (Some(ma), Some(mb)) if !shoulder(a) => compare_games(a, b, &ma, &mb, rules, gap),
        _ => compare_shows(a, b, rules, gap),
    }
}
