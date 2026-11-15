//! The pack browser shared by the character voice-pack tab and the sounds
//! page: pack rows that open to their tracks, each track playable, with its
//! duration and its own checkbox.

use super::{
    EchoArchive, Page,
    character::LangFilter,
    pack_selection::{CheckState, PackSelection, Selections, occurrence_keys, track_key},
    player_bar::{ItemState, PlayItem, Playlist, TrackItem, voice_button},
    sounds::SoundFilter,
    state::RowStatus,
    theme::*,
    widgets::{check_glyph, empty_state, group_title, icon, mono_note, one_line, row_frame},
};
use crate::{
    catalog::{Language, SourceInfo, SourceKind},
    extraction::TrackChoice,
};
use gpui::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ListAlignment,
    ListState, ParentElement, SharedString, StatefulInteractiveElement, Styled, WeakEntity, div,
    list, prelude::FluentBuilder, px,
};
use gpui_component::scroll::ScrollableElement;
use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

const TRACK_HEIGHT: f32 = 34.;
const NOTE_HEIGHT: f32 = 34.;
const SECTION_HEIGHT: f32 = 40.;
/// Width of the expand control in front of a pack's checkbox.
const CHEVRON_WIDTH: f32 = 20.;
/// Longest stretch of header reads before the durations found so far are shown.
const DURATION_SLICE: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum BrowserPage {
    Voice,
    Sounds,
}

/// Where a track is listed, so the player can lead back to it.
#[derive(Clone, Debug)]
pub struct TrackOrigin {
    pub page: BrowserPage,
    /// Roster key of the character, on the voice-pack tab.
    pub character: Option<String>,
    /// Category filter, on the sounds page.
    pub filter: Option<SoundFilter>,
    pub pack: String,
    pub track: String,
}

/// One pack as a page lists it.
pub struct BrowserPack {
    pub key: String,
    pub title: String,
    pub note: String,
    pub languages: String,
    pub packaging: String,
    /// Indexes into the scanned sources.
    pub sources: Vec<usize>,
    pub status: Option<RowStatus>,
    /// The pack's own name matches the page search.
    pub name_matches: bool,
}

/// A titled group of packs; untitled on the sounds page.
pub struct BrowserSection {
    pub title: Option<String>,
    pub packs: Vec<BrowserPack>,
}

/// What a page hands the browser for one render.
pub struct BrowserInput {
    pub page: BrowserPage,
    pub sections: Vec<BrowserSection>,
    /// The page search, trimmed and lower case.
    pub query: String,
    pub lang: LangFilter,
    /// Character name or category label, shown by the player.
    pub origin_label: String,
    pub origin: TrackOrigin,
    pub pack_height: f32,
    pub pad: f32,
    pub empty: &'static str,
}

/// Per-page browser state.
pub struct PackBrowserState {
    /// Keys of the open packs.
    pub expanded: BTreeSet<String>,
    pub list: ListState,
    rows: Vec<RowId>,
    /// (pack, track) to scroll to once it is listed.
    pub reveal: Option<(String, Option<String>)>,
}

impl Default for PackBrowserState {
    fn default() -> Self {
        Self {
            expanded: BTreeSet::new(),
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            rows: Vec::new(),
            reveal: None,
        }
    }
}

impl PackBrowserState {
    /// Closes every pack and returns to the top.
    pub fn reset(&mut self) {
        self.expanded.clear();
        self.reveal = None;
        self.rows.clear();
        self.list.reset(0);
    }

    pub fn scroll_to_top(&self) {
        self.list.scroll_to(gpui::ListOffset {
            item_ix: 0,
            offset_in_item: px(0.),
        });
    }

    /// Brings the list in line with `rows`, keeping the measured rows and the
    /// scroll position of the unchanged start and end.
    fn sync(&mut self, rows: Vec<RowId>) {
        if rows == self.rows {
            return;
        }
        let old = &self.rows;
        let prefix = old.iter().zip(&rows).take_while(|(a, b)| a == b).count();
        let room = old.len().min(rows.len()) - prefix;
        let suffix = old
            .iter()
            .rev()
            .zip(rows.iter().rev())
            .take(room)
            .take_while(|(a, b)| a == b)
            .count();
        self.list
            .splice(prefix..old.len() - suffix, rows.len() - prefix - suffix);
        self.rows = rows;
    }
}

/// The occurrence key of each stream of one pack file, and its base name and
/// occurrence number for display.
pub struct SourceTracks {
    pub keys: Vec<String>,
    pub labels: Vec<(String, usize)>,
}

enum Listing {
    Loading,
    Failed(String),
    Ready(Arc<SourceTracks>),
}

#[derive(Clone, Copy, PartialEq)]
enum Length {
    Pending,
    Seconds(f64),
    Unknown,
}

/// Track listings and durations, shared by both pages and dropped when a
/// scan replaces the sources.
#[derive(Default)]
pub struct PackCache {
    version: usize,
    listings: HashMap<PathBuf, Listing>,
    /// By stream position, for packs whose tracks were shown.
    lengths: HashMap<PathBuf, Vec<Length>>,
    /// Bumped whenever a file's listing or durations change.
    revisions: HashMap<PathBuf, u64>,
    next_revision: u64,
    /// Built tracks of open packs, by page and pack key.
    built: HashMap<(BrowserPage, String), (BuildStamp, Rc<OpenPack>)>,
}

impl PackCache {
    fn revision(&self, path: &Path) -> u64 {
        self.revisions.get(path).copied().unwrap_or(0)
    }

