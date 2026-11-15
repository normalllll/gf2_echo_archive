//! Which packs and tracks a page has selected for export, and how a track is
//! identified within its pack.

use crate::audio::PackStream;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The base name of a track: the first cue name, or `#<index>` when the
/// stream has none.
pub fn track_key(cue_name: Option<&str>, index: usize) -> String {
    let first = cue_name
        .and_then(|names| names.split(';').next())
        .map(str::trim)
        .unwrap_or_default();
    if first.is_empty() {
        format!("#{index}")
    } else {
        first.to_owned()
    }
}

/// Each stream's identity within its pack: its base name, and for the n-th
/// stream with the same base (ASCII case-insensitive) `"{base} #{n}"`, so
/// different recordings under one cue name stay apart. CN and JP packs are
/// matched by this key, never by position, because their order may differ.
pub fn occurrence_keys(streams: &[PackStream]) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    streams
        .iter()
        .map(|stream| {
            let base = track_key(stream.cue_name.as_deref(), stream.index);
            let count = seen.entry(base.to_ascii_lowercase()).or_default();
            *count += 1;
            if *count == 1 {
                base
            } else {
                format!("{base} #{count}")
            }
        })
        .collect()
}

/// Positions (0-based) in `streams` whose occurrence key is one of `keys`,
/// ASCII case-insensitive.
pub fn occurrence_positions(streams: &[PackStream], keys: &BTreeSet<String>) -> BTreeSet<usize> {
    if keys.is_empty() {
        return BTreeSet::new();
    }
    let wanted: BTreeSet<String> = keys.iter().map(|key| key.to_ascii_lowercase()).collect();
    occurrence_keys(streams)
        .iter()
        .enumerate()
        .filter(|(_, key)| wanted.contains(&key.to_ascii_lowercase()))
        .map(|(position, _)| position)
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackSelection {
    /// The whole pack, exported as a complete pack.
    All,
    /// Some tracks, by track key; never empty and never every track.
    Tracks(BTreeSet<String>),
}

/// A pack checkbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckState {
    None,
    Partial,
    All,
}

/// A page's selection, by pack key.
#[derive(Clone, Debug, Default)]
pub struct Selections {
    packs: BTreeMap<String, PackSelection>,
}

impl Selections {
    pub fn get(&self, pack: &str) -> Option<&PackSelection> {
        self.packs.get(pack)
    }

    pub fn state(&self, pack: &str) -> CheckState {
        match self.packs.get(pack) {
            None => CheckState::None,
            Some(PackSelection::All) => CheckState::All,
            Some(PackSelection::Tracks(_)) => CheckState::Partial,
        }
    }

    /// None or partial becomes the whole pack; the whole pack becomes none.
    pub fn toggle_pack(&mut self, pack: &str) {
        if self.packs.get(pack) == Some(&PackSelection::All) {
            self.packs.remove(pack);
        } else {
            self.packs.insert(pack.to_owned(), PackSelection::All);
        }
    }

    /// Toggles one track of a pack whose tracks are `all`. Selecting the last
    /// unselected track selects the whole pack; unselecting the last selected
    /// one removes the pack.
    pub fn toggle_track(&mut self, pack: &str, track: &str, all: &[String]) {
        let mut chosen = match self.packs.remove(pack) {
            None => BTreeSet::new(),
            Some(PackSelection::All) => all.iter().cloned().collect(),
            Some(PackSelection::Tracks(chosen)) => chosen,
        };
        if !chosen.remove(track) {
            chosen.insert(track.to_owned());
        }
        if chosen.is_empty() {
            return;
        }
        let selection = if !all.is_empty() && all.iter().all(|key| chosen.contains(key)) {
            PackSelection::All
        } else {
            PackSelection::Tracks(chosen)
        };
        self.packs.insert(pack.to_owned(), selection);
    }

    pub fn is_track_selected(&self, pack: &str, track: &str) -> bool {
        match self.packs.get(pack) {
            None => false,
            Some(PackSelection::All) => true,
            Some(PackSelection::Tracks(chosen)) => chosen.contains(track),
        }
    }

    /// Whole packs, and tracks of partly selected packs.
    pub fn counts(&self) -> (usize, usize) {
        self.packs
            .values()
            .fold((0, 0), |(packs, tracks), selection| match selection {
                PackSelection::All => (packs + 1, tracks),
                PackSelection::Tracks(chosen) => (packs, tracks + chosen.len()),
            })
    }

    pub fn is_empty(&self) -> bool {
        self.packs.is_empty()
    }

    pub fn clear(&mut self) {
        self.packs.clear();
    }
}

#[cfg(test)]
#[path = "pack_selection_tests.rs"]
mod tests;
