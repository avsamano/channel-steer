//! The settings people can change on the Settings page, and where they're kept.
//!
//! Each one has the name it has as an environment variable. Until the page is saved, the
//! variables are used. After that the file is, so there's only one place to look.

use crate::config::Config;
use crate::ui::{escape, note};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub enum Kind {
    Switch,
    /// Values, and what they're called.
    Choice(&'static [(&'static str, &'static str)]),
    Number(i64, i64),
    Text(&'static str),
    /// The setting with the address this key is for.
    Secret(&'static str),
    /// Entries separated by commas.
    List,
    /// The same, when the order matters.
    Groups,
    /// Channel numbers, like 4=NBC (Springfield).
    Numbers,
}
use Kind::*;

pub struct Field {
    pub name: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: Kind,
    pub default: &'static str,
    /// Changing it changes Jellyfin's guide.
    pub guide: bool,
}

pub struct Section {
    /// Its page.
    pub path: &'static str,
    pub name: &'static str,
    pub main: &'static [Field],
    /// Settings few people need, closed at first.
    pub more: &'static [Field],
}

const fn field(
    name: &'static str,
    label: &'static str,
    kind: Kind,
    default: &'static str,
    help: &'static str,
) -> Field {
    Field { name, label, help, kind, default, guide: false }
}

/// One that changes Jellyfin's guide.
const fn guide(
    name: &'static str,
    label: &'static str,
    kind: Kind,
    default: &'static str,
    help: &'static str,
) -> Field {
    Field { name, label, help, kind, default, guide: true }
}

pub const SECTIONS: &[Section] = &[
    Section {
        path: "/settings/connections",
        name: "Connections",
        main: &[
            field(
                "DISPATCHARR_URL",
                "Dispatcharr's address",
                Text("http://my-server:9191"),
                "",
                "Jellyfin has to be able to open it too, so don't use localhost.",
            ),
            field(
                "DISPATCHARR_API_KEY",
                "Dispatcharr API key",
                Secret("DISPATCHARR_URL"),
                "",
                "From an admin user in Dispatcharr. Without it, nothing is matched.",
            ),
            field(
                "JELLYFIN_URL",
                "Jellyfin's address",
                Text("http://my-server:8096"),
                "",
                "Needed to close abandoned streams and refresh the guide.",
            ),
            field(
                "JELLYFIN_API_KEY",
                "Jellyfin API key",
                Secret("JELLYFIN_URL"),
                "",
                "From Jellyfin's dashboard, under API Keys.",
            ),
        ],
        more: &[
            guide(
                "DISPATCHARR_PUBLIC_URL",
                "Address Jellyfin uses for video",
                Text("The same address"),
                "",
                "Only if Jellyfin can't open Dispatcharr's address above.",
            ),
            guide(
                "LINEUP_PATH",
                "Lineup",
                Text("/hdhr/lineup.json"),
                "/hdhr/lineup.json",
                "Change it if Jellyfin uses a channel profile, like /hdhr/Family/lineup.json.",
            ),
            field(
                "PROVIDER_STREAMS",
                "Provider streams",
                Number(1, 100),
                "",
                "How many your provider allows at once. Leave it blank to use Dispatcharr's tuner count.",
            ),
        ],
    },
    Section {
        path: "/settings/steering",
        name: "Steering",
        main: &[
            field(
                "MODE",
                "Steering",
                Choice(&[("log", "Only record what it would do"), ("steer", "On")]),
                "log",
                "Sends people watching the same thing to one shared stream.",
            ),
            field(
                "CONFIDENCE",
                "How sure to be",
                Choice(&[("certain", "Only proven matches"), ("likely", "Probable matches too")]),
                "certain",
                "Probable matches can sometimes be wrong.",
            ),
            field(
                "VERIFY",
                "Video check",
                Switch,
                "false",
                "Confirms probable matches by comparing the video. It uses an extra stream while someone is watching.",
            ),
            guide(
                "NEVER_STEER",
                "Channels to leave alone",
                List,
                "",
                "Any channel with one of these in its name is never steered.",
            ),
        ],
        more: &[
            field(
                "OVERRIDE_SECONDS",
                "Time to pick again",
                Number(0, 3600),
                "120",
                "How many seconds you have to pick a channel again and get that exact one, or the next copy.",
            ),
            field(
                "START_TOLERANCE_MINUTES",
                "Start time difference",
                Number(0, 600),
                "75",
                "How many minutes apart two listings of one game may start.",
            ),
            field(
                "SEPARATE_4K",
                "Keep 4K apart",
                Switch,
                "true",
                "Never treats a 4K channel as the same as an ordinary one.",
            ),
            field(
                "LOOKUP_TIMEOUT",
                "Time to look for a match",
                Number(1, 30),
                "4",
                "In seconds. After that, the channel opens as picked.",
            ),
            field("VERIFY_SECONDS", "Video check length", Number(20, 120), "45", "In seconds."),
            field(
                "VERIFY_GAP_SECONDS",
                "Time between video checks",
                Number(0, 3600),
                "240",
                "In seconds, for the same two channels.",
            ),
            field("VERIFY_KEEP_FREE", "Streams the video check leaves free", Number(0, 20), "1", ""),
        ],
    },
    Section {
        path: "/settings/events",
        name: "Guide and Events",
        main: &[
            guide(
                "LIST_PROGRAMS_ONCE",
                "List each program once",
                Switch,
                "false",
                "In Jellyfin's rows, instead of once for every channel that has it.",
            ),
            field(
                "REFRESH_GUIDE",
                "Refresh Jellyfin's guide by itself",
                Switch,
                "false",
                "When your channels or guide change. Needs Jellyfin's address and key.",
            ),
            guide(
                "EVENT_CHANNELS",
                "Event channels",
                Number(0, 50),
                "0",
                "Lists each live game once at the top of the guide. 0 is off.",
            ),
            guide(
                "UHD_EVENT_CHANNELS",
                "4K event channels",
                Number(0, 20),
                "0",
                "Lists games that have a 4K channel a second time, in 4K. They're hidden while there aren't any. 0 is off.",
            ),
            guide(
                "TIDY_ROWS",
                "Keep clutter out of Jellyfin's rows",
                Switch,
                "true",
                "Paid programming, listings with nothing on, other languages, and channels that keep failing. They stay in the guide.",
            ),
            guide("FAVORITE_TEAMS", "Favorite teams", List, "", "Their games go on the first event channels."),
        ],
        more: &[guide("EVENT_FIRST_NUMBER", "First event channel's number", Text("0.01"), "0.01", "")],
    },
    Section {
        path: "/settings/channels",
        name: "Channels",
        main: &[
            guide("CHANNEL_ORDER", "Sort channels", Switch, "false", "Into sections, like a cable lineup."),
            guide(
                "LOCAL_ZIP",
                "Your ZIP code",
                Text("12345"),
                "",
                "Gives your local stations their usual numbers. It's sent to wheresiton.com to look them up. Needs sorting.",
            ),
            guide(
                "CHANNEL_NUMBERS",
                "Numbers you choose",
                Numbers,
                "",
                "Needs sorting. You can also set one on a channel's own page.",
            ),
            guide(
                "HIDE_EMPTY",
                "Hide empty channels",
                Switch,
                "false",
                "Dividers, game channels with no game, and events that are over.",
            ),
            guide(
                "HIDE_OTHER_LOCALS",
                "Hide stations from other cities",
                Switch,
                "false",
                "Needs sorting and your ZIP code.",
            ),
            guide(
                "COMBINE_COPIES",
                "Combine copies",
                Switch,
                "false",
                "Lists several copies of a channel once, and opens the best one. Needs channel checks. See what it would do on the Copies page.",
            ),
            guide(
                "PREFERRED_GROUPS",
                "Preferred groups",
                Groups,
                "",
                "Your favorite channel groups, best first. They decide between copies, or channels with one game, that work and look about the same.",
            ),
            guide(
                "HIDE_DEAD",
                "Hide dead channels",
                Switch,
                "false",
                "Ones that have failed for 3 days while something was on. They come back when they work. Needs channel checks.",
            ),
        ],
        more: &[guide(
            "KEEP_APART",
            "Channels never to combine",
            List,
            "",
            "Any channel with one of these in its name.",
        )],
    },
    Section {
        path: "/settings/checks",
        name: "Checks",
        main: &[
            field(
                "CHECK_CHANNELS",
                "Check channels",
                Switch,
                "false",
                "Uses idle streams to try your channels and learn which work. It uses a lot of data.",
            ),
            field(
                "CLOSE_ABANDONED",
                "Abandoned streams",
                Choice(&[("off", "Off"), ("log", "Only record what it would close"), ("close", "Close them")]),
                "off",
                "Ones Jellyfin leaves open with nobody watching. Needs Jellyfin's address and key.",
            ),
            field(
                "RECORD_PLAYBACK",
                "Record how streams play",
                Switch,
                "true",
                "Helps find what's behind a problem. It opens no streams, and the files have a size limit.",
            ),
        ],
        more: &[
            field("CHECK_KEEP_FREE", "Streams the checks leave free", Number(1, 20), "1", "Always at least 1."),
            field(
                "ABANDONED_SECONDS",
                "Time to start playing",
                Number(10, 600),
                "20",
                "How many seconds a channel has to start once its video arrives.",
            ),
        ],
    },
];

/// The big decisions, which have cards on the main page: a setting, and what's good to know.
const CARDS: &[(&str, &str)] = &[
    ("MODE", "People watching the same thing share one stream."),
    ("EVENT_CHANNELS", "Each live game is listed once, at the top of the guide."),
    ("CHANNEL_ORDER", "Channels are in sections, like a cable lineup."),
    ("COMBINE_COPIES", "Several copies of a channel are listed once, and the best one opens."),
    ("CHECK_CHANNELS", "Idle streams learn which channels work. This uses a lot of data."),
    ("CLOSE_ABANDONED", "Streams nobody is watching don't use up your provider's limit."),
];

/// The page with the setting an error is about.
pub fn page_of(error: &str) -> Option<&'static str> {
    let words: Vec<&str> = error.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).collect();
    SECTIONS.iter().find(|s| s.main.iter().chain(s.more).any(|f| words.contains(&f.name))).map(|s| s.path)
}

/// The page a setting is on, and its place there.
pub fn at(name: &str) -> String {
    let holds = |s: &&Section| s.main.iter().chain(s.more).any(|f| f.name == name);
    format!("{}#{name}", SECTIONS.iter().find(holds).map_or("/settings", |s| s.path))
}

pub fn fields() -> impl Iterator<Item = &'static Field> {
    SECTIONS.iter().flat_map(|s| s.main.iter().chain(s.more))
}

