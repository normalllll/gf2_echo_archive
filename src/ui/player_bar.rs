//! The global player bar: transport, title, seekable waveform, volume and
//! output device. It is its own entity and the only view that asks for
//! animation frames, and only while a clip plays.

use super::{
    pack_browser::TrackOrigin,
    story::StoryData,
    theme::*,
    widgets::{icon, one_line},
};
use crate::{
    catalog::{Language, SourceInfo},
    player::{
        Clip,
        engine::{Engine, Output, default_device_name, output_devices},
        load::Loader,
        lookup::story_sources,
        peaks::{normalized, peaks},
    },
    roster::speakers::is_player_placeholder,
    settings::PlayerSettings,
    story::{Selection, link::Linked},
};
use gpui::{
    Anchor, AnyElement, App, Bounds, Context, EventEmitter, Focusable, FontWeight,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement, Styled, Task,
    WeakEntity, Window, anchored, canvas, deferred, div, point, prelude::FluentBuilder, px,
};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration,
};

pub const PLAYER_BAR_HEIGHT: f32 = 62.;
/// How often the output device is checked while nothing forces a rebuild.
const DEVICE_CHECK: Duration = Duration::from_secs(2);
/// How often the end of a clip is checked outside rendering.
const END_CHECK: Duration = Duration::from_millis(50);
const WAVE_BAR: f32 = 2.;
const WAVE_STEP: f32 = 3.;
const VOLUME_WIDTH: f32 = 84.;

/// One voice slot of one story line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoryVoiceKey {
    /// Search position of the line.
    pub position: usize,
    pub language: &'static str,
    pub variant: &'static str,
}

/// What can be played.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayItem {
    Story(StoryVoiceKey),
    /// A pack track: index into the playlist's `tracks`.
    Track(usize),
}

/// One track of an audio pack and where it is listed.
#[derive(Clone, Debug)]
pub struct TrackItem {
    pub path: PathBuf,
    /// Stream position (0-based) in the pack at `path`.
    pub position: usize,
    pub language: Language,
    pub key: String,
    pub pack_title: String,
    /// The character or the category the pack is listed under.
    pub origin_label: String,
    pub origin: TrackOrigin,
}

/// The list playback walks with previous / next and autoplay.
pub struct Playlist {
    /// Story data for story items.
    pub story: Option<Arc<StoryData>>,
    pub sources: Arc<Vec<SourceInfo>>,
    pub items: Vec<PlayItem>,
    pub tracks: Vec<TrackItem>,
}

/// Where the current item is shown, for the title link.
pub enum Reveal {
    /// Search position of a story line.
    Story(usize),
    Track(TrackOrigin),
}

/// Play state of an item as rows and the drawer show it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ItemState {
    Playing,
    /// Current item, paused, ended or still loading.
    Current,
}

pub enum PlayerEvent {
    /// The current item or play / pause state changed.
    Changed,
    SettingsChanged(PlayerSettings),
    /// The title was clicked: show where the current item comes from.
    Reveal(Reveal),
}

#[derive(Clone, PartialEq)]
enum Status {
    Idle,
    Loading,
    Ready,
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Seek,
    Volume,
}

/// Devices listed in the open menu.
struct DeviceMenu {
    devices: Option<Vec<String>>,
    default: Option<String>,
}

/// Work shared with the background loader.
struct Background {
    loader: Arc<Loader>,
    /// The last book linked for voice lookup.
    linked: Mutex<Option<(usize, Arc<Linked>)>>,
}

pub struct PlayerBar {
    engine: Engine,
    background: Arc<Background>,
    settings: PlayerSettings,
    playlist: Option<Rc<Playlist>>,
    index: Option<usize>,
    status: Status,
    /// Bumped by every load request; stale results are dropped.
    generation: u64,
    load: Option<Task<()>>,
    reopen: Option<Task<()>>,
    _watch: Task<()>,
    _end_watch: Task<()>,
    menu: Option<DeviceMenu>,
    drag: Option<Drag>,
    /// Seek preview while dragging, 0 to 1.
    seek_preview: Option<f32>,
    wave_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    volume_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Waveform buckets of a clip: (clip id, bucket count, buckets).
    peaks: Rc<RefCell<Option<PeaksCache>>>,
    /// The end of the current clip was reported to listeners.
    end_reported: bool,
}

/// Waveform buckets of a clip: (clip id, bucket count, buckets).
type PeaksCache = (u64, usize, Rc<Vec<f32>>);

impl EventEmitter<PlayerEvent> for PlayerBar {}

