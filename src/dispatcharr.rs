//! The parts of Dispatcharr's API this uses.

use crate::config::Config;
use crate::listing::Listing;
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::task::JoinSet;

pub type Error = String;

/// Marks this service's own connections, so they don't count as viewers.
pub const USER_AGENT: &str = "channel-steer";
const JOINABLE: &[&str] = &["active", "waiting_for_clients", "connecting", "initializing", "buffering"];

/// The channel in a stream link's path, or None if it's some other path.
pub fn stream_channel(path: &str) -> Option<String> {
    let id = path.strip_prefix("/proxy/ts/stream/")?.trim_end_matches('/');
    is_channel(id).then(|| id.to_lowercase())
}

/// Channels use UUIDs. Stream previews use a hash instead.
fn is_channel(id: &str) -> bool {
    id.len() == 36
        && id.char_indices().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { c == '-' } else { c.is_ascii_hexdigit() })
}

fn path_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let path = rest.find('/').map_or("", |i| &rest[i..]);
    path.split('?').next().unwrap_or("")
}

#[derive(Default)]
struct Lineup {
    names: Arc<Vec<(String, String)>>,
    loaded: Option<Instant>,
}

/// What's playing right now.
#[derive(Debug, Default)]
pub struct Playing {
    /// Channels people can join, with their viewer counts.
    pub channels: HashMap<String, i64>,
    /// Channels holding a provider connection, including our own checks.
    pub open: Vec<String>,
}

/// One open stream.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stream {
    pub id: String,
    pub name: String,
    pub login_id: i64,
    /// The provider login it's using.
    pub login: String,
    pub has_video: bool,
    /// Jellyfin's connections to it.
    pub clients: Vec<String>,
    /// Something other than Jellyfin is using it.
    pub others: bool,
    /// Dispatcharr doesn't list any connections to it yet.
    pub unlisted: bool,
}

/// How well an open channel's video is arriving.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Feed {
    pub id: String,
    pub name: String,
    pub login_id: i64,
    pub state: String,
    /// Connections that aren't from here.
    pub viewers: i64,
    /// Seconds of video received each second.
    pub speed: Option<f32>,
    /// Seconds of video saved up.
    pub cushion: Option<f32>,
    pub kbps: Option<f32>,
    pub size: Option<String>,
    pub fps: Option<f32>,
    /// Seconds since it opened.
    pub up: f32,
}

#[derive(Default)]
pub struct GuideSources {
    pub sources: Vec<Value>,
    /// Each channel's entry, with its source, ID, and name there. Channels without a guide aren't in it.
    pub channels: HashMap<String, Value>,
}

pub struct Dispatcharr {
    cfg: Arc<Config>,
    http: reqwest::Client,
    lineup: Mutex<Lineup>,
    details: Mutex<HashMap<i64, Value>>,
    logins: Mutex<HashMap<i64, String>>,
    /// Each channel's group, from the last time they were read.
    known_groups: Mutex<Arc<HashMap<String, String>>>,
}

const NOT_FOUND: &str = "404";

/// One lineup entry's number, ID, and name.
pub fn row(entry: &Value) -> Option<(String, String, String)> {
    let number = &entry["GuideNumber"];
    let number = number.as_str().map_or_else(|| number.to_string(), str::to_string);
    let id = stream_channel(path_of(entry["URL"].as_str()?))?;
    Some((number, id, entry["GuideName"].as_str().unwrap_or("").to_string()))
}