    fn touch(&mut self, path: &Path) {
        self.next_revision += 1;
        self.revisions.insert(path.to_owned(), self.next_revision);
    }
}

/// What an open pack's built tracks depend on.
#[derive(PartialEq)]
struct BuildStamp {
    lang: LangFilter,
    query: String,
    languages: Vec<(Language, Vec<PathBuf>)>,
    revisions: Vec<u64>,
}

/// One track of an open pack.
struct TrackRow {
    /// Occurrence key: identity for selection, search and export.
    key: SharedString,
    base: SharedString,
    /// 1 for the first stream with this base name, 2 for the second, ….
    occurrence: usize,
    /// Where each language (in CN, JP, Common order) has this track.
    plays: Vec<(Language, PathBuf, usize)>,
    length: Length,
}

enum PackTracks {
    Loading,
    Failed(String),
    Ready(Vec<TrackRow>),
}

/// An open pack as rendered: all its tracks and the ones shown.
struct OpenPack {
    tracks: PackTracks,
    shown: Vec<usize>,
    /// Matches of the search, when it matched tracks.
    matches: Option<usize>,
    /// Every track key, for toggling one track.
    keys: Rc<Vec<String>>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum RowId {
    Section(String),
    Pack(String),
    Track(Rc<str>, usize),
    Note(String),
}

enum Row {
    Section(String),
    Pack(usize),
    /// Pack, track, place among the shown tracks, last of its card.
    Track(usize, usize, usize, bool),
    Note(usize),
}

/// Everything a row needs to render, shared by the list's render callback.
struct Frame {
    page: BrowserPage,
    packs: Vec<BrowserPack>,
    open: Vec<Option<Rc<OpenPack>>>,
    rows: Vec<Row>,
    selections: Selections,
    playing: Option<(PathBuf, usize, ItemState)>,
    lang: LangFilter,
    pack_height: f32,
    pad: f32,
}

fn kind_rank(kind: SourceKind) -> u8 {
    match kind {
        SourceKind::Awb => 0,
        SourceKind::Acb => 1,
        SourceKind::Hca => 2,
    }
}

/// A track key with the file and stream position that hold it.
type Located = (String, PathBuf, usize);
/// Lower-case occurrence key to the file and stream position that hold it.
type KeyLookup = HashMap<String, (PathBuf, usize)>;

/// The tracks of the first language, then those whose key (ASCII
/// case-insensitive) no earlier language has, each language in its own order.
fn union_tracks(languages: &[(Language, Vec<Located>)]) -> Vec<Located> {
    let mut known = std::collections::HashSet::new();
    let mut union = Vec::new();
    for (_, tracks) in languages {
        let added: Vec<&Located> = tracks
            .iter()
            .filter(|(key, _, _)| !known.contains(&key.to_ascii_lowercase()))
            .collect();
        known.extend(tracks.iter().map(|(key, _, _)| key.to_ascii_lowercase()));
        union.extend(added.into_iter().cloned());
    }
    union
}

const LANGUAGES: [Language; 3] = [Language::Cn, Language::Jp, Language::Common];

fn language_label(language: Language) -> &'static str {
    match language {
        Language::Cn => "CN",
        Language::Jp => "JP",
        Language::Common => tr!("通用", "Common"),
    }
}

fn length_label(length: Length) -> String {
    match length {
        Length::Pending => "…".to_owned(),
        Length::Unknown => "—".to_owned(),
        Length::Seconds(seconds) => super::widgets::clock_label(seconds),
    }
}

impl EchoArchive {
    pub(super) fn browser_state(&mut self, page: BrowserPage) -> &mut PackBrowserState {
        match page {
            BrowserPage::Voice => &mut self.character.voice_browser,
            BrowserPage::Sounds => &mut self.sounds.browser,
        }
    }

    pub(super) fn browser_selections(&mut self, page: BrowserPage) -> &mut Selections {
        match page {
            BrowserPage::Voice => &mut self.character.voice_selected,
            BrowserPage::Sounds => &mut self.sounds.selected,
        }
    }

    pub(super) fn fresh_pack_cache(&mut self, cx: &mut Context<Self>) {
        if self.pack_cache.version != self.state.sources_version {
            self.pack_cache = PackCache {
                version: self.state.sources_version,
                ..PackCache::default()
            };
            // Files may have changed under the same paths; nothing read
            // before the scan is trusted.
            self.player.read(cx).loader().clear();
        }
    }

