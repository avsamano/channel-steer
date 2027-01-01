//! Repairs Dispatcharr's XMLTV guide on its way to Jellyfin.
//!
//! Some guides write the category, year, and episode into the title and description instead
//! of the fields Jellyfin reads. This adds the missing fields. Everything it doesn't
//! understand passes through unchanged.

use crate::events::{self, Candidate, Event};
use crate::listing::{Listing, norm, say_once, split_title, take_labels};
use crate::matcher::{matchup, nothing_on, sides};
use crate::order::{Change, Renumber, is_over};
use crate::teams;
use chrono::{DateTime, Utc};
use regex::Regex;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::LazyLock;

/// The rows and filters Jellyfin has for live TV.
pub const ROWS: [&str; 4] = ["Movies", "Sports", "Kids", "News"];
const MOVIES: usize = 0;
const SPORTS: usize = 1;

/// The default category names behind each row, from Jellyfin's ListingsProviderInfo.cs.
/// A category has to be exactly one of these, ignoring capitals.
const JELLYFIN: [&[&str]; 4] = [
    &["movie"],
    &["sports", "basketball", "baseball", "football"],
    &["kids", "family", "children", "childrens", "disney"],
    &["news", "journalism", "documentary", "current affairs"],
];

/// More than any real listing or channel list needs.
const MAX_BUFFER: usize = 64 << 20;
const MAX_TITLES: usize = 500;
const MAX_CANDIDATES: usize = 30_000;

fn rows_for<'a>(categories: impl IntoIterator<Item = &'a str>) -> [bool; 4] {
    let mut rows = [false; 4];
    for c in categories {
        for (row, names) in rows.iter_mut().zip(JELLYFIN) {
            *row |= names.iter().any(|n| n.eq_ignore_ascii_case(c));
        }
    }
    rows
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Movie,
    Sport,
    Kids,
    News,
    Show,
}

/// What guides call things, by kind. The names are in `norm` form.
static KINDS: LazyLock<HashMap<&str, Kind>> = LazyLock::new(|| {
    let lists = [
        (Kind::Movie, "movie|movies|film|feature film|tv movie"),
        (
            Kind::Sport,
            "sports|sport|sports event|sport event|sports non event|sports talk|classic sport event|playoff sports|\
             multi sport event|action sports|football|american football|basketball|baseball|softball|hockey|field hockey|\
             soccer|golf|tennis|table tennis|cricket|rugby|rugby union|rugby league|lacrosse|volleyball|boxing|wrestling|\
             pro wrestling|mixed martial arts|mma|martial arts|ufc|auto racing|motorsports|motor sports|motorcycle racing|\
             motorcycle|horse racing|rodeo|cycling|triathlon|gymnastics|figure skating|skiing|alpine skiing|snowboarding|\
             bowling|billiards|snooker|darts|badminton|weightlifting|surfing",
        ),
        (Kind::Kids, "kids|kids and family|children|childrens|family"),
        (Kind::News, "news|newsmagazine|news magazine|news and documentary|weather|current affairs"),
        (
            Kind::Show,
            "reality|reality tv|competition reality|sitcom|comedy|comedy drama|dark comedy|romantic comedy|standup|game show|\
             game shows|series|miniseries|drama|crime drama|historical drama|docudrama|documentary|docu series|biography|\
             history|law|legal|crime|true crime|talk|talk show|talk shows|interview|entertainment|special|specials|\
             animated|animation|anime|action|action and adventure|adventure|thriller|suspense|mystery|horror|paranormal|\
             science fiction|sci fi|sci fi and fantasy|fantasy|romance|western|war|variety|cooking|food|music|concert|musical|\
             performing arts|soap|soaps|holiday|medical|travel|classic tv|religious|house garden|home improvement|\
             outdoors|hunting|fishing|science|technology|nature|animals|how to|public affairs|politics|educational|\
             anthology|health|exercise|auto|automotive|fashion|collectibles|auction|shopping|consumer|community|\
             lifestyle|awards|poker",
        ),
    ];
    lists.iter().flat_map(|(kind, names)| names.split('|').map(|n| (n.trim(), *kind))).collect()
});

/// The name to write for a guide's own category.
fn label(raw: &str) -> String {
    let raw = raw.trim();
    // Jellyfin counts "Documentary" as news, which would put nature films in the News row.
    if norm(raw) == "documentary" {
        return "Documentaries".into();
    }
    let mut chars = raw.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

pub(crate) fn decode(text: &str) -> String {
    static CODE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"&(?:#(\d{1,7})|#[xX]([0-9a-fA-F]{1,6})|(amp|lt|gt|quot|apos));").unwrap());
    if !text.contains('&') {
        return text.to_string();
    }
    CODE.replace_all(text, |c: &regex::Captures| {
        let number = c
            .get(1)
            .and_then(|d| d.as_str().parse().ok())
            .or_else(|| c.get(2).and_then(|h| u32::from_str_radix(h.as_str(), 16).ok()));
        match (number, c.get(3).map(|n| n.as_str())) {
            (Some(n), _) => char::from_u32(n).map_or_else(|| c[0].to_string(), String::from),
            (_, Some("amp")) => "&".into(),
            (_, Some("lt")) => "<".into(),
            (_, Some("gt")) => ">".into(),
            (_, Some("quot")) => "\"".into(),
            _ => "'".into(),
        }
    })
    .into_owned()
}