pub type Values = BTreeMap<String, String>;

/// The saved settings, and the environment they started from.
pub struct Store {
    file: PathBuf,
    env: HashMap<String, String>,
    saved: Mutex<Option<Values>>,
}

impl Store {
    pub fn load(data_dir: &str, env: HashMap<String, String>) -> Self {
        let file = Path::new(data_dir).join("settings.json");
        let saved = match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice(&b)
                .map_err(|e| {
                    log::error!("couldn't read the saved settings, so the container's variables are used: {e}")
                })
                .ok(),
            Err(_) => None,
        };
        Self { file, env, saved: Mutex::new(saved) }
    }

    /// What's in use, by name. Blank for ones that aren't set.
    pub fn values(&self) -> Values {
        let saved = self.saved.lock().unwrap();
        // One added since the page was last saved isn't in the file.
        let value = |name: &str| {
            let saved = saved.as_ref().and_then(|s| s.get(name));
            saved.or_else(|| self.env.get(name)).map(|v| v.trim().to_string()).unwrap_or_default()
        };
        fields().map(|f| (f.name.to_string(), value(f.name))).collect()
    }

    pub fn is_saved(&self) -> bool {
        self.saved.lock().unwrap().is_some()
    }

    /// The settings with these values, or what's wrong with them.
    pub fn config(&self, values: &Values) -> Result<Config, String> {
        let is_ours = |name: &str| fields().any(|f| f.name == name);
        Config::from_lookup(|name| if is_ours(name) { values.get(name).cloned() } else { self.env.get(name).cloned() })
    }

    pub fn save(&self, values: Values) -> Result<(), String> {
        let text = serde_json::to_vec_pretty(&values).map_err(|e| e.to_string())?;
        let part = self.file.with_extension("part");
        let write = || -> std::io::Result<()> {
            use std::os::unix::fs::OpenOptionsExt;
            let _ = std::fs::remove_file(&part);
            // It has the API keys, so only this program's user can read it.
            let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part)?;
            std::io::Write::write_all(&mut file, &text)?;
            std::fs::rename(&part, &self.file)
        };
        write().map_err(|e| format!("couldn't save the settings: {e}"))?;
        *self.saved.lock().unwrap() = Some(values);
        Ok(())
    }

    /// Variables on the container that no longer do anything.
    fn ignored(&self) -> Vec<&'static str> {
        if !self.is_saved() {
            return vec![];
        }
        fields().map(|f| f.name).filter(|n| self.env.get(*n).is_some_and(|v| !v.trim().is_empty())).collect()
    }
}

