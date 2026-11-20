use super::{DRAWER_WIDTH, ScriptScope};
use crate::ui::{
    EchoArchive,
    export::{ExportKind, ExportPanel, LineFilter},
    fmt_count,
    player_bar::{StoryVoiceKey, line_voice_buttons, row_voice_state, slot_suffix, voice_button},
    roster::{CharEntry, CharKind},
    story::{
        StoryData, display_speaker, multi_line_text, narrator_label, tree_label, wrap_for_display,
    },
    theme::*,
    widgets::{
        chip, drawer_frame, empty_state, group_title, icon, link, mono_note, page_scroll,
        row_frame, search_field, soft_button,
    },
};
use crate::{
    settings::StoryScope,
    story::{
        Selection,
        link::{Line, Linked, Voice},
    },
};
use gpui::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, div, list,
    prelude::FluentBuilder, px,
};
use gpui_component::scroll::ScrollableElement;
use std::{collections::BTreeSet, rc::Rc, sync::Arc};

/// Rows of the story tab: a heading per script, then its lines.
#[derive(Clone)]
enum StoryRow {
    Script { book: usize },
    Line(usize),
}

const ROW_LINE: f32 = 48.;
const LINE_HEIGHT: f32 = 24.;
const LINE_NUMBER: f32 = 44.;
const LINE_VOICES: f32 = 104.;
const LINE_GAP: f32 = 18.;
const STORY_SEARCH_MIN: f32 = 140.;
/// Search field at its minimum plus the three script-scope chips.
const STORY_TOOLS_MIN: f32 = 500.;
const STORY_SEARCH_MAX: f32 = 320.;

impl EchoArchive {
    // -----------------------------------------------------------------------
    // Story tab.

    /// Search positions of the entry's lines in the current scope and query.
    pub(super) fn visible_story_lines(&self, entry: &CharEntry) -> Vec<usize> {
        let Some(data) = self.state.story_data() else {
            return Vec::new();
        };
        let query = self.character.story_query.trim().to_lowercase();
        entry
            .lines
            .iter()
            .copied()
            .filter(|&i| {
                let line = &data.search[i];
                self.character
                    .scope
                    .accepts(data.books[line.book].label.starts_with("CN_"))
                    && (query.is_empty() || line.text.to_lowercase().contains(&query))
            })
            .collect()
    }

    pub(super) fn set_story_scope(&mut self, scope: ScriptScope, cx: &mut Context<Self>) {
        self.character.scope = scope;
        self.character.story_drawer = None;
        match scope {
            ScriptScope::Cn => self.settings.story_scope = StoryScope::Cn,
            ScriptScope::All => self.settings.story_scope = StoryScope::All,
            // Saved scope is CN or all; the original-region view is per session.
            ScriptScope::Original => {}
        }
        self.save_settings();
        cx.notify();
    }