fn encode(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The first `<name>text</name>` in a listing: where its text is, and where the element ends.
pub(crate) fn element(xml: &str, name: &str) -> Option<(std::ops::Range<usize>, usize)> {
    let mut from = 0;
    loop {
        let at = from + xml[from..].find(&format!("<{name}"))?;
        let after = at + 1 + name.len();
        match xml.as_bytes().get(after)? {
            b'>' | b' ' => {
                let open = after + xml[after..].find('>')? + 1;
                if xml[..open].ends_with("/>") {
                    return None;
                }
                let close = open + xml[open..].find(&format!("</{name}>"))?;
                return Some((open..close, close + name.len() + 3));
            }
            _ => from = after,
        }
    }
}

pub(crate) fn attribute(xml: &str, name: &str) -> Option<String> {
    let tag = &xml[..xml.find('>')?];
    let at = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    Some(decode(&tag[at..at + tag[at..].find('"')?]))
}

/// The element with one attribute of its first tag changed.
fn set_attribute(xml: &str, name: &str, value: &str) -> String {
    let tag = &xml[..xml.find('>').unwrap_or(xml.len())];
    let key = format!(" {name}=\"");
    let Some(from) = tag.find(&key).map(|at| at + key.len()) else { return xml.to_string() };
    let Some(to) = tag[from..].find('"').map(|n| from + n) else { return xml.to_string() };
    format!("{}{}{}", &xml[..from], encode(value), &xml[to..])
}

pub(crate) fn time(text: Option<String>) -> Option<DateTime<Utc>> {
    let text = text?;
    DateTime::parse_from_str(&text, "%Y%m%d%H%M%S %z").ok().map(|t| t.with_timezone(&Utc))
}

/// What the end of a description says: "(Sitcom) - 2009-05-18", "(movie) - 2001", "(S6, ep 4)".
#[derive(Default)]
struct Ending {
    names: Vec<String>,
    year: Option<String>,
    /// The date is a year and nothing more.
    year_only: bool,
    /// Where it starts.
    at: Option<usize>,
}

fn ending(description: &str) -> Ending {
    static TAIL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\(([^()]{2,120})\)\s*(?:-\s*((?:19|20)\d\d)(-?\d\d-?\d\d)?)?\s*$").unwrap());
    static BETWEEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*,\s*|\s+/\s+").unwrap());
    let Some(c) = TAIL.captures(description) else {
        return Ending::default();
    };
    Ending {
        // "Kids + Family" is one category, so a plus sign doesn't separate them.
        names: BETWEEN.split(&c[1].replace(" + ", " & ")).map(str::to_string).collect(),
        year: c.get(2).map(|y| y.as_str().to_string()),
        year_only: c.get(2).is_some() && c.get(3).is_none(),
        at: Some(c.get(0).unwrap().start()),
    }
}

fn episode_number(text: &str) -> Option<(u32, u32)> {
    static NUMBER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\bS(\d{1,4})[ ,.]*E(?:p(?:isode)?)?\.? ?(\d{1,4})\b").unwrap());
    let c = NUMBER.captures(text)?;
    let (season, episode) = (c[1].parse().ok()?, c[2].parse().ok()?);
    (season > 0 && episode > 0).then_some((season, episode))
}

/// Two teams it knows, like "Miami Heat @ Dallas Mavericks". Event channels often keep the
/// name of a game from some other day, and that isn't a game to list now.
fn is_game(item: &Listing) -> bool {
    static VERSUS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i) (?:at|@|vs?\.?) ").unwrap());
    VERSUS.is_match(&item.title)
        && !item.titled_for_another_day()
        && matchup(item).is_some_and(|(a, b)| teams::INDEX.contains_key(&a) && teams::INDEX.contains_key(&b))
}

/// Paid programming and shopping, by its title or its kind.
fn is_ad<'a>(title: &str, mut kinds: impl Iterator<Item = &'a String>) -> bool {
    static AD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(paid program(s|me|mes|ming)?|programa pagado|infomercials?|teleshopping|home shopping)\b")
            .unwrap()
    });
    let kind = |k: &String| {
        matches!(norm(k).as_str(), "paid program" | "paid programming" | "infomercial" | "shopping" | "consumer")
    };
    AD.is_match(&norm(title)) || kinds.any(kind)
}

struct Repaired {
    /// Paid programming, or nothing at all.
    clutter: bool,
    xml: String,
    title: String,
    before: [bool; 4],
    after: [bool; 4],
}

