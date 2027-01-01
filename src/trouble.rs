//! Sorts what was recorded into problems, by where they most likely come from, and looks for
//! settings that don't go together.

use crate::config::{Close, Config};
use crate::teams;
use crate::watch::{self, Cause, Timings, Viewing};
use crate::web::App;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

/// How many days to look back.
pub const DAYS: i64 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum From {
    Setup,
    Provider,
    Server,
    Apps,
    Connections,
    Unknown,
}

pub const PLACES: &[(From, &str, &str)] = &[
    (From::Setup, "Settings", "Things that are set up in a way that can cause trouble."),
    (From::Provider, "Your Provider", "Video that stopped or came too slowly, before it got to Jellyfin."),
    (From::Server, "Your Server", "Jellyfin couldn't keep up, though the video arrived fine."),
    (
        From::Apps,
        "The Apps People Watch On",
        "What an app can't play by itself, and playback that fell behind for no reason seen here. That's often Wi-Fi.",
    ),
    (From::Connections, "Jellyfin and Dispatcharr", "Slow answers and errors."),
    (From::Unknown, "Not Sure", "Something went wrong, and nothing recorded says why."),
];

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Finding {
    pub from: From,
    /// Worth fixing. The rest is only good to know.
    pub bad: bool,
    pub what: String,
    pub more: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub login: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub times: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
}

fn finding(from: From, bad: bool, what: impl Into<String>, more: impl Into<String>) -> Finding {
    let (what, more) = (what.into(), more.into());
    Finding { from, bad, what, more, login: String::new(), id: String::new(), times: 0, last: None }
}

fn times(n: usize) -> String {
    if n == 1 { "once".into() } else { format!("{n} times") }
}

/// Why Jellyfin converts something, in plain words.
fn reason(why: &str) -> String {
    match why {
        "ContainerNotSupported" => "can't play this kind of stream directly".into(),
        "VideoCodecNotSupported" => "can't play the video format".into(),
        "AudioCodecNotSupported" => "can't play the sound format".into(),
        "AudioChannelsNotSupported" => "can't play that many sound channels".into(),
        "VideoResolutionNotSupported" => "can't show that resolution".into(),
        "VideoFramerateNotSupported" => "can't show that many frames a second".into(),
        "VideoLevelNotSupported" | "VideoProfileNotSupported" => "can't play that version of the video format".into(),
        "InterlacedVideoNotSupported" => "can't show interlaced video".into(),
        "ContainerBitrateExceedsLimit" | "VideoBitrateNotSupported" => {
            "has a quality limit that's lower than the channel".into()
        }
        "DirectPlayError" => "tried to play it directly and failed".into(),
        other => format!("needs it converted ({other})"),
    }
}

/// A channel's name, how often each thing happened, how often in all, and when it last did.
type Lost<'a> = (String, BTreeMap<&'a str, usize>, usize, &'a str);