    pub(super) fn render_story_tab(
        &mut self,
        entry: &CharEntry,
        main_width: f32,
        pad: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(data) = self.state.story_data().cloned() else {
            return empty_state(tr!(
                "剧情索引尚未载入。",
                "The story index is not loaded yet."
            ));
        };
        let lines = self.visible_story_lines(entry);
        let mut rows: Vec<StoryRow> = Vec::with_capacity(lines.len() + 16);
        let mut last_book = None;
        for &line in &lines {
            let book = data.search[line].book;
            if last_book != Some(book) {
                last_book = Some(book);
                rows.push(StoryRow::Script { book });
            }
            rows.push(StoryRow::Line(line));
        }
        let rows = Rc::new(rows);
        let scope = self.character.scope;
        let toolbar = div()
            .flex()
            .flex_wrap()
            .flex_shrink_0()
            .items_center()
            .gap(px(12.))
            .pt(px(20.))
            .pb(px(8.))
            .px(px(pad))
            .child(
                // The search field shrinks first; the export link keeps its
                // place at the right and wraps below only as a last resort.
                div()
                    .flex()
                    .flex_1()
                    .min_w(px(STORY_TOOLS_MIN))
                    .items_center()
                    .gap(px(12.))
                    .child(
                        search_field(&self.story_tab_search, 34., cx)
                            .flex_1()
                            .min_w(px(STORY_SEARCH_MIN))
                            .max_w(px(STORY_SEARCH_MAX)),
                    )
                    .child(
                        div().flex().flex_shrink_0().gap(px(4.)).children(
                            [
                                (ScriptScope::Cn, "scope-cn"),
                                (ScriptScope::Original, "scope-original"),
                                (ScriptScope::All, "scope-all"),
                            ]
                            .into_iter()
                            .map(|(option, id)| {
                                chip(id, scope == option, true)
                                    .child(option.label())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_story_scope(option, cx);
                                    }))
                            }),
                        ),
                    ),
            )
            .when(!lines.is_empty(), |this| {
                this.child(
                    link(
                        "story-export-all",
                        tr!("导出全部台词…", "Export all lines…"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.open_character_story_export(cx))),
                )
            });

        let drawer = self.render_line_drawer(DRAWER_WIDTH, window, cx);
        let content_width = main_width - drawer.as_ref().map_or(0., |_| DRAWER_WIDTH);
        let text_width =
            (content_width - pad * 2. - LINE_NUMBER - LINE_VOICES - LINE_GAP * 2.).max(120.);
        let key = (
            entry.key.clone(),
            scope,
            self.character.story_query.trim().to_owned(),
            text_width as u32,
        );
        let list_for = &mut self.character.story_list_for;
        if list_for.as_ref() != Some(&key) {
            // Only a change of width keeps the reading position.
            let same_rows = list_for
                .as_ref()
                .is_some_and(|old| (&old.0, old.1, &old.2) == (&key.0, key.1, &key.2));
            *list_for = Some(key);
            let list = &self.character.story_list;
            let top = same_rows.then(|| list.logical_scroll_top());
            list.reset(rows.len());
            if let Some(top) = top {
                list.scroll_to(top);
            }
        }
        // Keep the line the player moved to in view.
        if let Some(position) = self.character.story_follow.take()
            && let Some(index) = rows
                .iter()
                .position(|row| matches!(row, StoryRow::Line(line) if *line == position))
        {
            crate::ui::player_bar::reveal_if_hidden(&self.character.story_list, index);
        }

        let list: AnyElement = if rows.is_empty() {
            empty_state(if self.character.story_query.trim().is_empty() {
                tr!(
                    "这个范围内没有该角色的台词。",
                    "This character has no lines in this scope."
                )
            } else {
                tr!("没有符合搜索条件的台词。", "No lines match the search.")
            })
        } else {
            let weak = cx.entity().downgrade();
            let selected = self.character.story_drawer;
            let rows = rows.clone();
            let story = data.clone();
            let playing = self.playing_story(cx);
            let lines = Rc::new(lines);
            let body = list(self.character.story_list.clone(), move |position, _, cx| {
                story_row(
                    &rows[position],
                    &story,
                    RowContext {
                        selected,
                        playing,
                        lines: &lines,
                    },
                    pad,
                    text_width,
                    &weak,
                    cx,
                )
            })
            .size_full()
            .pb(px(90.));
            div()
                .id("story-lines-area")
                .size_full()
                .relative()
                .child(body)
                .vertical_scrollbar(&self.character.story_list)
                .into_any_element()
        };

        div()
            .size_full()
            .relative()
            .flex()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(toolbar)
                    .child(div().flex_1().min_h_0().child(list)),
            )
            .children(drawer)
            .into_any_element()
    }

    /// Linked lines of a book (kept for the most recent book).
    pub(in crate::ui) fn linked_book(&mut self, book: usize) -> Option<Rc<Linked>> {
        if let Some((cached, linked)) = &self.character.linked
            && *cached == book
        {
            return Some(linked.clone());
        }
        let data = self.state.story_data()?.clone();
        let linked = Rc::new(
            data.index
                .link(&Selection::Script(data.books[book].book.clone())),
        );
        self.character.linked = Some((book, linked.clone()));
        Some(linked)
    }

    pub(super) fn render_line_drawer(
        &mut self,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let position = self.character.story_drawer?;
        let body = self.line_drawer_body(position, width, window, cx)?;
        let close = cx.listener(|this: &mut Self, _: &gpui::ClickEvent, _, cx| {
            this.character.story_drawer = None;
            cx.notify();
        });
        let data = self.state.story_data()?.clone();
        let line = data.search.get(position)?;
        let info = &data.books[line.book];
        Some(
            drawer_frame(
                width,
                tr!(
                    "{} · {} · 第 {} 行",
                    "{} · {} · line {}",
                    tree_label(&info.chapter),
                    info.label,
                    line.row
                ),
                close,
                body,
            )
            .into_any_element(),
        )
    }

    /// Drawer content for a story line: shared by the character tab and the
    /// chapter reader.
    pub(in crate::ui) fn line_drawer_body(
        &mut self,
        position: usize,
        width: f32,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let data = self.state.story_data()?.clone();
        let entry = data.search.get(position)?;
        let book_name = data.books[entry.book].book.clone();
        let row = entry.row;
        let linked = self.linked_book(entry.book)?;
        let index = linked.lines.iter().position(|l| l.identity.row == row)?;
        let line = &linked.lines[index];
        let previous = index.checked_sub(1).map(|p| &linked.lines[p]);
        let text_width = width - 56.;

        let previous_block = previous.map(|prev| {
            let speaker = prev
                .speaker
                .as_deref()
                .map(display_speaker)
                .unwrap_or_else(|| narrator_label().to_owned());
            let text = multi_line_text(prev.text.as_deref().unwrap_or_default());
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(SIZE_GROUP))
                        .text_color(hsla(TEXT_FAINT))
                        .child(tr!(
                            "上一句 · {speaker}",
                            "Previous line · {speaker}",
                            speaker = speaker
                        )),
                )
                .child(
                    div()
                        .text_size(px(SIZE_BODY))
                        .text_color(hsla(TEXT_MUTED))
                        .child(wrap_for_display(&text, text_width, SIZE_BODY, cx)),
                )
        });

        let voices = voice_slots(line);
        let playing = self.playing_story(cx);
        let voice_block = (!voices.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(group_title(tr!("语音", "Voices")))
                .children(voices.into_iter().enumerate().map(|(slot, voice)| {
                    let (language, variant) = (voice.language, voice.variant);
                    let label: AnyElement = if voice.playable {
                        voice_button(
                            SharedString::from(format!("drawer-play-{slot}")),
                            voice.label,
                            row_voice_state(playing, position, language, variant),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.play_drawer_voice(position, language, variant, cx);
                        }))
                        .into_any_element()
                    } else {
                        div()
                            .px(px(8.))
                            .whitespace_nowrap()
                            .text_size(px(SIZE_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(voice.label)
                            .into_any_element()
                    };
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(div().w(px(72.)).flex_shrink_0().child(label))
                        .child(mono_note(voice.value).flex_1().text_color(hsla(TEXT_MUTED)))
                }))
        });

        let open = self.character.drawer_sources_open;
        let source_rows = source_chain(line);
        let sources = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_size(px(SIZE_CONTROL))
            .child(
                div()
                    .id("drawer-sources")
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .cursor_pointer()
                    .text_color(hsla(TEXT_FAINT))
                    .child(icon(
                        if open {
                            "app/chevron-down.svg"
                        } else {
                            "app/chevron-right.svg"
                        },
                        12.,
                        TEXT_FAINT,
                    ))
                    .child(tr!("数据来源", "Data source"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.character.drawer_sources_open = !this.character.drawer_sources_open;
                        cx.notify();
                    })),
            )
            .when(open, |this| {
                this.child(mono(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .text_size(px(SIZE_MONO))
                        .line_height(px(19.))
                        .text_color(hsla(TEXT_MUTED))
                        .children(
                            source_rows
                                .into_iter()
                                .map(|row| div().child(row).into_any_element()),
                        ),
                ))
            });

        let primary = multi_line_text(entry.primary());
        let alternate = line
            .text_alt
            .clone()
            .filter(|alt| Some(alt) != line.text.as_ref());
        let speaker = entry.speaker.label();
        Some(
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(
                    div().flex_1().min_h_0().child(page_scroll(
                        "line-drawer",
                        &self.character.drawer_scroll,
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(22.))
                            .px(px(28.))
                            .pt(px(6.))
                            .pb(px(20.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(SIZE_GROUP))
                                            .text_color(hsla(TEXT_MUTED))
                                            .child(speaker),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(18.))
                                            .line_height(px(30.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(wrap_for_display(&primary, text_width, 18., cx)),
                                    )
                                    .children(alternate.map(|alt| {
                                        div()
                                            .text_size(px(SIZE_CONTROL))
                                            .text_color(hsla(TEXT_MUTED))
                                            .child(wrap_for_display(
                                                &multi_line_text(&tr!(
                                                    "备选文本：{alt}",
                                                    "Alternate text: {alt}",
                                                    alt = alt
                                                )),
                                                text_width,
                                                SIZE_CONTROL,
                                                cx,
                                            ))
                                    })),
                            )
                            .children(previous_block)
                            .children(voice_block)
                            .child(sources),
                    )),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .px(px(28.))
                        .pb(px(24.))
                        .pt(px(8.))
                        .child(
                            soft_button(
                                "drawer-open-chapter",
                                tr!("在章节中查看上下文", "View in chapter"),
                                true,
                            )
                            .w_full()
                            .h(px(40.))
                            .rounded(px(10.))
                            .text_size(px(SIZE_BODY))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.open_chapter(book_name.clone(), Some(row), cx);
                                },
                            )),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Plays a drawer voice slot within the list the drawer was opened from:
    /// the chapter's lines in the reader, the character's listed lines here.
    fn play_drawer_voice(
        &mut self,
        position: usize,
        language: &'static str,
        variant: &'static str,
        cx: &mut Context<Self>,
    ) {
        let lines = if self.page == crate::ui::Page::Chapter {
            self.state
                .story_data()
                .zip(self.chapter.book)
                .and_then(|(data, book)| data.book_lines.get(book).cloned())
                .unwrap_or_default()
        } else {
            self.current_entry()
                .map(|(roster, index)| self.visible_story_lines(&roster.entries[index]))
                .unwrap_or_default()
        };
        self.play_story(&lines, position, language, variant, cx);
    }

    pub(super) fn open_character_story_export(&mut self, cx: &mut Context<Self>) {
        let Some((roster, index)) = self.current_entry() else {
            return;
        };
        let Some(data) = self.state.story_data().cloned() else {
            return;
        };
        let entry = &roster.entries[index];
        let scope = self.character.scope;
        // The export covers the whole scope, not the search term.
        let positions: Vec<usize> = entry
            .lines
            .iter()
            .copied()
            .filter(|&i| scope.accepts(data.books[data.search[i].book].label.starts_with("CN_")))
            .collect();
        let books: BTreeSet<usize> = positions.iter().map(|&i| data.search[i].book).collect();
        let name = entry.resource.clone().unwrap_or_else(|| entry.key.clone());
        let speakers: BTreeSet<String> = entry.speaker_names.iter().cloned().collect();
        let filter: LineFilter = Arc::new(move |line: &Line| {
            line.speaker
                .as_ref()
                .is_some_and(|speaker| speakers.contains(speaker))
                && scope.accepts(line.identity.script.starts_with("CN_"))
        });
        let selection = Selection::Character {
            name: name.clone(),
            books: books
                .iter()
                .map(|&book| data.books[book].book.clone())
                .collect(),
            commander: entry.kind == CharKind::Commander,
        };
        self.open_export(
            ExportPanel {
                kind: ExportKind::Story {
                    selection,
                    filter: Some(filter),
                },
                title: tr!(
                    "导出 {} 条台词",
                    "Export {} lines",
                    fmt_count(positions.len())
                ),
                subtitle: format!(
                    "{} · {} · {}",
                    entry.display_name(),
                    scope.label(),
                    tr!(
                        "另附出场脚本全文 {}",
                        "plus the whole scripts in {}",
                        crate::story::export::TRANSCRIPT_FILE
                    )
                ),
                destination: vec!["Story".to_owned(), name],
                thumbs: Vec::new(),
                agree: false,
                scope: None,
            },
            cx,
        );
    }
}

