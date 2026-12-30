//! Looks up which stations serve a ZIP code, and the channel numbers people know them by.
//!
//! Where's It On has a page for each ZIP code, with its station list under CC BY-SA 4.0. Its
//! terms allow what its robots.txt does, which includes these pages. One page is read, once a
//! month, and the answer is kept so the numbers don't depend on the site being up.

use crate::config::Config;
use crate::dispatcharr::root;
use crate::listing::norm;
use crate::zones::{is_city, zone_of};
use chrono::{Duration, NaiveDate, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::Instant;

pub const SITE: &str = "https://wheresiton.com/local-channels";
const RECHECK_DAYS: i64 = 30;
const RETRY: std::time::Duration = std::time::Duration::from_secs(3600);
/// These pages are well under this. Anything more isn't what we asked for.
const MAX_PAGE: usize = 4 << 20;
const MAX_FOUND: usize = 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Station {
    pub call_sign: String,
    /// As `network_of` gives it.
    pub network: String,
    pub number: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Locals {
    zip: String,
    pub market: String,
    /// The market and the stations' cities, in `norm` form.
    cities: Vec<String>,
    pub stations: Vec<Station>,
    /// The first station's city and state. Missing from files saved before this was kept.
    #[serde(default)]
    place: Option<String>,
    checked: NaiveDate,
}

/// The broadcast network in a channel's name, like "nbc" for "NBC (Springfield)".
pub fn network_of(channel: &str) -> Option<String> {
    static NETWORK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^\s*(?:us\s*[:|-]\s*)?(?:the\s+)?(abc|cbs|nbc|fox|cw|pbs)(?:\s*\d{1,2})?\s*(?:[(\[]|$)")
            .unwrap()
    });
    NETWORK.captures(channel).map(|c| c[1].to_lowercase())
}

/// True for one city's station, like "NBC (Springfield)", "ABC 7 (WXYZ) Springfield", or
/// "SPRINGFIELD, IL WXYZ NBC 20".
pub fn is_station(channel: &str) -> bool {
    static STATION: LazyLock<Regex> = LazyLock::new(|| {
        let network = "(?:abc|cbs|nbc|fox|the cw|cw|pbs|ion|mynetworktv|mytv|my|telemundo|univision)";
        let start = r"^\s*(?:us\s*[:|-]\s*)?";
        let sign = r"[(\[]\s*[kw][a-z]{2,3}(?:-[a-z0-9]+)?\s*[)\]]";
        Regex::new(&format!(
            r"(?i){start}{network}\s*[(\[]|{start}{network}\s*\d{{1,2}}(?:$|[\s/(\[])|{start}(?:the )?cw\s+(?:pix|[a-z ]+$)|\b{network}\b.*{sign}|{sign}.*\b{network}\b"
        ))
        .unwrap()
    });
    static CALL_SIGN: LazyLock<Regex> = LazyLock::new(|| {
        let (sign, network) = (r"([KW][A-Z]{2,3})(?:-(?:TV|DT|LD|CD))?", "(?:ABC|CBS|NBC|FOX|CW|PBS)");
        Regex::new(&format!(r"\b{sign}[ -]+{network}\b|\b{network}(?: \d{{1,2}})? {sign}\b|[(\[]{sign}[)\]]")).unwrap()
    });
    const NOT_CALL_SIGNS: &[&str] =
        &["WNBA", "WWE", "WBC", "WBA", "WBO", "WTA", "WNT", "KBO", "WEST", "WITH", "WEEK", "KIDS", "WLD"];
    // These look like call signs in lowercase.
    static WORD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)[(\[]\s*(?:west|kids|week|wnba)\s*[)\]]").unwrap());
    let channel = &*WORD.replace_all(channel, " ");
    let sign = CALL_SIGN.captures(channel).and_then(|c| c.iter().skip(1).flatten().next().map(|m| m.as_str()));
    norm(channel) != "the cw network" && STATION.is_match(channel)
        || names_a_city(channel)
        || sign.is_some_and(|word| !NOT_CALL_SIGNS.contains(&word))
}

/// "NBC LOS ANGELES", "KABC Los Angeles", "BOSTON 25 NEWS", or "CBS Wlny".
fn names_a_city(channel: &str) -> bool {
    static SOURCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\((?:A|D|F|H|S|PC)\)").unwrap());
    static START: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:(abc|cbsn?|nbc|fox|cw)|([kw][a-z]{3})) ").unwrap());
    static BARE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:abc|cbs|nbc|fox|cw) ([kw][a-z]{3})\s*(?:[(\[]|$)|^cw \d\d[a-z]").unwrap()
    });
    if let Some(c) = BARE.captures(channel) {
        return c
            .get(1)
            .is_none_or(|w| !matches!(&*w.as_str().to_lowercase(), "west" | "kids" | "week" | "wwii" | "wild"));
    }
    let name = norm(&SOURCE.replace_all(channel, " "));
    let begins = START.is_match(&name);
    let rest = START.replace(&name, "");
    let words: Vec<&str> =
        rest.split(' ').filter(|w| !w.chars().all(|c| c.is_ascii_digit()) && !matches!(*w, "raw" | "hd")).collect();
    let (words, news) = match words.split_last() {
        Some((&"news", words)) => (words, true),
        _ => (&words[..], false),
    };
    (begins || news) && is_city(&words.join(" "))
}

