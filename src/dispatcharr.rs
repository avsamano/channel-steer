//! The parts of Dispatcharr's API this uses.

use crate::config::Config;
use crate::listing::Listing;
use serde_json::{Value, json};
use std::collections::HashMap;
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

pub struct Dispatcharr {
    cfg: Arc<Config>,
    http: reqwest::Client,
    lineup: Mutex<Lineup>,
    details: Mutex<HashMap<i64, Value>>,
}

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
        Self { cfg, http, lineup: Mutex::default(), details: Mutex::default() }
    }

    async fn call(&self, path: &str, body: Option<Value>) -> Result<Value, Error> {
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

    /// Current guide entries. Channels without guide data get an entry with only a name.
    pub async fn listings(&self, channels: &[(String, String)]) -> Result<Vec<(String, Listing)>, Error> {
        let mut programs: HashMap<String, Value> = HashMap::new();
        for chunk in channels.chunks(300) {
            let ids: Vec<&String> = chunk.iter().map(|(id, _)| id).collect();
            let rows = self.call("/api/epg/current-programs/", Some(json!({"channel_uuids": ids}))).await?;
            for row in rows.as_array().ok_or("the guide isn't a list")? {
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

    async fn detail(&self, id: i64) -> Result<Value, Error> {
        if let Some(found) = self.details.lock().unwrap().get(&id) {
            return Ok(found.clone());
        }
        let found = self.call(&format!("/api/epg/programs/{id}/"), None).await?;
        let mut cache = self.details.lock().unwrap();
        if cache.len() > 3000 {
            cache.clear();
        }
        cache.insert(id, found.clone());
        Ok(found)
    }

    /// Add rerun flags, air dates, and categories, which need one request per program.
    pub async fn add_details(self: &Arc<Self>, items: Vec<&mut Listing>) -> Result<(), Error> {
        let mut jobs = JoinSet::new();
        let limit = Arc::new(tokio::sync::Semaphore::new(8));
        for (i, item) in items.iter().enumerate().filter(|(_, l)| l.program_id > 0) {
            let (api, id, limit) = (self.clone(), item.program_id, limit.clone());
            jobs.spawn(async move {
                let _permit = limit.acquire_owned().await;
                (i, api.detail(id).await)
            });
        }
        let mut found = vec![];
        while let Some(done) = jobs.join_next().await {
            let (i, detail) = done.map_err(|e| e.to_string())?;
            found.push((i, detail?));
        }
        let mut items = items;
        for (i, detail) in found {
            items[i].add_detail(&detail);
        }
        Ok(())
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