/// One `<programme>` element. None means there's nothing here to work with.
fn repair(xml: &str) -> Option<Repaired> {
    static CATEGORY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"<category(?: [^>]*)?>([^<]*)</category>").unwrap());
    static YEAR_TITLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\(((?:19|20)\d\d)\)$").unwrap());

    let (title_at, title_end) = element(xml, "title")?;
    let raw_title = decode(&xml[title_at.clone()]);
    let (title, labels) = take_labels(&raw_title);
    let title = say_once(&title).to_string();
    if title.is_empty() {
        return None;
    }
    let sub = element(xml, "sub-title");
    let desc = element(xml, "desc");
    let description = desc.as_ref().map(|(r, _)| decode(&xml[r.clone()])).unwrap_or_default();
    let had: Vec<String> = CATEGORY.captures_iter(xml).map(|c| decode(&c[1]).trim().to_string()).collect();
    let before = rows_for(had.iter().map(String::as_str));

    let (start, stop) = (time(attribute(xml, "start")), time(attribute(xml, "stop")));
    let item = Listing { title: title.clone(), description: description.clone(), start, ..Default::default() };
    if nothing_on(&item) {
        return Some(Repaired { clutter: true, xml: xml.to_string(), title, before, after: before });
    }

    let end = ending(&description);
    let clutter =
        is_ad(&title, had.iter().chain(&end.names)) || is_over(&title, start.unwrap_or_default().date_naive());
    let known: Vec<(String, Kind)> =
        had.iter().chain(&end.names).filter_map(|n| KINDS.get(norm(n).as_str()).map(|k| (label(n), *k))).collect();
    let is = |kind: Kind| known.iter().any(|(_, k)| *k == kind);
    let length = stop.zip(start).map(|(e, s)| (e - s).num_minutes());
    // Some film channels only give the genre, as in "Calendar Girls (2003)" and "(Comedy drama) - 2003".
    let named_like_a_movie = end.year_only
        && !known.is_empty()
        && length.is_some_and(|m| m >= 70)
        && YEAR_TITLE.captures(&title).is_some_and(|c| Some(&c[1]) == end.year.as_deref());
    let movie = is(Kind::Movie) || (named_like_a_movie && !is(Kind::Sport));
    // A film about football isn't football.
    let sport = !movie && (before[SPORTS] || is(Kind::Sport) || is_game(&item));

    let mut add: Vec<String> = vec![];
    for (on, name) in [(movie, "Movie"), (sport, "Sports"), (is(Kind::Kids), "Kids"), (is(Kind::News), "News")] {
        if on {
            add.push(name.into());
        }
    }
    let genres = known.iter().filter(|(_, k)| match k {
        Kind::Movie => false,
        Kind::Sport => !movie,
        _ => true,
    });
    add.extend(genres.map(|(n, _)| n.clone()));
    let mut categories = had;
    let mut fields = String::new();
    if movie
        && !xml.contains("<date>")
        && let Some(year) = &end.year
    {
        let _ = write!(fields, "\n    <date>{year}</date>");
    }
    for name in add {
        if !categories.iter().any(|c| c.eq_ignore_ascii_case(&name)) {
            let _ = write!(fields, "\n    <category>{}</category>", encode(&name));
            categories.push(name);
        }
    }

    // Only a show has episodes. "Mission: Impossible - Fallout" has to stay whole, and so does
    // "NHL Hockey - Rangers at Bruins", because Jellyfin's TV guide only shows the title.
    let show = !movie && !sport && !known.is_empty();
    let parts = if show && sub.is_none() && !title.contains('|') { split_title(&title) } else { None };
    if (show || sub.is_some())
        && !sport
        && !movie
        && !xml.contains("<episode-num")
        && let Some((s, e)) = episode_number(&raw_title).or_else(|| episode_number(&description))
    {
        let _ = write!(fields, "\n    <episode-num system=\"xmltv_ns\">{}.{}.</episode-num>", s - 1, e - 1);
    }
    let labeled = |names: &[&str]| labels.iter().any(|l| names.contains(&l.as_str()));
    let mut flags = String::new();
    for (on, tag) in [
        (labeled(&["repeat", "rerun", "replay"]), "previously-shown"),
        (labeled(&["premiere"]), "premiere"),
        (labeled(&["new"]), "new"),
        (labeled(&["live"]), "live"),
    ] {
        if on && !xml.contains(&format!("<{tag}")) {
            let _ = write!(flags, "\n    <{tag} />");
        }
    }

    // "NHL Hockey : Stars at Senators" reads better without the space.
    let whole = if sport { title.replace(" : ", ": ") } else { title.clone() };
    let (name, episode) = parts.unwrap_or((whole, String::new()));
    let last = [Some(title_end), sub.map(|s| s.1), desc.map(|d| d.1)].into_iter().flatten().max()?;
    let close = xml.rfind("</programme>").filter(|c| *c >= last)?;
    let tail = xml[last..close].trim_end();
    let mut out = String::with_capacity(xml.len() + fields.len() + flags.len() + 64);
    out.push_str(&xml[..title_at.start]);
    // Untouched text keeps its own encoding.
    if name == raw_title {
        out.push_str(&xml[title_at.clone()])
    } else {
        out.push_str(&encode(&name))
    }
    out.push_str(&xml[title_at.end..title_end]);
    if !episode.is_empty() {
        let _ = write!(out, "\n    <sub-title>{}</sub-title>", encode(&episode));
    }
    out.push_str(&xml[title_end..last]);
    out.push_str(&fields);
    out.push_str(tail);
    out.push_str(&flags);
    out.push_str("\n  </programme>");
    let after = rows_for(categories.iter().map(String::as_str));
    Some(Repaired { clutter, xml: out, title: name, before, after })
}

/// What a repair did, for the status pages.
#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub at: Option<DateTime<Utc>>,
    pub listings: usize,
    /// How many were kept out of the rows as clutter.
    pub tidied: usize,
    /// How many listings each of Jellyfin's rows had, and has now.
    pub before: [usize; 4],
    pub after: [usize; 4],
    /// Titles showing now in each row, with their channels.
    pub on_now: [BTreeMap<String, Vec<String>>; 4],
}

impl Summary {
    pub fn counts(&self) -> String {
        let rows: Vec<String> =
            (0..4).map(|i| format!("{} {} to {}", ROWS[i], self.before[i], self.after[i])).collect();
        format!("{} listings. {}", self.listings, rows.join(", "))
    }
}

/// Finds listings of a program that's already in Jellyfin's rows from another channel.
struct Once {
    /// The event channels list these games.
    events: Vec<Event>,
    games: HashMap<String, Vec<DateTime<Utc>>>,
    seen: HashSet<u64>,
}

impl Once {
    fn is_repeat(&mut self, listing: &str, after: &[bool; 4]) -> bool {
        const SAME_GAME: i64 = 75;
        let Some(start) = time(attribute(listing, "start")) else { return false };
        let text = |name: &str| element(listing, name).map(|(r, _)| decode(&listing[r])).unwrap_or_default();
        let (title, sub_title, description) = (text("title"), text("sub-title"), text("desc"));
        if after[SPORTS] {
            let item = Listing {
                title: title.clone(),
                sub_title: sub_title.clone(),
                description: description.clone(),
                ..Default::default()
            };
            if let Some(sides) = sides(&item) {
                let key = sides.key();
                let near = |t: &DateTime<Utc>| (*t - start).num_minutes().abs() <= SAME_GAME;
                if self.events.iter().any(|e| e.key == key && near(&e.start)) {
                    return true;
                }
                let starts = self.games.entry(key).or_default();
                let repeat = starts.iter().any(near);
                if !repeat {
                    starts.push(start);
                }
                return repeat;
            }
        }
        // Each row has its own copy, so a program doesn't leave Sports because Shows has it.
        let row = after.iter().position(|on| *on).unwrap_or(after.len());
        let mut key = |kind: u8, about: &str, add: bool| {
            let mut hash = DefaultHasher::new();
            (row, kind, norm(&title), about, start.timestamp()).hash(&mut hash);
            if add { !self.seen.insert(hash.finish()) } else { self.seen.contains(&hash.finish()) }
        };
        if after[MOVIES] {
            return key(0, "", true);
        }
        // "Local News" and "College Basketball" can be something else on every channel, so what
        // it's about has to match too. Some guides put the episode's name in the description, as
        // in "S3 E2 The Long Way Home Two rivals meet.", so the end of it is what gets compared.
        const EPISODE: u8 = 1;
        const ABOUT: u8 = 2;
        const ABOUT_ALONE: u8 = 3;
        let said = norm(&description[..ending(&description).at.unwrap_or(description.len())]);
        let about: String = said.chars().rev().take(60).collect();
        if sub_title.is_empty() {
            key(ABOUT_ALONE, &about, true);
            return key(ABOUT, &about, true);
        }
        // Two episode names are two episodes, even with one description.
        let known = key(EPISODE, &norm(&sub_title), true) | key(ABOUT_ALONE, &about, false);
        key(ABOUT, &about, true);
        known
    }
}

