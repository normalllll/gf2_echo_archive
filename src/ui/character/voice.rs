use super::LangFilter;
use crate::catalog::{Language, SourceInfo};
use crate::ui::{
    EchoArchive,
    export::{ExportKind, ExportPanel},
    pack_browser::{
        BrowserInput, BrowserPack, BrowserPage, BrowserSection, TrackOrigin, selection_label,
        selection_text,
    },
    roster::CharEntry,
    state::RowStatus,
    theme::*,
    widgets::{action_bar, chip, empty_state, ghost_button, primary_button, search_field},
};
use gpui::{
    AnyElement, Context, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};
use std::collections::{BTreeMap, BTreeSet};

/// One merged voice row: every CN/JP and AWB/ACB file of one resource.
pub(super) struct VoiceRow {
    key: String,
    title: String,
    sources: Vec<usize>,
    languages: String,
    packaging: String,
    character_voice: bool,
}

/// The resource name without `VO_` and the character's own name tokens;
/// nothing left means the base voice pack. Never translated or guessed.
pub fn voice_title(key: &str, names: &[String]) -> String {
    let rest = key
        .get(..3)
        .filter(|prefix| prefix.eq_ignore_ascii_case("VO_"))
        .map_or(key, |_| &key[3..]);
    let kept: Vec<&str> = rest
        .split('_')
        .filter(|token| {
            !token.is_empty() && !names.iter().any(|name| name.eq_ignore_ascii_case(token))
        })
        .collect();
    if kept.is_empty() {
        tr!("基础语音", "Base voice").to_owned()
    } else {
        kept.join("_")
    }
}

fn is_character_voice(key: &str) -> bool {
    key.get(..3)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("VO_"))
}

fn language_label(languages: &BTreeSet<Language>) -> String {
    let has = |language| languages.contains(&language);
    match (has(Language::Cn), has(Language::Jp)) {
        (true, true) => "CN · JP".to_owned(),
        (true, false) => "CN".to_owned(),
        (false, true) => "JP".to_owned(),
        (false, false) => tr!("通用", "Common").to_owned(),
    }
}

fn voice_rows(entry: &CharEntry, sources: &[SourceInfo]) -> Vec<VoiceRow> {
    let names: Vec<String> = entry
        .resource
        .iter()
        .chain(entry.aliases.iter().filter(|alias| alias.is_ascii()))
        .cloned()
        .collect();
    let mut grouped: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for &index in &entry.voice {
        if let Some(source) = sources.get(index) {
            grouped.entry(source.key.as_str()).or_default().push(index);
        }
    }
    grouped
        .into_iter()
        .map(|(key, indices)| {
            let languages: BTreeSet<Language> =
                indices.iter().map(|&i| sources[i].language).collect();
            let kinds: BTreeSet<&str> = indices.iter().map(|&i| sources[i].kind.label()).collect();
            VoiceRow {
                key: key.to_owned(),
                title: voice_title(key, &names),
                languages: language_label(&languages),
                packaging: kinds.into_iter().collect::<Vec<_>>().join(" + "),
                character_voice: is_character_voice(key),
                sources: indices,
            }
        })
        .collect()
}

const ROW_VOICE: f32 = 60.;

impl EchoArchive {
    // -----------------------------------------------------------------------
    // Voice-pack tab.

    /// The character's packs under the language filter, whatever the search,
    /// as (character voices, related sounds).
    fn voice_packs(&self, entry: &CharEntry, query: &str) -> (Vec<BrowserPack>, Vec<BrowserPack>) {
        let lang = self.character.lang;
        voice_rows(entry, &self.state.sources)
            .into_iter()
            .filter(|row| {
                row.sources
                    .iter()
                    .any(|&i| lang.accepts(self.state.sources[i].language))
            })
            .map(|row| {
                let status = self.voice_status(&row);
                let pack = BrowserPack {
                    name_matches: query.is_empty()
                        || row.key.to_lowercase().contains(query)
                        || row.title.to_lowercase().contains(query),
                    note: row.key.clone(),
                    key: row.key,
                    title: row.title,
                    languages: row.languages,
                    packaging: row.packaging,
                    sources: row.sources,
                    status,
                };
                (pack, row.character_voice)
            })
            .fold(
                (Vec::new(), Vec::new()),
                |(mut voices, mut others), (pack, voice)| {
                    if voice {
                        voices.push(pack);
                    } else {
                        others.push(pack);
                    }
                    (voices, others)
                },
            )
    }