/// One row of the story tab: a script heading or a line wrapped to the
/// available width.
/// What a story row needs besides its own data.
struct RowContext<'a> {
    selected: Option<usize>,
    playing: Option<(StoryVoiceKey, bool)>,
    /// Search positions of the listed lines, in display order.
    lines: &'a Rc<Vec<usize>>,
}

fn story_row(
    row: &StoryRow,
    data: &Arc<StoryData>,
    context: RowContext,
    pad: f32,
    text_width: f32,
    view: &WeakEntity<EchoArchive>,
    cx: &mut App,
) -> AnyElement {
    match row {
        StoryRow::Script { book } => {
            let book = *book;
            let info = &data.books[book];
            let book_name = info.book.clone();
            let view = view.clone();
            div()
                .w_full()
                .h(px(ROW_LINE))
                .px(px(pad))
                .flex()
                .items_end()
                .gap(px(10.))
                .pb(px(8.))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(hsla(TEXT_SECONDARY))
                        .child(tree_label(&info.chapter)),
                )
                .child(mono_note(info.label.clone()).text_size(px(12.)))
                .child(div().flex_1())
                .child(
                    link(
                        SharedString::from(format!("story-open-{book}")),
                        tr!("在章节中阅读 →", "Read in chapter →"),
                    )
                    .text_size(px(12.))
                    .on_click(move |_, _, cx| {
                        let book_name = book_name.clone();
                        let _ = view.update(cx, move |this, cx| {
                            this.open_chapter(book_name, None, cx);
                        });
                    }),
                )
                .into_any_element()
        }
        StoryRow::Line(index) => {
            let index = *index;
            let line = &data.search[index];
            let is_selected = context.selected == Some(index);
            let voices = line_voice_buttons(
                index,
                (line.cn, line.jp),
                context.playing,
                context.lines,
                view,
            );
            let view = view.clone();
            div()
                .px(px(pad))
                .child(
                    row_frame(
                        SharedString::from(format!("line-{index}")),
                        is_selected,
                        ROW_LINE - 2.,
                    )
                    .h_auto()
                    .min_h(px(ROW_LINE - 2.))
                    .py(px(11.))
                    .items_start()
                    .gap(px(LINE_GAP))
                    .child(mono(
                        div()
                            .w(px(LINE_NUMBER))
                            .flex_shrink_0()
                            .text_size(px(12.))
                            .line_height(px(LINE_HEIGHT))
                            .text_color(hsla(if is_selected {
                                ACCENT_HOVER
                            } else {
                                TEXT_FAINT
                            }))
                            .child(line.row.to_string()),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(15.))
                            .line_height(px(LINE_HEIGHT))
                            .text_color(hsla(if is_selected { TEXT } else { TEXT_READING }))
                            .child(wrap_for_display(
                                &multi_line_text(line.primary()),
                                text_width,
                                15.,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .w(px(LINE_VOICES))
                            .h(px(LINE_HEIGHT))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(4.))
                            .children(voices),
                    )
                    .on_click(move |_, _, cx| {
                        let _ = view.update(cx, move |this, cx| {
                            this.character.story_drawer = Some(index);
                            this.character.drawer_sources_open = false;
                            cx.notify();
                        });
                    }),
                )
                .into_any_element()
        }
    }
}

