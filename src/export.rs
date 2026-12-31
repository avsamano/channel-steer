//! One file with everything the program knows, for someone else to look through.
//! It's made while it's downloaded and never saved. Keys and addresses are left out.

use crate::config::Config;
use crate::dispatcharr::root;
use crate::guide::{self, attribute, find, time};
use crate::order::{self, SECTIONS};
use crate::web::{self, App};
use chrono::{DateTime, Local, Utc};
use regex::Regex;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::io::{Cursor, Write};
use std::sync::{LazyLock, Mutex};
use zip::write::SimpleFileOptions;

/// Log lines kept in memory, and the most characters of each.
const LINES: usize = 2000;
const LONGEST: usize = 500;

/// How much of the guide to include, in hours from now.
const GUIDE: (i64, i64) = (-3, 48);
/// Stop adding to the guide when the file is this big, so it stays small enough to send.
const BIGGEST: u64 = 20_000_000;

/// Everything saved in the data folder.
const SAVED: &[&str] = &[
    "decisions.jsonl.1",
    "decisions.jsonl",
    "streams.jsonl.1",
    "streams.jsonl",
    "checks.json",
    "compared.json",
    "copies.json",
    "events.json",
    "channels.json",
    "locals.json",
    "refresh.json",
];

const README: &str = "Everything channel-steer knew when this was made.\n\n\
summary.json   The version, settings, and anything that couldn't be read\n\
channels.json  Every channel, with its group, section, number, and guide source\n\
sources.json   The guide sources in Dispatcharr\n\
guide.xml      The guide from Dispatcharr before any changes, for the next 2 days\n\
now.json       What the guide says each channel is showing\n\
copies.json    Channels that look like copies of each other\n\
log.txt        The latest log lines\n\
data/          The files channel-steer saves\n\
pages/         Its pages. Open them in a browser\n\n\
API keys, web and network addresses, and your ZIP code are left out. Provider logins are\n\
numbered instead of named, in Dispatcharr's order. Your channel, group, and guide source\n\
names, local stations, and what was watched are still here, so don't post this publicly.\n";

static LOG: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
static STARTED: LazyLock<DateTime<Utc>> = LazyLock::new(Utc::now);

/// Remembers a log line.
pub fn note(line: &str) {
    LazyLock::force(&STARTED);
    let mut log = LOG.lock().unwrap();
    log.push_back(line.chars().take(LONGEST).collect());
    while log.len() > LINES {
        log.pop_front();
    }
}

/// Takes out what could let someone in, or say where the viewer is.
struct Cleaner {
    keys: Vec<String>,
    zip: String,
    /// Real login names, longest first, and what they're called here.
    logins: Vec<(String, String)>,
}