    /// Starts listing the streams of `path` unless it is listed or listing.
    fn request_listing(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.pack_cache.listings.contains_key(path) {
            return;
        }
        self.pack_cache
            .listings
            .insert(path.to_owned(), Listing::Loading);
        let loader = self.player.read(cx).loader();
        let version = self.pack_cache.version;
        let path = path.to_owned();
        let read = path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    loader
                        .pack(&read)
                        .map(|pack| {
                            let keys = occurrence_keys(&pack.streams);
                            let mut seen: HashMap<String, usize> = HashMap::new();
                            let labels = pack
                                .streams
                                .iter()
                                .map(|stream| {
                                    let base = track_key(stream.cue_name.as_deref(), stream.index);
                                    let count = seen.entry(base.to_ascii_lowercase()).or_default();
                                    *count += 1;
                                    (base, *count)
                                })
                                .collect();
                            SourceTracks { keys, labels }
                        })
                        .map_err(|error| format!("{error:#}"))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.pack_cache.version != version {
                    return;
                }
                let listing = match result {
                    Ok(tracks) => Listing::Ready(Arc::new(tracks)),
                    Err(message) => Listing::Failed(message),
                };
                this.pack_cache.touch(&path);
                this.pack_cache.listings.insert(path, listing);
                cx.notify();
            });
        })
        .detach();
    }

    /// Starts reading the durations of the `count` streams of `path` from
    /// their headers; they are shown as they arrive.
    fn request_lengths(&mut self, path: &Path, count: usize, cx: &mut Context<Self>) {
        if self.pack_cache.lengths.contains_key(path) {
            return;
        }
        self.pack_cache
            .lengths
            .insert(path.to_owned(), vec![Length::Pending; count]);
        let loader = self.player.read(cx).loader();
        let version = self.pack_cache.version;
        let path = path.to_owned();
        cx.spawn(async move |this, cx| {
            let mut start = 0;
            while start < count {
                let loader = loader.clone();
                let read = path.clone();
                let slice: Vec<Length> = cx
                    .background_executor()
                    .spawn(async move {
                        let Ok(pack) = loader.pack(&read) else {
                            return vec![Length::Unknown; count - start];
                        };
                        let began = Instant::now();
                        let mut found = Vec::new();
                        for position in start..count {
                            found.push(match pack.duration(position) {
                                Ok(seconds) => Length::Seconds(seconds),
                                Err(_) => Length::Unknown,
                            });
                            if began.elapsed() >= DURATION_SLICE {
                                break;
                            }
                        }
                        found
                    })
                    .await;
                let read = slice.len();
                let current = this
                    .update(cx, |this, cx| {
                        if this.pack_cache.version != version {
                            return false;
                        }
                        if let Some(lengths) = this.pack_cache.lengths.get_mut(&path) {
                            for (offset, length) in slice.into_iter().enumerate() {
                                if let Some(slot) = lengths.get_mut(start + offset) {
                                    *slot = length;
                                }
                            }
                        }
                        this.pack_cache.touch(&path);
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !current || read == 0 {
                    break;
                }
                start += read;
            }
        })
        .detach();
    }

    /// The row's sources of each accepted language, AWB before ACB before HCA.
    fn sources_by_language(
        &self,
        pack: &BrowserPack,
        lang: LangFilter,
    ) -> Vec<(Language, Vec<PathBuf>)> {
        LANGUAGES
            .into_iter()
            .filter(|language| lang.accepts(*language))
            .filter_map(|language| {
                let mut sources: Vec<&SourceInfo> = pack
                    .sources
                    .iter()
                    .filter_map(|&index| self.state.sources.get(index))
                    .filter(|source| source.language == language)
                    .collect();
                sources.sort_by_key(|source| kind_rank(source.kind));
                (!sources.is_empty()).then(|| {
                    (
                        language,
                        sources.iter().map(|source| source.path.clone()).collect(),
                    )
                })
            })
            .collect()
    }

    /// An open pack's tracks, built again only when one of its files'
    /// listing or durations, the language filter or the search changed.
    fn open_pack(
        &mut self,
        page: BrowserPage,
        pack: &BrowserPack,
        lang: LangFilter,
        query: &str,
        cx: &mut Context<Self>,
    ) -> Rc<OpenPack> {
        let languages = self.sources_by_language(pack, lang);
        for (_, paths) in &languages {
            for path in paths {
                self.request_listing(path, cx);
            }
        }
        let stamp = BuildStamp {
            lang,
            query: query.to_owned(),
            revisions: languages
                .iter()
                .flat_map(|(_, paths)| paths)
                .map(|path| self.pack_cache.revision(path))
                .collect(),
            languages: languages.clone(),
        };
        let cache_key = (page, pack.key.clone());
        if let Some((built, open)) = self.pack_cache.built.get(&cache_key)
            && *built == stamp
        {
            return open.clone();
        }
        let tracks = self.pack_tracks(&languages, cx);
        let (shown, matches) = match &tracks {
            PackTracks::Ready(list) if !query.is_empty() => {
                let hits: Vec<usize> = list
                    .iter()
                    .enumerate()
                    .filter(|(_, track)| track.key.to_lowercase().contains(query))
                    .map(|(index, _)| index)
                    .collect();
                if hits.is_empty() {
                    ((0..list.len()).collect(), None)
                } else {
                    let count = hits.len();
                    (hits, Some(count))
                }
            }
            PackTracks::Ready(list) => ((0..list.len()).collect(), None),
            _ => (Vec::new(), None),
        };
        let keys = match &tracks {
            PackTracks::Ready(list) => list.iter().map(|track| track.key.to_string()).collect(),
            _ => Vec::new(),
        };
        let open = Rc::new(OpenPack {
            tracks,
            shown,
            matches,
            keys: Rc::new(keys),
        });
        self.pack_cache
            .built
            .insert(cache_key, (stamp, open.clone()));
        open
    }

    /// Tracks of an open pack: those of its first language (CN, JP, then
    /// Common), then those only a later language has, each in its own order.
    /// A track plays in every language that has its key.
    fn pack_tracks(
        &mut self,
        languages: &[(Language, Vec<PathBuf>)],
        cx: &mut Context<Self>,
    ) -> PackTracks {
        let mut merged: Vec<(Language, Vec<Located>)> = Vec::new();
        let mut failures = Vec::new();
        for (language, paths) in languages {
            let mut tracks: Vec<Located> = Vec::new();
            // Keys of the earlier files: an ACB that repeats its AWB's tracks
            // adds only the ones the AWB lacks.
            let mut earlier = std::collections::HashSet::new();
            let mut failure = None;
            for path in paths {
                match self.pack_cache.listings.get(path) {
                    None | Some(Listing::Loading) => return PackTracks::Loading,
                    Some(Listing::Failed(message)) => {
                        failure.get_or_insert_with(|| message.clone());
                    }
                    Some(Listing::Ready(listed)) => {
                        for (position, key) in listed.keys.iter().enumerate() {
                            if !earlier.contains(&key.to_ascii_lowercase()) {
                                tracks.push((key.clone(), path.clone(), position));
                            }
                        }
                        earlier.extend(listed.keys.iter().map(|key| key.to_ascii_lowercase()));
                    }
                }
            }
            if tracks.is_empty()
                && let Some(message) = failure
            {
                failures.push(message);
                continue;
            }
            merged.push((*language, tracks));
        }
        if merged.is_empty()
            && let Some(message) = failures.into_iter().next()
        {
            return PackTracks::Failed(message);
        }
        let listed = union_tracks(&merged);
        // Occurrence keys match the n-th recording of a name to the n-th
        // recording of that name in another language.
        let lookups: Vec<(Language, KeyLookup)> = merged
            .iter()
            .map(|(language, tracks)| {
                (
                    *language,
                    tracks
                        .iter()
                        .map(|(key, path, position)| {
                            (key.to_ascii_lowercase(), (path.clone(), *position))
                        })
                        .collect(),
                )
            })
            .collect();
        let mut counts: HashMap<PathBuf, usize> = HashMap::new();
        for (_, path, _) in &listed {
            if !counts.contains_key(path)
                && let Some(Listing::Ready(source)) = self.pack_cache.listings.get(path)
            {
                counts.insert(path.clone(), source.keys.len());
            }
        }
        for (path, count) in counts {
            self.request_lengths(&path, count, cx);
        }
        let lengths = &self.pack_cache.lengths;
        let listings = &self.pack_cache.listings;
        PackTracks::Ready(
            listed
                .iter()
                .map(|(key, path, position)| {
                    let lower = key.to_ascii_lowercase();
                    let (base, occurrence) = match listings.get(path) {
                        Some(Listing::Ready(source)) => source
                            .labels
                            .get(*position)
                            .cloned()
                            .unwrap_or_else(|| (key.clone(), 1)),
                        _ => (key.clone(), 1),
                    };
                    TrackRow {
                        key: SharedString::from(key.clone()),
                        base: SharedString::from(base),
                        occurrence,
                        plays: lookups
                            .iter()
                            .filter_map(|(language, lookup)| {
                                let (path, position) = lookup.get(&lower)?;
                                Some((*language, path.clone(), *position))
                            })
                            .collect(),
                        length: lengths
                            .get(path)
                            .and_then(|lengths| lengths.get(*position))
                            .copied()
                            .unwrap_or(Length::Pending),
                    }
                })
                .collect(),
        )
    }

    /// The shared pack list of a page.
    pub(super) fn render_pack_browser(
        &mut self,
        input: BrowserInput,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.fresh_pack_cache(cx);
        let page = input.page;
        let expanded = self.browser_state(page).expanded.clone();
        let query = input.query.clone();
        let mut packs = Vec::new();
        let mut open = Vec::new();
        let mut rows = Vec::new();
        let mut ids = Vec::new();
        for section in input.sections {
            let mut section_rows = Vec::new();
            let mut section_ids = Vec::new();
            for pack in section.packs {
                let opened = expanded
                    .contains(&pack.key)
                    .then(|| self.open_pack(page, &pack, input.lang, &query, cx));
                let visible = query.is_empty()
                    || pack.name_matches
                    || opened.as_ref().is_some_and(|open| open.matches.is_some());
                if !visible {
                    continue;
                }
                let index = packs.len();
                section_rows.push(Row::Pack(index));
                section_ids.push(RowId::Pack(pack.key.clone()));
                let pack_id: Rc<str> = Rc::from(pack.key.as_str());
                if let Some(opened) = &opened {
                    match &opened.tracks {
                        PackTracks::Ready(list) if !list.is_empty() => {
                            let count = opened.shown.len();
                            for (ordinal, &track) in opened.shown.iter().enumerate() {
                                section_rows.push(Row::Track(
                                    index,
                                    track,
                                    ordinal,
                                    ordinal + 1 == count,
                                ));
                                section_ids.push(RowId::Track(pack_id.clone(), track));
                            }
                        }
                        _ => {
                            section_rows.push(Row::Note(index));
                            section_ids.push(RowId::Note(pack.key.clone()));
                        }
                    }
                }
                packs.push(pack);
                open.push(opened);
            }
            if section_rows.is_empty() {
                continue;
            }
            if let Some(title) = section.title {
                rows.push(Row::Section(title.clone()));
                ids.push(RowId::Section(title));
            }
            rows.extend(section_rows);
            ids.extend(section_ids);
        }
        if rows.is_empty() {
            let state = self.browser_state(page);
            state.sync(Vec::new());
            return empty_state(input.empty);
        }

        // Scroll to a revealed track once its pack is listed.
        let reveal = self.browser_state(page).reveal.clone();
        let mut reveal_at = None;
        if let Some((pack, track)) = reveal {
            let still_loading = packs.iter().zip(&open).any(|(listed, opened)| {
                listed.key == pack
                    && opened
                        .as_ref()
                        .is_some_and(|opened| matches!(opened.tracks, PackTracks::Loading))
            });
            if !still_loading {
                let track_row = track.as_ref().and_then(|track| {
                    rows.iter().position(|row| match row {
                        Row::Track(listed, index, _, _) => {
                            packs[*listed].key == pack
                                && match open[*listed].as_ref().map(|open| &open.tracks) {
                                    Some(PackTracks::Ready(list)) => {
                                        list[*index].key.eq_ignore_ascii_case(track)
                                    }
                                    _ => false,
                                }
                        }
                        _ => false,
                    })
                });
                reveal_at = track_row
                    .or_else(|| ids.iter().position(|id| *id == RowId::Pack(pack.clone())));
                self.browser_state(page).reveal = None;
            }
        }
        let state = self.browser_state(page);
        state.sync(ids);
        if let Some(index) = reveal_at {
            state.list.scroll_to_reveal_item(index);
        }
        let list_state = state.list.clone();

        let playing = self
            .player
            .read(cx)
            .current_track()
            .map(|(track, state)| (track.path.clone(), track.position, state));
        let frame = Rc::new(Frame {
            page,
            packs,
            open,
            rows,
            selections: self.browser_selections(page).clone(),
            playing,
            lang: input.lang,
            pack_height: input.pack_height,
            pad: input.pad,
        });
        let origin = Rc::new((input.origin, input.origin_label));
        let weak = cx.entity().downgrade();
        let body = list(list_state.clone(), move |index, _, cx| {
            render_row(&frame, index, &origin, &weak, cx)
        })
        .size_full()
        .pb(px(90.));
        div()
            .id(match page {
                BrowserPage::Voice => "voice-pack-area",
                BrowserPage::Sounds => "sound-pack-area",
            })
            .size_full()
            .relative()
            .child(body)
            .vertical_scrollbar(&list_state)
            .into_any_element()
    }

    fn browser_toggle_expand(&mut self, page: BrowserPage, pack: String, cx: &mut Context<Self>) {
        let expanded = &mut self.browser_state(page).expanded;
        if !expanded.remove(&pack) {
            expanded.insert(pack);
        }
        cx.notify();
    }

    fn browser_toggle_pack(&mut self, page: BrowserPage, pack: &str, cx: &mut Context<Self>) {
        self.browser_selections(page).toggle_pack(pack);
        cx.notify();
    }

    fn browser_toggle_track(
        &mut self,
        page: BrowserPage,
        pack: &str,
        track: &str,
        all: &[String],
        cx: &mut Context<Self>,
    ) {
        self.browser_selections(page).toggle_track(pack, track, all);
        cx.notify();
    }

    /// Plays `index` of `tracks`, or toggles it when it is already current.
    fn browser_play(&mut self, tracks: Vec<TrackItem>, index: usize, cx: &mut Context<Self>) {
        let Some(chosen) = tracks.get(index) else {
            return;
        };
        let current = self
            .player
            .read(cx)
            .current_track()
            .is_some_and(|(track, _)| {
                track.path == chosen.path && track.position == chosen.position
            });
        if current {
            self.player.update(cx, |bar, cx| bar.toggle(cx));
            return;
        }
        let items = (0..tracks.len()).map(PlayItem::Track).collect();
        self.player.update(cx, |bar, cx| {
            bar.play_list(
                Playlist {
                    story: None,
                    sources: Arc::default(),
                    items,
                    tracks,
                },
                index,
                cx,
            );
        });
    }

    /// Shows a track the player is playing: its page, its pack open and the
    /// list scrolled to it.
    pub(super) fn reveal_track(&mut self, origin: TrackOrigin, cx: &mut Context<Self>) {
        match origin.page {
            BrowserPage::Voice => {
                let Some(character) = origin.character.clone() else {
                    return;
                };
                self.page = Page::Character;
                self.character.tab = super::character::CharTab::Voice;
                self.select_character(character, cx);
                self.character.tab = super::character::CharTab::Voice;
            }
            BrowserPage::Sounds => {
                self.page = Page::Sounds;
                if let Some(filter) = origin.filter
                    && self.sounds.filter != filter
                {
                    self.sounds.filter = filter;
                    self.sounds.selected.clear();
                    self.sounds.browser.reset();
                }
            }
        }
        let state = self.browser_state(origin.page);
        state.expanded.insert(origin.pack.clone());
        state.reveal = Some((origin.pack, Some(origin.track)));
        cx.notify();
    }

    /// Sources to export for a page's selection among `packs`, and the
    /// chosen stream positions of partly selected packs.
    pub(super) fn browser_export(
        &self,
        packs: &[BrowserPack],
        selections: &Selections,
        lang: LangFilter,
    ) -> (Vec<SourceInfo>, TrackChoice) {
        let mut sources = Vec::new();
        let mut tracks = TrackChoice::new();
        for pack in packs {
            let Some(selection) = selections.get(&pack.key) else {
                continue;
            };
            for source in pack
                .sources
                .iter()
                .filter_map(|&index| self.state.sources.get(index))
                .filter(|source| lang.accepts(source.language))
            {
                match selection {
                    PackSelection::All => sources.push(source.clone()),
                    PackSelection::Tracks(keys) => {
                        // The export job finds these keys in each file and
                        // reports the ones no file of the pack has.
                        sources.push(source.clone());
                        tracks.insert(source.path.clone(), keys.clone());
                    }
                }
            }
        }
        (sources, tracks)
    }
}

/// "N audio packs" with the English singular for one.
fn packs_text(count: usize) -> String {
    if count == 1 {
        tr!("1 个音频包", "1 audio pack").to_owned()
    } else {
        tr!("{} 个音频包", "{} audio packs", super::fmt_count(count))
    }
}

/// "N tracks" with the English singular for one.
pub fn tracks_text(count: usize) -> String {
    if count == 1 {
        tr!("1 条音轨", "1 track").to_owned()
    } else {
        tr!("{} 条音轨", "{} tracks", super::fmt_count(count))
    }
}

/// "N audio packs", "M tracks" or both, for a selection; a zero count is left out.
pub fn selection_text(selections: &Selections) -> String {
    let (packs, tracks) = selections.counts();
    if tracks == 0 {
        packs_text(packs)
    } else if packs == 0 {
        tracks_text(tracks)
    } else {
        format!("{} · {}", packs_text(packs), tracks_text(tracks))
    }
}

/// The selection bar's label.
pub fn selection_label(selections: &Selections) -> gpui::Div {
    div()
        .flex()
        .items_baseline()
        .gap(px(4.))
        .text_size(px(SIZE_BODY))
        .child(tr!("已选", "Selected"))
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child(selection_text(selections)),
        )
}