/// News channels with a version for each area.
pub fn is_regional_news(channel: &str) -> bool {
    static NEWS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(spectrum (bay )?news|news 12)\b").unwrap());
    NEWS.is_match(&norm(channel))
}

impl Locals {
    /// The viewer's time zone, for choosing a stand-in.
    pub fn zone(&self) -> Option<i8> {
        zone_of(self.place.as_deref().unwrap_or("")).or_else(|| zone_of(&self.market))
    }

    /// True for any station in the viewer's market.
    pub fn is_ours(&self, channel: &str) -> bool {
        let name = format!(" {} ", norm(channel));
        let has = |words: &str| name.contains(&format!(" {words} "));
        self.cities.iter().any(|c| has(c)) || self.stations.iter().any(|s| has(&norm(&s.call_sign)))
    }

    /// True if this channel is the station itself, not the same network from somewhere else.
    pub fn is_own(&self, channel: &str, station: &Station) -> bool {
        let network = network_of(channel);
        if network.as_ref().is_some_and(|n| *n != station.network) {
            return false;
        }
        let name = format!(" {} ", norm(channel));
        let has = |words: &str| name.contains(&format!(" {words} "));
        has(&norm(&station.call_sign)) || network.is_some() && self.cities.iter().any(|c| has(c))
    }

    fn parse(page: &str, zip: &str, today: NaiveDate) -> Result<Self, String> {
        static HIDDEN: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?s)<!--.*?-->|<script\b.*?</script>|<style\b.*?</style>").unwrap());
        static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]*>").unwrap());
        static STATION: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"\b([KWX][A-Z0-9]{2,6})(?:-[A-Z0-9]+)? for ([A-Za-z ]{2,20}?) \(channel (\d{1,3})(?:\.\d+)?\)")
                .unwrap()
        });
        static CITY: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"([A-Z][A-Za-z .'’-]{1,40}), [A-Z]{2}\s*·\s*about \d").unwrap());
        static MARKET: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"That.{1,8}s the ([^<>\n]{2,60}?) TV market").unwrap());

        let text = HIDDEN.replace_all(page, "");
        let text = TAG.replace_all(&text, "\n").replace("&#x27;", "'").replace("&#39;", "'").replace("&amp;", "&");
        // Bold text and the like shouldn't matter in the sentence that lists them.
        let sentence = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if !text.contains(zip) {
            return Err("the page isn't about that ZIP code".into());
        }
        let mut stations: Vec<Station> = vec![];
        for c in STATION.captures_iter(&sentence) {
            let (Some(network), Ok(number)) = (network_of(&c[2]), c[3].parse()) else { continue };
            if number > 0 && stations.len() < MAX_FOUND && !stations.iter().any(|s| s.network == network) {
                stations.push(Station { call_sign: c[1].to_string(), network, number });
            }
        }
        if stations.is_empty() {
            return Err("it lists no stations for that ZIP code".into());
        }
        let market = MARKET.captures(&sentence).map_or(String::new(), |c| c[1].to_string());
        // Some markets are named for several cities, like "Tampa-St. Petersburg".
        let mut cities: Vec<String> = market.split(['-', '/', ',', '&']).map(norm).collect();
        cities.extend(CITY.captures_iter(&text).map(|c| norm(&c[1])));
        cities.retain(|c| c.len() > 2);
        cities.sort();
        cities.dedup();
        cities.truncate(MAX_FOUND);
        let place = CITY.captures(&text).map_or(String::new(), |c| c[0].split('·').next().unwrap_or("").trim().into());
        Ok(Self { zip: zip.into(), market, cities, stations, place: Some(place), checked: today })
    }
}

