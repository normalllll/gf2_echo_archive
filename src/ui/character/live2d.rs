use super::{CARD_GAP, DRAWER_WIDTH, tree_row};
use crate::live2d::{FileStatus, manifest::Role};
use crate::ui::{
    EchoArchive,
    export::{ExportKind, ExportPanel},
    fmt_count,
    live2d::{core_line, file_name_of, file_tree, status_color},
    portrait::Thumb,
    roster::CharEntry,
    theme::*,
    widgets::{
        action_bar, check_glyph, drawer_frame, empty_state, ghost_button, group_title, icon,
        mono_note, page_scroll, primary_button, selected_label, selection_ring,
    },
};
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    StatefulInteractiveElement, Styled, StyledImage, div, img, prelude::FluentBuilder, px,
    uniform_list,
};
use gpui_component::scroll::ScrollableElement;
use std::{path::PathBuf, rc::Rc};

const MODEL_CARD_RADIUS: f32 = 14.;
const MODEL_CARD_THUMB: f32 = 200.;
const MODEL_CARD_CAPTION: f32 = 52.;

impl EchoArchive {
    // -----------------------------------------------------------------------
    // Live2D tab.

    pub(super) fn render_live2d_tab(
        &mut self,
        entry: &CharEntry,
        main_width: f32,
        pad: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.state.live2d_data().is_none() {
            return empty_state(tr!(
                "Live2D 索引尚未载入。",
                "The Live2D index is not loaded yet."
            ));
        }
        let drawer = self.render_model_drawer(cx);
        let list_width = main_width - drawer.as_ref().map_or(0., |_| DRAWER_WIDTH);
        let content_width = (list_width - pad * 2.).max(200.);
        let columns =
            (((content_width + CARD_GAP) / (MODEL_CARD_THUMB + CARD_GAP)) as usize).max(1);
        let card = ((content_width - CARD_GAP * (columns - 1) as f32) / columns as f32)
            .min(MODEL_CARD_THUMB + 64.);
        let indices = Rc::new(entry.live2d.clone());
        let rows = indices.len().div_ceil(columns);
        let list = uniform_list(
            "live2d-cards",
            rows,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|row| {
                        let cards: Vec<AnyElement> = indices
                            .iter()
                            .skip(row * columns)
                            .take(columns)
                            .map(|&index| this.render_model_card(index, card, cx))
                            .collect();
                        div()
                            .flex()
                            .gap(px(CARD_GAP))
                            .px(px(pad))
                            .pb(px(CARD_GAP))
                            .children(cards)
                            .into_any_element()
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.character.live2d_scroll)
        .size_full()
        .pb(px(90.));

        let selected = self.character.live2d_selected.len();
        let bar = (selected > 0).then(|| {
            action_bar(
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .child(selected_label(selected, tr!("个模型", "models")))
                    .child(
                        ghost_button("live2d-clear", tr!("取消选择", "Clear selection")).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.character.live2d_selected.clear();
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        primary_button("live2d-export", tr!("导出…", "Export…"), true)
                            .on_click(cx.listener(|this, _, _, cx| this.open_live2d_export(cx))),
                    ),
            )
        });
        div()
            .size_full()
            .relative()
            .flex()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .relative()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("live2d-area")
                            .flex_1()
                            .min_h_0()
                            .relative()
                            .pt(px(24.))
                            .child(list)
                            .vertical_scrollbar(&self.character.live2d_scroll),
                    )
                    .children(bar),
            )
            .children(drawer)
            .into_any_element()
    }

    pub(super) fn render_model_card(
        &mut self,
        index: usize,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(data) = self.state.live2d_data().cloned() else {
            return div().into_any_element();
        };
        let Some(entry) = data.index.entries.get(index) else {
            return div().into_any_element();
        };
        let thumb = self.live2d_thumb(index, 0, cx);
        let selected = self.character.live2d_selected.contains(&index);
        let focused = self.character.live2d_drawer == Some(index);
        let complete = entry.model.is_complete();
        let problems = entry.model.problems().len();
        let name = entry.model.name.clone();
        let preview: AnyElement = match thumb {
            Some(Thumb::Ready(path)) => img(path)
                .size_full()
                .rounded(px(MODEL_CARD_RADIUS))
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            Some(Thumb::Failed(reason)) => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p(px(12.))
                .text_size(px(11.5))
                .text_color(hsla(WARNING))
                .child(reason)
                .into_any_element(),
            Some(Thumb::Pending) => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .text_color(hsla(TEXT_FAINT))
                .child(tr!("载入中…", "Loading…"))
                .into_any_element(),
            None => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .text_color(hsla(TEXT_FAINT))
                .child(tr!("没有贴图", "No texture"))
                .into_any_element(),
        };
        div()
            .id(("model-card", index))
            .w(px(width))
            .flex()
            .flex_col()
            .gap(px(10.))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                let selected = &mut this.character.live2d_selected;
                if !selected.remove(&index) {
                    selected.insert(index);
                }
                cx.notify();
            }))
            .child(
                div()
                    .relative()
                    .h(px(MODEL_CARD_THUMB))
                    .rounded(px(MODEL_CARD_RADIUS))
                    .overflow_hidden()
                    .bg(hsla(BG_CARD))
                    .child(preview)
                    .when(selected || focused, |this| {
                        this.child(selection_ring(
                            MODEL_CARD_RADIUS,
                            if selected { ACCENT } else { FOCUS_RING },
                        ))
                    })
                    .child(
                        // State only: the whole card toggles the selection.
                        div()
                            .absolute()
                            .top(px(10.))
                            .left(px(10.))
                            .size(px(26.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(hsla_alpha(BG_APP, 0.72))
                            .child(check_glyph(selected)),
                    )
                    .child(
                        div()
                            .id(("model-details", index))
                            .absolute()
                            .top(px(10.))
                            .right(px(10.))
                            .size(px(26.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(hsla_alpha(BG_APP, 0.72))
                            .cursor_pointer()
                            .hover(|style| style.bg(hsla(BG_BUTTON_HOVER)))
                            .child(icon("app/info.svg", 15., TEXT_SECONDARY))
                            .tooltip(|window, cx| {
                                gpui_component::tooltip::Tooltip::new(tr!("详情", "Details"))
                                    .build(window, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.character.live2d_drawer = Some(index);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .h(px(MODEL_CARD_CAPTION - 10.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(mono_note(name).text_size(px(12.)).text_color(hsla(TEXT)))
                    .child(
                        div()
                            .text_size(px(SIZE_GROUP))
                            .text_color(hsla(if complete { TEXT_FAINT } else { WARNING }))
                            .child(if complete {
                                tr!("完整", "Complete").to_owned()
                            } else {
                                tr!(
                                    "不完整 · {problems} 个问题",
                                    "Incomplete · {problems} problems",
                                    problems = problems
                                )
                            }),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_model_drawer(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let index = self.character.live2d_drawer?;
        let data = self.state.live2d_data()?.clone();
        let entry = data.index.entries.get(index)?;
        let model = &entry.model;
        let mut rows: Vec<AnyElement> = Vec::new();
        for (directory, files) in file_tree(&model.files) {
            if let Some(directory) = &directory {
                rows.push(tree_row(
                    format!("{directory}/"),
                    String::new(),
                    true,
                    TEXT_FAINT,
                    0.,
                ));
            }
            let indent = if directory.is_some() { 18. } else { 0. };
            for file in files {
                let meta = match file.status {
                    FileStatus::Ok => match (&file.texture, file.size) {
                        (Some(texture), _) => {
                            format!("{} × {}", texture.info.width, texture.info.height)
                        }
                        (None, Some(size)) => format!("{} B", fmt_count(size as usize)),
                        (None, None) => String::new(),
                    },
                    status => status.label().to_owned(),
                };
                rows.push(tree_row(
                    file_name_of(&file.path).to_owned(),
                    meta,
                    false,
                    status_color(file.status),
                    indent,
                ));
            }
        }
        let problems: Vec<AnyElement> = model
            .problems()
            .into_iter()
            .map(|(problem, file)| {
                div()
                    .text_size(px(SIZE_MONO))
                    .text_color(hsla(WARNING_BODY))
                    .child(format!(
                        "{} · {}{}",
                        problem.label(),
                        file.path,
                        file.detail
                            .as_ref()
                            .map(|d| tr!("：{}", ": {}", d.text()))
                            .unwrap_or_default()
                    ))
                    .into_any_element()
            })
            .collect();
        let core = self.state.live2d_core.get(&model.name).map(core_line);
        let stat = |value: String, label: &'static str| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(18.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(value),
                )
                .child(
                    div()
                        .text_size(px(SIZE_GROUP))
                        .text_color(hsla(TEXT_FAINT))
                        .child(label),
                )
        };
        let close = cx.listener(|this: &mut Self, _: &gpui::ClickEvent, _, cx| {
            this.character.live2d_drawer = None;
            cx.notify();
        });
        let body = page_scroll(
            "model-drawer",
            &self.character.drawer_scroll,
            div()
                .flex()
                .flex_col()
                .gap(px(20.))
                .px(px(28.))
                .pt(px(6.))
                .pb(px(24.))
                .child(
                    div()
                        .flex()
                        .gap(px(28.))
                        .child(stat(fmt_count(model.count(Role::Expression)), tr!("表情", "Expressions")))
                        .child(stat(fmt_count(model.count(Role::Motion)), tr!("动作", "Motions")))
                        .child(stat(fmt_count(model.files.len()), tr!("文件", "Files"))),
                )
                .children(core.map(|line| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(group_title(tr!("Core 校验", "Core check")))
                        .child(
                            div()
                                .text_size(px(SIZE_CONTROL))
                                .text_color(hsla(SUCCESS_TEXT))
                                .child(line),
                        )
                }))
                .when(!problems.is_empty(), |this| {
                    this.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .p(px(12.))
                            .rounded(px(10.))
                            .bg(hsla(BG_WARN_PANEL))
                            .child(
                                div()
                                    .text_size(px(SIZE_GROUP))
                                    .text_color(hsla(WARNING))
                                    .child(tr!("不完整：以下文件不会导出", "Incomplete: these files will not be exported")),
                            )
                            .children(problems),
                    )
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(group_title(tr!("导出内容", "Export contents")))
                        .child(mono(div().flex().flex_col().text_size(px(12.)).children(rows))),
                )
                .child(
                    div()
                        .text_size(px(SIZE_GROUP))
                        .line_height(px(19.))
                        .text_color(hsla(TEXT_FAINT))
                        .child(tr!("导出的是运行时资源（model3.json、moc3、贴图、表情、动作），不是 Cubism Editor 的 .cmo3 工程。", "These are runtime resources (model3.json, moc3, textures, expressions, motions), not a Cubism Editor .cmo3 project.")),
                ),
        );
        Some(drawer_frame(DRAWER_WIDTH, model.name.clone(), close, body).into_any_element())
    }

    pub(super) fn open_live2d_export(&mut self, cx: &mut Context<Self>) {
        let Some((data, index)) = self.current_entry() else {
            return;
        };
        let entry = &data.entries[index];
        let indices: Vec<usize> = self.character.live2d_selected.iter().copied().collect();
        let count = indices.len();
        let thumbs: Vec<PathBuf> = indices
            .iter()
            .filter_map(|&i| match self.live2d.thumbs.get(&(i, 0)) {
                Some(Thumb::Ready(path)) => Some(path.clone()),
                _ => None,
            })
            .take(2)
            .collect();
        self.open_export(
            ExportPanel {
                kind: ExportKind::Live2d { indices },
                title: tr!(
                    "导出 {} 个 Live2D 模型",
                    "Export {} Live2D models",
                    fmt_count(count)
                ),
                subtitle: tr!(
                    "{} · 运行时资源整包",
                    "{} · Runtime resource package",
                    entry.display_name()
                ),
                destination: vec![crate::live2d::OUTPUT_FOLDER.to_owned()],
                thumbs,
                agree: false,
                scope: None,
            },
            cx,
        );
    }
}