/// A checkbox with a third, partly checked state.
fn tri_check(state: CheckState) -> gpui::Div {
    match state {
        CheckState::All => check_glyph(true),
        CheckState::None => check_glyph(false).opacity(0.7),
        CheckState::Partial => div()
            .size(px(16.))
            .flex_shrink_0()
            .rounded(px(4.))
            .flex()
            .items_center()
            .justify_center()
            .bg(hsla(ACCENT_FILL))
            .child(
                div()
                    .w(px(8.))
                    .h(px(2.))
                    .rounded(px(1.))
                    .bg(hsla(TEXT_ON_ACCENT)),
            ),
    }
}

fn render_row(
    frame: &Rc<Frame>,
    index: usize,
    origin: &Rc<(TrackOrigin, String)>,
    view: &WeakEntity<EchoArchive>,
    _cx: &mut App,
) -> AnyElement {
    match frame.rows.get(index) {
        Some(Row::Section(title)) => div()
            .px(px(frame.pad))
            .h(px(SECTION_HEIGHT))
            .flex()
            .items_end()
            .pb(px(6.))
            .child(group_title(title.clone()))
            .into_any_element(),
        Some(Row::Pack(pack)) => render_pack_row(frame, *pack, view),
        Some(Row::Track(pack, track, ordinal, last)) => {
            render_track_row(frame, *pack, *track, (*ordinal, *last), origin, view)
        }
        Some(Row::Note(pack)) => {
            let text = match frame.open[*pack].as_ref().map(|open| &open.tracks) {
                Some(PackTracks::Failed(message)) => {
                    tr!("无法列出音轨：{}", "Cannot list the tracks: {}", message)
                }
                Some(PackTracks::Ready(_)) => tr!("没有音轨", "No tracks").to_owned(),
                _ => tr!("正在列出音轨…", "Listing tracks…").to_owned(),
            };
            card_row(
                frame.pad,
                true,
                div()
                    .h(px(NOTE_HEIGHT))
                    .ml(px(BAND_LEFT + BAND_PAD))
                    .flex()
                    .items_center()
                    .text_size(px(SIZE_CONTROL))
                    .text_color(hsla(TEXT_FAINT))
                    .child(one_line(text)),
            )
        }
        None => div().into_any_element(),
    }
}