impl Dispatcharr {
    pub fn new(cfg: Arc<Config>) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(90))
            .build()
            .expect("HTTP client");
        Self {
            cfg,
            http,
            lineup: Mutex::default(),
            details: Mutex::default(),
            logins: Mutex::default(),
            known_groups: Mutex::default(),
        }
    }

    async fn call(&self, path: &str, body: Option<Value>) -> Result<Value, Error> {
        let began = Instant::now();
        let result = self.ask(path, body).await;
        crate::watch::timed("Dispatcharr", path, began, result.as_ref().err().map(String::as_str));
        result
    }

    async fn ask(&self, path: &str, body: Option<Value>) -> Result<Value, Error> {
        let url = format!("{}{path}", self.cfg.internal);
        let mut req = match &body {
            Some(b) => self.http.post(&url).json(b),
            None => self.http.get(&url),
        };
        if (path.starts_with("/api/") || path.starts_with("/proxy/")) && !self.cfg.api_key.is_empty() {
            req = req.header("X-API-Key", &self.cfg.api_key);
        }
        let res = req.send().await.map_err(|e| format!("Dispatcharr didn't answer {path}: {}", root(&e)))?;
        match res.status().as_u16() {
            200..=299 => res.json().await.map_err(|e| format!("unexpected answer from {path}: {}", root(&e))),
            code @ (401 | 403) => {
                Err(format!("Dispatcharr refused {path} ({code}). DISPATCHARR_API_KEY must be an admin user's key"))
            }
            404 => Err(format!("Dispatcharr answered {path} with error {NOT_FOUND}")),
            code => Err(format!("Dispatcharr answered {path} with error {code}")),
        }
    }

    /// Fetch a device file as text, with its content type.
    pub async fn raw(&self, path: &str) -> Result<(String, String), Error> {
        let res = self.http.get(format!("{}{path}", self.cfg.internal)).send().await.map_err(|e| root(&e))?;
        if !res.status().is_success() {
            return Err(format!("error {}", res.status()));
        }
        let kind =
            res.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("application/json").to_string();
        Ok((res.text().await.map_err(|e| root(&e))?, kind))
    }

    /// Start downloading the guide. It can be large, and Dispatcharr may need a while to build it.
    pub async fn guide(&self, path: &str) -> Result<reqwest::Response, Error> {
        let request = self.http.get(format!("{}{path}", self.cfg.internal)).timeout(Duration::from_secs(900));
        let res = request.send().await.map_err(|e| root(&e))?;
        if res.status().is_success() { Ok(res) } else { Err(format!("error {}", res.status())) }
    }

    /// Every channel's number, ID, and name, in lineup order.
    pub async fn numbered(&self) -> Result<Vec<(String, String, String)>, Error> {
        let rows = self.call(&self.cfg.lineup_path, None).await?;
        Ok(rows.as_array().ok_or("the lineup isn't a list")?.iter().filter_map(row).collect())
    }

    /// Channel IDs and names in lineup order. Reloaded hourly, or for an unknown channel.
    pub async fn lineup(&self, wanted: Option<&str>) -> Result<Arc<Vec<(String, String)>>, Error> {
        {
            let known = self.lineup.lock().unwrap();
            let age = known.loaded.map_or(Duration::MAX, |t| t.elapsed());
            let missing = wanted.is_some_and(|w| !known.names.iter().any(|(id, _)| id == w));
            if age < Duration::from_secs(3600) && !(missing && age > Duration::from_secs(60)) {
                return Ok(known.names.clone());
            }
        }
        let rows = self.call(&self.cfg.lineup_path, None).await?;
        let names: Vec<(String, String)> = rows
            .as_array()
            .ok_or("the lineup isn't a list")?
            .iter()
            .filter_map(|c| {
                Some((stream_channel(path_of(c["URL"].as_str()?))?, c["GuideName"].as_str().unwrap_or("").to_string()))
            })
            .collect();
        let names = Arc::new(names);
        *self.lineup.lock().unwrap() = Lineup { names: names.clone(), loaded: Some(Instant::now()) };
        Ok(names)
    }

    /// The channel's name if the lineup is already loaded.
    pub fn name(&self, id: &str) -> Option<String> {
        self.lineup.lock().unwrap().names.iter().find(|(i, _)| i == id).map(|(_, n)| n.clone())
    }

    pub async fn playing(&self) -> Result<Playing, Error> {
        let status = self.call("/proxy/ts/status", None).await?;
        let mut out = Playing::default();
        for ch in status["channels"].as_array().ok_or("the status has no channel list")? {
            let id = ch["channel_id"].as_str().unwrap_or("").to_lowercase();
            let state = ch["state"].as_str().unwrap_or("");
            if state != "stopped" && state != "error" {
                out.open.push(id.clone());
            }
            let ours = ch["clients"].as_array().map_or(0, |c| {
                c.iter().filter(|c| c["user_agent"].as_str().is_some_and(|u| u.starts_with(USER_AGENT))).count()
            });
            let viewers = ch["client_count"].as_i64().unwrap_or(0) - ours as i64;
            if is_channel(&id) && viewers > 0 && JOINABLE.contains(&state) {
                out.channels.insert(id, viewers);
            }
        }
        Ok(out)
    }

    /// How every open channel is doing. Some of it's missing in older versions.
    pub async fn feeds(&self) -> Result<Vec<Feed>, Error> {
        let status = self.call("/proxy/ts/status", None).await?;
        let rows = status["channels"].as_array().ok_or("the status has no channel list")?;
        let feed = |ch: &Value| -> Option<Feed> {
            let id = ch["channel_id"].as_str()?.to_lowercase();
            let number = |key: &str| {
                let v = &ch[key];
                v.as_f64().or_else(|| v.as_str()?.parse().ok()).map(|n| (n * 100.0).round() as f32 / 100.0)
            };
            let ours = ch["clients"].as_array().map_or(0, |c| {
                c.iter().filter(|c| c["user_agent"].as_str().is_some_and(|u| u.starts_with(USER_AGENT))).count()
            });
            is_channel(&id).then(|| Feed {
                name: ch["channel_name"].as_str().unwrap_or("").to_string(),
                login_id: ch["m3u_profile_id"].as_i64().unwrap_or(0),
                state: ch["state"].as_str().unwrap_or("").to_string(),
                viewers: ch["client_count"].as_i64().unwrap_or(0) - ours as i64,
                speed: number("ffmpeg_speed"),
                cushion: number("cushion_remaining"),
                kbps: number("avg_bitrate_kbps"),
                size: ch["resolution"].as_str().map(String::from),
                fps: number("source_fps"),
                up: number("uptime").unwrap_or(0.0),
                id,
            })
        };
        Ok(rows.iter().filter_map(feed).collect())
    }

    /// Dispatcharr's own record of what happened, newest first.
    pub async fn events(&self, most: usize) -> Result<Vec<Value>, Error> {
        let found = self.call(&format!("/api/core/system-events/?limit={most}"), None).await?;
        Ok(found["events"].as_array().cloned().unwrap_or_default())
    }

    /// Its version, and the settings that change how streams play.
    pub async fn about(&self) -> Result<Value, Error> {
        let version = self.call("/api/core/version/", None).await?["version"].clone();
        let groups = self.call("/api/core/settings/", None).await.unwrap_or_default();
        let proxy = groups.as_array().and_then(|g| g.iter().find(|g| g["key"] == "proxy_settings"));
        // Only numbers and switches, so nothing private comes along.
        let mut shown = serde_json::Map::new();
        for (key, v) in proxy.and_then(|p| p["value"].as_object()).into_iter().flatten() {
            if v.is_number() || v.is_boolean() {
                shown.insert(key.clone(), v.clone());
            }
        }
        Ok(json!({"version": version, "proxy": shown}))
    }

    /// The end of its newest log.
    pub async fn log(&self) -> Result<String, Error> {
        let list = self.call("/api/core/logs/", None).await?;
        let Some(name) = list["files"][0]["name"].as_str() else { return Ok(String::new()) };
        let safe = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
        if !name.chars().all(safe) {
            return Err("its log has an odd name".into());
        }
        let found = self.call(&format!("/api/core/logs/{name}/"), None).await?;
        Ok(found["content"].as_str().unwrap_or("").to_string())
    }

    /// How many streams the provider logins allow together. None if any has no limit.
    pub async fn allowed(&self) -> Result<Option<i64>, Error> {
        let accounts = self.call("/api/m3u/accounts/", None).await?;
        let on = |v: &&Value| v["is_active"].as_bool().unwrap_or(true);
        let most: Vec<i64> = accounts
            .as_array()
            .into_iter()
            .flatten()
            .filter(on)
            .flat_map(|a| a["profiles"].as_array().into_iter().flatten())
            .filter(on)
            .map(|p| p["max_streams"].as_i64().unwrap_or(0))
            .collect();
        Ok((!most.is_empty() && !most.contains(&0)).then(|| most.iter().sum()))
    }

    /// Every open channel, how many provider streams other people are using, previews included,
    /// and how many only this service is using.
    pub async fn streams(&self) -> Result<(Vec<Stream>, usize, usize), Error> {
        let status = self.call("/proxy/ts/status", None).await?;
        let (mut out, mut in_use, mut ours_only) = (vec![], 0, 0);
        for ch in status["channels"].as_array().ok_or("the status has no channel list")? {
            let id = ch["channel_id"].as_str().unwrap_or("").to_lowercase();
            let state = ch["state"].as_str().unwrap_or("");
            if matches!(state, "stopped" | "stopping" | "error") {
                continue;
            }
            let none = vec![];
            let clients = ch["clients"].as_array().unwrap_or(&none);
            let is_ours = |c: &&Value| c["user_agent"].as_str().is_some_and(|u| u.starts_with(USER_AGENT));
            let ours = clients.iter().filter(is_ours).count();
            // One that just opened may have no connections listed yet, so it counts as someone's.
            if ours > 0 && ours == clients.len() {
                ours_only += 1;
            } else {
                in_use += 1;
            }
            if !is_channel(&id) {
                continue;
            }
            let is_jellyfin = |c: &&Value| c["user_agent"].as_str().is_some_and(|u| u.starts_with("Jellyfin"));
            let jellyfins: Vec<String> =
                clients.iter().filter(is_jellyfin).map(|c| c["client_id"].as_str().unwrap_or("").to_string()).collect();
            // Dispatcharr lists only some of the connections when there are many.
            let total = ch["client_count"].as_u64().unwrap_or(0) as usize;
            out.push(Stream {
                name: ch["channel_name"].as_str().unwrap_or(&id).to_string(),
                login_id: ch["m3u_profile_id"].as_i64().unwrap_or(0),
                login: String::new(),
                has_video: ch["buffer_index"].as_i64().unwrap_or(0) > 0
                    || matches!(state, "active" | "waiting_for_clients"),
                others: total.max(clients.len()) > jellyfins.len() + ours,
                clients: jellyfins,
                unlisted: clients.is_empty(),
                id,
            });
        }
        Ok((out, in_use, ours_only))
    }

    /// The names of the provider logins.
    pub async fn logins(&self) -> Result<HashMap<i64, String>, Error> {
        let accounts = self.call("/api/m3u/accounts/", None).await?;
        let accounts = accounts.as_array().ok_or("the account list isn't a list")?;
        let profiles = accounts.iter().filter_map(|a| a["profiles"].as_array()).flatten();
        Ok(profiles.filter_map(|p| Some((p["id"].as_i64()?, p["name"].as_str()?.to_string()))).collect())
    }

    pub async fn load_logins(&self) {
        if let Ok(found) = self.logins().await {
            *self.logins.lock().unwrap() = found;
        }
    }

    /// A login's name, once `load_logins` has read them.
    pub fn login_name(&self, id: i64) -> String {
        self.logins.lock().unwrap().get(&id).cloned().unwrap_or_default()
    }

    /// When Dispatcharr's guides were last updated. None while one is being read.
    pub async fn guide_updated(&self) -> Result<Option<String>, Error> {
        let sources = self.call("/api/epg/sources/", None).await?;
        let sources = sources.as_array().ok_or("the guide source list isn't a list")?;
        let on = || sources.iter().filter(|s| s["is_active"].as_bool().unwrap_or(true));
        if on().any(|s| matches!(s["status"].as_str(), Some("fetching" | "parsing"))) {
            return Ok(None);
        }
        Ok(Some(on().filter_map(|s| s["updated_at"].as_str()).max().unwrap_or("").to_string()))
    }

    /// The name of each channel's group.
    pub async fn groups(&self) -> Result<HashMap<String, String>, Error> {
        let (channels, groups) = tokio::try_join!(
            self.call("/api/channels/channels/summary/", None),
            self.call("/api/channels/groups/", None)
        )?;
        let groups = groups.as_array().ok_or("the group list isn't a list")?;
        let names: HashMap<i64, &str> =
            groups.iter().filter_map(|g| Some((g["id"].as_i64()?, g["name"].as_str()?))).collect();
        let channels = channels.as_array().ok_or("the channel list isn't a list")?;
        let of = |c: &Value| {
            Some((c["uuid"].as_str()?.to_lowercase(), names.get(&c["channel_group_id"].as_i64()?)?.to_string()))
        };
        let found: HashMap<String, String> = channels.iter().filter_map(of).collect();
        *self.known_groups.lock().unwrap() = Arc::new(found.clone());
        Ok(found)
    }

    /// The same, from the last time they were read, so nobody waits.
    pub fn known_groups(&self) -> Arc<HashMap<String, String>> {
        self.known_groups.lock().unwrap().clone()
    }

    /// Where guide data comes from, and which entry each channel uses.
    pub async fn guide_sources(&self) -> Result<GuideSources, Error> {
        let (sources, entries, channels) = tokio::try_join!(
            self.call("/api/epg/sources/", None),
            self.call("/api/epg/epgdata/", None),
            self.call("/api/channels/channels/summary/", None)
        )?;
        let sources = sources.as_array().ok_or("the guide source list isn't a list")?;
        // Only these, because the rest has addresses and passwords.
        let safe =
            ["name", "source_type", "is_active", "priority", "status", "last_message", "updated_at", "epg_data_count"];
        let kept = sources.iter().map(|s| safe.iter().map(|k| (k.to_string(), s[*k].clone())).collect()).collect();
        let names: HashMap<i64, &Value> =
            sources.iter().filter_map(|s| Some((s["id"].as_i64()?, &s["name"]))).collect();
        let entries: HashMap<i64, &Value> = entries
            .as_array()
            .ok_or("the guide entry list isn't a list")?
            .iter()
            .filter_map(|e| Some((e["id"].as_i64()?, e)))
            .collect();
        let of = |c: &Value| {
            let entry = entries.get(&c["epg_data_id"].as_i64()?)?;
            let source = entry["epg_source"].as_i64().and_then(|id| names.get(&id));
            let entry = json!({"source": source, "id": entry["tvg_id"], "name": entry["name"]});
            Some((c["uuid"].as_str()?.to_lowercase(), entry))
        };
        let channels = channels.as_array().ok_or("the channel list isn't a list")?;
        Ok(GuideSources { sources: kept, channels: channels.iter().filter_map(of).collect() })
    }

    /// Opens a channel's video, the way a player does.
    pub async fn open(&self, id: &str) -> Result<reqwest::Response, Error> {
        let url = format!("{}/proxy/ts/stream/{id}?output_format=mpegts", self.cfg.internal);
        self.http.get(url).send().await.map_err(|e| format!("Dispatcharr didn't answer a check: {}", root(&e)))
    }

    /// Closes a channel for everyone on it.
    pub async fn stop(&self, id: &str) -> Result<(), Error> {
        self.call(&format!("/proxy/ts/stop/{id}"), Some(json!({}))).await.map(|_| ())
    }

    /// Current guide entries. Channels without guide data get an entry with only a name.
    pub async fn listings(&self, channels: &[(String, String)]) -> Result<Vec<(String, Listing)>, Error> {
        let ask = |chunk: &[(String, String)]| {
            let ids: Vec<&String> = chunk.iter().map(|(id, _)| id).collect();
            let body = json!({"channel_uuids": ids});
            async move { self.call("/api/epg/current-programs/", Some(body)).await }
        };
        // Dispatcharr looks channels up one at a time, so a long list takes it a while.
        let answers: Vec<Result<Value, Error>> =
            futures_util::stream::iter(channels.chunks(200).map(ask)).buffer_unordered(4).collect().await;
        let mut programs: HashMap<String, Value> = HashMap::new();
        for rows in answers {
            for row in rows?.as_array().ok_or("the guide isn't a list")? {
                if let Some(id) = row["channel_uuid"].as_str() {
                    programs.insert(id.to_lowercase(), row.clone());
                }
            }
        }
        Ok(channels
            .iter()
            .map(|(id, name)| (id.clone(), Listing::new(name, programs.get(id).unwrap_or(&Value::Null))))
            .collect())
    }

    /// None if it's gone. Dispatcharr gives every listing a new ID when it refreshes its guide.
    async fn detail(&self, id: i64) -> Result<Option<Value>, Error> {
        if let Some(found) = self.details.lock().unwrap().get(&id) {
            return Ok(Some(found.clone()));
        }
        let found = match self.call(&format!("/api/epg/programs/{id}/"), None).await {
            Ok(found) => found,
            Err(e) if e.ends_with(NOT_FOUND) => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut cache = self.details.lock().unwrap();
        if cache.len() > 3000 {
            cache.clear();
        }
        cache.insert(id, found.clone());
        Ok(Some(found))
    }

    /// Add rerun flags, air dates, and categories, which need one request per program.
    /// Says how many programs were gone. Those channels are left with no guide data, because
    /// without the details a replay could pass for a live game.
    pub async fn add_details(self: &Arc<Self>, items: Vec<&mut Listing>) -> Result<usize, Error> {
        let mut jobs = JoinSet::new();
        let limit = Arc::new(tokio::sync::Semaphore::new(8));
        // Channels with the same guide share its programs.
        let wanted: HashSet<i64> = items.iter().map(|l| l.program_id).filter(|id| *id > 0).collect();
        for id in wanted {
            let (api, limit) = (self.clone(), limit.clone());
            jobs.spawn(async move {
                let _permit = limit.acquire_owned().await;
                (id, api.detail(id).await)
            });
        }
        let mut found = HashMap::new();
        while let Some(done) = jobs.join_next().await {
            let (id, detail) = done.map_err(|e| e.to_string())?;
            found.insert(id, detail?);
        }
        let mut gone = 0;
        for item in items {
            match found.get(&item.program_id) {
                Some(Some(detail)) => item.add_detail(detail),
                Some(None) => {
                    *item = Listing { id: item.id.clone(), ..Listing::new(&item.channel, &Value::Null) };
                    gone += 1;
                }
                None => {}
            }
        }
        Ok(gone)
    }

    /// How many provider streams can be open at once.
    pub async fn stream_limit(&self) -> Result<i64, Error> {
        if let Some(n) = self.cfg.provider_streams {
            return Ok(n);
        }
        self.call("/hdhr/discover.json", None).await?["TunerCount"]
            .as_i64()
            .ok_or_else(|| "no TunerCount in discover.json".into())
    }
}

/// The innermost message, which is the useful one ("Connection refused").
pub fn root(e: &dyn std::error::Error) -> String {
    let mut e = e;
    while let Some(next) = e.source() {
        e = next;
    }
    e.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_links() {
        let id = "0000000a-0000-4000-8000-000000000001";
        assert_eq!(stream_channel(path_of(&format!("http://tv:9191/proxy/ts/stream/{id}?a=b"))).as_deref(), Some(id));
        assert_eq!(stream_channel("/proxy/ts/stream/abc123"), None);
        assert_eq!(stream_channel("/hdhr/lineup.json"), None);
    }
}