impl PlayerBar {
    pub fn new(settings: PlayerSettings, cx: &mut Context<Self>) -> Self {
        let engine = Engine::new(gain_of(&settings));
        let watch = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(DEVICE_CHECK).await;
                let Ok(check) = this.update(cx, |bar, _| bar.device_check()) else {
                    break;
                };
                let rebuild = match check {
                    DeviceCheck::Nothing => false,
                    DeviceCheck::Rebuild => true,
                    DeviceCheck::Default(current) => {
                        let name = cx
                            .background_executor()
                            .spawn(async move { default_device_name() })
                            .await;
                        name.is_some_and(|name| name != current)
                    }
                };
                if rebuild && this.update(cx, |bar, cx| bar.reopen(cx)).is_err() {
                    break;
                }
            }
        });
        // Ends are also caught here, because a minimized or hidden window
        // does not render, and autoplay must go on while it is not shown.
        let end_watch = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(END_CHECK).await;
                if this.update(cx, |bar, cx| bar.handle_end(cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            engine,
            background: Arc::new(Background {
                loader: Arc::new(Loader::default()),
                linked: Mutex::new(None),
            }),
            settings,
            playlist: None,
            index: None,
            status: Status::Idle,
            generation: 0,
            load: None,
            reopen: None,
            _watch: watch,
            _end_watch: end_watch,
            menu: None,
            drag: None,
            seek_preview: None,
            wave_bounds: Rc::new(Cell::new(None)),
            volume_bounds: Rc::new(Cell::new(None)),
            peaks: Rc::new(RefCell::new(None)),
            end_reported: false,
        }
    }

    /// A clip that ended moves on, or stops at its end.
    fn handle_end(&mut self, cx: &mut Context<Self>) {
        if self.status != Status::Ready || !self.engine.ended() || self.drag.is_some() {
            return;
        }
        let next = self.index.map(|index| index + 1);
        let has_next = next
            .zip(self.playlist.as_ref())
            .is_some_and(|(next, playlist)| next < playlist.items.len());
        if self.settings.autoplay_next && has_next {
            if let Some(next) = next {
                self.play_index(next, 0., false, cx);
            }
        } else if !self.end_reported {
            // Reported once per end, so rows drop their playing state.
            self.end_reported = true;
            cx.emit(PlayerEvent::Changed);
            cx.notify();
        }
    }

    /// Plays `index` of `playlist`; previous / next walk the list.
    pub fn play_list(&mut self, playlist: Playlist, index: usize, cx: &mut Context<Self>) {
        if index >= playlist.items.len() {
            return;
        }
        self.playlist = Some(Rc::new(playlist));
        self.play_index(index, 0., false, cx);
    }

    /// State of `item` if it is the current one.
    pub fn item_state(&self, item: PlayItem) -> Option<ItemState> {
        (self.current_item()? == item).then(|| {
            if self.is_playing() {
                ItemState::Playing
            } else {
                ItemState::Current
            }
        })
    }

    /// The current item and whether it is audibly playing (or about to).
    pub fn now_playing(&self) -> Option<(PlayItem, bool)> {
        Some((self.current_item()?, self.is_playing()))
    }

    /// The current pack track and its state.
    pub fn current_track(&self) -> Option<(&TrackItem, ItemState)> {
        let PlayItem::Track(index) = self.current_item()? else {
            return None;
        };
        let track = self.playlist.as_ref()?.tracks.get(index)?;
        let state = if self.is_playing() {
            ItemState::Playing
        } else {
            ItemState::Current
        };
        Some((track, state))
    }

    /// The pack loader shared with track listing.
    pub fn loader(&self) -> Arc<Loader> {
        self.background.loader.clone()
    }

    /// Asks the page to show where the current item comes from.
    fn reveal(&mut self, cx: &mut Context<Self>) {
        let Some(item) = self.current_item() else {
            return;
        };
        let reveal = match item {
            PlayItem::Story(key) => Reveal::Story(key.position),
            PlayItem::Track(index) => {
                let Some(track) = self
                    .playlist
                    .as_ref()
                    .and_then(|list| list.tracks.get(index))
                else {
                    return;
                };
                Reveal::Track(track.origin.clone())
            }
        };
        cx.emit(PlayerEvent::Reveal(reveal));
    }

    /// Play or pause the current item; replays one that ended.
    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        match self.status {
            Status::Ready => {
                if self.engine.ended() {
                    self.engine.seek(0);
                    self.engine.set_paused(false);
                    self.end_reported = false;
                } else {
                    self.engine.set_paused(!self.engine.paused());
                }
            }
            Status::Failed(_) => {
                if let Some(index) = self.index {
                    self.play_index(index, 0., false, cx);
                }
                return;
            }
            Status::Idle | Status::Loading => return,
        }
        self.changed(cx);
    }

    pub fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let (Some(index), Some(playlist)) = (self.index, &self.playlist) else {
            return;
        };
        let target = index as isize + delta;
        if (0..playlist.items.len() as isize).contains(&target) {
            self.play_index(target as usize, 0., false, cx);
        }
    }

    fn current_item(&self) -> Option<PlayItem> {
        Some(*self.playlist.as_ref()?.items.get(self.index?)?)
    }

    fn is_playing(&self) -> bool {
        match self.status {
            Status::Loading => true,
            Status::Ready => !self.engine.paused() && !self.engine.ended(),
            _ => false,
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(PlayerEvent::Changed);
        cx.notify();
    }

    fn settings_changed(&mut self, cx: &mut Context<Self>) {
        self.engine.set_gain(gain_of(&self.settings));
        cx.emit(PlayerEvent::SettingsChanged(self.settings.clone()));
        cx.notify();
    }

    /// Loads item `index` on a background thread and plays it from `start`
    /// seconds, opening the output stream first when there is none.
    fn play_index(&mut self, index: usize, start: f64, paused: bool, cx: &mut Context<Self>) {
        let Some(playlist) = self.playlist.clone() else {
            return;
        };
        let Some(&item) = playlist.items.get(index) else {
            return;
        };
        self.generation += 1;
        let generation = self.generation;
        self.index = Some(index);
        self.status = Status::Loading;
        self.engine.stop();
        self.end_reported = false;
        self.seek_preview = None;
        self.changed(cx);

        let opener = self
            .engine
            .output()
            .is_none()
            .then(|| (self.engine.opener(), self.settings.output_device.clone()));
        let rate = self.engine.output().map(|output| output.sample_rate);
        let opened_for = self.settings.output_device.clone();
        let background = self.background.clone();
        let story = playlist.story.clone();
        let sources = playlist.sources.clone();
        let track = match item {
            PlayItem::Track(track) => playlist
                .tracks
                .get(track)
                .map(|track| (track.path.clone(), track.position)),
            PlayItem::Story(_) => None,
        };
        let work = cx.background_executor().spawn(async move {
            let opened = opener.map(|(opener, device)| opener.open(device.as_deref()));
            let rate = match (&opened, rate) {
                (Some(Ok(output)), _) => output.sample_rate,
                (None, Some(rate)) => rate,
                _ => return (opened, Err(no_output())),
            };
            let clip = match (item, &story, track) {
                (PlayItem::Story(key), Some(story), _) => {
                    load_story_voice(&background, story, &sources, key, rate)
                }
                (PlayItem::Track(_), _, Some((path, position))) => background
                    .loader
                    .clip(&path, position, rate)
                    .map_err(|error| format!("{error:#}")),
                _ => Err(tr!("找不到这条音轨", "Track not found").to_owned()),
            };
            (opened, clip)
        });
        self.load = Some(cx.spawn(async move |this, cx| {
            let (opened, clip) = work.await;
            let _ = this.update(cx, |bar, cx| {
                // A stream opened for a stale request is still worth keeping.
                let open_error = match opened {
                    Some(Ok(output)) => {
                        // Only for the device still chosen; otherwise it is dropped.
                        if bar.engine.output().is_none() && bar.settings.output_device == opened_for
                        {
                            bar.install_output(output, cx);
                        }
                        None
                    }
                    Some(Err(error)) => Some(error),
                    None => None,
                };
                if bar.generation != generation {
                    return;
                }
                let result = match (open_error, clip) {
                    (Some(error), _) => Err(tr!(
                        "无法打开音频输出：{}",
                        "Cannot open the audio output: {}",
                        error
                    )),
                    (_, Err(message)) => Err(message),
                    (_, Ok(clip)) => match bar.engine.output().map(|output| output.sample_rate) {
                        None => Err(no_output()),
                        // The device changed rate while this clip decoded.
                        Some(rate) if rate != clip.sample_rate => {
                            bar.play_index(index, start, paused, cx);
                            return;
                        }
                        Some(_) => Ok(clip),
                    },
                };
                match result {
                    Ok(clip) => {
                        let start = (start * f64::from(clip.sample_rate)) as u64;
                        bar.engine.play(clip, start, paused);
                        bar.status = Status::Ready;
                    }
                    Err(message) => bar.status = Status::Failed(message),
                }
                bar.changed(cx);
            });
        }));
    }

    fn device_check(&mut self) -> DeviceCheck {
        self.engine.tidy();
        let Some(output) = self.engine.output() else {
            return DeviceCheck::Nothing;
        };
        if self.engine.failed() {
            DeviceCheck::Rebuild
        } else if self.settings.output_device.is_none() || output.missing {
            DeviceCheck::Default(output.device_name.clone())
        } else {
            DeviceCheck::Nothing
        }
    }

    /// Rebuilds the output stream on the chosen device, keeping playback.
    /// The latest request wins: a pending reopen is replaced, and dropping its
    /// task drops whatever stream it opened.
    fn reopen(&mut self, cx: &mut Context<Self>) {
        let opener = self.engine.opener();
        let device = self.settings.output_device.clone();
        let requested = device.clone();
        let work = cx
            .background_executor()
            .spawn(async move { opener.open(device.as_deref()) });
        self.reopen = Some(cx.spawn(async move |this, cx| {
            let opened = work.await;
            let _ = this.update(cx, |bar, cx| {
                if bar.settings.output_device != requested {
                    return;
                }
                bar.reopen = None;
                match opened {
                    Ok(output) => bar.install_output(output, cx),
                    Err(error) => {
                        bar.engine.close();
                        bar.engine.stop();
                        if matches!(bar.status, Status::Ready | Status::Loading) {
                            bar.status = Status::Failed(tr!(
                                "无法打开音频输出：{}",
                                "Cannot open the audio output: {}",
                                error
                            ));
                        }
                        bar.changed(cx);
                    }
                }
            });
        }));
    }

    fn install_output(&mut self, output: Output, cx: &mut Context<Self>) {
        // Clips are resampled for one rate; another rate needs a new decode.
        if let Some(resume) = self.engine.install(output)
            && let Some(index) = self.index
        {
            self.play_index(index, resume.seconds, resume.paused, cx);
        }
        cx.notify();
    }

    fn choose_device(&mut self, device: Option<String>, cx: &mut Context<Self>) {
        let default = self.menu.take().and_then(|menu| menu.default);
        if self.settings.output_device == device {
            cx.notify();
            return;
        }
        // The open stream already plays on the device this choice resolves
        // to (the default chosen by name, or "system default" while that
        // device is in use). Opening the same endpoint again can fail while
        // the old stream holds it, so only the setting changes.
        let resolved = device.clone().or(default);
        let same_device = self.engine.output().is_some_and(|output| {
            !output.missing && resolved.as_deref() == Some(output.device_name.as_str())
        });
        self.settings.output_device = device;
        self.settings_changed(cx);
        if self.engine.output().is_some() && !same_device {
            self.reopen(cx);
        }
    }

    fn open_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.is_some() {
            self.menu = None;
            cx.notify();
            return;
        }
        self.menu = Some(DeviceMenu {
            devices: None,
            default: None,
        });
        let work = cx
            .background_executor()
            .spawn(async move { (output_devices(), default_device_name()) });
        cx.spawn(async move |this, cx| {
            let (devices, default) = work.await;
            let _ = this.update(cx, |bar, cx| {
                if let Some(menu) = &mut bar.menu {
                    menu.devices = Some(devices);
                    menu.default = default;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn total_frames(&self) -> Option<(u64, u32)> {
        let current = self.engine.current()?;
        Some((current.clip.frames(), current.clip.sample_rate))
    }

    fn seek_to(&mut self, fraction: f32, cx: &mut Context<Self>) {
        if let Some((frames, _)) = self.total_frames() {
            let target = (frames as f64 * f64::from(fraction.clamp(0., 1.))) as u64;
            if self.engine.ended() {
                self.engine.set_paused(false);
            }
            self.engine.seek(target);
            self.end_reported = false;
            self.changed(cx);
        }
    }

    /// Applies a volume while dragging; the setting is saved when the drag ends.
    fn set_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        self.settings.volume = volume.clamp(0., 1.);
        self.settings.muted = false;
        self.engine.set_gain(gain_of(&self.settings));
        cx.notify();
    }

    fn fraction_in(bounds: &Rc<Cell<Option<Bounds<Pixels>>>>, x: Pixels) -> Option<f32> {
        let bounds = bounds.get()?;
        let width = f32::from(bounds.size.width);
        (width > 0.).then(|| (f32::from(x - bounds.origin.x) / width).clamp(0., 1.))
    }

    fn drag_to(&mut self, x: Pixels, cx: &mut Context<Self>) {
        match self.drag {
            Some(Drag::Seek) => {
                self.seek_preview = Self::fraction_in(&self.wave_bounds, x);
                cx.notify();
            }
            Some(Drag::Volume) => {
                if let Some(fraction) = Self::fraction_in(&self.volume_bounds, x) {
                    self.set_volume(fraction, cx);
                }
            }
            None => {}
        }
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(Drag::Seek) => {
                if let Some(fraction) = self.seek_preview.take() {
                    self.seek_to(fraction, cx);
                }
            }
            Some(Drag::Volume) => self.settings_changed(cx),
            None => {}
        }
    }

    /// Title and source lines of the current item.
    fn labels(&self) -> Option<(String, String)> {
        let playlist = self.playlist.as_ref()?;
        match self.current_item()? {
            PlayItem::Track(index) => {
                let track = playlist.tracks.get(index)?;
                let language = match track.language {
                    Language::Cn => "CN",
                    Language::Jp => "JP",
                    Language::Common => tr!("通用", "Common"),
                };
                Some((
                    track.key.clone(),
                    format!("{language} · {} · {}", track.pack_title, track.origin_label),
                ))
            }
            PlayItem::Story(key) => {
                let story = playlist.story.as_ref()?;
                let entry = story.search.get(key.position)?;
                let script = &story.books[entry.book].label;
                let commander = entry.name.as_deref().is_some_and(is_player_placeholder);
                Some((
                    tr!(
                        "第 {} 行 · {}",
                        "Line {} · {}",
                        entry.row,
                        entry.speaker.label()
                    ),
                    format!(
                        "{}{} · {script}",
                        key.language,
                        slot_suffix(key.variant, commander)
                    ),
                ))
            }
        }
    }
}

enum DeviceCheck {
    Nothing,
    Rebuild,
    /// Following the default device, currently this one.
    Default(String),
}

fn no_output() -> String {
    tr!("没有可用的音频输出", "No audio output is available").to_owned()
}

fn gain_of(settings: &PlayerSettings) -> f32 {
    if settings.muted {
        0.
    } else {
        settings.volume.clamp(0., 1.)
    }
}

/// ` 男` / ` 女` for the commander's slots, ` 备` for another alternate.
pub fn slot_suffix(variant: &str, commander: bool) -> &'static str {
    match (variant, commander) {
        ("default", true) => tr!(" 男", " male"),
        ("default", false) => "",
        (_, true) => tr!(" 女", " female"),
        (_, false) => tr!("备", " alt"),
    }
}

/// Finds a story voice's pack and stream and decodes it at `rate`.
fn load_story_voice(
    background: &Background,
    story: &StoryData,
    sources: &[SourceInfo],
    key: StoryVoiceKey,
    rate: u32,
) -> Result<Arc<Clip>, String> {
    let unavailable = || tr!("找不到这句台词的语音", "No voice found for this line").to_owned();
    let entry = story.search.get(key.position).ok_or_else(unavailable)?;
    let linked = {
        let mut cached = background.linked.lock().unwrap_or_else(|e| e.into_inner());
        match &*cached {
            Some((book, linked)) if *book == entry.book => linked.clone(),
            _ => {
                let linked = Arc::new(
                    story
                        .index
                        .link(&Selection::Script(story.books[entry.book].book.clone())),
                );
                *cached = Some((entry.book, linked.clone()));
                linked
            }
        }
    };
    let line = linked
        .lines
        .iter()
        .find(|line| line.identity.row == entry.row)
        .ok_or_else(unavailable)?;
    let voice = line
        .voices
        .iter()
        .find(|voice| voice.language == key.language && voice.variant == key.variant)
        .ok_or_else(unavailable)?;
    let (Some(bank), Some(cue)) = (&voice.bank, &voice.cue) else {
        return Err(unavailable());
    };
    let packs: Vec<PathBuf> = story_sources(sources, bank, key.language)
        .into_iter()
        .map(|index| sources[index].path.clone())
        .filter(|path| path.is_file())
        .collect();
    if packs.is_empty() {
        return Err(tr!(
            "语音包 {} 不在游戏目录中（可能尚未下载）",
            "Voice pack {} is not in the game folder (it may not be downloaded)",
            bank
        ));
    }
    let (path, position) = background
        .loader
        .find_cue(&packs, cue)
        .map_err(|error| format!("{error:#}"))?
        .ok_or_else(|| tr!("语音包 {} 中没有 {}", "{} has no cue {}", bank, cue))?;
    background
        .loader
        .clip(&path, position, rate)
        .map_err(|error| format!("{error:#}"))
}

fn time_label(frames: u64, rate: u32) -> String {
    super::widgets::clock_label(frames as f64 / f64::from(rate.max(1)))
}

/// Round play / pause control used by rows and the drawer.
pub fn voice_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    state: Option<ItemState>,
) -> gpui::Stateful<gpui::Div> {
    let playing = state == Some(ItemState::Playing);
    let current = state.is_some();
    div()
        .id(id)
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(4.))
        .h(px(22.))
        .pl(px(6.))
        .pr(px(8.))
        .rounded(px(11.))
        .cursor_pointer()
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .when(current, |this| {
            this.bg(hsla(ACCENT_FILL)).text_color(hsla(TEXT_ON_ACCENT))
        })
        .when(!current, |this| {
            this.bg(hsla(BG_PLAY_BUTTON))
                .text_color(hsla(TEXT_MUTED))
                .hover(|style| style.bg(hsla(BG_PLAY_BUTTON_HOVER)).text_color(hsla(TEXT)))
        })
        .child(icon(
            if playing {
                "app/pause.svg"
            } else {
                "app/play.svg"
            },
            11.,
            if current { TEXT_ON_ACCENT } else { TEXT_MUTED },
        ))
        .child(label.into())
}