/// Left edge of a track row's band inside the card, so the band's content
/// lines up with the pack row's checkbox.
const BAND_PAD: f32 = 8.;
const BAND_LEFT: f32 = ROW_INSET + CHEVRON_WIDTH + PACK_GAP - BAND_PAD;
/// Horizontal padding of a pack row (as `row_frame` lays it out).
const ROW_INSET: f32 = 14.;
/// Gap between a pack row's chevron and checkbox.
const PACK_GAP: f32 = 12.;
/// Right-hand columns of a pack row; the last one shares its right edge with
/// a track row's duration.
const STATUS_WIDTH: f32 = 132.;
const LANGUAGES_WIDTH: f32 = 72.;
const PACKAGING_WIDTH: f32 = 96.;
/// Gap under an open pack's card.
const CARD_GAP: f32 = 6.;

/// A row of an open pack's card below its header: the card background with
/// the guide line at the chevron's centre, square except the last row's
/// bottom corners.
fn card_row(pad: f32, last: bool, content: impl IntoElement) -> AnyElement {
    div()
        .px(px(pad))
        .when(last, |this| this.pb(px(CARD_GAP)))
        .child(
            div()
                .relative()
                .mx(px(-ROW_INSET))
                .bg(hsla(BG_PACK_CARD))
                .when(last, |this| this.rounded_b(px(10.)).pb(px(4.)))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(ROW_INSET + CHEVRON_WIDTH / 2.))
                        .w(px(1.))
                        .bg(hsla(DIVIDER)),
                )
                .child(content),
        )
        .into_any_element()
}

