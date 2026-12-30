//! Scans the whole guide for channels showing the same thing now.

use crate::config::Config;
use crate::dispatcharr::{Dispatcharr, Error};
use crate::listing::Listing;
use crate::matcher::{Outline, Rules, Verdict, compare, core_title, is_sport, matchup};
use crate::order::{is_empty, is_over};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub struct Group {
    pub why: String,
    pub items: Vec<Listing>,
}

pub struct Scan {
    pub same: Vec<Group>,
    pub likely: Vec<Group>,
    pub channels: usize,
    pub with_guide: usize,
    /// Channels left out because their guide data changed during the scan.
    pub changed: usize,
}

/// Groups where each channel matches the first one at least this well.
fn group(items: Vec<Listing>, rules: Rules, least: Verdict) -> Vec<Group> {
    let mut buckets: HashMap<String, Vec<(Outline, Group)>> = HashMap::new();
    for item in items {
        let key = if matchup(&item).is_some() {
            "a game".to_string()
        } else if is_sport(&item) {
            "an event".to_string()
        } else {
            core_title(&item)
        };
        let groups = buckets.entry(key).or_default();
        let outline = Outline::new(&item);
        let found = groups.iter_mut().filter(|(o, _)| o.may_match(&outline)).find_map(|(_, g)| {
            let m = compare(&g.items[0], &item, rules);
            (m.verdict >= least).then_some((g, m.why))
        });
        match found {
            Some((g, why)) => {
                g.items.push(item);
                g.why = why;
            }
            None => groups.push((outline, Group { why: String::new(), items: vec![item] })),
        }
    }
    let mut out: Vec<Group> = buckets.into_values().flatten().map(|(_, g)| g).filter(|g| g.items.len() > 1).collect();
    out.sort_by_key(|g| (std::cmp::Reverse(g.items.len()), g.items[0].channel.clone()));
    out
}

pub async fn scan(cfg: &Config, api: &Arc<Dispatcharr>) -> Result<Scan, Error> {
    let (rules, today) = (cfg.rules(), chrono::Utc::now().date_naive());
    let lineup: Vec<_> = api
        .lineup(None)
        .await?
        .iter()
        .filter(|(_, n)| !cfg.never_steer(n) && !is_empty(n) && !is_over(n, today))
        .cloned()
        .collect();
    let items: Vec<Listing> = api.listings(&lineup).await?.into_iter().map(|(id, l)| Listing { id, ..l }).collect();
    let (channels, with_guide) = (items.len(), items.iter().filter(|l| l.program_id > 0).count());

    // Details take a request each, so only get them for channels that might match.
    let maybe = run(move || group(items, rules, Verdict::Likely)).await?;
    let mut items: Vec<Listing> = maybe.into_iter().flat_map(|g| g.items).collect();
    let changed = api.add_details(items.iter_mut().collect()).await?;

    let (same, likely) = run(move || {
        let same = group(items.clone(), rules, Verdict::Same);
        // One channel stands in for each sure group, so this only shows what's uncertain.
        let covered: HashSet<&String> = same.iter().flat_map(|g| g.items[1..].iter().map(|i| &i.id)).collect();
        let mut rest: Vec<Listing> = items.into_iter().filter(|i| !covered.contains(&i.id)).collect();
        for item in &mut rest {
            item.others = same.iter().find(|g| g.items[0].id == item.id).map_or(0, |g| g.items.len() - 1);
        }
        let likely = group(rest, rules, Verdict::Likely);
        (same, likely)
    })
    .await?;
    Ok(Scan { same, likely, channels, with_guide, changed })
}

async fn run<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static) -> Result<T, Error> {
    tokio::task::spawn_blocking(job).await.map_err(|e| e.to_string())
}