/// The values in a submitted form, starting from the ones in use.
pub fn read_form(body: &str, now: &Values) -> Result<Values, String> {
    let mut sent: HashMap<String, String> = HashMap::new();
    if let Ok(url) = reqwest::Url::parse(&format!("http://x/?{body}")) {
        sent.extend(url.query_pairs().map(|(k, v)| (k.into_owned(), v.trim().to_string())));
    }
    let old = |name: &str| now.get(name).cloned().unwrap_or_default();
    // Each page has some of the settings, and says which.
    let here: Vec<String> = sent.get("only").map_or(vec![], |o| o.split(',').map(str::to_string).collect());
    let mut out = Values::new();
    for f in fields() {
        if !here.is_empty() && !here.iter().any(|h| h == f.name) {
            out.insert(f.name.into(), old(f.name));
            continue;
        }
        let given = sent.get(f.name).cloned();
        let value = match &f.kind {
            // A form leaves out a switch that's off.
            Switch => given.is_some().to_string(),
            Secret(address) => {
                let same = |a: String| a.trim_end_matches('/').to_string();
                let moved = sent.get(*address).is_some_and(|a| same(a.clone()) != same(old(address)));
                match given.filter(|v| !v.is_empty()) {
                    Some(key) => key,
                    None if sent.contains_key(&format!("{}-remove", f.name)) => String::new(),
                    // Sending a saved key to a new address would give it away.
                    None if moved && !old(f.name).is_empty() => {
                        return Err(format!("{address} changed, so enter {} again", f.name));
                    }
                    None => old(f.name),
                }
            }
            _ => given.unwrap_or_else(|| old(f.name)),
        };
        out.insert(f.name.into(), value.chars().filter(|c| !c.is_control()).collect());
    }
    Ok(out)
}