fn render_pack_row(frame: &Rc<Frame>, index: usize, view: &WeakEntity<EchoArchive>) -> AnyElement {
    let pack = &frame.packs[index];
    let opened = frame.open[index].as_ref();
    let state = frame.selections.state(&pack.key);
    let selected = state != CheckState::None;
    let status = pack.status;
    let status_color = match status {
        Some(RowStatus::Done | RowStatus::Reused | RowStatus::Tracks(_)) => SUCCESS_TEXT,
        Some(RowStatus::Failed) => DANGER,
        Some(RowStatus::Warning(_)) => WARNING,
        _ => TEXT_MUTED,
    };
    let matches = opened.and_then(|open| match (&open.tracks, open.matches) {
        (PackTracks::Ready(list), Some(count)) => Some(format!("{count}/{}", list.len())),
        _ => None,
    });
    let count = opened.and_then(|open| match &open.tracks {
        PackTracks::Ready(list) if open.matches.is_none() => Some(tracks_text(list.len())),
        _ => None,
    });
    let page = frame.page;
    let expand_key = pack.key.clone();
    let toggle_key = pack.key.clone();
    let expand_view = view.clone();
    let toggle_view = view.clone();
    let chevron = div()
        .id(SharedString::from(format!("pack-open-{}", pack.key)))
        .w(px(CHEVRON_WIDTH))
        .h(px(CHEVRON_WIDTH))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .hover(|style| style.bg(hsla(BG_BUTTON_HOVER)))
        .child(icon(
            if opened.is_some() {
                "app/chevron-down.svg"
            } else {
                "app/chevron-right.svg"
            },
            12.,
            TEXT_MUTED,
        ))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            let key = expand_key.clone();
            let _ = expand_view.update(cx, move |this, cx| {
                this.browser_toggle_expand(page, key, cx);
            });
        });
    let open = opened.is_some();
    div()
        .px(px(frame.pad))
        .child(
            row_frame(
                SharedString::from(format!("pack-{}", pack.key)),
                selected,
                frame.pack_height,
            )
            .gap(px(PACK_GAP))
            // An open pack is the top of its card: square bottom corners on
            // the card background.
            .when(open, |this| {
                this.rounded_b(px(0.)).when(!selected, |this| {
                    this.bg(hsla(BG_PACK_CARD))
                        .hover(|style| style.bg(hsla(BG_PACK_ROW_HOVER)))
                })
            })
            .child(chevron)
            .child(tri_check(state))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(SIZE_ROW_TITLE))
                            .font_weight(if selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .child(one_line(pack.title.clone())),
                    )
                    .child(mono_note(match &count {
                        Some(count) => format!("{} · {count}", pack.note),
                        None => pack.note.clone(),
                    })),
            )
            .children(matches.map(|text| {
                mono(
                    div()
                        .flex_shrink_0()
                        .px(px(8.))
                        .py(px(2.))
                        .rounded(px(8.))
                        .bg(hsla(BG_CHIP_ACTIVE))
                        .text_size(px(SIZE_MONO))
                        .text_color(hsla(TEXT)),
                )
                .child(text)
            }))
            // Right-aligned columns ending at the same edge as a track row's
            // duration, so pack and track rows read as one table.
            .child(
                div()
                    .w(px(STATUS_WIDTH))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(SIZE_CONTROL))
                    .text_color(hsla(status_color))
                    .children(status.map(|status| status.label())),
            )
            .child(
                div()
                    .w(px(LANGUAGES_WIDTH))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(SIZE_CONTROL))
                    .text_color(hsla(TEXT_MUTED))
                    .child(pack.languages.clone()),
            )
            .child(
                div()
                    .w(px(PACKAGING_WIDTH))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(SIZE_CONTROL))
                    .text_color(hsla(TEXT_FAINT))
                    .child(pack.packaging.clone()),
            )
            .on_click(move |_, _, cx| {
                let key = toggle_key.clone();
                let _ = toggle_view.update(cx, move |this, cx| {
                    this.browser_toggle_pack(page, &key, cx);
                });
            }),
        )
        .into_any_element()
}

