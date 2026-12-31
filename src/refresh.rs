//! Has Jellyfin refresh its guide when something in it changed.

use crate::config::Config;
use crate::jellyfin::Jellyfin;
use crate::quiet::Quiet;
use crate::web::App;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const LOOK_EVERY: Duration = Duration::from_secs(300);
/// Jellyfin keeps a downloaded guide for an hour. Refreshing sooner would put the old guide on the
/// new channel list.
const HOUR: i64 = 62 * 60;
/// Game channels come and go all day, and a refresh is a lot of work for Jellyfin.
const CHANNELS_CHANGED: i64 = 2 * 3600;

/// What a guide was made from.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Made {
    /// The settings and version.
    pub settings: u64,
    /// When Dispatcharr last got its guide.
    pub guide: String,
    /// The channels, with their names and numbers.
    pub channels: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Saved {
    /// When Jellyfin last downloaded the guide.
    sent: i64,
    made: Made,
    /// When a refresh was last started from here.
    #[serde(default)]
    asked: i64,
}

#[derive(Debug, PartialEq)]
enum Next {
    Nothing,
    /// There's a reason to refresh, but not until this time.
    Wait(&'static str, i64),
    Go(&'static str),
}

pub fn hash(of: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    of.hash(&mut h);
    h.finish()
}

fn decide(saved: &Saved, made: &Made, now: i64) -> Next {
    let (why, wait) = if saved.made.settings != made.settings {
        ("the settings or version changed", HOUR)
    } else if saved.made.guide != made.guide {
        ("Dispatcharr has a new guide", HOUR)
    } else if saved.made.channels != made.channels {
        ("the channels changed", CHANNELS_CHANGED)
    } else {
        return Next::Nothing;
    };
    let at = saved.sent.max(saved.asked) + wait;
    if now >= at { Next::Go(why) } else { Next::Wait(why, at) }
}

pub struct Refresher {
    cfg: Arc<Config>,
    jellyfin: Jellyfin,
    saved: Mutex<Saved>,
    /// What the page says, and when it happens.
    note: Mutex<Option<(String, Option<i64>)>>,
}

impl Refresher {
    pub fn new(cfg: Arc<Config>) -> Self {
        let saved = std::fs::read(Self::path(&cfg)).ok().and_then(|b| serde_json::from_slice(&b).ok());
        let jellyfin = Jellyfin::new(&cfg);
        Self { cfg, jellyfin, saved: Mutex::new(saved.unwrap_or_default()), note: Default::default() }
    }

    fn path(cfg: &Config) -> PathBuf {
        PathBuf::from(&cfg.data_dir).join("refresh.json")
    }

    pub fn note(&self) -> Option<(String, Option<i64>)> {
        self.note.lock().unwrap().clone()
    }

    fn change(&self, with: impl FnOnce(&mut Saved)) {
        let mut saved = self.saved.lock().unwrap();
        with(&mut saved);
        let text = serde_json::to_vec(&*saved).unwrap_or_default();
        if let Err(e) = std::fs::write(Self::path(&self.cfg), text) {
            log::warn!("couldn't save when the guide was sent: {e}");
        }
    }

    /// What a guide sent now would be made from.
    pub async fn made(&self, app: &App) -> Option<Made> {
        if !self.cfg.refresh_guide {
            return None;
        }
        crate::web::made_from(app).await.ok().flatten()
    }

    /// Jellyfin has the whole guide.
    pub fn sent(&self, made: Made) {
        self.change(|s| (s.sent, s.made) = (Utc::now().timestamp(), made));
        *self.note.lock().unwrap() = None;
    }

    /// One look. `last` is what the one before it saw, so a change that's still going on can finish.
    pub async fn look(&self, app: &App, last: &mut Option<Made>) -> Result<(), String> {
        // Dispatcharr is still reading its new guide.
        let Some(made) = crate::web::made_from(app).await? else { return Ok(()) };
        let settled = last.as_ref() == Some(&made);
        let next = decide(&self.saved.lock().unwrap(), &made, Utc::now().timestamp());
        *last = Some(made);
        let note = match next {
            Next::Nothing => None,
            Next::Wait(why, at) => Some((format!("Jellyfin will refresh its guide, because {why}"), Some(at))),
            Next::Go(_) if !settled => return Ok(()),
            Next::Go(why) => {
                if self.jellyfin.refresh_guide().await? {
                    log::info!("asked Jellyfin to refresh its guide, because {why}");
                }
                self.change(|s| s.asked = Utc::now().timestamp());
                Some((format!("Jellyfin is refreshing its guide, because {why}"), None))
            }
        };
        *self.note.lock().unwrap() = note;
        Ok(())
    }

    pub async fn run(self: Arc<Self>, app: Arc<App>) {
        if !self.cfg.refresh_guide {
            return;
        }
        let (mut last, mut quiet) = (None, Quiet::default());
        loop {
            match self.look(&app, &mut last).await {
                Err(e) if quiet.failed(&e, Instant::now()) => log::warn!("couldn't check Jellyfin's guide: {e}"),
                Ok(()) if quiet.worked() => log::info!("checking Jellyfin's guide works again"),
                _ => {}
            }
            tokio::time::sleep(LOOK_EVERY).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn when_to_refresh() {
        let made = |settings, guide: &str, channels| Made { settings, guide: guide.into(), channels };
        let saved = Saved { sent: 10_000, made: made(1, "a", 1), asked: 0 };
        let at = |made: &Made, after: i64| decide(&saved, made, 10_000 + after);
        assert_eq!(at(&made(1, "a", 1), 999_999), Next::Nothing);
        // Jellyfin would still use its old copy.
        assert!(matches!(at(&made(2, "a", 1), 3600), Next::Wait(..)));
        assert!(matches!(at(&made(2, "a", 1), HOUR), Next::Go(_)));
        assert_eq!(at(&made(1, "b", 2), HOUR), Next::Go("Dispatcharr has a new guide"));
        assert!(matches!(at(&made(1, "a", 2), HOUR), Next::Wait(..)));
        assert!(matches!(at(&made(1, "a", 2), CHANNELS_CHANGED), Next::Go(_)));
        // It asked, and nothing came of it, so it doesn't keep asking.
        let asked = Saved { asked: 20_000, ..saved.clone() };
        assert!(matches!(decide(&asked, &made(2, "a", 1), 20_300), Next::Wait(..)));
        assert!(matches!(decide(&Saved::default(), &made(2, "a", 1), 1_800_000_000), Next::Go(_)));
    }
}