/// Takes out what puts a listing in Jellyfin's rows: the row's category, the episode's number and
/// name, because either one makes it a show, and the live mark, which moves it to the front of On
/// Now. The episode's name goes in the description.
fn out_of_rows(xml: &str) -> String {
    static MARKS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s)\s*(?:<category(?: [^>]*)?>([^<]*)</category>|<episode-num(?: [^>]*)?>.*?</episode-num>|<sub-title(?: [^>]*)?>[^<]*</sub-title>|<live\s*/>|<live>.*?</live>)").unwrap()
    });
    let episode = element(xml, "sub-title").map(|(r, _)| xml[r].trim()).unwrap_or_default();
    let mut out = MARKS
        .replace_all(xml, |c: &regex::Captures| match c.get(1) {
            Some(name) if !rows_for([decode(name.as_str()).trim()]).contains(&true) => c[0].to_string(),
            _ => String::new(),
        })
        .into_owned();
    if episode.is_empty() {
        return out;
    }
    if let Some((desc, _)) = element(&out, "desc") {
        if !norm(&decode(&out[desc.clone()])).contains(&norm(&decode(episode))) {
            let stop = if episode.ends_with(['.', '!', '?']) { "" } else { "." };
            out.insert_str(desc.start, &format!("{episode}{stop} "));
        }
    } else if let Some((_, end)) = element(&out, "title") {
        out.insert_str(end, &format!("\n    <desc>{episode}</desc>"));
    }
    out
}

/// The end of a repaired guide, with room to add to it.
pub struct Finished {
    pub before_end: Vec<u8>,
    pub end_tag: Vec<u8>,
    pub candidates: Vec<Candidate>,
    pub summary: Summary,
}

/// Takes the guide in pieces of any size, and gives back the repaired guide.
pub struct Repairer {
    held: Vec<u8>,
    searched: usize,
    names: HashMap<String, String>,
    keep_titles: bool,
    /// Listings that may be live games, if event channels are on.
    candidates: Option<Vec<Candidate>>,
    /// Dispatcharr's address in picture links, and the one Jellyfin can open.
    address: Option<(String, String)>,
    /// New channel numbers, if the lineup has them too.
    numbers: Option<Renumber>,
    once: Option<Once>,
    /// Channels whose programs stay out of the rows, by their ID in this guide.
    tidy: Option<HashSet<String>>,
    /// Channels that get another's listings too, and the ones whose own are left out.
    copies: HashMap<String, Vec<String>>,
    replaced: HashSet<String>,
    summary: Summary,
}

impl Repairer {
    pub fn new(keep_titles: bool, want_events: bool, internal: &str, public: &str) -> Self {
        Self {
            held: vec![],
            searched: 0,
            names: HashMap::new(),
            keep_titles,
            candidates: want_events.then(Vec::new),
            address: (internal != public).then(|| (format!("{internal}/"), format!("{public}/"))),
            numbers: None,
            once: None,
            tidy: None,
            copies: HashMap::new(),
            replaced: HashSet::new(),
            summary: Summary { at: Some(Utc::now()), ..Default::default() },
        }
    }

    pub fn renumber(mut self, numbers: Option<Renumber>) -> Self {
        self.numbers = numbers;
        self
    }

    /// Gives channels with the wrong guide the one they should have, by channel ID in this guide.
    pub fn correct(mut self, copies: HashMap<String, Vec<String>>) -> Self {
        self.replaced = copies.values().flatten().cloned().collect();
        self.copies = copies;
        self
    }

    /// Keeps clutter out of Jellyfin's rows, and everything on these channels.
    pub fn tidy(mut self, channels: Option<HashSet<String>>) -> Self {
        self.tidy = channels;
        self
    }

    /// Puts each program in Jellyfin's rows once. Games on the event channels are listed there.
    pub fn once(mut self, events: Option<Vec<Event>>) -> Self {
        self.once = events.map(|events| Once { events, games: HashMap::new(), seen: HashSet::new() });
        self
    }

    /// The part before a listing, with its channels renumbered and hidden ones left out.
    fn head(&self, head: &str, out: &mut Vec<u8>) {
        const END: &str = "</channel>";
        let Some(numbers) = &self.numbers else { return self.text(head, out) };
        let mut rest = head;
        while let Some(at) = rest.find("<channel ") {
            let Some(end) = rest[at..].find(END).map(|e| at + e + END.len()) else { break };
            let channel = &rest[at..end];
            let id = attribute(channel, "id").unwrap_or_default();
            match numbers.of(&id) {
                Change::Keep => self.text(&rest[..end], out),
                Change::To(to) => {
                    self.text(&rest[..at], out);
                    self.text(&set_attribute(channel, "id", to), out);
                }
                // Its line break goes too.
                Change::Drop => self.text(rest[..at].trim_end(), out),
            }
            rest = &rest[end..];
        }
        self.text(rest, out);
    }

    pub fn push(&mut self, piece: &[u8]) -> Result<Vec<u8>, String> {
        const END: &[u8] = b"</programme>";
        self.held.extend_from_slice(piece);
        let mut out = Vec::with_capacity(piece.len() * 5 / 4);
        let mut done = 0;
        let mut from = self.searched;
        while let Some(at) = find(&self.held[from..], END) {
            let end = from + at + END.len();
            let block = self.held[done..end].to_vec();
            self.block(&block, &mut out);
            done = end;
            from = end;
        }
        self.held.drain(..done);
        // The end tag may be split between two pieces.
        self.searched = self.held.len().saturating_sub(END.len());
        if self.held.len() > MAX_BUFFER {
            return Err("the guide has a listing that never ends".into());
        }
        Ok(out)
    }

    /// Whatever is left. A guide that stops early is an error, so Jellyfin keeps its old one.
    pub fn finish(mut self) -> Result<Finished, String> {
        if find(&self.held, b"</tv>").is_none() {
            return Err("the guide was cut short".into());
        }
        let rest = String::from_utf8_lossy(&std::mem::take(&mut self.held)).into_owned();
        let end = rest.rfind("</tv>").unwrap_or(0);
        let (mut before_end, mut end_tag) = (vec![], vec![]);
        self.head(&rest[..end], &mut before_end);
        self.text(&rest[end..], &mut end_tag);
        let candidates = self.candidates.take().unwrap_or_default();
        Ok(Finished { before_end, end_tag, candidates, summary: self.summary })
    }