/// What a few days of recordings say.
fn from_records(viewings: &[Viewing], events: &[Value], timings: &Timings) -> Vec<Finding> {
    let mut out = vec![];
    // Channels that lost video while someone was watching.
    let mut lost: BTreeMap<&str, Lost> = BTreeMap::new();
    for e in events.iter().filter(|e| e["watched"] == true) {
        let (kind, id) = (e["kind"].as_str().unwrap_or(""), e["id"].as_str().unwrap_or(""));
        if watch::is_trouble(kind) {
            let row = lost.entry(id).or_default();
            row.0 = e["channel"].as_str().unwrap_or(id).into();
            *row.1.entry(kind).or_default() += 1;
            row.2 += 1;
            row.3 = row.3.max(e["time"].as_str().unwrap_or(""));
        }
    }
    for (id, (name, kinds, n, last)) in lost {
        let how: Vec<String> = kinds.iter().map(|(k, n)| format!("{} {}", watch::in_words(k), times(*n))).collect();
        let about = format!("It {}.", how.join(", "));
        out.push(Finding {
            id: id.into(),
            times: n,
            last: Some(last.into()),
            ..finding(From::Provider, n >= 2, format!("{name} lost its video while someone watched"), about)
        });
    }
    let by = |cause: Cause| viewings.iter().filter(move |v| v.cause() == Some(cause));
    // One login that does much worse than the rest.
    let mut logins: HashMap<&str, (usize, usize)> = HashMap::new();
    for v in viewings.iter().filter(|v| !v.login.is_empty()) {
        let row = logins.entry(&v.login).or_default();
        row.0 += 1;
        row.1 += usize::from(v.cause() == Some(Cause::Provider));
    }
    let (all, bad) = logins.values().fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    for (login, (n, failed)) in &logins {
        let (rest, rest_bad) = (all - n, bad - failed);
        if *failed >= 3 && rest >= 3 && failed * rest > 2 * rest_bad * n {
            let about = format!("{failed} of {n} viewings on it had trouble, and {rest_bad} of {rest} on the others.");
            out.push(Finding {
                login: login.to_string(),
                times: *failed,
                ..finding(From::Provider, true, "One provider login does worse than the others", about)
            });
        }
    }
    let mut slow: HashMap<&str, Vec<&Viewing>> = HashMap::new();
    by(Cause::Provider).filter(|v| v.slow >= 2).for_each(|v| slow.entry(&v.opened).or_default().push(v));
    for (name, all) in slow {
        let least = all.iter().filter_map(|v| v.slowest).fold(1.0, f32::min);
        out.push(Finding {
            id: all[0].id.clone(),
            times: all.len(),
            last: all.last().map(|v| v.time.clone()),
            ..finding(
                From::Provider,
                true,
                format!("{name} came in slower than it plays"),
                format!("At its worst, {:.0}% of the speed it needs.", least * 100.0),
            )
        });
    }
    let behind: Vec<&Viewing> = by(Cause::Server).collect();
    if !behind.is_empty() {
        let cpu = behind.iter().filter_map(|v| v.most_cpu).fold(0.0, f32::max);
        out.push(Finding {
            times: behind.len(),
            last: behind.last().map(|v| v.time.clone()),
            ..finding(
                From::Server,
                true,
                "Jellyfin converted video slower than it plays",
                if cpu >= 85.0 {
                    format!("The processor got as busy as {cpu:.0}%. Turning on hardware conversion in Jellyfin, under Playback, may help.")
                } else {
                    format!("The processor was only {cpu:.0}% busy at most, so look at Jellyfin's hardware conversion settings, under Playback.")
                },
            )
        });
    }
    // What each app needs converted.
    let mut apps: BTreeMap<(&str, &str), (usize, usize, &str)> = BTreeMap::new();
    for v in viewings {
        for why in &v.why {
            let row = apps.entry((&v.app, why)).or_default();
            row.0 += 1;
            row.1 += usize::from(v.converts_video);
            row.2 = row.2.max(&v.time);
        }
    }
    for ((app, why), (n, video, last)) in apps {
        let about = if video > 0 {
            format!("The video had to be converted {}, which is hard work for the server.", times(video))
        } else {
            "Only the sound or the wrapping is converted, which is easy.".into()
        };
        out.push(Finding {
            times: n,
            last: Some(last.into()),
            ..finding(From::Apps, video >= 3, format!("{app} {}", reason(why)), about)
        });
    }
    let mut stalls: BTreeMap<(&str, &str), (usize, u64, &str)> = BTreeMap::new();
    for v in by(Cause::Player) {
        let row = stalls.entry((&v.app, &v.who)).or_default();
        *row = (row.0 + 1, row.1 + v.stalled, row.2.max(&v.time));
    }
    for ((app, who), (n, secs, last)) in stalls {
        out.push(Finding {
            times: n,
            last: Some(last.into()),
            ..finding(
                From::Apps,
                true,
                format!("{app} fell behind for {who}"),
                format!("{secs} seconds in all, while the provider and the server looked fine."),
            )
        });
    }
    // Channels people left right away, with nothing else to explain it.
    let mut left: BTreeMap<&str, (usize, &Viewing)> = BTreeMap::new();
    for v in viewings.iter().filter(|v| v.seconds < 60 && v.cause().is_none() && v.end != watch::RESTARTED) {
        let row = left.entry(&v.opened).or_insert((0, v));
        *row = (row.0 + 1, v);
    }
    for (name, (n, v)) in left.into_iter().filter(|(name, (n, _))| *n >= 3 && !name.is_empty()) {
        out.push(Finding {
            id: v.id.clone(),
            times: n,
            last: Some(v.time.clone()),
            ..finding(
                From::Unknown,
                false,
                format!("{name} was left within a minute"),
                "It could be a bad picture, or just someone looking around.",
            )
        });
    }
    let waits: Vec<&Viewing> = viewings.iter().filter(|v| v.wait.is_some_and(|w| w >= 12.0)).collect();
    let mut slow_start: BTreeMap<&str, Vec<&Viewing>> = BTreeMap::new();
    waits.iter().for_each(|v| slow_start.entry(&v.opened).or_default().push(v));
    for (name, all) in slow_start {
        let worst = all.iter().filter_map(|v| v.wait).fold(0.0, f32::max);
        out.push(Finding {
            id: all[0].id.clone(),
            times: all.len(),
            last: all.last().map(|v| v.time.clone()),
            ..finding(
                From::Provider,
                all.len() >= 2,
                format!("{name} was slow to start"),
                format!("It took up to {worst:.0} seconds."),
            )
        });
    }
    for (what, t) in timings {
        // The guide takes as long as it takes.
        let usual = t.total_ms / t.count.max(1);
        if t.errors >= 3 {
            let why = t.last_error.clone().unwrap_or_default();
            out.push(Finding {
                times: t.errors as usize,
                ..finding(
                    From::Connections,
                    true,
                    format!("{what} failed"),
                    format!("{} of {} tries. The last said: {why}", t.errors, t.count),
                )
            });
        } else if t.count >= 5 && usual >= 2000 && !what.contains("epg") {
            out.push(Finding {
                times: t.count as usize,
                ..finding(
                    From::Connections,
                    false,
                    format!("{what} is slow"),
                    format!(
                        "It usually takes {:.1} seconds, and took up to {:.1}.",
                        usual as f32 / 1000.0,
                        t.worst_ms as f32 / 1000.0
                    ),
                )
            });
        }
    }
    out.sort_by_key(|f| (!f.bad, std::cmp::Reverse(f.times)));
    out
}