/// One voice slot of a line as the drawer lists it.
struct VoiceSlot {
    label: String,
    /// `bank / cue`, or why the voice is unresolved.
    value: String,
    language: &'static str,
    variant: &'static str,
    playable: bool,
}

/// (label, `bank / cue`) rows of a line's voices, default variants first.
#[cfg(test)]
fn voice_lines(line: &Line) -> Vec<(String, String)> {
    voice_slots(line)
        .into_iter()
        .map(|slot| (slot.label, slot.value))
        .collect()
}

/// A line's voice slots, default variants first. An alternate voice is
/// listed only when it differs from the default one of its language: an
/// empty alternate column falls back to the default voice. The commander's
/// slots are labelled by gender.
fn voice_slots(line: &Line) -> Vec<VoiceSlot> {
    let commander = line
        .speaker
        .as_deref()
        .is_some_and(crate::roster::speakers::is_player_placeholder);
    let same_as_default = |alternate: &Voice| {
        line.voices.iter().any(|voice| {
            voice.variant == "default"
                && voice.language == alternate.language
                && voice.audio_id == alternate.audio_id
        })
    };
    let mut rows: Vec<VoiceSlot> = Vec::new();
    for variant in ["default", "alternate"] {
        for voice in line
            .voices
            .iter()
            .filter(|v| v.variant == variant)
            .filter(|v| variant == "default" || !same_as_default(v))
        {
            let label = format!(
                "{}{}",
                voice.language,
                slot_suffix(voice.variant, commander)
            );
            let value = match (&voice.bank, &voice.cue) {
                (Some(bank), Some(cue)) => format!("{bank} / {cue}"),
                _ => tr!(
                    "未解析（{}={}）",
                    "Unresolved ({}={})",
                    voice.column,
                    voice.audio_id
                ),
            };
            if !rows
                .iter()
                .any(|row| row.label == label && row.value == value)
            {
                rows.push(VoiceSlot {
                    label,
                    value,
                    language: voice.language,
                    variant: voice.variant,
                    playable: voice.bank.is_some() && voice.cue.is_some(),
                });
            }
        }
    }
    rows
}

