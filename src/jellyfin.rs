//! The parts of Jellyfin's API this uses: who's playing live TV and how it's going, what it's
//! recording, and its settings and logs.

use crate::config::Config;
use crate::dispatcharr::root;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Players say where they are about every ten seconds. After this long without that, one is
/// probably gone, though Jellyfin itself waits five minutes or more.
const QUIET_SECS: i64 = 60;

/// Someone playing a live channel, or a recording of one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Viewer {
    /// The app, like "Jellyfin Roku".
    pub device: String,
    pub channel: String,
    pub number: String,
    /// The player stopped answering, so it may have crashed or lost power.
    pub quiet: bool,
}

pub struct Jellyfin {
    url: String,
    key: String,
    http: reqwest::Client,
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// How one player is doing.
#[derive(Clone, Debug, PartialEq)]
pub struct Player {
    pub session: String,
    /// The account's ID. It's never saved.
    pub user: String,
    /// The app and its version.
    pub app: String,
    pub viewer: Viewer,
    pub method: String,
    /// Why Jellyfin has to convert it.
    pub why: Vec<String>,
    pub converts_video: bool,
    pub video: String,
    pub audio: String,
    pub height: Option<u32>,
    /// Frames Jellyfin converts each second.
    pub fps: Option<f32>,
    pub kbps: Option<u64>,
    pub hardware: String,
    pub paused: bool,
    /// Seconds into it, and when the player said so.
    pub position: f64,
    pub reported: i64,
}

fn player(session: &Value, now: DateTime<Utc>) -> Option<Player> {
    let viewer = viewer(session, now)?;
    let (play, made) = (&session["PlayState"], &session["TranscodingInfo"]);
    let method = text(&play["PlayMethod"]);
    let convert = made.is_object() && method != "DirectPlay";
    // A list in most versions, and one line in some.
    let why = match &made["TranscodeReasons"] {
        Value::Array(all) => all.iter().map(text).collect(),
        Value::String(all) => all.split(',').map(|s| s.trim().to_string()).collect(),
        _ => vec![],
    };
    let seen = session["LastPlaybackCheckIn"].as_str().and_then(|t| DateTime::parse_from_rfc3339(t).ok());
    let streams = session["NowPlayingItem"]["MediaStreams"].as_array();
    let codec = |kind: &str, key: &str| {
        let source = streams.and_then(|s| s.iter().find(|s| s["Type"] == kind));
        let from = source.map_or(String::new(), |s| text(&s["Codec"]));
        let to = text(&made[key]);
        if convert && !to.is_empty() && to != from { format!("{from} to {to}") } else { from }
    };
    Some(Player {
        session: text(&session["Id"]),
        user: text(&session["UserId"]),
        app: format!("{} {}", text(&session["Client"]), text(&session["ApplicationVersion"])).trim().to_string(),
        method,
        why: if convert { why.into_iter().filter(|w| !w.is_empty() && w != "0").collect() } else { vec![] },
        converts_video: convert && made["IsVideoDirect"] == false,
        video: codec("Video", "VideoCodec"),
        audio: codec("Audio", "AudioCodec"),
        height: made["Height"].as_u64().filter(|_| convert).map(|h| h as u32),
        fps: made["Framerate"].as_f64().filter(|_| convert).map(|f| f as f32),
        kbps: made["Bitrate"].as_u64().filter(|_| convert).map(|b| b / 1000),
        hardware: if convert { text(&made["HardwareAccelerationType"]) } else { String::new() },
        paused: play["IsPaused"].as_bool().unwrap_or(false),
        position: play["PositionTicks"].as_f64().unwrap_or(0.0) / 1e7,
        reported: seen.map_or(0, |t| t.timestamp()).max(0),
        viewer,
    })
}

/// None if it isn't live TV. A viewer with no channel means it is, but not which one.
fn viewer(session: &Value, now: DateTime<Utc>) -> Option<Viewer> {
    let item = session.get("NowPlayingItem").filter(|i| i.is_object())?;
    let play = &session["PlayState"];
    let kind = item["Type"].as_str().unwrap_or("");
    let program = matches!(kind, "Program" | "TvProgram" | "LiveTvProgram");
    let channel = if matches!(kind, "TvChannel" | "LiveTvChannel") {
        text(&item["Name"])
    } else if program {
        text(&item["ChannelName"])
    } else if play["LiveStreamId"].as_str().is_some_and(|id| !id.is_empty()) {
        String::new()
    } else {
        return None;
    };
    let seen = session["LastPlaybackCheckIn"].as_str().and_then(|t| DateTime::parse_from_rfc3339(t).ok());
    // Jellyfin uses the year 1 for never.
    let silent = seen.filter(|t| t.timestamp() > 0).map_or(0, |t| (now - t.with_timezone(&Utc)).num_seconds());
    Some(Viewer {
        device: text(&session["Client"]),
        number: if channel.is_empty() { String::new() } else { text(&item["ChannelNumber"]) },
        channel,
        quiet: silent >= QUIET_SECS && !play["IsPaused"].as_bool().unwrap_or(false),
    })
}

impl Jellyfin {
    pub fn new(cfg: &Arc<Config>) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(5))
            .build()
            .expect("HTTP client");
        Self { url: cfg.jellyfin_url.clone(), key: cfg.jellyfin_key.clone(), http }
    }

    /// The answer, and the time on Jellyfin's clock.
    async fn get(&self, path: &str) -> Result<(Value, DateTime<Utc>), String> {
        let began = Instant::now();
        let result = self.ask(path).await;
        crate::watch::timed("Jellyfin", path, began, result.as_ref().err().map(String::as_str));
        result
    }

    async fn ask(&self, path: &str) -> Result<(Value, DateTime<Utc>), String> {
        let ask = self.http.get(format!("{}{path}", self.url));
        let ask = ask.header("Authorization", format!("MediaBrowser Token=\"{}\"", self.key));
        let res = ask.send().await.map_err(|e| format!("Jellyfin didn't answer: {}", root(&e)))?;
        let date = res.headers().get("date").and_then(|d| d.to_str().ok());
        let now = date.and_then(|d| DateTime::parse_from_rfc2822(d).ok()).map_or_else(Utc::now, |d| d.to_utc());
        match res.status().as_u16() {
            200..=299 => {}
            401 | 403 => return Err("Jellyfin refused the key in JELLYFIN_API_KEY".into()),
            code => return Err(format!("Jellyfin answered {path} with error {code}")),
        }
        Ok((res.json().await.map_err(|e| format!("unexpected answer from Jellyfin: {}", root(&e)))?, now))
    }

    /// Starts Jellyfin's Refresh Guide task. False if it was already running.
    pub async fn refresh_guide(&self) -> Result<bool, String> {
        let (tasks, _) = self.get("/ScheduledTasks").await?;
        let tasks = tasks.as_array().ok_or("Jellyfin's task list isn't a list")?;
        let task = tasks.iter().find(|t| t["Key"] == "RefreshGuide").ok_or("Jellyfin has no Refresh Guide task")?;
        if task["State"].as_str().is_some_and(|s| s != "Idle") {
            return Ok(false);
        }
        let id = task["Id"].as_str().ok_or("Jellyfin's Refresh Guide task has no ID")?;
        let ask = self.http.post(format!("{}/ScheduledTasks/Running/{id}", self.url));
        let ask = ask.header("Authorization", format!("MediaBrowser Token=\"{}\"", self.key));
        let res = ask.send().await.map_err(|e| format!("Jellyfin didn't answer: {}", root(&e)))?;
        if res.status().is_success() {
            Ok(true)
        } else {
            Err(format!("Jellyfin wouldn't refresh its guide: error {}", res.status().as_u16()))
        }
    }

    /// Everyone watching live TV, and how it's going. Nobody if Jellyfin isn't set up here.
    pub async fn players(&self) -> Result<Vec<Player>, String> {
        if self.url.is_empty() {
            return Ok(vec![]);
        }
        let (sessions, now) = self.get("/Sessions").await?;
        let sessions = sessions.as_array().ok_or("Jellyfin's session list isn't a list")?;
        Ok(sessions.iter().filter_map(|s| player(s, now)).collect())
    }

    /// Its version and the settings that change how live TV plays, and how far its clock is from
    /// this one, in seconds. Tuner and guide addresses are only for checking, not for showing.
    pub async fn about(&self) -> Result<(Value, i64), String> {
        let (info, now) = self.get("/System/Info").await?;
        let away = (now - Utc::now()).num_seconds();
        let encoding = self.get("/System/Configuration/encoding").await.map(|v| v.0).unwrap_or_default();
        let live = self.get("/System/Configuration/livetv").await.map(|v| v.0).unwrap_or_default();
        let only = |from: &Value, keys: &[&str]| -> Value {
            keys.iter().filter(|k| !from[**k].is_null()).map(|k| (k.to_string(), from[*k].clone())).collect()
        };
        let each = |list: &str, keys: &[&str]| -> Vec<Value> {
            live[list].as_array().into_iter().flatten().map(|t| only(t, keys)).collect()
        };
        let converting = [
            "HardwareAccelerationType",
            "EnableHardwareEncoding",
            "EncodingThreadCount",
            "EnableThrottling",
            "ThrottleDelaySeconds",
            "EnableSegmentDeletion",
            "AllowHevcEncoding",
            "EncoderPreset",
            "DeinterlaceMethod",
            "HardwareDecodingCodecs",
            "MaxMuxingQueueSize",
        ];
        let tuners = [
            "Url",
            "Type",
            "TunerCount",
            "AllowHWTranscoding",
            "AllowFmp4TranscodingContainer",
            "AllowStreamSharing",
            "FallbackMaxStreamingBitrate",
            "EnableStreamLooping",
            "IgnoreDts",
            "ReadAtNativeFramerate",
        ];
        let about = json!({
            "version": info["Version"],
            "encoding": only(&encoding, &converting),
            "tuners": each("TunerHosts", &tuners),
            "guides": each("ListingProviders", &["Path", "Type", "EnableAllTuners"]),
        });
        Ok((about, away))
    }

    /// The names of everyone with an account, so they can be left out of an export.
    pub async fn people(&self) -> Result<Vec<String>, String> {
        let (users, _) = self.get("/Users").await?;
        Ok(users.as_array().into_iter().flatten().map(|u| text(&u["Name"])).filter(|n| !n.is_empty()).collect())
    }

    /// Its log files: the name, when it last changed, and the size.
    pub async fn logs(&self) -> Result<Vec<(String, DateTime<Utc>, u64)>, String> {
        let (logs, _) = self.get("/System/Logs").await?;
        let one = |l: &Value| {
            let at = DateTime::parse_from_rfc3339(l["DateModified"].as_str()?).ok()?.to_utc();
            Some((l["Name"].as_str()?.to_string(), at, l["Size"].as_u64()?))
        };
        Ok(logs.as_array().into_iter().flatten().filter_map(one).collect())
    }

    /// Reads one a line at a time, since they can be huge. Stops if `each` says to.
    pub async fn read_log(&self, name: &str, mut each: impl FnMut(&str) -> bool) -> Result<(), String> {
        const LONGEST: usize = 64 * 1024;
        let ask = self.http.get(format!("{}/System/Logs/Log", self.url)).query(&[("name", name)]);
        let ask = ask.header("Authorization", format!("MediaBrowser Token=\"{}\"", self.key));
        let ask = ask.timeout(Duration::from_secs(60));
        let mut res = ask.send().await.map_err(|e| format!("Jellyfin didn't answer: {}", root(&e)))?;
        if !res.status().is_success() {
            return Err(format!("Jellyfin wouldn't give its log: error {}", res.status().as_u16()));
        }
        let mut held: Vec<u8> = vec![];
        let mut skipping = false;
        while let Some(piece) = res.chunk().await.map_err(|e| root(&e))? {
            // Progress is written with returns in place of new lines.
            for part in piece.split_inclusive(|b| matches!(b, b'\n' | b'\r')) {
                let ended = matches!(part.last(), Some(b'\n' | b'\r'));
                if !skipping {
                    held.extend_from_slice(part);
                }
                if (ended || held.len() > LONGEST) && !skipping {
                    skipping = !ended;
                    if !each(String::from_utf8_lossy(&held).trim_end()) {
                        return Ok(());
                    }
                    held.clear();
                } else if ended {
                    skipping = false;
                }
            }
        }
        if !held.is_empty() {
            each(&String::from_utf8_lossy(&held));
        }
        Ok(())
    }

    /// Everything Jellyfin needs a live channel for right now.
    pub async fn watching(&self) -> Result<Vec<Viewer>, String> {
        let (sessions, timers) = tokio::join!(self.get("/Sessions"), self.get("/LiveTv/Timers?isActive=true"));
        let ((sessions, now), (timers, _)) = (sessions?, timers?);
        let sessions = sessions.as_array().ok_or("Jellyfin's session list isn't a list")?;
        let mut out: Vec<Viewer> = sessions.iter().filter_map(|s| viewer(s, now)).collect();
        for timer in timers["Items"].as_array().ok_or("Jellyfin's recording list isn't a list")? {
            if timer["Status"] == "InProgress" {
                out.push(Viewer {
                    device: "Recording".into(),
                    channel: text(&timer["ChannelName"]),
                    ..Default::default()
                });
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn who_is_watching() {
        let now = "2027-01-05T01:00:00Z".parse().unwrap();
        let session = |kind: &str, seen: &str, paused: bool| {
            json!({"Client": "Jellyfin Roku", "LastPlaybackCheckIn": seen, "PlayState": {"IsPaused": paused},
                "NowPlayingItem": {"Type": kind, "Name": "Harbor TV", "ChannelNumber": "7"}})
        };
        let on = viewer(&session("TvChannel", "2027-01-05T00:59:50.1234567Z", false), now).unwrap();
        assert_eq!((on.channel.as_str(), on.number.as_str(), on.quiet), ("Harbor TV", "7", false));
        assert!(viewer(&session("LiveTvChannel", "2027-01-05T00:58:00Z", false), now).unwrap().quiet);
        assert!(!viewer(&session("TvChannel", "2027-01-05T00:58:00Z", true), now).unwrap().quiet);
        assert!(!viewer(&session("TvChannel", "0001-01-01T00:00:00Z", false), now).unwrap().quiet);
        assert_eq!(viewer(&session("Movie", "2027-01-05T00:59:50Z", false), now), None);
        assert_eq!(viewer(&json!({"Client": "Web"}), now), None);
        // It's live TV, but there's no telling which channel.
        let odd = json!({"NowPlayingItem": {"Type": "Video"}, "PlayState": {"LiveStreamId": "abc"}});
        assert_eq!(viewer(&odd, now).unwrap().channel, "");
    }
}