fn recent(time: &str) -> bool {
    let since = Utc::now() - chrono::Duration::days(DAYS);
    DateTime::parse_from_rfc3339(time).is_ok_and(|t| t.to_utc() > since)
}

/// Answer times from the last few days.
pub fn timings(dir: &str) -> Timings {
    let mut all = watch::timings();
    for row in watch::lines::<Value>(dir, watch::TIMINGS) {
        if row["time"].as_str().is_some_and(recent) {
            for (what, t) in serde_json::from_value::<Timings>(row["asked"].clone()).unwrap_or_default() {
                all.entry(what).or_default().add(&t);
            }
        }
    }
    all
}

pub fn findings(app: &App) -> Vec<Finding> {
    let dir = &app.cfg.data_dir;
    let mut viewings: Vec<Viewing> = watch::lines(dir, watch::VIEWINGS);
    viewings.retain(|v| recent(&v.time));
    let mut events: Vec<Value> = watch::lines(dir, watch::EVENTS);
    events.retain(|e| e["time"].as_str().is_some_and(recent));
    let mut out = from_records(&viewings, &events, &timings(dir));
    // Picks that never got as far as a viewing.
    let mut never: BTreeMap<String, (usize, String, String)> = BTreeMap::new();
    for r in app.cleaner.rows().into_iter().filter(|r| recent(&r.time)) {
        if matches!(r.note.as_str(), "No video arrived" | "Never opened") {
            let row = never.entry(r.channel).or_insert((0, r.time, r.id));
            row.0 += 1;
        }
    }
    for (name, (n, last, id)) in never {
        let what = format!("{name} opened without any video");
        out.push(Finding {
            id,
            times: n,
            last: Some(last),
            ..finding(From::Provider, true, what, "Someone picked it, and nothing arrived.")
        });
    }
    out
}

