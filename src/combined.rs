//! Lists several copies of a channel once, and opens the best one when it's picked.
//!
//! The one that stays in the guide never changes by itself, because Jellyfin ties favorites and
//! recordings to it. Which copy it opens can be different every time.

use crate::config::Config;
use crate::copies::{self, Group, Picture};
use crate::listing::norm;
use crate::web::App;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;

/// Copies have to keep the same schedule this long first.
pub const DAYS: i64 = 3;

/// The channel that stays in the guide, and the copies behind it.
type Faces = BTreeMap<String, Vec<String>>;

pub struct Combined {
    on: bool,
    file: PathBuf,
    /// Kept up to date even when it's off, to show what it would do.
    faces: Mutex<Faces>,
}

/// What's known about two channels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tie {
    /// Everything agrees that they're one channel.
    Sure,
    /// Not enough to combine them, but nothing to split them up.
    Maybe,
    No,
}

pub fn tie(app: &App, a: (&str, &str), b: (&str, &str)) -> Tie {
    let apart = |name: &str| app.cfg.keep_apart.iter().any(|k| norm(name).contains(k.as_str()));
    let compared = app.steerer.pairs().get(a.0, b.0);
    let picture = copies::picture(compared.as_ref());
    match app.finder.matched(a.0, b.0) {
        _ if apart(a.1) || apart(b.1) || picture == Picture::Differs => Tie::No,
        // Someone looked at them both, so there's nothing to wait for.
        _ if compared.is_some_and(|c| c.said == Some(true)) => Tie::Sure,
        _ if app.doubts.is_wrong(a.0) || app.doubts.is_wrong(b.0) => Tie::No,
        None => Tie::No,
        Some(days) if days >= DAYS && picture == Picture::Matches => Tie::Sure,
        Some(_) => Tie::Maybe,
    }
}

/// Works out which copies go behind which channel. `here` is what can be in the guide, in order.
fn plan(before: &Faces, groups: &[Group], here: &[(String, String)], tie: impl Fn(&str, &str) -> Tie) -> Faces {
    let known: HashSet<&str> = here.iter().map(|(id, _)| id.as_str()).collect();
    let mut out = Faces::new();
    let mut taken: HashSet<String> = HashSet::new();
    for (face, copies) in before {
        let all: Vec<&String> = std::iter::once(face).chain(copies).filter(|id| known.contains(id.as_str())).collect();
        // If that channel is gone, the first copy in the guide's order takes its place.
        let Some(first) = here.iter().map(|(id, _)| id).find(|id| all.contains(id)) else { continue };
        let face = if all.contains(&face) { face } else { first };
        let rest: Vec<String> = all.into_iter().filter(|id| *id != face && tie(face, id) != Tie::No).cloned().collect();
        if !rest.is_empty() {
            taken.extend(rest.iter().cloned().chain([face.clone()]));
            out.insert(face.clone(), rest);
        }
    }
    for group in groups {
        let face = match group.iter().find(|m| out.contains_key(&m.id)) {
            Some(m) => &m.id,
            None => &group[0].id,
        };
        for m in group {
            if m.id != *face && !taken.contains(&m.id) && tie(face, &m.id) == Tie::Sure {
                taken.extend([m.id.clone(), face.clone()]);
                out.entry(face.clone()).or_default().push(m.id.clone());
            }
        }
    }
    out
}

impl Combined {
    pub fn load(cfg: &Config) -> Self {
        let file = PathBuf::from(&cfg.data_dir).join("combined.json");
        let faces = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { on: cfg.combine_copies, file, faces: Mutex::new(faces) }
    }

