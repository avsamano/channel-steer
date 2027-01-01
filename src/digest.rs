//! One reading of the whole guide, shared by everything that needs it.

use crate::copies::{Learned, Reader, Schedule};
use crate::dispatcharr::root;
use crate::events::Candidate;
use crate::guide::{self, Finished, Repairer, Summary};
use crate::web::App;
use chrono::Utc;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What's on now is part of it, so it doesn't stay useful for long.
const LASTS: Duration = Duration::from_secs(600);

pub struct Digest {
    /// Listings that may be live games.
    pub candidates: Vec<Candidate>,
    /// What the repair did to Jellyfin's rows.
    pub summary: Summary,
    /// Each channel's programs for the next week.
    pub schedules: HashMap<String, Schedule>,
    read: Instant,
    /// When Dispatcharr's guide was updated.
    guide: Option<String>,
}

/// The last reading, and what it said about the channels, which is kept for the next start.
pub struct Guide {
    file: std::path::PathBuf,
    last: tokio::sync::Mutex<Option<Arc<Digest>>>,
    learned: Mutex<Arc<Learned>>,
}

impl Guide {
    pub fn load(cfg: &crate::config::Config) -> Self {
        let file = std::path::PathBuf::from(&cfg.data_dir).join("learned.json");
        let learned: Learned =
            std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { file, last: Default::default(), learned: Mutex::new(Arc::new(learned)) }
    }

    pub fn learned(&self) -> Arc<Learned> {
        self.learned.lock().unwrap().clone()
    }

    fn learn(&self, learned: Learned) {
        let mut now = self.learned.lock().unwrap();
        if **now == learned {
            return;
        }
        let text = serde_json::to_vec(&learned).unwrap_or_default();
        if let Err(e) = std::fs::write(&self.file, text) {
            log::warn!("couldn't save what the guide says about the channels: {e}");
        }
        *now = Arc::new(learned);
    }

    /// The last reading if it's still good. If not, a new one. Others wait for it and share it.
    pub async fn get(&self, app: &App) -> Result<Arc<Digest>, String> {
        let mut held = self.last.lock().await;
        let guide = app.api.guide_updated().await.ok().flatten();
        if let Some(d) = &*held
            && d.read.elapsed() < LASTS
            && (guide.is_none() || d.guide == guide)
        {
            return Ok(d.clone());
        }
        let (digest, learned) = read(app, guide).await?;
        self.learn(learned);
        let digest = Arc::new(digest);
        *held = Some(digest.clone());
        Ok(digest)
    }
}

async fn read(app: &App, guide: Option<String>) -> Result<(Digest, Learned), String> {
    let lineup = app.api.numbered().await?;
    let mut from = app.api.guide(&guide::path_for(&app.cfg.lineup_path)).await?;
    let once = crate::web::listed_events(app);
    let mut repairer = Repairer::new(true, true, &app.cfg.internal, &app.cfg.public)
        .once(once)
        .tidy(crate::web::out_of_rows(app, &lineup))
        .correct(crate::web::corrected(app, &lineup));
    let mut reader = Reader::new(Utc::now().timestamp());
    while let Some(piece) = from.chunk().await.map_err(|e| root(&e))? {
        repairer.push(&piece)?;
        reader.push(&piece);
    }
    let Finished { candidates, summary, .. } = repairer.finish()?;
    let work = move || reader.finish(&lineup);
    let (schedules, learned) = tokio::task::spawn_blocking(work).await.map_err(|e| e.to_string())?;
    Ok((Digest { candidates, summary, schedules, read: Instant::now(), guide }, learned))
}