/// The host and port in an address.
fn host(url: &str) -> Option<String> {
    let url = reqwest::Url::parse(url).ok()?;
    Some(format!("{}:{}", url.host_str()?.to_lowercase(), url.port_or_known_default()?))
}

/// Settings that are wrong by themselves, or that don't go together.
fn conflicts(cfg: &Config) -> Vec<Finding> {
    let mut out = vec![];
    let mut say = |bad: bool, what: &str, more: &str| out.push(finding(From::Setup, bad, what, more));
    if !cfg.check_channels {
        let needs = [(cfg.hide_dead, "Hide dead channels"), (cfg.combine_copies, "Combine copies")];
        for (_, name) in needs.iter().filter(|(on, _)| *on) {
            say(
                true,
                &format!("{name} is on, but Check channels is off"),
                "It can't learn anything new without the checks.",
            );
        }
    }
    if cfg.event_channels == 0 && cfg.uhd_event_channels == 0 && !cfg.favorite_teams.is_empty() {
        say(false, "There are favorite teams, but no event channels", "Favorite teams only matter for event channels.");
    }
    for team in cfg.favorite_teams.iter().filter(|t| !teams::is_known(t)) {
        say(true, &format!("No team is called \"{team}\""), "Check the spelling in Favorite teams.");
    }
    if cfg.close_abandoned == Close::Off {
        say(
            false,
            "Abandoned streams are off",
            "Jellyfin can leave a stream open with nobody watching, which uses up a provider stream.",
        );
    }
    if !cfg.record_playback {
        say(false, "Record how streams play is off", "Without it, only the settings can be checked here.");
    }
    if std::env::var("TZ").is_ok_and(|tz| tz == "Etc/UTC") {
        say(
            false,
            "The container's time zone is UTC",
            "Set TZ to yours, like America/Chicago, so times in the guide and the log match your clock.",
        );
    }
    out
}

/// What Jellyfin's own settings say.
fn in_jellyfin(cfg: &Config, about: &Value, away: i64) -> Vec<Finding> {
    let mut out = vec![];
    let direct: Vec<String> = [&cfg.public, &cfg.internal].into_iter().filter_map(|u| host(u)).collect();
    let goes_around = |url: &Value| url.as_str().and_then(host).is_some_and(|h| direct.contains(&h));
    let none = vec![];
    let tuners = about["tuners"].as_array().unwrap_or(&none);
    for t in tuners {
        if goes_around(&t["Url"]) {
            out.push(finding(
                From::Setup,
                true,
                "A tuner in Jellyfin goes straight to Dispatcharr",
                "Channels from it skip channel-steer. Use channel-steer's address for the tuner.",
            ));
        }
        if t["AllowStreamSharing"] == false {
            out.push(finding(
                From::Setup,
                false,
                "Stream sharing is off for a tuner in Jellyfin",
                "Everyone who picks the same channel opens another connection to Dispatcharr.",
            ));
        }
        if let (Some(n), Some(most)) = (t["TunerCount"].as_i64(), cfg.provider_streams)
            && n > 0
            && n < most
        {
            out.push(finding(
                From::Setup,
                true,
                format!("Jellyfin only allows {n} streams at once"),
                format!("You have {most} provider streams. Set the tuner's limit in Jellyfin to 0 or {most}."),
            ));
        }
    }
    for g in about["guides"].as_array().unwrap_or(&none) {
        if goes_around(&g["Path"]) {
            out.push(finding(From::Setup, true, "A guide in Jellyfin comes straight from Dispatcharr", "It doesn't have event channels or anything else that channel-steer adds. Use channel-steer's address for the guide."));
        }
    }
    if about["encoding"]["HardwareAccelerationType"].as_str().is_some_and(|h| h.eq_ignore_ascii_case("none")) {
        out.push(finding(From::Setup, false, "Jellyfin converts video without hardware help", "If your server has a graphics chip, turn it on in Jellyfin, under Playback. It matters when an app can't play a channel directly."));
    }
    if away.abs() > 60 {
        out.push(finding(
            From::Setup,
            true,
            "Jellyfin's clock is off",
            format!("It's {} seconds away from this one, so programs can start at the wrong time.", away.abs()),
        ));
    }
    out
}