#[derive(Default)]
struct State {
    saved: Option<Locals>,
    failed: Option<(Instant, String)>,
}

pub struct Lookup {
    file: PathBuf,
    state: tokio::sync::Mutex<State>,
}

impl Lookup {
    pub fn load(cfg: &Config) -> Self {
        let file = PathBuf::from(&cfg.data_dir).join("locals.json");
        let saved = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok());
        Self { file, state: tokio::sync::Mutex::new(State { saved, failed: None }) }
    }

    /// The viewer's stations, and what went wrong if they couldn't be looked up.
    pub async fn get(&self, cfg: &Config) -> (Option<Locals>, Option<String>) {
        if cfg.local_zip.is_empty() {
            return (None, None);
        }
        let mut state = self.state.lock().await;
        state.saved = state.saved.take().filter(|s| s.zip == cfg.local_zip);
        let today = Utc::now().date_naive();
        if state.saved.as_ref().is_some_and(|s| s.place.is_some() && today - s.checked < Duration::days(RECHECK_DAYS)) {
            return (state.saved.clone(), None);
        }
        if state.failed.as_ref().is_none_or(|(at, _)| at.elapsed() > RETRY) {
            match fetch(cfg).await.and_then(|page| Locals::parse(&page, &cfg.local_zip, today)) {
                Ok(found) => {
                    log::info!("local stations: found {} for the {} market", found.stations.len(), found.market);
                    self.save(&found);
                    *state = State { saved: Some(found), failed: None };
                }
                Err(e) => {
                    log::error!("couldn't look up the local stations: {e}");
                    state.failed = Some((Instant::now(), e));
                }
            }
        }
        (state.saved.clone(), state.failed.as_ref().map(|(_, e)| e.clone()))
    }

    fn save(&self, found: &Locals) {
        let part = self.file.with_extension("part");
        let saved = serde_json::to_vec_pretty(found)
            .map_err(std::io::Error::other)
            .and_then(|b| std::fs::write(&part, b))
            .and_then(|()| std::fs::rename(&part, &self.file));
        if let Err(e) = saved {
            log::error!("couldn't save the local stations: {e}");
        }
    }
}