    /// The channel that others in a group are compared with.
    pub fn reference<'a>(&self, group: &'a Group) -> &'a str {
        let faces = self.faces.lock().unwrap();
        &group.iter().find(|m| faces.contains_key(&m.id)).unwrap_or(&group[0]).id
    }

    /// Every channel behind this one, itself included, if it has any.
    pub fn versions(&self, id: &str) -> Option<Vec<String>> {
        let faces = self.faces.lock().unwrap();
        let copies = faces.get(id).filter(|_| self.on)?;
        Some(std::iter::once(id.to_string()).chain(copies.iter().cloned()).collect())
    }

    /// The channels left out of the guide, with the one that stands in for each.
    pub fn hidden(&self) -> HashMap<String, String> {
        if self.on { self.would_hide() } else { HashMap::new() }
    }

    /// The same, whether or not it's on.
    pub fn would_hide(&self) -> HashMap<String, String> {
        let faces = self.faces.lock().unwrap();
        faces.iter().flat_map(|(face, copies)| copies.iter().map(|c| (c.clone(), face.clone()))).collect()
    }

    /// Looks again at what belongs together.
    pub async fn update(&self, app: &App) -> Result<(), String> {
        let here: Vec<(String, String)> =
            crate::web::worth_checking(app).await?.into_iter().map(|t| (t.id, t.name)).collect();
        let names: HashMap<&str, &str> = here.iter().map(|(id, name)| (id.as_str(), name.as_str())).collect();
        let name = |id: &str| names.get(id).copied().unwrap_or("");
        let judge = |a: &str, b: &str| tie(app, (a, name(a)), (b, name(b)));
        let mut faces = self.faces.lock().unwrap();
        let next = plan(&faces, &app.finder.known(), &here, judge);
        if next != *faces {
            let text = serde_json::to_vec(&next).unwrap_or_default();
            if let Err(e) = std::fs::write(&self.file, text) {
                log::warn!("couldn't save which copies are combined: {e}");
            }
            if self.on {
                log::info!(
                    "copies: {} channels now stand in for {} others",
                    next.len(),
                    next.values().flatten().count()
                );
            }
            *faces = next;
        }
        Ok(())
    }

    #[doc(hidden)]
    pub fn set(&self, face: &str, copies: &[&str]) {
        self.faces.lock().unwrap().insert(face.into(), copies.iter().map(|c| c.to_string()).collect());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copies::{Member, Sign};

    #[test]
    fn the_same_channel_stays_in_the_guide() {
        let here = |ids: &[&str]| ids.iter().map(|i| (i.to_string(), i.to_string())).collect::<Vec<_>>();
        let group = |ids: &[&str]| {
            ids.iter().map(|i| Member { id: i.to_string(), name: i.to_string(), sign: Sign::Same }).collect::<Group>()
        };
        let sure = |_: &str, _: &str| Tie::Sure;
        let faces = |f: &str, c: &[&str]| Faces::from([(f.to_string(), c.iter().map(|c| c.to_string()).collect())]);
        let first = plan(&Faces::new(), &[group(&["a", "b", "c"])], &here(&["a", "b", "c"]), sure);
        assert_eq!(first, faces("a", &["b", "c"]));
        // A new copy comes first in the lineup, but the guide keeps the one it had.
        let all = here(&["d", "a", "b", "c"]);
        assert_eq!(plan(&first, &[group(&["d", "a", "b", "c"])], &all, sure), faces("a", &["b", "c", "d"]));
        // The guide was missing for a while, so nothing is known now. They stay together.
        assert_eq!(plan(&first, &[], &here(&["a", "b", "c"]), |_, _| Tie::Maybe), first);
        // Not sure enough to start with.
        let maybe = plan(&Faces::new(), &[group(&["a", "b"])], &here(&["a", "b"]), |_, _| Tie::Maybe);
        assert!(maybe.is_empty());
        // One turned out to be something else.
        let split = |_: &str, b: &str| if b == "b" { Tie::No } else { Tie::Maybe };
        assert_eq!(plan(&first, &[], &here(&["a", "b", "c"]), split), faces("a", &["c"]));
        // The one in the guide is gone.
        assert_eq!(plan(&first, &[], &here(&["b", "c"]), sure), faces("b", &["c"]));
        assert!(plan(&first, &[], &here(&["c"]), sure).is_empty());
    }
}