/// Where a line's speaker, text and voices come from.
fn source_chain(line: &Line) -> Vec<String> {
    let cell = |key: &str| line.raw_cells.get(key).unwrap_or_default().to_owned();
    let speaker_id = cell("Arg1");
    let mut rows = vec![
        if speaker_id.is_empty() {
            tr!("Arg1 为空（旁白）", "Arg1 is empty (narrator)").to_owned()
        } else if speaker_id.bytes().all(|b| b.is_ascii_digit()) {
            tr!(
                "Arg1={speaker_id} → AvgContent → 说话人",
                "Arg1={speaker_id} → AvgContent → speaker",
                speaker_id = speaker_id
            )
        } else {
            tr!(
                "Arg1={speaker_id}（字面文本）",
                "Arg1={speaker_id} (literal text)",
                speaker_id = speaker_id
            )
        },
        tr!(
            "Text={} → AvgContent → 中文语言表",
            "Text={} → AvgContent → Chinese language table",
            line.content_id
        ),
    ];
    let mut seen = BTreeSet::new();
    for voice in &line.voices {
        let row = format!("{}={} → AudioData", voice.column, voice.audio_id);
        if seen.insert(row.clone()) {
            rows.push(row);
        }
    }
    rows.push(tr!("表格 {}", "Sheet {}", line.identity.sheet));
    rows.push(tr!(
        "资源包 {} @ {} · PathID {}",
        "Bundle {} @ {} · PathID {}",
        line.identity.source_bundle,
        line.identity.source_offset,
        line.identity.source_path_id
    ));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn voice(language: &'static str, variant: &'static str, id: &str, cue: &str) -> Voice {
        Voice {
            language,
            variant,
            column: "Voice",
            audio_id: id.into(),
            bank: Some("VO_Chapter_22_EP3".into()),
            cue: Some(cue.into()),
            wav: None,
            decoder_warning: None,
            sample_rate: None,
            channels: None,
            samples: None,
        }
    }

    fn voiced_line(voices: Vec<Voice>) -> Line {
        Line {
            identity: crate::story::link::Identity {
                script: "M22003.book".into(),
                sheet: String::new(),
                row: 1,
                source_bundle: String::new(),
                source_offset: 0,
                source_path_id: 0,
            },
            sequence: 1,
            speaker_id: None,
            speaker: None,
            speaker_alt: None,
            content_id: String::new(),
            text: None,
            text_alt: None,
            voices,
            raw_cells: crate::story::link::Cells::default(),
        }
    }

    #[test]
    fn alternate_voices_are_listed_only_when_they_differ() {
        let same = voiced_line(vec![
            voice("CN", "default", "1", "VO_0679"),
            voice("JP", "default", "1", "VO_0679"),
            voice("CN", "alternate", "1", "VO_0679"),
            voice("JP", "alternate", "1", "VO_0679"),
        ]);
        let labels: Vec<String> = voice_lines(&same).into_iter().map(|(l, _)| l).collect();
        assert_eq!(labels, ["CN", "JP"]);
        let commander = voiced_line(vec![
            voice("CN", "default", "1", "VO_0096"),
            voice("CN", "alternate", "2", "Female_VO_0096"),
        ]);
        assert_eq!(
            voice_lines(&commander),
            [
                ("CN".to_owned(), "VO_Chapter_22_EP3 / VO_0096".to_owned()),
                (
                    "CN备".to_owned(),
                    "VO_Chapter_22_EP3 / Female_VO_0096".to_owned()
                ),
            ]
        );
    }
}
