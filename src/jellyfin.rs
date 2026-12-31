//! The parts of Jellyfin's API this uses: who's playing live TV, and what it's recording.

use crate::config::Config;
use crate::dispatcharr::root;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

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