/// Gives a channel a number, or takes it away if the number is blank.
pub fn with_number(values: &Values, name: &str, number: &str) -> Values {
    let clean = crate::listing::norm;
    let now = values.get("CHANNEL_NUMBERS").map_or("", String::as_str);
    let mut list: Vec<String> = now
        .split(',')
        .map(str::trim)
        .filter(|p| p.split_once('=').is_some_and(|(n, c)| n.trim() != number && clean(c) != clean(name)))
        .map(str::to_string)
        .collect();
    if !number.is_empty() {
        list.push(format!("{number}={}", name.replace(',', " ")));
    }
    let mut out = values.clone();
    out.insert("CHANNEL_NUMBERS".into(), list.join(","));
    out
}

/// What changed, for the log. Private ones are only named.
pub fn changes(old: &Values, new: &Values) -> String {
    let of =
        |values: &Values, f: &Field| values.get(f.name).filter(|v| !v.is_empty()).map_or(f.default, |v| v).to_string();
    let one = |f: &Field| {
        let (was, now) = (of(old, f), of(new, f));
        let private = matches!(f.kind, Secret(_)) || f.name.ends_with("_URL") || f.name == "LOCAL_ZIP";
        let blank = |v: String| if v.is_empty() { "blank".to_string() } else { v.chars().take(100).collect() };
        (was != now).then(|| {
            if private { f.name.to_string() } else { format!("{} from {} to {}", f.name, blank(was), blank(now)) }
        })
    };
    fields().filter_map(one).collect::<Vec<_>>().join(", ")
}