    pub(super) fn render_voice_tab(
        &mut self,
        entry: &CharEntry,
        pad: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.state.is_scanned() {
            return empty_state(tr!("音频尚未扫描。", "Audio has not been scanned yet."));
        }
        let query = self.character.voice_query.trim().to_lowercase();
        let lang = self.character.lang;
        let (voices, others) = self.voice_packs(entry, &query);
        let sections = vec![
            BrowserSection {
                title: Some(tr!("角色语音 · {}", "Character voices · {}", voices.len())),
                packs: voices,
            },
            BrowserSection {
                title: Some(tr!("相关音效 · {}", "Related sounds · {}", others.len())),
                packs: others,
            },
        ];
        let list = self.render_pack_browser(
            BrowserInput {
                page: BrowserPage::Voice,
                sections,
                query,
                lang,
                origin_label: entry.display_name(),
                origin: TrackOrigin {
                    page: BrowserPage::Voice,
                    character: Some(entry.key.clone()),
                    filter: None,
                    pack: String::new(),
                    track: String::new(),
                },
                pack_height: ROW_VOICE,
                pad,
                empty: tr!(
                    "没有符合筛选条件的音频包。",
                    "No audio packs match the filter."
                ),
            },
            cx,
        );

        let toolbar = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(12.))
            .pt(px(20.))
            .pb(px(8.))
            .px(px(pad))
            .child(search_field(&self.voice_search, 34., cx).w(px(280.)))
            .child(
                div().flex().gap(px(4.)).children(
                    [
                        (LangFilter::All, "lang-all", tr!("全部", "All")),
                        (LangFilter::Cn, "lang-cn", "CN"),
                        (LangFilter::Jp, "lang-jp", "JP"),
                    ]
                    .into_iter()
                    .map(|(filter, id, label)| {
                        chip(id, lang == filter, true)
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.character.lang = filter;
                                cx.notify();
                            }))
                    }),
                ),
            );

        let bar = (!self.character.voice_selected.is_empty()).then(|| {
            action_bar(
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .child(selection_label(&self.character.voice_selected))
                    .child(
                        div()
                            .text_size(px(SIZE_CONTROL))
                            .text_color(hsla(TEXT_MUTED))
                            .child(lang.label()),
                    )
                    .child(
                        ghost_button("voice-clear", tr!("取消选择", "Clear selection")).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.character.voice_selected.clear();
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        primary_button("voice-export", tr!("导出…", "Export…"), true)
                            .on_click(cx.listener(|this, _, _, cx| this.open_voice_export(cx))),
                    ),
            )
        });
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(div().flex_1().min_h_0().child(list))
            .children(bar)
            .into_any_element()
    }

    fn voice_status(&self, row: &VoiceRow) -> Option<RowStatus> {
        let statuses: Vec<RowStatus> = row
            .sources
            .iter()
            .filter_map(|&i| {
                self.state
                    .row_status
                    .get(&self.state.sources[i].path)
                    .copied()
            })
            .collect();
        let find = |wanted: fn(&RowStatus) -> bool| statuses.iter().find(|s| wanted(s)).copied();
        find(|s| matches!(s, RowStatus::Decoding))
            .or_else(|| find(|s| matches!(s, RowStatus::Queued)))
            .or_else(|| find(|s| matches!(s, RowStatus::Failed)))
            .or_else(|| find(|s| matches!(s, RowStatus::Warning(_))))
            .or_else(|| find(|s| matches!(s, RowStatus::Done)))
            .or_else(|| find(|s| matches!(s, RowStatus::Tracks(_))))
            .or_else(|| find(|s| matches!(s, RowStatus::Reused)))
            .or_else(|| statuses.first().copied())
    }

    pub(super) fn open_voice_export(&mut self, cx: &mut Context<Self>) {
        let Some((data, index)) = self.current_entry() else {
            return;
        };
        let entry = &data.entries[index];
        let lang = self.character.lang;
        let (voices, others) = self.voice_packs(entry, "");
        let packs: Vec<BrowserPack> = voices.into_iter().chain(others).collect();
        let (sources, tracks) = self.browser_export(&packs, &self.character.voice_selected, lang);
        let title = tr!(
            "导出 {}",
            "Export {}",
            selection_text(&self.character.voice_selected)
        );
        self.open_export(
            ExportPanel {
                kind: ExportKind::Audio {
                    sources,
                    tracks,
                    character: entry.resource.clone(),
                },
                title,
                subtitle: format!("{} · {}", entry.display_name(), lang.label()),
                destination: entry.resource.iter().cloned().collect(),
                thumbs: Vec::new(),
                agree: false,
                scope: None,
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn voice_titles_drop_prefix_and_character_tokens() {
        let charolic = names(&["Charolic", "Krolik"]);
        assert_eq!(voice_title("VO_Charolic", &charolic), "基础语音");
        assert_eq!(voice_title("VO_Bedroom_Charolic", &charolic), "Bedroom");
        assert_eq!(
            voice_title("VO_Lobby_Exclam_krolik", &charolic),
            "Lobby_Exclam"
        );
        assert_eq!(voice_title("C_SR01_Charolic", &charolic), "C_SR01");
        assert_eq!(voice_title("vo_ServR_CHAROLIC", &charolic), "ServR");
    }
}