impl Cleaner {
    /// `files` may have logins that Dispatcharr no longer has, or couldn't list just now.
    fn new(cfg: &Config, logins: &HashMap<i64, String>, files: &[(String, String)]) -> Self {
        static SAVED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""login":("(?:[^"\\]|\\.)*")"#).unwrap());
        let mut ids: Vec<_> = logins.iter().collect();
        ids.sort();
        let mut names: Vec<String> = ids.into_iter().map(|(_, name)| name.clone()).collect();
        let data = files.iter().filter(|(name, _)| name.starts_with("data/"));
        for found in data.flat_map(|(_, text)| SAVED.captures_iter(text)) {
            let name: String = serde_json::from_str(&found[1]).unwrap_or_default();
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let mut logins: Vec<(String, String)> =
            names.into_iter().enumerate().map(|(i, name)| (name, format!("Login {}", i + 1))).collect();
        logins.retain(|(name, _)| !name.is_empty());
        logins.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
        let keys = [&cfg.api_key, &cfg.jellyfin_key].into_iter().filter(|k| k.len() >= 6).cloned().collect();
        Self { keys, zip: cfg.local_zip.clone(), logins }
    }

    fn clean(&self, name: &str, text: &str) -> String {
        static ADDRESS: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r#"https?://[^\s"'<>\\]+|\b\d{1,3}(?:\.\d{1,3}){3}(?::\d+)?\b"#).unwrap());
        let mut text = ADDRESS.replace_all(text, "[address]").into_owned();
        for key in &self.keys {
            text = text.replace(key.as_str(), "[key]");
        }
        let data = name.contains(".json");
        if !self.zip.is_empty() {
            // In data, a bare number could be anything.
            text = if data {
                text.replace(&format!("\"{}\"", self.zip), "\"[zip]\"")
            } else {
                Regex::new(&format!(r"\b{}\b", self.zip)).unwrap().replace_all(&text, "[zip]").into_owned()
            };
        }
        // A login can be named like a channel, so only look where logins go. Marked first, so one
        // new name can't be taken for another login's real one.
        for (i, (from, _)) in self.logins.iter().enumerate() {
            let quoted = serde_json::to_string(from).unwrap_or_default();
            for (before, was, after) in [
                ("\"login\":", quoted.as_str(), ""),
                ("<td>", web::escape(from).as_str(), "<"),
                ("login=", from.as_str(), " "),
            ] {
                let mark =
                    if before.starts_with('"') { format!("\"\u{1}{i}\u{1}\"") } else { format!("\u{1}{i}\u{1}") };
                text = text.replace(&format!("{before}{was}{after}"), &format!("{before}{mark}{after}"));
            }
        }
        for (i, (_, to)) in self.logins.iter().enumerate() {
            text = text.replace(&format!("\u{1}{i}\u{1}"), to);
        }
        text
    }
}

/// The settings, by name. Listing every field means a new one can't be forgotten, or slip out.
fn settings(cfg: &Config) -> Value {
    let Config {
        internal: _,
        public: _,
        jellyfin_url: _,
        local_site: _,
        data_dir: _,
        api_key,
        jellyfin_key,
        local_zip,
        mode,
        confidence,
        lineup_path,
        never,
        tolerance_min,
        separate_4k,
        override_secs,
        lookup_secs,
        port,
        verify,
        verify_secs,
        verify_gap_secs,
        keep_free,
        provider_streams,
        event_channels,
        event_first_number,
        favorite_teams,
        channel_order,
        channel_numbers,
        hide_empty,
        hide_other_locals,
        list_once,
        close_abandoned,
        abandoned_secs,
        refresh_guide,
        check_channels,
        preferred_groups,
        check_keep_free,
    } = cfg;
    let is_set = |text: &String| if text.is_empty() { "not set" } else { "set" };
    json!({
        "DISPATCHARR_API_KEY": is_set(api_key),
        "JELLYFIN_API_KEY": is_set(jellyfin_key),
        "LOCAL_ZIP": is_set(local_zip),
        "MODE": format!("{mode:?}").to_lowercase(),
        "CONFIDENCE": format!("{confidence:?}").to_lowercase(),
        "LINEUP_PATH": lineup_path,
        "NEVER_STEER": never,
        "START_TOLERANCE_MINUTES": tolerance_min,
        "SEPARATE_4K": separate_4k,
        "OVERRIDE_SECONDS": override_secs,
        "LOOKUP_TIMEOUT": lookup_secs,
        "PORT": port,
        "VERIFY": verify,
        "VERIFY_SECONDS": verify_secs,
        "VERIFY_GAP_SECONDS": verify_gap_secs,
        "VERIFY_KEEP_FREE": keep_free,
        "PROVIDER_STREAMS": provider_streams,
        "EVENT_CHANNELS": event_channels,
        "EVENT_FIRST_NUMBER": event_first_number,
        "FAVORITE_TEAMS": favorite_teams,
        "CHANNEL_ORDER": channel_order,
        "CHANNEL_NUMBERS": channel_numbers,
        "HIDE_EMPTY": hide_empty,
        "HIDE_OTHER_LOCALS": hide_other_locals,
        "LIST_PROGRAMS_ONCE": list_once,
        "CLOSE_ABANDONED": format!("{close_abandoned:?}").to_lowercase(),
        "ABANDONED_SECONDS": abandoned_secs,
        "REFRESH_GUIDE": refresh_guide,
        "CHECK_CHANNELS": check_channels,
        "PREFERRED_GROUPS": preferred_groups,
        "CHECK_KEEP_FREE": check_keep_free,
    })
}

/// Keeps going when something can't be read, and says what it was.
struct Problems(Vec<String>);

impl Problems {
    fn or_default<T: Default>(&mut self, what: &str, got: Result<T, String>) -> T {
        got.unwrap_or_else(|e| {
            self.0.push(format!("{what}: {e}"));
            T::default()
        })
    }
}

async fn channels(
    app: &App,
    groups: HashMap<String, String>,
    guides: &HashMap<String, Value>,
) -> Result<Value, String> {
    let rows = app.api.numbered().await?;
    let channels = web::ordered(app, &rows).await;
    let row = |c: &order::Channel| {
        json!({
            "id": c.id, "name": c.name, "group": groups.get(&c.id), "guide": guides.get(&c.id), "dispatcharr_number": c.old,
            "number": c.number, "hidden": c.hidden, "other_city": c.away,
            "section": c.section.map(|s| SECTIONS[s].name),
        })
    };
    Ok(channels.iter().map(row).collect())
}

async fn now(app: &App) -> Result<Value, String> {
    let lineup = app.api.lineup(None).await?;
    let listings = app.api.listings(&lineup).await?;
    let row = |(id, l): &(String, crate::listing::Listing)| {
        json!({
            "id": id, "channel": l.channel, "title": l.title, "sub_title": l.sub_title,
            "description": l.description.chars().take(200).collect::<String>(), "start": l.start, "end": l.end,
            "season": l.season, "episode": l.episode, "live": l.is_live, "new": l.is_new,
        })
    };
    Ok(listings.iter().filter(|(_, l)| l.program_id > 0).map(row).collect())
}

async fn copies(app: &App) -> Result<Value, String> {
    let groups = app.finder.get(app).await?;
    let row = |g: &crate::copies::Group| -> Value {
        let first = &g[0].id;
        g.iter()
            .map(|m| {
                json!({"id": m.id, "name": m.name, "sign": format!("{:?}", m.sign).to_lowercase(),
                    "days_matched": app.finder.days(&m.id, first)})
            })
            .collect()
    };
    Ok(groups.iter().map(row).collect())
}

/// The whole file, as a ZIP archive.
pub async fn make(app: &App) -> Result<Vec<u8>, String> {
    static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _busy = ONE_AT_A_TIME.lock().await;
    let mut problems = Problems(vec![]);
    let logins = problems.or_default("provider logins", app.api.logins().await);
    let groups = problems.or_default("channel groups", app.api.groups().await);
    let guides = problems.or_default("guide sources", app.api.guide_sources().await);
    let limit = app.api.stream_limit().await.map_err(|e| problems.0.push(format!("stream limit: {e}"))).ok();
    // The guide is the only big part, so it goes straight in.
    let mut out = zip::ZipWriter::new(Cursor::new(vec![]));
    if let Err(e) = add_guide(app, &Cleaner::new(&app.cfg, &logins, &[]), &mut out).await {
        problems.0.push(format!("guide.xml: {e}"));
    }
    let mut files: Vec<(String, String)> = vec![("README.txt".into(), README.into())];
    files.push(("sources.json".into(), Value::Array(guides.sources).to_string()));
    for (name, got) in [
        ("channels.json", channels(app, groups, &guides.channels).await),
        ("now.json", now(app).await),
        ("copies.json", copies(app).await),
    ] {
        files.push((name.into(), problems.or_default(name, got).to_string()));
    }
    for (path, title) in web::PAGES.iter().filter(|(path, _)| !matches!(*path, "/why" | "/export")) {
        let Some(page) = web::show(app, path).await else { continue };
        if !page.status().is_success() {
            problems.0.push(format!("the {title} page: {}", page.status()));
        }
        let got = axum::body::to_bytes(page.into_body(), 100_000_000).await.map_err(|e| e.to_string());
        let text = String::from_utf8_lossy(&problems.or_default(title, got)).into_owned();
        files.push((format!("pages/{}.html", title.to_lowercase().replace(' ', "-")), text));
    }
    for name in SAVED {
        match tokio::fs::read(std::path::Path::new(&app.cfg.data_dir).join(name)).await {
            Ok(bytes) => files.push((format!("data/{name}"), String::from_utf8_lossy(&bytes).into_owned())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => problems.0.push(format!("data/{name}: {e}")),
        }
    }
    let progress = app.prober.progress();
    let (_, kept_free, most) = progress.math;
    let summary = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "made": Utc::now(),
        "local_time": Local::now().to_rfc3339(),
        "started": *STARTED,
        "settings": settings(&app.cfg),
        "streams": {"limit": limit, "kept_free": kept_free, "in_use_by_others": progress.others, "most_for_checks": most},
        "checks_running": progress.running,
        "checks_waiting": progress.waiting,
        "refresh": app.refresher.note().map(|(note, _)| note),
        "cleanup_problem": app.cleaner.problem(),
        "problems": problems.0,
    });
    files.push(("summary.json".into(), serde_json::to_string_pretty(&summary).unwrap_or_default()));
    files.push(("log.txt".into(), LOG.lock().unwrap().iter().map(|l| format!("{l}\n")).collect()));
    let cleaner = Cleaner::new(&app.cfg, &logins, &files);
    tokio::task::spawn_blocking(move || pack(out, &cleaner, files)).await.map_err(|e| e.to_string())?
}

/// Picks the listings in a window of time out of a guide as it arrives.
struct Window {
    from: i64,
    to: i64,
    held: Vec<u8>,
    searched: usize,
}

impl Window {
    fn new(now: i64) -> Self {
        Self { from: now + GUIDE.0 * 3600, to: now + GUIDE.1 * 3600, held: vec![], searched: 0 }
    }

