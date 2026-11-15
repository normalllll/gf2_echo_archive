//! Character page: header with fading portrait, tabs for voice, story
//! lines, portraits and Live2D, the story-line and model drawers.

mod live2d;
mod portrait;
mod story;
mod voice;

use crate::ui::{
    EchoArchive, Page, fmt_count,
    pack_browser::PackBrowserState,
    pack_selection::Selections,
    portrait::{Backdrop, Thumb},
    roster::{CharEntry, CharKind},
    theme::*,
    widgets::{icon, one_line},
};
use crate::{catalog::Language, story::link::Linked};
use gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement, IntoElement, ListAlignment,
    ListState, ObjectFit, ParentElement, ScrollStrategy, StatefulInteractiveElement, Styled,
    StyledImage, UniformListScrollHandle, Window, div, img, linear_color_stop, linear_gradient,
    prelude::FluentBuilder, px,
};
use gpui_component::input::InputState;
use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CharTab {
    Voice,
    Story,
    Portrait,
    Live2d,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LangFilter {
    All,
    Cn,
    Jp,
}

impl LangFilter {
    pub fn accepts(self, language: Language) -> bool {
        match self {
            Self::All => true,
            Self::Cn => language != Language::Jp,
            Self::Jp => language != Language::Cn,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "CN + JP",
            Self::Cn => "CN",
            Self::Jp => "JP",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScriptScope {
    Cn,
    Original,
    All,
}

impl ScriptScope {
    pub fn accepts(self, cn_script: bool) -> bool {
        match self {
            Self::Cn => cn_script,
            Self::Original => !cn_script,
            Self::All => true,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Cn => tr!("中文脚本", "Chinese scripts"),
            Self::Original => tr!("原始区域", "Original region"),
            Self::All => tr!("全部脚本", "All scripts"),
        }
    }
}

pub struct CharacterView {
    /// Roster key of the character on screen.
    pub current: Option<String>,
    pub tab: CharTab,
    pub lang: LangFilter,
    pub voice_query: String,
    pub voice_selected: Selections,
    pub voice_browser: PackBrowserState,
    pub scope: ScriptScope,
    pub story_query: String,
    pub story_list: ListState,
    /// Line open in the drawer (index into `StoryData::search`).
    pub story_drawer: Option<usize>,
    /// Line the player moved to, shown on the next render if out of view.
    pub story_follow: Option<usize>,
    pub drawer_sources_open: bool,
    pub drawer_scroll: gpui::ScrollHandle,
    /// Book position → linked lines, for the drawer.
    pub linked: Option<(usize, Rc<Linked>)>,
    pub portrait_backdrop: Backdrop,
    pub portrait_selected: BTreeSet<usize>,
    pub portrait_scroll: UniformListScrollHandle,
    pub live2d_selected: BTreeSet<usize>,
    pub live2d_scroll: UniformListScrollHandle,
    pub live2d_drawer: Option<usize>,
    /// (character, script scope, query, text width) the story list was measured for.
    pub story_list_for: Option<(String, ScriptScope, String, u32)>,
    /// Figure top of header images, by thumbnail path.
    pub art_tops: HashMap<PathBuf, f32>,
}

impl Default for CharacterView {
    fn default() -> Self {
        Self {
            current: None,
            tab: CharTab::Voice,
            lang: LangFilter::All,
            voice_query: String::new(),
            voice_selected: Selections::default(),
            voice_browser: PackBrowserState::default(),
            scope: ScriptScope::Cn,
            story_query: String::new(),
            story_list: ListState::new(0, ListAlignment::Top, px(600.)),
            story_drawer: None,
            story_follow: None,
            drawer_sources_open: false,
            drawer_scroll: gpui::ScrollHandle::new(),
            linked: None,
            portrait_backdrop: Backdrop::Dark,
            portrait_selected: BTreeSet::new(),
            portrait_scroll: UniformListScrollHandle::new(),
            live2d_selected: BTreeSet::new(),
            live2d_scroll: UniformListScrollHandle::new(),
            live2d_drawer: None,
            story_list_for: None,
            art_tops: HashMap::new(),
        }
    }
}

const HEADER_TALL: f32 = 196.;
const HEADER_SHORT: f32 = 160.;
pub(super) const DRAWER_WIDTH: f32 = 360.;
pub(super) const CARD_GAP: f32 = 24.;

/// Horizontal page padding for a main-area width.
pub(super) fn page_padding(main_width: f32) -> f32 {
    if main_width >= 1000. { 48. } else { 28. }
}

impl EchoArchive {
    /// Switches the character, keeping the tab when the new one has content
    /// there; selections belong to the previous character and are cleared.
    pub(super) fn select_character(&mut self, key: String, cx: &mut Context<Self>) {
        let view = &mut self.character;
        if view.current.as_deref() != Some(key.as_str()) {
            view.voice_selected.clear();
            view.portrait_selected.clear();
            view.live2d_selected.clear();
            view.story_drawer = None;
            view.live2d_drawer = None;
            view.voice_browser.reset();
            view.story_list_for = None;
            view.portrait_scroll.scroll_to_item(0, ScrollStrategy::Top);
            view.live2d_scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        view.current = Some(key.clone());
        if let Some(data) = self.roster.clone()
            && let Some(index) = data.find(&key)
        {
            let entry = &data.entries[index];
            let has = |tab| match tab {
                CharTab::Voice => !entry.voice.is_empty(),
                CharTab::Story => !entry.lines.is_empty(),
                CharTab::Portrait => !entry.portraits.is_empty(),
                CharTab::Live2d => !entry.live2d.is_empty(),
            };
            if !has(self.character.tab)
                && let Some(tab) = [
                    CharTab::Voice,
                    CharTab::Story,
                    CharTab::Portrait,
                    CharTab::Live2d,
                ]
                .into_iter()
                .find(|tab| has(*tab))
            {
                self.character.tab = tab;
            }
            if entry.kind != CharKind::Unassigned {
                self.settings.touch_character(&entry.key);
                self.save_settings();
            }
        }
        cx.notify();
    }

    /// Lines of the entry in the current script scope.
    fn scope_line_count(&self, entry: &CharEntry) -> usize {
        let Some(data) = self.state.story_data() else {
            return 0;
        };
        entry
            .lines
            .iter()
            .filter(|&&i| {
                self.character
                    .scope
                    .accepts(data.books[data.search[i].book].label.starts_with("CN_"))
            })
            .count()
    }

    fn current_entry(&self) -> Option<(Arc<super::roster::RosterData>, usize)> {
        let data = self.roster.clone()?;
        let index = data.find(self.character.current.as_deref()?)?;
        Some((data, index))
    }

    pub(super) fn render_character(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some((data, index)) = self.current_entry() else {
            return self.render_picker_page(window, cx);
        };
        let entry = &data.entries[index];
        let main_width = f32::from(window.viewport_size().width) - self.nav_width(window);
        let height = f32::from(window.viewport_size().height);
        let header_height = if height >= 760. {
            HEADER_TALL
        } else {
            HEADER_SHORT
        };
        let pad = page_padding(main_width);
        let header = self.render_character_header(entry, header_height, pad, cx);
        let body = match self.character.tab {
            CharTab::Voice => self.render_voice_tab(entry, pad, cx),
            CharTab::Story => self.render_story_tab(entry, main_width, pad, window, cx),
            CharTab::Portrait => self.render_portrait_tab(entry, main_width, pad, cx),
            CharTab::Live2d => self.render_live2d_tab(entry, main_width, pad, cx),
        };
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_1().min_h_0().relative().child(body))
            .into_any_element()
    }

    /// Where the figure starts in a header image (share of its height),
    /// measured once per image.
    fn art_top_fraction(&mut self, path: &std::path::Path) -> f32 {
        *self
            .character
            .art_tops
            .entry(path.to_path_buf())
            .or_insert_with(|| {
                image::open(path)
                    .map(|image| figure_top(&image.to_rgba8()))
                    .unwrap_or(0.17)
            })
    }

    fn render_character_header(
        &mut self,
        entry: &CharEntry,
        height: f32,
        pad: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let art = entry.portraits.first().copied().and_then(|index| {
            match self.portrait_thumb(index, cx) {
                Thumb::Ready(path) => Some(path),
                _ => None,
            }
        });
        let art = art.map(|path| {
            let top = art_offset(self.art_top_fraction(&path), height);
            div()
                .absolute()
                .right(px(24.))
                .top(px(top))
                .size(px(420.))
                .child(img(path).size_full().object_fit(ObjectFit::Cover))
                .child(
                    // Fades the art into the header, as the design's mask does.
                    div().absolute().inset_0().bg(linear_gradient(
                        90.,
                        linear_color_stop(hsla(BG_HEADER), 0.),
                        linear_color_stop(hsla_alpha(BG_HEADER, 0.), 0.45),
                    )),
                )
        });
        let voice_count = entry.voice.len();
        let has_lines = !entry.lines.is_empty();
        let story_count = self.scope_line_count(entry);
        let tabs = [
            (
                CharTab::Voice,
                "tab-voice",
                tr!("语音包", "Voice packs"),
                voice_count,
            ),
            (
                CharTab::Story,
                "tab-story",
                tr!("剧情语音", "Story voices"),
                story_count,
            ),
            (
                CharTab::Portrait,
                "tab-portrait",
                tr!("立绘", "Portraits"),
                entry.portraits.len(),
            ),
            (CharTab::Live2d, "tab-live2d", "Live2D", entry.live2d.len()),
        ];
        let current = self.character.tab;
        div()
            .relative()
            .flex_shrink_0()
            .h(px(height))
            .overflow_hidden()
            .bg(hsla(BG_HEADER))
            .children(art)
            .child(
                div()
                    .absolute()
                    .left(px(pad))
                    .top(px(if height >= HEADER_TALL { 36. } else { 24. }))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("character-name")
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .cursor_pointer()
                            .child(
                                div()
                                    .text_size(px(SIZE_HERO))
                                    .font_weight(FontWeight::BOLD)
                                    .child(entry.display_name()),
                            )
                            .child(icon("app/chevron-down.svg", 18., TEXT_MUTED))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_picker(window, cx);
                            })),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(hsla(TEXT_MUTED))
                            .child(entry.subtitle()),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .left(px(pad))
                    .bottom_0()
                    .flex()
                    .gap(px(28.))
                    .children(tabs.into_iter().map(|(tab, id, label, count)| {
                        // Story stays open when another script scope has lines.
                        let enabled = count > 0 || (tab == CharTab::Story && has_lines);
                        let active = tab == current && enabled;
                        div()
                            .id(id)
                            .flex()
                            .items_baseline()
                            .gap(px(6.))
                            .pb(px(12.))
                            .border_b_2()
                            .border_color(if active {
                                hsla(ACCENT)
                            } else {
                                gpui::transparent_black()
                            })
                            .text_size(px(SIZE_TAB))
                            .when(active, |this| {
                                this.text_color(hsla(TEXT_STRONG))
                                    .font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(!active && enabled, |this| {
                                this.text_color(hsla(TEXT_MUTED))
                                    .cursor_pointer()
                                    .hover(|style| style.text_color(hsla(TEXT)))
                            })
                            .when(!enabled, |this| this.text_color(hsla(TEXT_DISABLED)))
                            .child(label)
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(hsla(if active {
                                        TEXT_MUTED
                                    } else if enabled {
                                        TEXT_FAINT
                                    } else {
                                        TEXT_DISABLED
                                    }))
                                    .child(fmt_count(count)),
                            )
                            .when(enabled, |this| {
                                this.on_click(cx.listener(move |this, _, _, cx| {
                                    this.character.tab = tab;
                                    cx.notify();
                                }))
                            })
                    })),
            )
            .into_any_element()
    }

    /// Keeps a search input's text in the matching view field.
    pub(super) fn voice_search_changed(
        &mut self,
        input: &Entity<InputState>,
        cx: &mut Context<Self>,
    ) {
        self.character.voice_query = input.read(cx).value().to_string();
        cx.notify();
    }

    pub(super) fn story_tab_search_changed(
        &mut self,
        input: &Entity<InputState>,
        cx: &mut Context<Self>,
    ) {
        self.character.story_query = input.read(cx).value().to_string();
        cx.notify();
    }

    pub(super) fn go_to_character_story(&mut self, key: String, cx: &mut Context<Self>) {
        self.page = Page::Character;
        self.character.tab = CharTab::Story;
        self.select_character(key, cx);
    }
}

pub(super) fn tree_row(
    name: String,
    meta: String,
    directory: bool,
    meta_color: Color,
    indent: f32,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(26.))
        .pl(px(indent))
        .text_color(hsla(if directory { TEXT } else { TEXT_SECONDARY }))
        .child(icon(
            if directory {
                "app/folder.svg"
            } else {
                "app/file.svg"
            },
            13.,
            if directory { TEXT_MUTED } else { TEXT_FAINT },
        ))
        .child(div().flex_1().min_w_0().child(one_line(name)))
        .child(
            div()
                .flex_shrink_0()
                .text_color(hsla(meta_color))
                .child(meta),
        )
        .into_any_element()
}

const ART_SIZE: f32 = 420.;
/// Space kept between the top of the header and the figure.
const ART_MARGIN: f32 = 12.;
/// Pixels at or above this alpha count as part of the figure.
const ART_OPAQUE: u8 = 128;
/// A row belongs to the head once this share of the image width is opaque;
/// thin raised weapons and ornaments stay below it.
const ART_HEAD_SHARE: f32 = 0.05;

/// Top of the figure as a share of the image height: the first row wide
/// enough to be the head rather than a weapon tip or a spark.
fn figure_top(image: &image::RgbaImage) -> f32 {
    let needed = (image.width() as f32 * ART_HEAD_SHARE).ceil() as usize;
    (0..image.height())
        .find(|&y| {
            (0..image.width())
                .filter(|&x| image.get_pixel(x, y)[3] >= ART_OPAQUE)
                .count()
                >= needed
        })
        .map_or(0.0, |y| y as f32 / image.height() as f32)
}

/// Vertical position of the header art so the figure's top sits just below
/// the header's top edge, and the image still covers the header's height.
fn art_offset(figure_top: f32, header_height: f32) -> f32 {
    (ART_MARGIN - figure_top * ART_SIZE).clamp(header_height - ART_SIZE, ART_MARGIN)
}

/// Card colour for the plain backdrops (the checkerboard is drawn).
pub(super) fn backdrop_fill(kind: Backdrop) -> Option<Color> {
    match kind {
        Backdrop::Dark => Some(ART_BACKDROP_DARK),
        Backdrop::White => Some(ART_BACKDROP_WHITE),
        Backdrop::Checker => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_art_starts_at_the_figure_and_ignores_thin_tips() {
        let mut image = image::RgbaImage::new(100, 100);
        // A thin weapon tip above a wide head.
        for y in 5..20 {
            image.put_pixel(50, y, image::Rgba([1, 1, 1, 255]));
        }
        for y in 20..60 {
            for x in 30..70 {
                image.put_pixel(x, y, image::Rgba([1, 1, 1, 255]));
            }
        }
        assert!((figure_top(&image) - 0.2).abs() < 1e-6);
        assert_eq!(figure_top(&image::RgbaImage::new(10, 10)), 0.0);
        assert!((art_offset(0.2, 196.) - (12. - 84.)).abs() < 1e-6);
        // Never above the header's top, never short of its bottom.
        assert_eq!(art_offset(0.0, 196.), 12.);
        assert_eq!(art_offset(0.9, 196.), 196. - 420.);
    }

    #[test]
    fn language_filter_always_keeps_common_packs() {
        assert!(LangFilter::Cn.accepts(Language::Common));
        assert!(LangFilter::Jp.accepts(Language::Common));
        assert!(!LangFilter::Cn.accepts(Language::Jp));
        assert!(!LangFilter::Jp.accepts(Language::Cn));
        assert!(LangFilter::All.accepts(Language::Jp));
    }

    #[test]
    fn script_scopes_split_cn_and_original() {
        assert!(ScriptScope::Cn.accepts(true) && !ScriptScope::Cn.accepts(false));
        assert!(ScriptScope::Original.accepts(false) && !ScriptScope::Original.accepts(true));
        assert!(ScriptScope::All.accepts(true) && ScriptScope::All.accepts(false));
    }
}