/// Settings go by their labels on the page, so errors do too.
pub fn plain(error: &str) -> String {
    let mut names: Vec<&Field> = fields().collect();
    // Longest first, because one name can be part of another.
    names.sort_by_key(|f| std::cmp::Reverse(f.name.len()));
    let text = names.iter().fold(error.to_string(), |text, f| text.replace(f.name, &format!("\"{}\"", f.label)));
    let mut letters = text.chars();
    letters.next().map_or(String::new(), |c| c.to_uppercase().chain(letters).collect())
}

fn input(f: &Field, value: &str, groups: &[String]) -> String {
    let (name, v) = (f.name, escape(value));
    let list = |kind: &str, add: &str| {
        format!(
            "<div data-list={kind}><input id={name} name={name} value=\"{v}\"><ul class=chips></ul>\
             <span class=find hidden>{add}<button type=button class=plain data-put>Add</button></span></div>"
        )
    };
    match &f.kind {
        Switch => {
            let on = if is_on(f, value) { " checked" } else { "" };
            format!("<input type=checkbox id={name} name={name} value=true{on}>")
        }
        Choice(options) => {
            let now = if value.is_empty() { f.default } else { value };
            let options: String = options
                .iter()
                .map(|(v, text)| {
                    let on = if v.eq_ignore_ascii_case(now) { " selected" } else { "" };
                    format!("<option value={v}{on}>{text}</option>")
                })
                .collect();
            format!("<select id={name} name={name}>{options}</select>")
        }
        Number(low, high) => {
            format!(
                "<input type=number id={name} name={name} value=\"{v}\" min={low} max={high} step=any placeholder=\"{}\">",
                f.default
            )
        }
        Text(example) => {
            format!("<input id={name} name={name} value=\"{v}\" placeholder=\"{example}\" autocomplete=off>")
        }
        Secret(_) if value.is_empty() => {
            format!("<input type=password id={name} name={name} autocomplete=new-password placeholder=\"Not set\">")
        }
        Secret(_) => format!(
            "<input type=password id={name} name={name} autocomplete=new-password placeholder=\"Saved. Leave blank to keep it\">\
             <label class=dim><input type=checkbox name={name}-remove value=true> Remove it</label>"
        ),
        List => list("plain", "<input data-add aria-label=\"New entry\" placeholder=\"Add one\">"),
        Groups => {
            let options: String = groups.iter().map(|g| format!("<option>{}</option>", escape(g))).collect();
            let add = if groups.is_empty() {
                "<input data-add aria-label=\"New group\" placeholder=\"Add a group\">".to_string()
            } else {
                format!(
                    "<select data-add aria-label=\"New group\"><option value=\"\">Choose a group</option>{options}</select>"
                )
            };
            list("ordered", &add)
        }
        Numbers => list(
            "numbers",
            "<input type=number data-number min=1 max=999 aria-label=\"Number\" placeholder=\"Number\">\
             <input data-add list=names aria-label=\"Channel\" placeholder=\"Channel\"><datalist id=names data-from=\"/channels/names\"></datalist>",
        ),
    }
}

fn is_on(f: &Field, value: &str) -> bool {
    let value = if value.is_empty() { f.default } else { value };
    matches!(value.to_lowercase().as_str(), "true" | "1" | "yes" | "on")
}

