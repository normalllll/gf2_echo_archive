use super::{CARD_GAP, backdrop_fill};
use crate::ui::{
    EchoArchive,
    export::{ExportKind, ExportPanel},
    fmt_count,
    portrait::{Backdrop, Thumb, checker_backdrop},
    roster::CharEntry,
    theme::*,
    widgets::{
        action_bar, check_badge, chip, empty_state, ghost_button, mono_note, primary_button,
        selected_label, selection_ring,
    },
};
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    StatefulInteractiveElement, Styled, StyledImage, div, img, prelude::FluentBuilder, px,
    uniform_list,
};
use gpui_component::scroll::ScrollableElement;
use std::{collections::BTreeSet, path::PathBuf, rc::Rc};

const CARD_CAPTION: f32 = 34.;
const CARD_MAX: f32 = 420.;
const CARD_RADIUS: f32 = 16.;

impl EchoArchive {
    // -----------------------------------------------------------------------
    // Portrait tab.

    pub(super) fn render_portrait_tab(
        &mut self,
        entry: &CharEntry,
        main_width: f32,
        pad: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(portrait) = self.state.portrait_data().cloned() else {
            return empty_state(tr!(
                "立绘索引尚未载入。",
                "The portrait index is not loaded yet."
            ));
        };
        let sizes: BTreeSet<(usize, usize)> = entry
            .portraits
            .iter()
            .filter_map(|&i| portrait.index.entries.get(i))
            .map(|e| (e.portrait.width(), e.portrait.height()))
            .collect();
        let size_note = match sizes.iter().next() {
            Some((w, h)) if sizes.len() == 1 => tr!(
                "原尺寸透明 PNG · {w} × {h}",
                "Full-size transparent PNG · {w} × {h}",
                w = w,
                h = h
            ),
            _ => tr!("原尺寸透明 PNG", "Full-size transparent PNG").to_owned(),
        };
        let current = self.character.portrait_backdrop;
        let toolbar = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(12.))
            .pt(px(20.))
            .pb(px(8.))
            .px(px(pad))
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(hsla(TEXT_MUTED))
                    .child(size_note),
            )
            .child(div().flex_1())
            .child(
                div()
                    .text_size(px(SIZE_CONTROL))
                    .text_color(hsla(TEXT_FAINT))
                    .child(tr!("背景", "Backdrop")),
            )
            .child(
                div().flex().gap(px(4.)).children(
                    [
                        (Backdrop::Dark, "bg-dark", tr!("深色", "Dark")),
                        (Backdrop::Checker, "bg-checker", tr!("棋盘格", "Checker")),
                        (Backdrop::White, "bg-white", tr!("白", "White")),
                    ]
                    .into_iter()
                    .map(|(kind, id, label)| {
                        chip(id, current == kind, true)
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.character.portrait_backdrop = kind;
                                cx.notify();
                            }))
                    }),
                ),
            );

        let content_width = (main_width - pad * 2.).max(200.);
        let columns: usize = if content_width >= 800. { 3 } else { 2 };
        let card =
            ((content_width - CARD_GAP * (columns - 1) as f32) / columns as f32).min(CARD_MAX);
        let indices = Rc::new(entry.portraits.clone());
        let resource = entry.resource.clone().unwrap_or_default();
        let rows = indices.len().div_ceil(columns);
        let list = uniform_list(
            "portrait-cards",
            rows,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|row| {
                        let cards: Vec<AnyElement> = indices
                            .iter()
                            .skip(row * columns)
                            .take(columns)
                            .map(|&index| this.render_portrait_card(index, &resource, card, cx))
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
        .track_scroll(&self.character.portrait_scroll)
        .size_full()
        .pb(px(90.));

        let selected = self.character.portrait_selected.len();
        let bar = (selected > 0).then(|| {
            action_bar(
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .child(selected_label(selected, tr!("张立绘", "portraits")))
                    .child(
                        ghost_button("portrait-clear", tr!("取消选择", "Clear selection"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.character.portrait_selected.clear();
                                cx.notify();
                            })),
                    )
                    .child(
                        primary_button("portrait-export", tr!("导出…", "Export…"), true)
                            .on_click(cx.listener(|this, _, _, cx| this.open_portrait_export(cx))),
                    ),
            )
        });
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(
                div()
                    .id("portrait-area")
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .pt(px(12.))
                    .child(list)
                    .vertical_scrollbar(&self.character.portrait_scroll),
            )
            .children(bar)
            .into_any_element()
    }

    pub(super) fn render_portrait_card(
        &mut self,
        index: usize,
        resource: &str,
        size: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(data) = self.state.portrait_data().cloned() else {
            return div().into_any_element();
        };
        let Some(entry) = data.index.entries.get(index) else {
            return div().into_any_element();
        };
        let thumb = self.portrait_thumb(index, cx);
        let selected = self.character.portrait_selected.contains(&index);
        let name = entry.portrait.name.clone();
        let label = portrait_label(&name, resource);
        let kind = self.character.portrait_backdrop;
        let image: AnyElement = match thumb {
            Thumb::Ready(path) => div()
                .absolute()
                .inset_0()
                .child(
                    img(path)
                        .size_full()
                        .rounded(px(CARD_RADIUS))
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element(),
            Thumb::Pending => div()
                .absolute()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .text_color(hsla(TEXT_FAINT))
                .child(tr!("载入中…", "Loading…"))
                .into_any_element(),
            Thumb::Failed(reason) => div()
                .absolute()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p(px(16.))
                .text_size(px(12.))
                .text_color(hsla(WARNING))
                .child(reason)
                .into_any_element(),
        };
        div()
            .id(("portrait-card", index))
            .w(px(size))
            .flex()
            .flex_col()
            .gap(px(12.))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                let selected = &mut this.character.portrait_selected;
                if !selected.remove(&index) {
                    selected.insert(index);
                }
                cx.notify();
            }))
            .child(
                div()
                    .relative()
                    .w(px(size))
                    .h(px(size))
                    .rounded(px(CARD_RADIUS))
                    .overflow_hidden()
                    .when_some(backdrop_fill(kind), |this, fill| this.bg(hsla(fill)))
                    .when(kind == Backdrop::Checker, |this| {
                        this.child(checker_backdrop(CARD_RADIUS))
                    })
                    .child(image)
                    .when(selected, |this| {
                        this.child(selection_ring(CARD_RADIUS, ACCENT)).child(
                            div()
                                .absolute()
                                .top(px(12.))
                                .left(px(12.))
                                .child(check_badge()),
                        )
                    }),
            )
            .child(
                div()
                    .h(px(CARD_CAPTION - 12.))
                    .flex()
                    .items_baseline()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(SIZE_ROW_TITLE))
                            .font_weight(if selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .child(label),
                    )
                    .child(mono_note(name).flex_1()),
            )
            .into_any_element()
    }

    pub(super) fn open_portrait_export(&mut self, cx: &mut Context<Self>) {
        let Some((data, index)) = self.current_entry() else {
            return;
        };
        let entry = &data.entries[index];
        let indices: Vec<usize> = self.character.portrait_selected.iter().copied().collect();
        let thumbs: Vec<PathBuf> = indices
            .iter()
            .filter_map(|i| match self.portrait.thumbs.get(i) {
                Some(Thumb::Ready(path)) => Some(path.clone()),
                _ => None,
            })
            .take(2)
            .collect();
        let count = indices.len();
        let folder = self.state.portrait_data().and_then(|portrait| {
            indices
                .first()
                .and_then(|&i| portrait.index.entries.get(i))
                .map(|e| e.character_resource.clone())
        });
        let mut destination = vec![crate::portrait::OUTPUT_FOLDER.to_owned()];
        destination.extend(folder);
        self.open_export(
            ExportPanel {
                kind: ExportKind::Portraits { indices },
                title: tr!("导出 {} 张立绘", "Export {} portraits", fmt_count(count)),
                subtitle: tr!(
                    "{} · 原尺寸透明 PNG",
                    "{} · Full-size transparent PNG",
                    entry.display_name()
                ),
                destination,
                thumbs,
                agree: false,
                scope: None,
            },
            cx,
        );
    }
}

/// Variant part of a portrait name: `Avatar_Whole_CharolicSR01` → `SR01`.
fn portrait_label(name: &str, resource: &str) -> String {
    let prefix = format!("{}{resource}", crate::portrait::index::NAME_PREFIX);
    let rest = name
        .get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(&prefix))
        .map_or(name, |_| &name[prefix.len()..])
        .trim_start_matches('_');
    if rest.is_empty() {
        tr!("基础", "Base").to_owned()
    } else {
        rest.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portrait_labels_keep_only_the_variant() {
        assert_eq!(
            portrait_label("Avatar_Whole_CharolicSR01", "Charolic"),
            "SR01"
        );
        assert_eq!(portrait_label("Avatar_Whole_Charolic", "charolic"), "基础");
        assert_eq!(
            portrait_label("Avatar_Whole_NeuralCloud_Lind", ""),
            "NeuralCloud_Lind"
        );
    }
}