fn round_button(
    id: &'static str,
    path: &'static str,
    size: f32,
    enabled: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .size(px(size))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .when(enabled, |this| {
            this.cursor_pointer()
                .hover(|style| style.bg(hsla(BG_BUTTON_HOVER)))
        })
        .child(icon(
            path,
            size * 0.5,
            if enabled { TEXT } else { TEXT_DISABLED },
        ))
}

impl PlayerBar {
    fn render_waveform(&self, progress: Option<f32>, cx: &mut Context<Self>) -> AnyElement {
        let clip = self.engine.current().map(|current| current.clip.clone());
        let cache = self.peaks.clone();
        let bounds_out = self.wave_bounds.clone();
        let enabled = clip.is_some();
        div()
            .id("player-wave")
            .flex_1()
            .min_w(px(80.))
            .h(px(34.))
            .when(enabled, |this| this.cursor_pointer())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|bar, event: &MouseDownEvent, _, cx| {
                    if bar.engine.current().is_some() {
                        bar.drag = Some(Drag::Seek);
                        bar.seek_preview = Self::fraction_in(&bar.wave_bounds, event.position.x);
                        cx.notify();
                    }
                }),
            )
            .child(
                canvas(
                    move |bounds, _, _| {
                        bounds_out.set(Some(bounds));
                        bounds
                    },
                    move |bounds: Bounds<Pixels>, _, window, _| {
                        let width = f32::from(bounds.size.width);
                        let height = f32::from(bounds.size.height);
                        let middle = height / 2.;
                        let count = (width / WAVE_STEP).floor().max(1.) as usize;
                        let buckets = clip.as_ref().map(|clip| {
                            let address = clip.id;
                            let mut cache = cache.borrow_mut();
                            match &*cache {
                                Some((cached, cached_count, buckets))
                                    if *cached == address && *cached_count == count =>
                                {
                                    buckets.clone()
                                }
                                _ => {
                                    let buckets = Rc::new(normalized(&peaks(
                                        &clip.samples,
                                        clip.channels,
                                        count,
                                    )));
                                    *cache = Some((address, count, buckets.clone()));
                                    buckets
                                }
                            }
                        });
                        let played_until = progress.map_or(-1., |p| p * width);
                        for index in 0..count {
                            let x = index as f32 * WAVE_STEP;
                            let amplitude = buckets
                                .as_ref()
                                .and_then(|buckets| buckets.get(index).copied())
                                .unwrap_or(0.);
                            let bar = (amplitude * (height - 4.)).max(2.);
                            let color = if x < played_until {
                                ACCENT
                            } else if enabled {
                                SEPARATOR_TEXT
                            } else {
                                BG_TRACK
                            };
                            window.paint_quad(gpui::fill(
                                Bounds::new(
                                    bounds.origin + point(px(x), px(middle - bar / 2.)),
                                    gpui::size(px(WAVE_BAR), px(bar)),
                                ),
                                hsla(color),
                            ));
                        }
                        if progress.is_some() {
                            let x = played_until.clamp(0., width - 1.5);
                            window.paint_quad(gpui::fill(
                                Bounds::new(
                                    bounds.origin + point(px(x), px(0.)),
                                    gpui::size(px(1.5), px(height)),
                                ),
                                hsla(TEXT_STRONG),
                            ));
                        }
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }

    fn render_volume(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = self.settings.muted;
        let level = if muted { 0. } else { self.settings.volume };
        let bounds_out = self.volume_bounds.clone();
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.))
            .child(
                round_button(
                    // A new id per state: an open tooltip is rebuilt with the new text.
                    if muted {
                        "player-unmute"
                    } else {
                        "player-mute"
                    },
                    if muted || self.settings.volume <= 0. {
                        "app/volume-mute.svg"
                    } else {
                        "app/volume.svg"
                    },
                    30.,
                    true,
                )
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(if muted {
                        tr!("取消静音", "Unmute")
                    } else {
                        tr!("静音", "Mute")
                    })
                    .build(window, cx)
                })
                .on_click(cx.listener(|bar, _, _, cx| {
                    bar.settings.muted = !bar.settings.muted;
                    bar.settings_changed(cx);
                })),
            )
            .child(
                div()
                    .id("player-volume")
                    .w(px(VOLUME_WIDTH))
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|bar, event: &MouseDownEvent, _, cx| {
                            bar.drag = Some(Drag::Volume);
                            bar.drag_to(event.position.x, cx);
                        }),
                    )
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(4.))
                            .rounded(px(2.))
                            .bg(hsla(BG_TRACK))
                            .child(
                                canvas(
                                    move |bounds, _, _| bounds_out.set(Some(bounds)),
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .size_full(),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .top_0()
                                    .h_full()
                                    .w(gpui::relative(level))
                                    .rounded(px(2.))
                                    .bg(hsla(if muted { TEXT_DISABLED } else { ACCENT })),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(px(-4.))
                                    .left(px(level * VOLUME_WIDTH - 6.))
                                    .size(px(12.))
                                    .rounded_full()
                                    .bg(hsla(TEXT_STRONG)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let chosen = self.settings.output_device.clone();
        let missing = self.engine.output().is_some_and(|output| output.missing)
            || chosen.as_ref().is_some_and(|name| {
                menu.devices
                    .as_ref()
                    .is_some_and(|devices| !devices.contains(name))
            });
        let item = |id: SharedString, label: String, note: Option<String>, checked: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(10.))
                .py(px(7.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|style| style.bg(hsla(BG_HOVER)))
                .child(div().w(px(14.)).flex_shrink_0().when(checked, |this| {
                    this.child(icon("app/check-bold.svg", 13., ACCENT))
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(one_line(label).text_size(px(SIZE_CONTROL)))
                        .children(note.map(|note| {
                            one_line(note)
                                .text_size(px(11.))
                                .text_color(hsla(TEXT_FAINT))
                        })),
                )
        };
        let default_note = match (&menu.default, menu.devices.is_some()) {
            (Some(name), _) => Some(name.clone()),
            (None, true) => Some(tr!("没有默认设备", "No default device").to_owned()),
            (None, false) => None,
        };
        let mut rows: Vec<AnyElement> = vec![
            item(
                "device-default".into(),
                tr!("系统默认", "System default").to_owned(),
                default_note,
                chosen.is_none(),
            )
            .on_click(cx.listener(|bar, _, _, cx| bar.choose_device(None, cx)))
            .into_any_element(),
        ];
        if let (Some(name), true) = (&chosen, missing) {
            rows.push(
                div()
                    .px(px(10.))
                    .py(px(6.))
                    .text_size(px(11.))
                    .text_color(hsla(WARNING))
                    .child(tr!(
                        "{} 不可用，正在使用系统默认设备",
                        "{} is unavailable; using the system default",
                        name
                    ))
                    .into_any_element(),
            );
        }
        match &menu.devices {
            None => rows.push(
                div()
                    .px(px(10.))
                    .py(px(7.))
                    .text_size(px(SIZE_CONTROL))
                    .text_color(hsla(TEXT_FAINT))
                    .child(tr!("正在列出设备…", "Listing devices…"))
                    .into_any_element(),
            ),
            Some(devices) => {
                for (index, name) in devices.iter().enumerate() {
                    let checked = chosen.as_ref() == Some(name);
                    let pick = name.clone();
                    rows.push(
                        item(
                            SharedString::from(format!("device-{index}")),
                            name.clone(),
                            None,
                            checked,
                        )
                        .on_click(cx.listener(move |bar, _, _, cx| {
                            bar.choose_device(Some(pick.clone()), cx)
                        }))
                        .into_any_element(),
                    );
                }
            }
        }
        Some(
            deferred(
                anchored()
                    .anchor(Anchor::BottomRight)
                    .snap_to_window()
                    .child(
                        div()
                            .id("device-menu")
                            // A deferred overlay inherits no text style from the bar.
                            .text_color(hsla(TEXT))
                            .occlude()
                            .mb(px(8.))
                            .w(px(300.))
                            .max_h(px(360.))
                            .overflow_y_scroll()
                            .p(px(6.))
                            .rounded(px(10.))
                            .bg(hsla(BG_DIALOG))
                            .border_1()
                            .border_color(hsla(DIVIDER))
                            .shadow_lg()
                            .child(
                                div()
                                    .px(px(10.))
                                    .py(px(6.))
                                    .text_size(px(SIZE_GROUP))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(hsla(TEXT_FAINT))
                                    .child(tr!("输出设备", "Output device")),
                            )
                            .children(rows)
                            .on_mouse_down_out(cx.listener(|bar, _, _, cx| {
                                bar.menu = None;
                                cx.notify();
                            })),
                    ),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }
}

impl Render for PlayerBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.engine.failed() && self.reopen.is_none() {
            self.reopen(cx);
        }
        self.handle_end(cx);
        let playing = self.is_playing();
        // Frames only while a stream exists and a clip is audibly advancing.
        if self.status == Status::Ready
            && self.engine.output().is_some()
            && !self.engine.paused()
            && !self.engine.ended()
        {
            window.request_animation_frame();
        }

        let total = self.total_frames();
        let position = match (self.engine.position(), total) {
            (Some(frame), Some((frames, _))) => Some(frame.min(frames)),
            _ => None,
        };
        let progress = match (self.seek_preview, position, total) {
            (Some(preview), _, _) => Some(preview),
            (None, Some(frame), Some((frames, _))) if frames > 0 => {
                Some(frame as f32 / frames as f32)
            }
            _ => None,
        };
        let (current_label, total_label) = match total {
            Some((frames, rate)) => {
                let shown = progress.map_or(0, |p| (p as f64 * frames as f64) as u64);
                (time_label(shown, rate), time_label(frames, rate))
            }
            None => ("0:00".to_owned(), "0:00".to_owned()),
        };

        let has_list = self.playlist.is_some() && self.index.is_some();
        let can_previous = has_list && self.index.is_some_and(|index| index > 0);
        let can_next = has_list
            && self
                .index
                .zip(self.playlist.as_ref())
                .is_some_and(|(index, playlist)| index + 1 < playlist.items.len());
        let idle = self.status == Status::Idle;
        let (title, source) = self.labels().unzip();
        let failed_frames = self
            .engine
            .current()
            .map_or(0, |current| current.clip.failed_frames);
        let note = match &self.status {
            Status::Failed(message) => Some((message.clone(), WARNING)),
            Status::Loading => Some((tr!("正在载入…", "Loading…").to_owned(), TEXT_FAINT)),
            Status::Ready if failed_frames > 0 => Some((
                tr!(
                    "{} 帧无法解码，已静音",
                    "{} frames could not be decoded and are silent",
                    failed_frames
                ),
                WARNING,
            )),
            _ => None,
        };
        let autoplay = self.settings.autoplay_next;

        let transport = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(4.))
            .child(
                round_button("player-previous", "app/previous.svg", 32., can_previous)
                    .when(can_previous, |this| {
                        this.on_click(cx.listener(|bar, _, _, cx| bar.step(-1, cx)))
                    }),
            )
            .child(
                div()
                    .id("player-toggle")
                    .size(px(38.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .when(!idle, |this| {
                        this.bg(hsla(ACCENT_FILL))
                            .cursor_pointer()
                            .hover(|style| style.bg(hsla(ACCENT_FILL_HOVER)))
                    })
                    .when(idle, |this| this.bg(hsla(BG_BUTTON)))
                    .child(icon(
                        if playing {
                            "app/pause.svg"
                        } else {
                            "app/play.svg"
                        },
                        16.,
                        if idle { TEXT_DISABLED } else { TEXT_ON_ACCENT },
                    ))
                    .on_click(cx.listener(|bar, _, _, cx| bar.toggle(cx))),
            )
            .child(
                round_button("player-next", "app/next.svg", 32., can_next).when(can_next, |this| {
                    this.on_click(cx.listener(|bar, _, _, cx| bar.step(1, cx)))
                }),
            );

        let titles = div()
            .w(px(230.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(2.))
            .min_w_0()
            .child(
                div()
                    .id("player-title")
                    .min_w_0()
                    .child(
                        one_line(
                            title.unwrap_or_else(|| tr!("未在播放", "Not playing").to_owned()),
                        )
                        .text_size(px(SIZE_CONTROL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(hsla(if idle {
                            TEXT_DISABLED
                        } else {
                            TEXT
                        })),
                    )
                    .when(!idle, |this| {
                        this.cursor_pointer()
                            .tooltip(|window, cx| {
                                gpui_component::tooltip::Tooltip::new(tr!(
                                    "显示出处",
                                    "Show where it comes from"
                                ))
                                .build(window, cx)
                            })
                            .on_click(cx.listener(|bar, _, _, cx| bar.reveal(cx)))
                    }),
            )
            .children(match note {
                Some((text, color)) => Some(
                    one_line(text)
                        .text_size(px(11.))
                        .text_color(hsla(color))
                        .into_any_element(),
                ),
                None => source.map(|source| {
                    one_line(source)
                        .text_size(px(11.))
                        .text_color(hsla(TEXT_FAINT))
                        .into_any_element()
                }),
            });

        let time = |text: String| {
            mono(
                div()
                    .w(px(40.))
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .text_size(px(SIZE_MONO))
                    .text_color(hsla(if idle { TEXT_DISABLED } else { TEXT_MUTED })),
            )
            .child(text)
        };

        let device_name = self
            .engine
            .output()
            .map(|output| output.device_name.clone());
        let device = round_button("player-device", "app/speaker.svg", 30., true)
            .when(self.menu.is_some(), |this| this.bg(hsla(BG_BUTTON_ACTIVE)))
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(match &device_name {
                    Some(name) => tr!("输出设备：{}", "Output device: {}", name),
                    None => tr!("输出设备", "Output device").to_owned(),
                })
                .build(window, cx)
            })
            .on_click(cx.listener(|bar, _, _, cx| bar.open_menu(cx)));

        div()
            .id("player-bar")
            .relative()
            .w_full()
            .h(px(PLAYER_BAR_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(14.))
            .px(px(16.))
            .bg(hsla(BG_NAV))
            .border_t_1()
            .border_color(hsla(DIVIDER))
            .on_mouse_move(cx.listener(|bar, event: &MouseMoveEvent, _, cx| {
                if bar.drag.is_some() {
                    if event.pressed_button == Some(MouseButton::Left) {
                        bar.drag_to(event.position.x, cx);
                    } else {
                        bar.end_drag(cx);
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|bar, _: &MouseUpEvent, _, cx| bar.end_drag(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|bar, _: &MouseUpEvent, _, cx| bar.end_drag(cx)),
            )
            .child(transport)
            .child(titles)
            .child(time(current_label))
            .child(self.render_waveform(progress, cx))
            .child(time(total_label))
            .child(
                // The id follows the state, so a tooltip opened before a click
                // closes instead of showing the old state.
                div()
                    .id(if autoplay {
                        "player-autoplay-on"
                    } else {
                        "player-autoplay-off"
                    })
                    .size(px(30.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    // On keeps its own look under the pointer: an accent icon on
                    // the active background, so a click shows its effect at once.
                    .map(|this| {
                        if autoplay {
                            this.bg(hsla(BG_CHIP_ACTIVE)).child(icon(
                                "app/autoplay.svg",
                                15.,
                                ACCENT,
                            ))
                        } else {
                            this.hover(|style| style.bg(hsla(BG_BUTTON_HOVER)))
                                .child(icon("app/autoplay.svg", 15., TEXT_MUTED))
                        }
                    })
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(if autoplay {
                            tr!("自动播放下一句：开", "Autoplay next line: on")
                        } else {
                            tr!("自动播放下一句：关", "Autoplay next line: off")
                        })
                        .build(window, cx)
                    })
                    .on_click(cx.listener(|bar, _, _, cx| {
                        bar.settings.autoplay_next = !bar.settings.autoplay_next;
                        bar.settings_changed(cx);
                    })),
            )
            .child(self.render_volume(cx))
            // The menu opens above the device button, right edges aligned: it is
            // anchored to a point at the button's top-right corner.
            .child(
                div().relative().flex_shrink_0().child(device).child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .children(self.render_menu(cx)),
                ),
            )
    }
}

impl super::EchoArchive {
    /// Plays one voice slot of the story line at search `position`. A default
    /// slot plays within the voiced lines of `lines` in the same language; an
    /// alternate slot plays on its own. The current item toggles instead.
    pub(super) fn play_story(
        &mut self,
        lines: &[usize],
        position: usize,
        language: &'static str,
        variant: &'static str,
        cx: &mut Context<Self>,
    ) {
        let key = StoryVoiceKey {
            position,
            language,
            variant,
        };
        if self
            .player
            .read(cx)
            .item_state(PlayItem::Story(key))
            .is_some()
        {
            self.player.update(cx, |bar, cx| bar.toggle(cx));
            return;
        }
        let Some(story) = self.state.story_data().cloned() else {
            return;
        };
        let voiced = |line: usize| {
            story.search.get(line).is_some_and(|entry| match language {
                "CN" => entry.cn,
                "JP" => entry.jp,
                _ => false,
            })
        };
        let listed: Vec<PlayItem> = lines
            .iter()
            .copied()
            .filter(|&line| voiced(line))
            .map(|line| {
                PlayItem::Story(StoryVoiceKey {
                    position: line,
                    language,
                    variant: "default",
                })
            })
            .collect();
        let found = listed.iter().position(|item| *item == PlayItem::Story(key));
        let (items, index) = match found {
            Some(index) => (listed, index),
            None => (vec![PlayItem::Story(key)], 0),
        };
        let sources = self.playlist_sources(cx);
        self.player.update(cx, |bar, cx| {
            bar.play_list(
                Playlist {
                    story: Some(story),
                    sources,
                    items,
                    tracks: Vec::new(),
                },
                index,
                cx,
            );
        });
    }

    fn playlist_sources(&mut self, cx: &mut Context<Self>) -> Arc<Vec<SourceInfo>> {
        self.fresh_pack_cache(cx);
        let version = self.state.sources_version;
        match &self.player_sources {
            Some((cached, sources)) if *cached == version => sources.clone(),
            _ => {
                let sources = Arc::new(self.state.sources.clone());
                self.player_sources = Some((version, sources.clone()));
                sources
            }
        }
    }

    /// When the player moves to another story line (autoplay, next,
    /// previous), asks the list on screen that holds it - the chapter reader
    /// or the character's story tab - to bring it into view on its next render.
    pub(super) fn follow_story_line(&mut self, cx: &App) {
        let line = self.playing_story(cx).map(|(key, _)| key.position);
        if line == self.followed_line {
            return;
        }
        self.followed_line = line;
        let Some(line) = line else {
            return;
        };
        match self.page {
            super::Page::Chapter => self.chapter.follow = Some(line),
            super::Page::Character if self.character.tab == super::character::CharTab::Story => {
                self.character.story_follow = Some(line);
            }
            _ => {}
        }
    }

    /// Opens the chapter of the story line at search `position`, at that line.
    pub(super) fn reveal_story_line(&mut self, position: usize, cx: &mut Context<Self>) {
        let Some(story) = self.state.story_data().cloned() else {
            return;
        };
        let Some(entry) = story.search.get(position) else {
            return;
        };
        let book = story.books[entry.book].book.clone();
        self.open_chapter(book, Some(entry.row), cx);
    }

    /// The story voice being played, if any, and whether it is audible.
    pub(super) fn playing_story(&self, cx: &App) -> Option<(StoryVoiceKey, bool)> {
        match self.player.read(cx).now_playing()? {
            (PlayItem::Story(key), playing) => Some((key, playing)),
            (PlayItem::Track(_), _) => None,
        }
    }

    /// Space, Left and Right drive the player unless a text field has focus.
    pub(super) fn player_key(
        &mut self,
        key: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(key, "space" | "left" | "right") {
            return false;
        }
        let inputs = [
            &self.game_input,
            &self.output_input,
            &self.chapter_search,
            &self.sounds_search,
            &self.voice_search,
            &self.story_tab_search,
            &self.picker_input,
        ];
        if inputs
            .iter()
            .any(|input| input.read(cx).focus_handle(cx).is_focused(window))
        {
            return false;
        }
        self.player.update(cx, |bar, cx| match key {
            "space" => bar.toggle(cx),
            "left" => bar.step(-1, cx),
            _ => bar.step(1, cx),
        });
        true
    }
}

/// State of a row's play button for slot (`position`, `language`, default).
pub fn row_voice_state(
    playing: Option<(StoryVoiceKey, bool)>,
    position: usize,
    language: &str,
    variant: &str,
) -> Option<ItemState> {
    let (key, audible) = playing?;
    (key.position == position && key.language == language && key.variant == variant).then_some(
        if audible {
            ItemState::Playing
        } else {
            ItemState::Current
        },
    )
}

/// CN / JP play buttons of a story line row, for the languages it has. A
/// click plays without selecting the row.
pub fn line_voice_buttons(
    position: usize,
    (cn, jp): (bool, bool),
    playing: Option<(StoryVoiceKey, bool)>,
    lines: &Rc<Vec<usize>>,
    view: &WeakEntity<super::EchoArchive>,
) -> Vec<AnyElement> {
    [("CN", cn), ("JP", jp)]
        .into_iter()
        .filter(|(_, voiced)| *voiced)
        .map(|(language, _)| {
            let lines = lines.clone();
            let view = view.clone();
            voice_button(
                SharedString::from(format!("play-{language}-{position}")),
                language,
                row_voice_state(playing, position, language, "default"),
            )
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                let lines = lines.clone();
                let _ = view.update(cx, move |this, cx| {
                    this.play_story(&lines, position, language, "default", cx);
                });
            })
            .into_any_element()
        })
        .collect()
}

/// Shows item `index` of `list` unless part of it is already in view: the
/// item is placed two rows below the top. Rows not laid out yet have no
/// height, so a "just enough" scroll would fall short of a line far below.
pub fn reveal_if_hidden(list: &gpui::ListState, index: usize) {
    let visible = list.item_is_above_viewport(index) == Some(false)
        && list.item_is_below_viewport(index) == Some(false);
    if !visible {
        list.scroll_to(gpui::ListOffset {
            item_ix: index.saturating_sub(2),
            offset_in_item: px(0.),
        });
    }
}