/// What a setting is now, for its card: whether it's fully on, and a word or two.
fn state(f: &Field, value: &str) -> (&'static str, String) {
    let value = if value.is_empty() { f.default } else { value };
    match &f.kind {
        Switch if is_on(f, value) => ("good", "On".into()),
        Number(..) if value.parse::<f64>().is_ok_and(|n| n > 0.0) => ("good", format!("On, {value}")),
        Switch | Number(..) => ("", "Off".into()),
        _ => match value.to_lowercase().as_str() {
            "steer" | "close" => ("good", "On".into()),
            "log" => ("warn", "Only recording".into()),
            _ => ("", "Off".into()),
        },
    }
}

/// Where settings came from, if that needs explaining.
fn source(store: &Store) -> String {
    let ignored = store.ignored();
    if !ignored.is_empty() {
        let names: Vec<String> = ignored.iter().map(|n| format!("<code>{n}</code>")).collect();
        return format!(
            "<details><summary>{} settings on the container aren't used anymore</summary><p>These pages have them now, so you can remove these variables: {}.</p></details>",
            ignored.len(),
            names.join(", ")
        );
    }
    if store.is_saved() {
        return String::new();
    }
    note(
        "",
        "These come from the container's variables. Once you save something here, these pages are in charge of them.",
    )
}

/// The main page: a card for each big decision, which saves as soon as it changes.
pub fn cards(store: &Store, values: &Values) -> String {
    let mut out = source(store) + "<div class=decisions>";
    for (name, about) in CARDS {
        let Some(f) = fields().find(|f| f.name == *name) else { continue };
        let value = values.get(*name).map_or("", String::as_str);
        let (kind, word) = state(f, value);
        let _ = write!(
            out,
            "<form method=post action=\"/settings\" class=\"decision {kind}\"><input type=hidden name=only value={name}>\
             <div><label for={name}>{}</label> {}</div><p>{about}</p><div class=control>{}<button class=plain>Save</button></div>\
             <a href=\"{}\">More about this</a></form>",
            f.label,
            crate::ui::pill(kind, &word),
            input(f, value, &[]),
            at(name)
        );
    }
    out + "</div><p class=dim>Everything else is on the other pages above. The port, data folder, time zone, and user IDs stay on \
           the container. These pages have no password, so keep them on your home network.</p>"
}