/// The shown tracks of `pack` that `language` has, as a playlist, and the
/// place of track `clicked` (an index into the pack's tracks) in it.
fn playlist(
    frame: &Frame,
    pack: usize,
    language: Language,
    origin: &(TrackOrigin, String),
    clicked: usize,
) -> (Vec<TrackItem>, Option<usize>) {
    let Some(open) = frame.open[pack].as_ref() else {
        return (Vec::new(), None);
    };
    let PackTracks::Ready(list) = &open.tracks else {
        return (Vec::new(), None);
    };
    let listed = &frame.packs[pack];
    let items: Vec<(usize, TrackItem)> = open
        .shown
        .iter()
        .filter_map(|&index| {
            let track = &list[index];
            let (_, path, position) = track
                .plays
                .iter()
                .find(|(listed, _, _)| *listed == language)?;
            let item = TrackItem {
                path: path.clone(),
                position: *position,
                language,
                key: track.key.to_string(),
                pack_title: listed.title.clone(),
                origin_label: origin.1.clone(),
                origin: TrackOrigin {
                    pack: listed.key.clone(),
                    track: track.key.to_string(),
                    ..origin.0.clone()
                },
            };
            Some((index, item))
        })
        .collect();
    let at = items.iter().position(|(index, _)| *index == clicked);
    (items.into_iter().map(|(_, item)| item).collect(), at)
}