    fn text(&self, text: &str, out: &mut Vec<u8>) {
        match &self.address {
            Some((from, to)) if text.contains(from) => out.extend_from_slice(text.replace(from, to).as_bytes()),
            _ => out.extend_from_slice(text.as_bytes()),
        }
    }

    fn block(&mut self, block: &[u8], out: &mut Vec<u8>) {
        let text = String::from_utf8_lossy(block);
        let start = text.find("<programme").unwrap_or(0);
        let (head, listing) = text.split_at(start);
        if self.keep_titles || self.candidates.is_some() || self.tidy.is_some() {
            self.learn_names(head);
        }
        self.head(head, out);
        let id = attribute(listing, "channel").unwrap_or_default();
        if self.replaced.contains(&id) {
            return;
        }
        self.listing(listing, true, out);
        for copy in self.copies.get(&id).cloned().unwrap_or_default() {
            out.push(b'\n');
            self.listing(&set_attribute(listing, "channel", &copy), false, out);
        }
    }

    /// `own` is false for a listing that was copied from another channel.
    fn listing(&mut self, listing: &str, own: bool, out: &mut Vec<u8>) {
        let (mut hidden, mut number) = (false, None);
        if let Some(numbers) = &self.numbers {
            match numbers.of(&attribute(listing, "channel").unwrap_or_default()) {
                Change::Keep => {}
                Change::To(to) => number = Some(to.to_string()),
                Change::Drop => hidden = true,
            }
        }
        let renumbered = |xml: &str| match &number {
            Some(to) => set_attribute(xml, "channel", to),
            None => xml.to_string(),
        };
        let fixed = repair(listing);
        // A hidden channel may have a game its name doesn't mention yet, so look for events first.
        if own && fixed.as_ref().is_some_and(|f| f.after[SPORTS]) {
            self.note_if_event(listing);
        }
        if hidden {
            return;
        }
        self.summary.listings += 1;
        let Some(mut fixed) = fixed else {
            return self.text(&renumbered(listing), out);
        };
        let marked = |tag: &str| fixed.xml.contains(tag);
        let shown = fixed.after.contains(&true) || marked("<sub-title") || marked("<episode-num") || marked("<live");
        let unwanted = |t: &HashSet<String>| {
            let id = attribute(listing, "channel").unwrap_or_default();
            let channel = self.names.get(&id).cloned().unwrap_or_default();
            let item = Listing { channel, title: fixed.title.clone(), ..Default::default() };
            fixed.clutter || t.contains(&id) || !item.is_english()
        };
        if shown && self.tidy.as_ref().is_some_and(unwanted) {
            self.summary.tidied += 1;
            fixed.xml = out_of_rows(&fixed.xml);
            fixed.after = [false; 4];
        } else if shown && self.once.as_mut().is_some_and(|o| o.is_repeat(&fixed.xml, &fixed.after)) {
            fixed.xml = out_of_rows(&fixed.xml);
            fixed.after = [false; 4];
        }
        for i in 0..4 {
            self.summary.before[i] += fixed.before[i] as usize;
            self.summary.after[i] += fixed.after[i] as usize;
        }
        if self.keep_titles && fixed.after.contains(&true) {
            self.note_if_on_now(listing, &fixed);
        }
        self.text(&renumbered(&fixed.xml), out);
    }

    fn note_if_event(&mut self, listing: &str) {
        let now = self.summary.at.unwrap_or_default();
        let Some(candidates) = self.candidates.as_mut().filter(|c| c.len() < MAX_CANDIDATES) else {
            return;
        };
        let text = |name: &str| element(listing, name).map(|(r, _)| decode(&listing[r])).unwrap_or_default();
        let when = |name: &str| time(attribute(listing, name)).map(|t| t.to_rfc3339());
        let guide_id = attribute(listing, "channel").unwrap_or_default();
        let channel = self.names.get(&guide_id).unwrap_or(&guide_id);
        let program = serde_json::json!({
            "title": text("title"), "sub_title": text("sub-title"), "description": text("desc"),
            "start_time": when("start"), "end_time": when("stop"),
            "is_live": listing.contains("<live"), "is_new": listing.contains("<new"),
        });
        let mut item = Listing::new(channel, &program);
        item.previously_shown |= listing.contains("<previously-shown");
        if events::wanted(&item, now) {
            let icon = listing.find("<icon ").and_then(|at| attribute(&listing[at..], "src"));
            candidates.push(Candidate { guide_id, item, icon });
        }
    }

    fn learn_names(&mut self, head: &str) {
        for channel in head.split("<channel ").skip(1) {
            let channel = format!("<channel {channel}");
            if let (Some(id), Some((name, _))) = (attribute(&channel, "id"), element(&channel, "display-name")) {
                self.names.insert(id, decode(&channel[name]));
            }
        }
    }

    fn note_if_on_now(&mut self, listing: &str, fixed: &Repaired) {
        let now = self.summary.at.unwrap_or_default();
        let (Some(start), Some(stop)) = (time(attribute(listing, "start")), time(attribute(listing, "stop"))) else {
            return;
        };
        if start > now || stop <= now {
            return;
        }
        let id = attribute(listing, "channel").unwrap_or_default();
        let channel = self.names.get(&id).cloned().unwrap_or(id);
        for (row, titles) in fixed.after.iter().zip(&mut self.summary.on_now) {
            if *row && (titles.len() < MAX_TITLES || titles.contains_key(&fixed.title)) {
                titles.entry(fixed.title.clone()).or_default().push(channel.clone());
            }
        }
    }
}

pub(crate) fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    let first = needle[0];
    let mut from = 0;
    while let Some(i) = hay[from..].iter().position(|b| *b == first) {
        let at = from + i;
        if hay[at..].starts_with(needle) {
            return Some(at);
        }
        from = at + 1;
    }
    None
}