/// One page of settings. `groups` has the names of the channel groups, if they're known.
pub fn form(store: &Store, path: &str, values: &Values, groups: &[String]) -> String {
    let Some(s) = SECTIONS.iter().find(|s| s.path == path) else { return String::new() };
    let row = |f: &Field| {
        let help = if f.help.is_empty() { String::new() } else { format!("<p>{}</p>", escape(f.help)) };
        format!(
            "<div class=field><div><label for={0}>{1}</label>{help}<p><code>{0}</code></p></div><div>{2}</div></div>",
            f.name,
            f.label,
            input(f, values.get(f.name).map_or("", String::as_str), groups)
        )
    };
    let names: Vec<&str> = s.main.iter().chain(s.more).map(|f| f.name).collect();
    let mut out = source(store);
    let _ = write!(
        out,
        "<form id=settings method=post action=\"{path}\"><input type=hidden name=only value=\"{}\">{}",
        names.join(","),
        s.main.iter().map(row).collect::<String>()
    );
    if s.name == "Connections" {
        out += "<p><button type=button class=plain data-test=dispatcharr>Test Dispatcharr</button> <span></span></p>\
                <p><button type=button class=plain data-test=jellyfin>Test Jellyfin</button> <span></span></p>";
    }
    let _ = write!(out, "<details><summary>More</summary>{}</details>", s.more.iter().map(row).collect::<String>());
    out + "<div class=save><button>Save</button><span id=unsaved hidden>You have unsaved changes.</span></div></form>"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(env: &[(&str, &str)]) -> Store {
        let env = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Store::load("/nonexistent", env)
    }

    #[test]
    fn defaults_are_the_real_ones() {
        let s = store(&[]);
        let url = ("DISPATCHARR_URL".to_string(), "http://tv".to_string());
        let blank = s.config(&Values::from([url.clone()])).unwrap();
        let mut full: Values = fields().map(|f| (f.name.to_string(), f.default.to_string())).collect();
        full.extend([url]);
        assert_eq!(format!("{blank:?}"), format!("{:?}", s.config(&full).unwrap()));
    }

    #[test]
    fn forms_keep_what_they_leave_out() {
        let s = store(&[
            ("DISPATCHARR_URL", "http://tv:9191"),
            ("DISPATCHARR_API_KEY", "secret"),
            ("VERIFY", "true"),
            ("EVENT_CHANNELS", "5"),
        ]);
        let now = s.values();
        let form = |body: &str| read_form(body, &now);
        let v =
            form("DISPATCHARR_URL=http%3A%2F%2Ftv%3A9191%2F&DISPATCHARR_API_KEY=&HIDE_EMPTY=true&NEVER_STEER=a+b%2Cc")
                .unwrap();
        assert_eq!((v["DISPATCHARR_API_KEY"].as_str(), v["EVENT_CHANNELS"].as_str()), ("secret", "5"));
        assert_eq!(
            (v["VERIFY"].as_str(), v["HIDE_EMPTY"].as_str(), v["NEVER_STEER"].as_str()),
            ("false", "true", "a b,c")
        );
        // The key only goes to the address it was given for.
        let e = plain(&form("DISPATCHARR_URL=http%3A%2F%2Felsewhere").unwrap_err());
        assert_eq!(e, "\"Dispatcharr's address\" changed, so enter \"Dispatcharr API key\" again");
        assert_eq!(
            form("DISPATCHARR_URL=http%3A%2F%2Felsewhere&DISPATCHARR_API_KEY=new").unwrap()["DISPATCHARR_API_KEY"],
            "new"
        );
        assert_eq!(form("DISPATCHARR_API_KEY-remove=true").unwrap()["DISPATCHARR_API_KEY"], "");
    }

    #[test]
    fn a_page_only_changes_its_own() {
        let now = store(&[("DISPATCHARR_URL", "http://tv"), ("VERIFY", "true"), ("HIDE_EMPTY", "true")]).values();
        let v = read_form("only=HIDE_EMPTY%2CEVENT_CHANNELS&EVENT_CHANNELS=9", &now).unwrap();
        assert_eq!(
            (v["VERIFY"].as_str(), v["HIDE_EMPTY"].as_str(), v["EVENT_CHANNELS"].as_str()),
            ("true", "false", "9")
        );
        assert_eq!(
            (at("HIDE_EMPTY").as_str(), at("MODE").as_str()),
            ("/settings/channels#HIDE_EMPTY", "/settings/steering#MODE")
        );
        assert!(CARDS.iter().all(|(name, _)| fields().any(|f| f.name == *name)));
    }

    #[test]
    fn numbers_from_a_channel_page() {
        let v = Values::from([("CHANNEL_NUMBERS".to_string(), "4=NBC (Springfield),11=PBS".to_string())]);
        assert_eq!(with_number(&v, "PBS", "12")["CHANNEL_NUMBERS"], "4=NBC (Springfield),12=PBS");
        assert_eq!(with_number(&v, "Movies, Etc", "4")["CHANNEL_NUMBERS"], "11=PBS,4=Movies  Etc");
        assert_eq!(with_number(&v, "PBS", "")["CHANNEL_NUMBERS"], "4=NBC (Springfield)");
    }

    #[test]
    fn the_file_takes_over_once_saved() {
        let dir = std::env::temp_dir().join("channel-steer-settings-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let load = |mode: &str| {
            let env = [("DISPATCHARR_URL", "http://tv"), ("MODE", mode)].map(|(k, v)| (k.to_string(), v.to_string()));
            Store::load(dir.to_str().unwrap(), env.into())
        };
        let s = load("log");
        assert!(!s.is_saved() && s.ignored().is_empty());
        let mut v = s.values();
        v.insert("MODE".into(), "steer".into());
        s.save(v).unwrap();
        let s = load("log");
        assert_eq!((s.values()["MODE"].as_str(), s.ignored()), ("steer", vec!["DISPATCHARR_URL", "MODE"]));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(dir.join("settings.json")).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