async fn fetch(cfg: &Config) -> Result<String, String> {
    let agent = concat!("channel-steer/", env!("CARGO_PKG_VERSION"), " (+https://github.com/avsamano/channel-steer)");
    let http = reqwest::Client::builder()
        .user_agent(agent)
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| root(&e))?;
    let mut res = http.get(format!("{}/{}", cfg.local_site, cfg.local_zip)).send().await.map_err(|e| root(&e))?;
    if !res.status().is_success() {
        return Err(format!("the site answered with error {}", res.status()));
    }
    let mut page = vec![];
    while let Some(piece) = res.chunk().await.map_err(|e| root(&e))? {
        page.extend_from_slice(&piece);
        if page.len() > MAX_PAGE {
            return Err("the page is too large".into());
        }
    }
    Ok(String::from_utf8_lossy(&page).into_owned())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Laid out like the real page, with a made-up market.
    pub const PAGE: &str = "<title>Local channels for ZIP 99999</title><script>var x = 'WAAA for ABC (channel 99)'</script>\
        <p>For ZIP code 99999, nearby station matches are <!-- -->WQAB-TV<!-- --> for <!-- -->ABC<!-- --> (channel <!-- -->7<!-- -->), \
        WQCB for CBS (channel 12), KQNB-LD for NBC (channel 4), WQCB for FOX (channel 12.2), WQCW-TV for <b>The CW</b> (channel 33) \
        and WQPB for PBS (channel 21). That&#x27;s the Springfield-St. Mary TV market.</p>\
        <div>ABC</div><div>WQAB-TV · channel 7</div><div>Maple Falls, IL · about 28 miles away</div>";

    pub fn springfield() -> Locals {
        Locals::parse(PAGE, "99999", NaiveDate::from_ymd_opt(2027, 1, 1).unwrap()).unwrap()
    }

    #[test]
    fn reads_the_page() {
        let l = springfield();
        assert_eq!(l.market, "Springfield-St. Mary");
        assert_eq!(l.cities, ["maple falls", "springfield", "st mary"]);
        let got: Vec<(&str, &str, u32)> =
            l.stations.iter().map(|s| (s.network.as_str(), s.call_sign.as_str(), s.number)).collect();
        let want = [
            ("abc", "WQAB", 7),
            ("cbs", "WQCB", 12),
            ("nbc", "KQNB", 4),
            ("fox", "WQCB", 12),
            ("cw", "WQCW", 33),
            ("pbs", "WQPB", 21),
        ];
        assert_eq!(got, want);
        let today = l.checked;
        assert!(
            Locals::parse("<h1>ZIP 99999 isn't in our list</h1>", "99999", today).unwrap_err().contains("no stations")
        );
        assert!(Locals::parse(PAGE, "88888", today).is_err());
    }

    #[test]
    fn knows_its_own_stations() {
        let l = springfield();
        let nbc = l.stations.iter().find(|s| s.network == "nbc").unwrap();
        for name in ["NBC (Springfield)", "US: NBC [St. Mary] 1080p", "KQNB", "NBC (KQNB)"] {
            assert!(l.is_own(name, nbc), "{name}");
        }
        for name in ["NBC (Chicago)", "NBC", "FOX (Springfield)", "Springfield Today", "NBC Sports (Springfield)"] {
            assert!(!l.is_own(name, nbc), "{name}");
        }
        assert_eq!(network_of("The CW [Springfield]").as_deref(), Some("cw"));
        assert_eq!(network_of("FOX Sports 1"), None);
    }

    #[test]
    fn tells_stations_from_networks_and_shows() {
        for name in [
            "NBC (Springfield)",
            "Cw 50[springfield]",
            "ABC 7 (WQAB) Springfield",
            "SPRINGFIELD, IL WQAB ABC 7 (A)",
            "CBS SPRINGFIELD (WQCB)",
            "FOX 33/40[springfield]",
            "FOX 29",
            "CW SPRINGFIELD",
            "7 News Springfield (WQAB)",
            "NBC LOS ANGELES",
            "NBC NEW YORK NEWS (PC) ᴿᴬᵂ",
            "CBSN Miami (D)",
            "BOSTON 25 NEWS",
            "Wqab Wheeling Wv 7",
            "CBS Wqab",
            "FOX wqab [springfield]",
            "Cw 20Greensboro/high Point",
        ] {
            assert!(is_station(name), "{name}");
        }
        for name in [
            "NBC",
            "PBS",
            "NBC (West)",
            "FOX Soccer Plus (West)",
            "FOX News 2",
            "FOX Sports 1",
            "NBC NEWS NOW (A)",
            "USA NETWORK (WEST)",
            "PBS Kids",
            "CBS Sports Network",
            "FOX College Football",
            "WNBA on ABC",
            "ABC News Live",
            "FS1",
            "The CW Network",
            "FOX Live Now",
            "My Cooking Show",
            "NBC Sports Boston",
            "NBC Sports Bay Area",
            "ABC Good Morning America",
            "FOX West",
            "NBC",
            "ALABAMA",
            "Boston Celtics",
            "Miami @ Utah",
        ] {
            assert!(!is_station(name), "{name}");
        }
        assert!(is_regional_news("SPECTRUM NEWS 1 - ALBANY") && !is_regional_news("News Nation"));
    }
}