fn render_track_row(
    frame: &Rc<Frame>,
    pack: usize,
    index: usize,
    (ordinal, last): (usize, bool),
    origin: &Rc<(TrackOrigin, String)>,
    view: &WeakEntity<EchoArchive>,
) -> AnyElement {
    let listed = &frame.packs[pack];
    let Some(PackTracks::Ready(list)) = frame.open[pack].as_ref().map(|open| &open.tracks) else {
        return div().into_any_element();
    };
    let track = &list[index];
    let selected = frame.selections.is_track_selected(&listed.key, &track.key);
    let page = frame.page;
    let single = track.plays.len() == 1 && track.plays[0].0 == Language::Common;
    let buttons: Vec<AnyElement> = track
        .plays
        .iter()
        .filter(|(language, _, _)| frame.lang.accepts(*language))
        .map(|(language, path, position)| {
            let language = *language;
            let state = frame
                .playing
                .as_ref()
                .filter(|(playing, at, _)| playing == path && at == position)
                .map(|(_, _, state)| *state);
            let frame = frame.clone();
            let origin = origin.clone();
            let view = view.clone();
            voice_button(
                SharedString::from(format!(
                    "track-play-{}-{}-{index}",
                    listed.key,
                    language_label(language),
                )),
                if single { "" } else { language_label(language) },
                state,
            )
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                let (tracks, at) = playlist(&frame, pack, language, &origin, index);
                let Some(at) = at else {
                    return;
                };
                let _ = view.update(cx, move |this, cx| this.browser_play(tracks, at, cx));
            })
            .into_any_element()
        })
        .collect();
    let all = frame.open[pack]
        .as_ref()
        .map(|open| open.keys.clone())
        .unwrap_or_default();
    let pack_key = listed.key.clone();
    let track_key = track.key.to_string();
    let toggle_view = view.clone();
    let zebra = ordinal % 2 == 1;
    let playing_here = frame.playing.as_ref().is_some_and(|(path, position, _)| {
        track
            .plays
            .iter()
            .any(|(_, played, at)| played == path && at == position)
    });
    let band = div()
        .id(SharedString::from(format!("track-{}-{index}", listed.key)))
        .h(px(TRACK_HEIGHT))
        .ml(px(BAND_LEFT))
        .mr(px(ROW_INSET / 2.))
        .pl(px(BAND_PAD))
        .pr(px(ROW_INSET / 2.))
        .relative()
        .flex()
        .items_center()
        .gap(px(10.))
        .cursor_pointer()
        .when(selected, |this| this.bg(hsla(BG_SELECTED)))
        .when(!selected && zebra, |this| this.bg(hsla(BG_FIELD)))
        .when(!selected, |this| {
            this.hover(|style| style.bg(hsla(BG_PACK_ROW_HOVER)))
        })
        // The playing track: an accent bar at the band's left edge.
        .when(playing_here, |this| {
            this.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(8.))
                    .bottom(px(8.))
                    .w(px(3.))
                    .rounded(px(1.5))
                    .bg(hsla(ACCENT_FILL)),
            )
        })
        .child(check_glyph(selected).when(!selected, |this| this.opacity(0.7)))
        .child(
            div()
                .w(px(96.))
                .flex_shrink_0()
                .flex()
                .gap(px(4.))
                .children(buttons),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    mono(div().min_w_0().text_size(px(SIZE_MONO)).text_color(hsla(
                        if playing_here {
                            ACCENT
                        } else if selected {
                            TEXT
                        } else {
                            TEXT_SECONDARY
                        },
                    )))
                    .child(one_line(track.base.clone())),
                )
                .when(track.occurrence > 1, |this| {
                    this.child(
                        mono(
                            div()
                                .flex_shrink_0()
                                .px(px(5.))
                                .rounded(px(4.))
                                .bg(hsla(BG_CHIP))
                                .text_size(px(10.5))
                                .text_color(hsla(TEXT_FAINT)),
                        )
                        .child(format!("#{}", track.occurrence)),
                    )
                }),
        )
        .child(
            mono(
                div()
                    .w(px(52.))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(SIZE_MONO))
                    .text_color(hsla(TEXT_FAINT)),
            )
            .child(length_label(track.length)),
        )
        .on_click(move |_, _, cx| {
            let (pack, track, all) = (pack_key.clone(), track_key.clone(), all.clone());
            let _ = toggle_view.update(cx, move |this, cx| {
                this.browser_toggle_track(page, &pack, &track, &all, cx);
            });
        });
    card_row(frame.pad, last, band)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracks(path: &str, keys: &[&str]) -> Vec<Located> {
        keys.iter()
            .enumerate()
            .map(|(position, key)| ((*key).to_owned(), PathBuf::from(path), position))
            .collect()
    }

    #[test]
    fn union_lists_the_first_language_then_keys_only_later_ones_have() {
        let languages = [
            (Language::Cn, tracks("cn", &["A", "B", "C"])),
            (Language::Jp, tracks("jp", &["X", "b", "A", "Y"])),
            (Language::Common, tracks("common", &["Y", "Z"])),
        ];
        let union: Vec<(String, String)> = union_tracks(&languages)
            .into_iter()
            .map(|(key, path, _)| (key, path.to_string_lossy().into_owned()))
            .collect();
        let expected = [
            ("A", "cn"),
            ("B", "cn"),
            ("C", "cn"),
            ("X", "jp"),
            ("Y", "jp"),
            ("Z", "common"),
        ];
        assert_eq!(
            union,
            expected.map(|(key, path)| (key.to_owned(), path.to_owned()))
        );
    }

    #[test]
    fn union_keeps_every_occurrence_of_a_new_name() {
        let languages = [
            (Language::Cn, tracks("cn", &["A"])),
            (Language::Jp, tracks("jp", &["A", "H", "H #2"])),
        ];
        let keys: Vec<String> = union_tracks(&languages)
            .into_iter()
            .map(|(key, _, _)| key)
            .collect();
        assert_eq!(keys, ["A", "H", "H #2"]);
    }
}
