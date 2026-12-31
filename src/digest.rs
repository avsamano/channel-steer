//! One reading of the whole guide, shared by everything that needs it.

use crate::copies::{Reader, Schedule};
use crate::dispatcharr::root;
use crate::events::Candidate;
use crate::guide::{self, Finished, Repairer, Summary};
use crate::web::App;
use chrono::Utc;
use std::collections::HashMap;
use std::sync::Arc;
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

#[derive(Default)]
pub struct Guide(tokio::sync::Mutex<Option<Arc<Digest>>>);

impl Guide {
    /// The last reading if it's still good. If not, a new one. Others wait for it and share it.
    pub async fn get(&self, app: &App) -> Result<Arc<Digest>, String> {
        let mut held = self.0.lock().await;
        let guide = app.api.guide_updated().await.ok().flatten();
        if let Some(d) = &*held
            && d.read.elapsed() < LASTS
            && (guide.is_none() || d.guide == guide)
        {
            return Ok(d.clone());
        }
        let digest = Arc::new(read(app, guide).await?);
        *held = Some(digest.clone());
        Ok(digest)
    }
}

async fn read(app: &App, guide: Option<String>) -> Result<Digest, String> {
    let lineup = app.api.numbered().await?;
    let mut from = app.api.guide(&guide::path_for(&app.cfg.lineup_path)).await?;
    let once = crate::web::listed_events(app);
    let mut repairer = Repairer::new(true, true, &app.cfg.internal, &app.cfg.public).once(once);
    let mut reader = Reader::new(Utc::now().timestamp());
    while let Some(piece) = from.chunk().await.map_err(|e| root(&e))? {
        repairer.push(&piece)?;
        reader.push(&piece);
    }
    let Finished { candidates, summary, .. } = repairer.finish()?;
    let schedules = tokio::task::spawn_blocking(move || reader.schedules(&lineup)).await.map_err(|e| e.to_string())?;
    Ok(Digest { candidates, summary, schedules, read: Instant::now(), guide })
}
