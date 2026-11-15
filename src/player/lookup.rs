//! Finding the pack and stream that hold a story voice.

use crate::audio::PackStream;
use crate::catalog::{Category, SourceInfo};

/// Position of the first stream one of whose `; `-joined cue names equals
/// `cue` (ASCII case-insensitive). An empty cue never matches.
pub fn stream_position(streams: &[PackStream], cue: &str) -> Option<usize> {
    if cue.is_empty() {
        return None;
    }
    streams.iter().position(|stream| {
        stream.cue_name.as_deref().is_some_and(|names| {
            names
                .split(';')
                .map(str::trim)
                .any(|name| !name.is_empty() && name.eq_ignore_ascii_case(cue))
        })
    })
}

/// Indexes of the story sources of `language` (`CN` or `JP`) whose key is
/// `bank`, ASCII case-insensitive, in source order.
pub fn story_sources(sources: &[SourceInfo], bank: &str, language: &str) -> Vec<usize> {
    sources
        .iter()
        .enumerate()
        .filter(|(_, source)| {
            source.category == Category::Story
                && source.language.folder() == language
                && language != "Common"
                && source.key.eq_ignore_ascii_case(bank)
        })
        .map(|(index, _)| index)
        .collect()
}