    fn push(&mut self, piece: &[u8]) -> String {
        const END: &[u8] = b"</programme>";
        self.held.extend_from_slice(piece);
        let (mut out, mut done, mut from) = (String::new(), 0, self.searched);
        while let Some(at) = find(&self.held[from..], END) {
            let end = from + at + END.len();
            let block = String::from_utf8_lossy(&self.held[done..end]);
            // The channels come before the first listing.
            let start = block.find("<programme").unwrap_or(0);
            out += &block[..start];
            let show = &block[start..];
            let at = |key: &str| time(attribute(show, key)).map(|t| t.timestamp());
            if at("start").is_none_or(|t| t < self.to) && at("stop").is_none_or(|t| t > self.from) {
                out += show;
            }
            (done, from) = (end, end);
        }
        self.held.drain(..done);
        self.searched = self.held.len().saturating_sub(END.len());
        out
    }
}

async fn add_guide(app: &App, cleaner: &Cleaner, out: &mut Archive) -> Result<(), String> {
    static NOISE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<icon\b[^>]*/>|\s*\n\s*").unwrap());
    let mut from = app.api.guide(&guide::path_for(&app.cfg.lineup_path)).await?;
    out.start_file("guide.xml", SimpleFileOptions::default()).map_err(|e| e.to_string())?;
    let mut window = Window::new(Utc::now().timestamp());
    let mut text = String::new();
    let mut result = Ok(());
    loop {
        let piece = match from.chunk().await {
            Ok(piece) => piece,
            Err(e) => {
                result = Err(format!("it was cut off: {}", root(&e)));
                None
            }
        };
        let ended = piece.is_none();
        text += &window.push(&piece.unwrap_or_default());
        // In bigger pieces, so an address or key can't be split between two.
        if ended || text.len() > 1_000_000 && text.ends_with("</programme>") {
            let clean = cleaner.clean("guide.xml", &NOISE.replace_all(&text, "\n"));
            out.write_all(clean.as_bytes()).map_err(|e| e.to_string())?;
            text.clear();
        }
        if ended {
            break;
        }
        if out.get_ref().is_none_or(|c| c.position() > BIGGEST) {
            result = Err("only part of it fits".into());
            break;
        }
    }
    out.write_all(b"\n</tv>\n").map_err(|e| e.to_string())?;
    result
}

type Archive = zip::ZipWriter<Cursor<Vec<u8>>>;

fn pack(mut out: Archive, cleaner: &Cleaner, files: Vec<(String, String)>) -> Result<Vec<u8>, String> {
    for (name, text) in files {
        out.start_file(&*name, SimpleFileOptions::default()).map_err(|e| e.to_string())?;
        out.write_all(cleaner.clean(&name, &text).as_bytes()).map_err(|e| e.to_string())?;
    }
    Ok(out.finish().map_err(|e| e.to_string())?.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_things_are_left_out() {
        let cfg = Config::from_lookup(|n| match n {
            "DISPATCHARR_URL" => Some("http://my-server:9191".into()),
            "DISPATCHARR_API_KEY" => Some("secret-one".into()),
            "JELLYFIN_API_KEY" => Some("secret-two".into()),
            "LOCAL_ZIP" => Some("12345".into()),
            _ => None,
        })
        .unwrap();
        // One login has another's new name, and one is named like a channel.
        let logins = HashMap::from([(3, "Login 2".to_string()), (5, "News".into()), (9, "Pat & Co".into())]);
        let old = [("data/checks.json".to_string(), r#"{"login":"Gone \"1\""}"#.to_string())];
        let c = Cleaner::new(&cfg, &logins, &old);
        assert_eq!(c.clean("data/checks.json", &old[0].1), r#"{"login":"Login 4"}"#);
        let log = "error at http://my-server:9191/x?key=secret-one from 10.1.2.3:80 for 12345 login=News video=3";
        assert_eq!(c.clean("log.txt", log), "error at [address] from [address] for [zip] login=Login 2 video=3");
        let data = r#"{"login":"Login 2","name":"News","program_id":12345,"zip":"12345","k":"secret-two"}"#;
        let want = r#"{"login":"Login 1","name":"News","program_id":12345,"zip":"[zip]","k":"[key]"}"#;
        assert_eq!(c.clean("data/checks.json", data), want);
        assert_eq!(c.clean("pages/checks.html", "<td>Pat &amp; Co<td>5"), "<td>Login 3<td>5");
        let s = settings(&cfg).to_string();
        assert!(!s.contains("secret") && !s.contains("my-server") && !s.contains("12345"), "{s}");
    }

    #[test]
    fn only_listings_near_now_are_kept() {
        let now = Utc::now();
        let show = |name: &str, from: i64, to: i64| {
            let at = |h| (now + chrono::Duration::hours(h)).format("%Y%m%d%H%M%S +0000");
            format!(
                "<programme start=\"{}\" stop=\"{}\" channel=\"1\"><title>{name}</title></programme>\n",
                at(from),
                at(to)
            )
        };
        let shows = show("Old", -9, -8) + &show("Now", -1, 1) + &show("Tomorrow", 24, 25) + &show("Later", 60, 61);
        let text = format!("<tv>\n<channel id=\"1\"><display-name>ESPN</display-name></channel>\n{shows}</tv>");
        for size in [1, 7, 10_000] {
            let mut w = Window::new(now.timestamp());
            let out: String = text.as_bytes().chunks(size).map(|p| w.push(p)).collect();
            assert!(out.starts_with("<tv>") && out.contains("ESPN"), "{out}");
            let has = |name: &str| out.contains(&format!("<title>{name}<"));
            assert!(!has("Old") && has("Now") && has("Tomorrow") && !has("Later"), "{out}");
        }
    }

    #[test]
    fn the_log_stops_growing() {
        for i in 0..LINES * 2 {
            note(&format!("{i} {}", "x".repeat(LONGEST * 2)));
        }
        let log = LOG.lock().unwrap();
        assert!(log.len() == LINES && log.iter().all(|l| l.chars().count() <= LONGEST));
    }
}