/// Checks the settings here, and in Jellyfin and Dispatcharr.
pub async fn setup(app: &App) -> Vec<Finding> {
    let cfg = &app.cfg;
    let mut out = conflicts(cfg);
    let mut say = |bad: bool, what: String, more: String| out.push(finding(From::Setup, bad, what, more));
    let (streams, allowed, groups, disk) =
        tokio::join!(app.api.feeds(), app.api.allowed(), app.api.groups(), watch::disk_free(&cfg.data_dir));
    if let Err(e) = streams {
        say(true, "Dispatcharr has a problem".into(), format!("{e}."));
    }
    if let (Ok(Some(allowed)), Some(set)) = (allowed, cfg.provider_streams)
        && set > allowed
    {
        say(true, format!("Provider streams is {set}, but your logins allow {allowed}"), "The checks could use a stream that someone needs. Lower it in Settings, or raise the limits in Dispatcharr if they're wrong.".into());
    }
    if let Ok(groups) = groups {
        let named = |g: &String| groups.values().any(|n| crate::listing::norm(n) == *g);
        for g in cfg.preferred_groups.iter().filter(|g| !groups.is_empty() && !named(g)) {
            say(true, format!("No channel group is called \"{g}\""), "Choose it again in Preferred groups.".into());
        }
    }
    if let Some(mb) = disk.filter(|mb| *mb < 1000) {
        say(
            true,
            format!("Only {mb} MB is free where settings are kept"),
            "Nothing can be saved once it's full.".into(),
        );
    }
    if !cfg.jellyfin_url.is_empty() {
        match app.recorder.jellyfin.about().await {
            Ok((about, away)) => out.extend(in_jellyfin(cfg, &about, away)),
            Err(e) => out.push(finding(From::Setup, true, "Jellyfin has a problem", format!("{e}."))),
        }
    }
    out.sort_by_key(|f| !f.bad);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn v(app: &str, change: impl FnOnce(&mut Viewing)) -> Viewing {
        let mut v = Viewing {
            app: app.into(),
            who: "Viewer 1".into(),
            opened: "Harbor TV".into(),
            login: "A".into(),
            time: "2027-01-03T18:00:00Z".into(),
            seconds: 900,
            ..Default::default()
        };
        change(&mut v);
        v
    }

    fn has<'a>(all: &'a [Finding], from: From, text: &str) -> &'a Finding {
        all.iter()
            .find(|f| f.from == from && f.what.contains(text))
            .unwrap_or_else(|| panic!("{text} isn't in {all:#?}"))
    }

    #[test]
    fn problems_go_where_they_come_from() {
        let viewings = [
            v("Roku 3", |v| {
                v.why = vec!["AudioCodecNotSupported".into()];
                v.wait = Some(21.0);
            }),
            v("Fire TV", |v| v.stalled = 40),
            v("Web", |v| {
                v.behind = 4;
                v.stalled = 60;
                v.most_cpu = Some(97.0);
            }),
            v("Web", |v| (v.slow, v.slowest) = (5, Some(0.6))),
        ];
        let event = |kind: &str, watched: bool| json!({"kind": kind, "id": "x", "channel": "Lake TV", "watched": watched, "time": "2027-01-03T18:00:00Z"});
        let events =
            [event("channel_reconnect", true), event("channel_buffering", true), event("channel_error", false)];
        let timing =
            |count, errors, total_ms| watch::Timing { count, errors, total_ms, worst_ms: 9000, last_error: None };
        let timings = Timings::from([
            ("Jellyfin /Sessions".to_string(), timing(10, 0, 30_000)),
            ("Dispatcharr /proxy/ts/status".to_string(), timing(100, 8, 1000)),
            ("Dispatcharr /hdhr/lineup.json".to_string(), timing(100, 0, 1000)),
        ]);
        let all = from_records(&viewings, &events, &timings);
        // The checks' own trouble isn't anyone's.
        assert_eq!(has(&all, From::Provider, "Lake TV lost").times, 2);
        assert!(has(&all, From::Provider, "slower than it plays").more.contains("60%"));
        assert!(has(&all, From::Provider, "slow to start").more.contains("21 seconds"));
        assert!(has(&all, From::Server, "converted video slower").more.contains("97%"));
        assert!(!has(&all, From::Apps, "Roku 3 can't play the sound").bad);
        assert!(has(&all, From::Apps, "Fire TV fell behind").bad);
        assert!(!has(&all, From::Connections, "/Sessions is slow").bad);
        assert!(has(&all, From::Connections, "status failed").bad);
        assert!(!all.iter().any(|f| f.what.contains("lineup")));
        assert!(from_records(&[v("Web", |_| {})], &[], &Timings::new()).is_empty());
    }

    #[test]
    fn a_bad_login_stands_out() {
        let on = |login: &str, bad: bool| {
            v("Web", |v| {
                v.login = login.into();
                v.slow = if bad { 3 } else { 0 };
            })
        };
        let mut all = vec![on("A", true), on("A", true), on("A", true), on("A", false)];
        all.extend((0..6).map(|i| on("B", i == 0)));
        let found = from_records(&all, &[], &Timings::new());
        assert_eq!(has(&found, From::Provider, "One provider login").login, "A");
        // When all of them have trouble, it isn't the login.
        let even: Vec<Viewing> = (0..8).map(|i| on(if i % 2 == 0 { "A" } else { "B" }, true)).collect();
        assert!(!from_records(&even, &[], &Timings::new()).iter().any(|f| f.what.contains("login")));
    }

    #[test]
    fn settings_that_do_not_go_together() {
        let cfg = |vars: &[(&str, &str)]| {
            let vars: HashMap<String, String> = vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            Config::from_lookup(|n| {
                let base = match n {
                    "DISPATCHARR_URL" => Some("http://my-server:9191".to_string()),
                    "DISPATCHARR_API_KEY" => Some("k".into()),
                    _ => None,
                };
                vars.get(n).cloned().or(base)
            })
            .unwrap()
        };
        let all =
            conflicts(&cfg(&[("HIDE_DEAD", "true"), ("EVENT_CHANNELS", "2"), ("FAVORITE_TEAMS", "Bears, Beers")]));
        has(&all, From::Setup, "Hide dead channels is on");
        assert!(has(&all, From::Setup, "beers").bad && !all.iter().any(|f| f.what.contains("bears")));
        let about = json!({
            "tuners": [{"Url": "http://MY-SERVER:9191/hdhr", "TunerCount": 2, "AllowStreamSharing": true}],
            "guides": [{"Path": "http://my-server:9292/output/epg"}],
            "encoding": {"HardwareAccelerationType": "none"},
        });
        let all = in_jellyfin(&cfg(&[("PROVIDER_STREAMS", "4")]), &about, -90);
        has(&all, From::Setup, "straight to Dispatcharr");
        has(&all, From::Setup, "only allows 2 streams");
        has(&all, From::Setup, "clock is off");
        assert!(!all.iter().any(|f| f.what.contains("A guide")));
    }
}
