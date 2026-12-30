//! One channel's current guide entry, and the text helpers used to compare them.

use chrono::{DateTime, Datelike, NaiveDate, Timelike, Utc};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/// Lowercase words separated by single spaces, without accents or punctuation.
pub fn norm(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.nfkd().filter(|c| !is_combining_mark(*c)) {
        match c {
            '&' => out.push_str(" and "),
            '\'' | '\u{2019}' => {}
            // What the raised "i" in "ᴸᶦᵛᵉ" turns into.
            'ɪ' => out.push('i'),
            c if c.is_alphanumeric() => out.extend(c.to_lowercase()),
            _ => out.push(' '),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freshness {
    /// Something says this is the first showing.
    Live,
    /// Something says this aired before.
    Replay,
    Unknown,
}

#[derive(Clone, Debug, Default)]
pub struct Listing {
    /// The channel's ID, set only for the status pages.
    pub id: String,
    /// How many more channels match this one, set only for the status pages.
    pub others: usize,
    pub channel: String,
    pub program_id: i64,
    pub title: String,
    pub sub_title: String,
    pub description: String,
    pub start: Option<DateTime<Utc>>,
    pub end: Option<DateTime<Utc>>,
    pub season: Option<i64>,
    pub episode: Option<i64>,
    pub is_live: bool,
    pub is_new: bool,
    // The rest is only known after the detail lookup.
    pub previously_shown: bool,
    pub first_aired: Option<NaiveDate>,
    pub year: Option<i32>,
    pub categories: Vec<String>,
    pub movie_id: String,
    pub language: String,
}

fn text(v: &Value, key: &str) -> String {
    match &v[key] {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn when(v: &Value, key: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(v[key].as_str()?).ok().map(|d| d.with_timezone(&Utc))
}

const MONTHS: &str = "janfebmaraprmayjunjulaugsepoctnovdec";

fn digits_date(s: &str) -> Option<NaiveDate> {
    let digits: String = s.chars().filter(|c| *c != '-').take(8).collect();
    NaiveDate::parse_from_str(&digits, "%Y%m%d").ok()
}

/// Takes labels like "ᴸᶦᵛᵉ", "ᴺᵉʷ", and "(New)" off a title, and returns them.
/// "Stars at Senators - Stars at Senators" is only worth saying once.
pub(crate) fn say_once(text: &str) -> &str {
    match text.rsplit_once(" - ") {
        Some((first, last)) if first == last || first.ends_with(&format!(" - {last}")) => first,
        _ => text,
    }
}

pub(crate) fn take_labels(title: &str) -> (String, Vec<String>) {
    static BRACKETED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)[(\[](live|new|premiere|repeat|rerun|replay)[)\]]").unwrap());
    let mut labels: Vec<String> = BRACKETED.captures_iter(title).map(|c| norm(&c[1])).collect();
    let title = BRACKETED.replace_all(title, " ");
    let raised = |w: &str| {
        w.chars().all(|c| matches!(c, '\u{02B0}'..='\u{02FF}' | '\u{1D2C}'..='\u{1D6A}' | '\u{1D78}' | '\u{1D9B}'..='\u{1DBF}' | 'ⁿ' | 'ⁱ'))
    };
    let mut kept = vec![];
    for word in title.split_whitespace() {
        if raised(word) {
            labels.push(norm(word));
        } else {
            kept.push(word);
        }
    }
    (kept.join(" "), labels)
}

/// Some guides end the description with a category and first air date:
/// "Hideo Nomo hurls a no-hitter. (Classic sport event, Baseball) - 2020-06-08".
fn split_description(text: &str) -> (String, Vec<String>, Option<NaiveDate>) {
    static TAIL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\s*\(([^()]{2,80})\)\s*(?:-\s*(\d{4}-\d\d-\d\d))?\s*$").unwrap());
    static KIND: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(classic )?(sports?( event| talk)?|soaps?|news\w*|game show|talk|movies?|film|drama|comedy|sitcom|reality|series|documentary|children|music|animated|animation|crime|western|horror|thriller|romance|action|adventure|science|nature|cooking|shopping|religious|entertainment|baseball|basketball|football|hockey|soccer|golf|tennis|racing|boxing|wrestling|interview|special|travel|history|variety|public affairs|consumer|health|law|politics)$").unwrap()
    });
    match TAIL.captures(text) {
        Some(c) if c.get(2).is_some() || c[1].split(',').any(|k| KIND.is_match(k.trim())) => (
            text[..c.get(0).unwrap().start()].to_string(),
            c[1].split(',').map(norm).collect(),
            c.get(2).and_then(|d| digits_date(d.as_str())),
        ),
        _ => (text.to_string(), vec![], None),
    }
}

/// Some guides put everything in the title: "Hot Bench - Trash and Dash".
pub(crate) fn split_title(title: &str) -> Option<(String, String)> {
    static GAP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+[-:\u{2013}\u{2014}]\s+").unwrap());
    let found = GAP.find(title)?;
    let (name, rest) = (title[..found.start()].trim(), title[found.end()..].trim());
    // In "Movie - Jaws", the first part isn't the title.
    let label = matches!(norm(name).as_str(), "" | "movie" | "film" | "cinema" | "live" | "new" | "special");
    (!label && !norm(rest).is_empty()).then(|| (name.to_string(), rest.to_string()))
}

impl Listing {
    /// From Dispatcharr's list of current programs. `program` may be null.
    pub fn new(channel: &str, program: &Value) -> Self {
        // An event channel's guide may only repeat the channel's name, in made-up time slots.
        let echo = !channel.is_empty() && norm(&text(program, "title")) == norm(channel);
        let program = if echo { &Value::Null } else { program };
        let flag = |k: &str| program[k].as_bool().unwrap_or(false);
        let (description, categories, dated) = split_description(&text(program, "description"));
        let (mut title, mut labels) = take_labels(&text(program, "title"));
        let (mut sub_title, more) = take_labels(&text(program, "sub_title"));
        labels.extend(more);
        if sub_title.is_empty()
            && !title.contains('|')
            && let Some((name, rest)) = split_title(&title)
        {
            (title, sub_title) = (name, rest);
        }
        let sub_title = say_once(&sub_title).to_string();
        let labeled = |names: &[&str]| labels.iter().any(|l| names.contains(&l.as_str()));
        let mut item = Self {
            channel: channel.to_string(),
            program_id: program["id"].as_i64().unwrap_or(0),
            title,
            sub_title,
            description,
            categories,
            start: when(program, "start_time"),
            end: when(program, "end_time"),
            season: program["season"].as_i64(),
            episode: program["episode"].as_i64(),
            is_live: flag("is_live") || labeled(&["live"]),
            is_new: flag("is_new") || flag("is_premiere") || labeled(&["new", "premiere"]),
            previously_shown: labeled(&["repeat", "rerun", "replay"]),
            ..Default::default()
        };
        item.set_first_aired(dated);
        item.previously_shown |= item.categories.iter().any(|c| c.starts_with("classic"));
        item
    }

    /// On something new, an old date is when the series began, so it says nothing.
    fn set_first_aired(&mut self, day: Option<NaiveDate>) {
        if let Some(day) = day
            && !((self.is_live || self.is_new) && self.is_past(day))
        {
            self.first_aired = Some(day);
        }
    }

    /// Adds what only the program detail endpoint knows.
    pub fn add_detail(&mut self, d: &Value) {
        self.previously_shown |= d["is_previously_shown"].as_bool().unwrap_or(false);
        self.set_first_aired(digits_date(&text(d, "original_air_date")));
        self.year = text(d, "production_date").get(..4).and_then(|y| y.parse().ok());
        let more = d["categories"].as_array().into_iter().flatten().filter_map(|c| c.as_str()).map(norm);
        self.categories.extend(more);
        self.movie_id = ["imdb_id", "tmdb_id"].iter().map(|k| text(d, k)).find(|s| !s.is_empty()).unwrap_or_default();
        self.language = norm(&text(d, "language"));
    }

    pub fn blurb(&self) -> String {
        self.description.chars().take(400).collect()
    }

    pub fn context(&self) -> String {
        let all = format!(
            "{} {} {} {} {}",
            self.channel,
            self.title,
            self.sub_title,
            self.blurb(),
            self.categories.join(" ")
        );
        // A town with TV stations, not a college game.
        norm(&all).replace("state college", "")
    }

    pub fn minutes(&self) -> Option<i64> {
        Some((self.end? - self.start?).num_minutes())
    }

    /// True when `day` is too long before the start to be this broadcast's own date.
    fn is_past(&self, day: NaiveDate) -> bool {
        let start = self.start.unwrap_or_else(Utc::now);
        match (start.date_naive() - day).num_days() {
            ..=0 => false,
            // An evening broadcast in the Americas is already "tomorrow" in UTC.
            1 => start.hour() > 10,
            _ => true,
        }
    }

    /// True when an event channel's name says it's for another day, like "Mon 28 Dec".
    fn named_for_another_day(&self) -> bool {
        static DAY: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)\b(?:(\d{1,2})(?:st|nd|rd|th)? (jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*|(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*\.? (\d{1,2}))\b").unwrap()
        });
        let today = self.start.unwrap_or_else(Utc::now).date_naive();
        let Some(c) = DAY.captures(&self.channel) else {
            return false;
        };
        let (day, month) = match (c.get(1), c.get(2)) {
            (Some(d), Some(m)) => (d.as_str(), m.as_str()),
            _ => (&c[4], &c[3]),
        };
        let month = MONTHS.find(&month.to_lowercase()).map_or(0, |i| i as u32 / 3 + 1);
        // No year is given, so use whichever is closest.
        (today.year() - 1..=today.year() + 1)
            .filter_map(|y| NaiveDate::from_ymd_opt(y, month, day.parse().ok()?))
            .min_by_key(|d| (*d - today).num_days().abs())
            .is_some_and(|d| d > today || self.is_past(d))
    }

    pub fn is_english(&self) -> bool {
        crate::matcher::language(self) == "en"
    }

    /// True when the title names some other day, like "Kings vs Rangers @ Nov 19".
    pub(crate) fn titled_for_another_day(&self) -> bool {
        let named = Self { channel: self.title.clone(), start: self.start, ..Default::default() };
        let dates = Self { title: self.title.clone(), ..Default::default() }.written_dates();
        // Evenings in the Americas are already the next day in UTC.
        let near = |d: &NaiveDate| {
            self.start.is_none_or(|s| *d == s.date_naive() || *d == (s - chrono::Duration::hours(8)).date_naive())
        };
        named.named_for_another_day() || !dates.iter().all(near)
    }

    /// Dates written out in the listing, like "12/27/2026" or "Dec 27, 2026".
    pub fn written_dates(&self) -> Vec<NaiveDate> {
        static NUM: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\b(\d{1,2})[/.](\d{1,2})[/.](20\d\d|\d\d)\b").unwrap());
        static ISO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(20\d\d)-(\d\d)-(\d\d)\b").unwrap());
        static WORD: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)\b(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*\.? (\d{1,2})(?:st|nd|rd|th)?,? (20\d\d)\b").unwrap()
        });
        let all = format!("{} {} {}", self.title, self.sub_title, self.blurb());
        let mut out = vec![];
        for c in NUM.captures_iter(&all) {
            let year: i32 = c[3].parse().unwrap_or(0);
            let year = if year < 100 { 2000 + year } else { year };
            let (x, y): (u32, u32) = (c[1].parse().unwrap_or(0), c[2].parse().unwrap_or(0));
            // Month first, or day first where that is the only reading.
            out.extend(NaiveDate::from_ymd_opt(year, x, y).or_else(|| NaiveDate::from_ymd_opt(year, y, x)));
        }
        for c in ISO.captures_iter(&all) {
            out.extend(digits_date(&c[0]));
        }
        for c in WORD.captures_iter(&all) {
            let month = MONTHS.find(&c[1].to_lowercase()).map_or(0, |i| i as u32 / 3 + 1);
            out.extend(NaiveDate::from_ymd_opt(c[3].parse().unwrap_or(0), month, c[2].parse().unwrap_or(0)));
        }
        out
    }

    /// True when the listing itself says it's live, which a recent date alone doesn't.
    pub fn says_live(&self) -> bool {
        static LIVE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\b(live|en vivo|en directo|en direct)\b").unwrap());
        self.is_live || LIVE.is_match(&norm(&format!("{} {}", self.title, self.sub_title)))
    }

    pub fn freshness(&self) -> Freshness {
        static REPLAY: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"\b(replay|re air|reair|rerun|rewind|highlights?|classics|(?:nfl|nba|nhl|mlb|ncaa|game|espn) classic|classic (?:games?|match)|encore|condensed|recap|tape delay|delayed|best of the|greatest games?|from the archives?|flashback|throwback|playback|compacto|full match|full game|as live|in (?:30|60)(?: minutes)?)\b").unwrap()
        });
        let head = norm(&format!("{} {}", self.title, self.sub_title));
        if self.previously_shown
            || REPLAY.is_match(&head)
            || REPLAY.is_match(&norm(&self.channel))
            || self.named_for_another_day()
            || self.first_aired.is_some_and(|d| self.is_past(d))
            || self.written_dates().iter().any(|d| self.is_past(*d))
        {
            return Freshness::Replay;
        }
        if self.is_new || self.says_live() || self.first_aired.is_some() {
            return Freshness::Live;
        }
        Freshness::Unknown
    }
}