/// The guide address that goes with a lineup, keeping its channel profile.
pub fn path_for(lineup: &str) -> String {
    let profile = lineup.trim_start_matches("/hdhr/").split('/').next().unwrap_or("");
    match profile {
        "" | "lineup.json" | "output_profile" => "/output/epg".into(),
        name => format!("/output/epg/{name}"),
    }
}

/// True for the addresses Dispatcharr serves its guide on.
pub fn is_guide(path: &str) -> bool {
    path.strip_prefix("/output/epg").is_some_and(|rest| {
        rest.is_empty() || (rest.starts_with('/') && !rest[1..].trim_end_matches('/').contains('/'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(title: &str, desc: &str, extra: &str) -> String {
        format!(
            "<programme start=\"20270105010000 +0000\" stop=\"20270105030000 +0000\" channel=\"7\">\n    <title>{title}</title>\n    <desc>{desc}</desc>{extra}\n  </programme>"
        )
    }

    fn fixed(title: &str, desc: &str) -> String {
        repair(&listing(title, desc, "")).unwrap().xml
    }

    fn rows(title: &str, desc: &str) -> Vec<&'static str> {
        let after = repair(&listing(title, desc, "")).unwrap().after;
        ROWS.into_iter().zip(after).filter(|(_, on)| *on).map(|(r, _)| r).collect()
    }

    #[test]
    fn categories_come_from_the_description() {
        assert_eq!(rows("Harbor Lights", "Two rivals meet. (movie) - 2001"), ["Movies"]);
        assert_eq!(rows("Evening Report", "Headlines. (news) - 2027-01-04"), ["News"]);
        assert_eq!(rows("Tiny Trains", "A new friend. (Kids + Family) - 2022"), ["Kids"]);
        assert_eq!(
            rows("Hoops Tonight", "Talk. (Show, Sports non-event, Sports talk, Basketball) - 20131111"),
            ["Sports"]
        );
        assert_eq!(rows("Coastal Kitchens", "Soup. (Cooking, House/garden)"), [""; 0]);
        assert!(
            fixed("Coastal Kitchens", "Soup. (Cooking, House/garden)").contains("<category>House/garden</category>")
        );
    }

    #[test]
    fn ordinary_words_in_brackets_are_not_categories() {
        for desc in ["He returns (again).", "With the band (Part 2)", "(Semifinal)", ""] {
            let xml = listing("Some Show", desc, "");
            assert!(!repair(&xml).unwrap().xml.contains("<category>"), "{desc}");
        }
    }

    #[test]
    fn documentaries_are_not_news() {
        assert_eq!(rows("Deep Rivers", "Fish. (Documentary, Nature) - 2020-02-01"), [""; 0]);
        assert!(fixed("Deep Rivers", "Fish. (Documentary)").contains("<category>Documentaries</category>"));
    }

    #[test]
    fn a_movie_about_a_sport_is_only_a_movie() {
        assert_eq!(rows("The Long Season", "A team. (Movie, Football, Drama) - 1998"), ["Movies"]);
        assert!(fixed("The Long Season", "A team. (Movie, Football) - 1998").contains("<date>1998</date>"));
    }

    #[test]
    fn film_channels_that_only_give_a_genre() {
        assert_eq!(rows("Paper Moons (2003)", "A calendar. (Comedy drama) - 2003"), ["Movies"]);
        assert_eq!(rows("Paper Moons (2003)", "A calendar. (Comedy drama) - 2003-05-06"), [""; 0]);
        assert_eq!(rows("Paper Moons (2003)", "A calendar."), [""; 0]);
    }

    #[test]
    fn games_are_found_by_team() {
        assert_eq!(rows("Miami Heat @ Dallas Mavericks", ""), ["Sports"]);
        assert_eq!(rows("NHL: Dallas vs Ottawa @ Jan 4 8:00 PM", ""), ["Sports"]);
        assert_eq!(rows("Hockey: Kings vs Rangers (2027-01-04 20:00:05)", ""), ["Sports"]);
        // Event channels that still have another day's game.
        assert_eq!(rows("Kings vs Rangers @ Nov 19 6:00 PM", ""), [""; 0]);
        assert_eq!(rows("Hockey: Kings vs Rangers (2027-01-06 20:00:05)", ""), [""; 0]);
        assert_eq!(rows("Dinner at Home", ""), [""; 0]);
        assert_eq!(rows("No Game Today", ""), [""; 0]);
        assert_eq!(rows("[MLB] Athletics - Next: Thu Mar 25, 4:12 PM EDT", "No game today. (Baseball)"), [""; 0]);
        let xml = fixed("NHL Hockey - Dallas Stars at Ottawa Senators - Dallas Stars at Ottawa Senators", "Hockey.");
        assert!(xml.contains("<title>NHL Hockey - Dallas Stars at Ottawa Senators</title>"), "{xml}");
        assert!(fixed("NHL Hockey : Dallas Stars at Ottawa Senators", "").contains("<title>NHL Hockey: Dallas"));
    }

    #[test]
    fn labels_become_flags() {
        let xml = fixed("College Football - Old Bowl: SMU vs. UCLA ᴸᶦᵛᵉ", "Both teams. (sports) - 2027-01-04");
        assert!(xml.contains("<title>College Football - Old Bowl: SMU vs. UCLA</title>"), "{xml}");
        assert!(xml.contains("<live />") && !xml.contains("<sub-title>"), "{xml}");
        let xml = repair(&listing("Quiz Hour ᴺᵉʷ", "", "\n    <new />")).unwrap().xml;
        assert_eq!(xml.matches("<new").count(), 1);
    }

    #[test]
    fn episode_names_move_only_for_shows() {
        let xml = fixed("Cobalt Street - Money &amp; Nothing", "Bills. (Crime drama, Action) - 2004-03-01");
        assert!(xml.contains("<title>Cobalt Street</title>\n    <sub-title>Money &amp; Nothing</sub-title>"), "{xml}");
        for desc in ["Stunts. (movie) - 2018", "Stunts."] {
            assert!(fixed("Far Mission - Fallout", desc).contains("<title>Far Mission - Fallout</title>"));
        }
    }

    #[test]
    fn episode_numbers() {
        assert_eq!(episode_number("Join us! (S6, ep 4)"), Some((6, 4)));
        assert_eq!(episode_number("(S2 Ep8/10)"), Some((2, 8)));
        assert_eq!(episode_number("(S1, E12)"), Some((1, 12)));
        assert_eq!(episode_number("The S5 engine"), None);
        assert_eq!(episode_number("(S0, ep 3)"), None);
    }

    #[test]
    fn fields_already_there_are_kept() {
        let xml = listing(
            "NFL Football",
            "",
            "\n    <category>Sports event</category>\n    <icon src=\"http://a/b?c=1&amp;d=2\" />",
        );
        let r = repair(&xml).unwrap();
        assert!(!r.before[SPORTS] && r.after[SPORTS] && !r.after[0]);
        assert!(r.xml.contains("<category>Sports event</category>") && r.xml.contains("c=1&amp;d=2"));
        assert!(r.xml.contains("<category>Sports</category>"));
    }

    #[test]
    fn same_result_however_the_guide_is_cut_up() {
        let guide = format!(
            "<?xml version=\"1.0\"?>\n<tv>\n  <channel id=\"7\">\n    <display-name>Éa &amp; B</display-name>\n  </channel>\n  {}\n  {}\n</tv>\n",
            listing("Tiny Trains ᴺᵉʷ", "Été. (Kids) - 2022", ""),
            listing("Harbor Lights", "(movie) - 2001", "")
        );
        let run = |size: usize| {
            let mut r = Repairer::new(true, false, "http://a", "http://a");
            let mut out = vec![];
            for piece in guide.as_bytes().chunks(size) {
                out.extend(r.push(piece).unwrap());
            }
            let Finished { before_end, end_tag, summary, .. } = r.finish().unwrap();
            out.extend(before_end);
            out.extend(end_tag);
            (String::from_utf8(out).unwrap(), summary.after)
        };
        let whole = run(1 << 20);
        assert_eq!(whole.1, [1, 0, 1, 0]);
        assert!(whole.0.ends_with("</tv>\n") && whole.0.contains("<display-name>Éa &amp; B</display-name>"));
        for size in [1, 7, 64] {
            assert_eq!(run(size), whole);
        }
    }

    #[test]
    fn a_guide_cut_short_is_an_error() {
        let mut r = Repairer::new(false, false, "http://a", "http://a");
        r.push(format!("<tv>{}", listing("A", "", "")).as_bytes()).unwrap();
        assert!(r.finish().is_err());
    }

    #[test]
    fn memory_is_capped() {
        let mut r = Repairer::new(false, false, "http://a", "http://a");
        let piece = vec![b'x'; 8 << 20];
        assert!((0..20).any(|_| r.push(&piece).is_err()));
        assert!(r.held.len() <= MAX_BUFFER + piece.len());
    }

    #[test]
    fn guide_addresses() {
        assert_eq!(path_for("/hdhr/lineup.json"), "/output/epg");
        assert_eq!(path_for("/hdhr/Family/lineup.json"), "/output/epg/Family");
        assert_eq!(path_for("/hdhr/output_profile/2/lineup.json"), "/output/epg");
        for (path, ok) in
            [("/output/epg", true), ("/output/epg/Family/", true), ("/output/epgx", false), ("/output/epg/a/b", false)]
        {
            assert_eq!(is_guide(path), ok, "{path}");
        }
    }

    #[test]
    fn channels_are_renumbered_in_pieces_of_any_size() {
        let channel = |old: &str, new: &str, hidden: bool| crate::order::Channel {
            id: old.into(),
            name: old.into(),
            old: old.into(),
            number: new.into(),
            hidden,
            away: false,
            section: None,
        };
        let show = |id: &str| {
            format!(
                "<programme start=\"20270105010000 +0000\" stop=\"20270105030000 +0000\" channel=\"{id}\"><title>T{id}</title></programme>\n"
            )
        };
        let station = |id: &str| format!("<channel id=\"{id}\"><display-name>C{id}</display-name></channel>\n");
        // 1 and 2 trade places, 3 is hidden, 4 is only in the guide, and 5 is too, with 6's new number.
        let ids = ["1", "2", "3", "4", "5", "6"];
        let guide = format!("<tv>\n{}{}</tv>", ids.map(station).concat(), ids.map(show).concat());
        let channels =
            [channel("1", "2", false), channel("2", "1", false), channel("3", "3", true), channel("6", "5", false)];
        for size in [1, 7, 100_000] {
            let mut r = Repairer::new(false, false, "http://a", "http://a").renumber(Some(Renumber::new(&channels)));
            let mut out = vec![];
            for piece in guide.as_bytes().chunks(size) {
                out.extend(r.push(piece).unwrap());
            }
            let end = r.finish().unwrap();
            out.extend(end.before_end);
            out.extend(end.end_tag);
            let out = String::from_utf8(out).unwrap();
            for (new, old) in [("2", "1"), ("1", "2"), ("4", "4"), ("5", "6")] {
                assert!(out.contains(&format!("<channel id=\"{new}\"><display-name>C{old}<")), "{out}");
                assert!(out.contains(&format!("channel=\"{new}\"><title>T{old}<")), "{out}");
            }
            assert_eq!((out.matches("<channel ").count(), out.matches("<programme ").count()), (4, 4), "{out}");
        }
    }

    #[test]
    fn a_program_is_in_the_rows_once() {
        let show = |ch: u32, hour: u32, title: &str, desc: &str, extra: &str| {
            format!(
                "<programme start=\"202701050{hour}0000 +0000\" stop=\"202701050{}0000 +0000\" channel=\"{ch}\"><title>{title}</title><desc>{desc}</desc>{extra}</programme>\n",
                hour + 2
            )
        };
        let game = "NHL Hockey - Boston Bruins at Ottawa Senators";
        let guide = [
            show(1, 1, "Harbor Lights", "Two rivals. (movie) - 2001", ""),
            show(2, 1, "Harbor Lights", "Old foes meet. (movie) - 2001", ""),
            // The same film later is worth listing again.
            show(3, 4, "Harbor Lights", "Two rivals. (movie) - 2001", ""),
            // One name, but two different games.
            show(4, 1, "College Basketball", "Harbor hosts Lakeside. (Basketball)", ""),
            show(5, 1, "College Basketball", "Hilltop visits Riverside. (Basketball)", ""),
            show(6, 1, "Fix It", "A leak. (Reality)", "<episode-num system=\"onscreen\">S1E2</episode-num>"),
            show(7, 1, "Fix It", "A leak. (Reality)", "<episode-num system=\"onscreen\">S1E2</episode-num>"),
            // On an event channel, and on two others under different names.
            show(8, 1, game, "A game. (sports)", "<live />"),
            show(9, 1, "Boston Bruins @ Ottawa Senators", "Puck drop soon. (Hockey)", "<live />"),
            // Not on an event channel.
            show(10, 1, "Dallas Stars at Utah Mammoth", "A game. (Hockey)", "<live />"),
            show(11, 1, "NHL Hockey - Dallas Stars at Utah Mammoth", "Tonight. (sports)", "<live />"),
        ]
        .concat();
        let run = |events: Option<Vec<Event>>| {
            let mut r = Repairer::new(false, false, "http://a", "http://a").once(events);
            let mut out = r.push(format!("<tv>\n{guide}</tv>").as_bytes()).unwrap();
            let end = r.finish().unwrap();
            out.extend(end.before_end);
            let out = String::from_utf8(out).unwrap();
            // Which channels have something that puts them in a row.
            let marked: Vec<u32> = (1..=11)
                .filter(|ch| {
                    let at = out.find(&format!("channel=\"{ch}\"")).unwrap();
                    let one = &out[at..at + out[at..].find("</programme>").unwrap()];
                    ["Movie<", ">Sports<", "<episode-num", "<live"].iter().any(|m| one.contains(m))
                })
                .collect();
            (marked, out, end.summary.after)
        };
        let event = |start: &str| Event {
            slot: 0,
            start: start.parse().unwrap(),
            stop: start.parse().unwrap(),
            title: String::new(),
            label: String::new(),
            sport: String::new(),
            symbol: String::new(),
            about: String::new(),
            icon: None,
            key: sides(&Listing { title: game.into(), ..Default::default() }).unwrap().key(),
            channels: vec![],
        };
        let (marked, out, after) = run(Some(vec![event("2027-01-05T01:00:00Z")]));
        assert_eq!(marked, [1, 3, 4, 5, 6, 10]);
        assert_eq!(after[..2], [2, 3]);
        // Everything is still in the guide, with its other genres.
        assert_eq!(out.matches("<programme ").count(), 11);
        assert_eq!(out.matches("<category>Reality</category>").count(), 2, "{out}");
        assert_eq!(run(Some(vec![])).0, [1, 3, 4, 5, 6, 8, 10]);
        assert_eq!(run(None).0.len(), 11);
    }

    #[test]
    fn an_episode_is_in_the_shows_row_once() {
        let show = |ch: u32, name: &str, desc: &str| {
            let name =
                if name.is_empty() { String::new() } else { format!("<sub-title lang=\"en\">{name}</sub-title>") };
            format!(
                "<programme start=\"20270105010000 +0000\" stop=\"20270105020000 +0000\" channel=\"{ch}\"><title>Harbor Lights</title>{name}{desc}</programme>\n"
            )
        };
        let about = "<desc>Two old rivals have to share a boat, and only one of them can swim to shore.";
        let guide = [
            // An episode name and no number is still a show to Jellyfin.
            show(1, "The Long Way Home", &format!("{about} (Drama) - 2026-04-26</desc>")),
            show(2, "The Long Way Home", &format!("{about} (Drama) - 2026-04-26</desc>")),
            // One description for two episodes.
            show(3, "Low Tide", &format!("{about} (Drama) - 2026-04-26</desc>")),
            // Another guide's way of writing the same episode.
            show(5, "", "<desc>S03 E02 The Long Way Home Two old rivals have to share a boat, and only one of them can swim to shore. (Drama)</desc>"),
            show(4, "The Long Way Home", ""),
        ]
        .concat();
        let mut r = Repairer::new(false, false, "http://a", "http://a").once(Some(vec![]));
        let mut out = r.push(format!("<tv>\n{guide}</tv>").as_bytes()).unwrap();
        out.extend(r.finish().unwrap().before_end);
        let out = String::from_utf8(out).unwrap();
        let listings: Vec<&str> = out.split("<programme ").skip(1).collect();
        let shows = |l: &&str| l.contains("<sub-title") || l.contains("<episode-num");
        assert_eq!(listings.iter().map(shows).collect::<Vec<_>>(), [true, false, true, false, false], "{out}");
        // The copies still say which episode it is, once.
        assert!(listings[1].contains("<desc>The Long Way Home. Two old rivals"), "{out}");
        assert!(listings[3].contains("<desc>S03 E02 The Long Way Home Two old rivals"), "{out}");
        assert!(listings[4].contains("<desc>The Long Way Home</desc>"), "{out}");
    }

    #[test]
    fn a_wrong_guide_is_replaced() {
        let show = |channel: &str, title: &str| {
            listing(title, "Two rivals meet. (movie) - 2001", "").replace("\"7\"", &format!("\"{channel}\""))
        };
        let text = format!(
            "<tv>\n<channel id=\"7\"><display-name>A</display-name></channel><channel id=\"8\"><display-name>B</display-name></channel>\n{}\n{}\n{}\n</tv>",
            show("7", "Harbor Lights"),
            show("8", "Wrong One"),
            show("7", "Lake Days")
        );
        let mut r = Repairer::new(false, false, "", "")
            .correct(HashMap::from([("7".to_string(), vec!["8".to_string()])]))
            .once(Some(vec![]));
        let mut out = r.push(text.as_bytes()).unwrap();
        let end = r.finish().unwrap();
        out.extend([end.before_end, end.end_tag].concat());
        let out = String::from_utf8(out).unwrap();
        assert!(!out.contains("Wrong One") && out.contains("<display-name>B<"), "{out}");
        for title in ["Harbor Lights", "Lake Days"] {
            let has = |channel: &str| {
                let of = |l: &&str| l.contains(&format!("channel=\"{channel}\"")) && l.contains(title);
                out.split("<programme").filter(of).map(|l| l.contains("<category>Movie")).collect::<Vec<_>>()
            };
            // The real channel has it in Jellyfin's rows.
            assert_eq!((has("7"), has("8")), (vec![true], vec![false]), "{out}");
        }
    }
}
