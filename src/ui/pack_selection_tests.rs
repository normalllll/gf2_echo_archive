use super::*;
use std::collections::BTreeSet;

use crate::audio::PackStream;

fn stream(index: usize, name: Option<&str>) -> PackStream {
    PackStream {
        index,
        cue_name: name.map(|s| s.to_string()),
    }
}

fn set(keys: &[&str]) -> BTreeSet<String> {
    keys.iter().map(|s| s.to_string()).collect()
}

fn tracks(keys: &[&str]) -> Vec<String> {
    keys.iter().map(|s| s.to_string()).collect()
}

#[test]
fn track_key_single_name() {
    assert_eq!(track_key(Some("VO_A"), 5), "VO_A");
}

#[test]
fn track_key_uses_first_of_several() {
    assert_eq!(track_key(Some("A; B"), 2), "A");
}

#[test]
fn track_key_trims_spaces() {
    assert_eq!(track_key(Some("  A  "), 2), "A");
}

#[test]
fn track_key_none_uses_index() {
    assert_eq!(track_key(None, 1), "#1");
    assert_eq!(track_key(None, 12), "#12");
}

#[test]
fn track_key_empty_uses_index() {
    assert_eq!(track_key(Some(""), 4), "#4");
}

#[test]
fn track_key_empty_first_part_uses_index() {
    assert_eq!(track_key(Some(" ; B"), 3), "#3");
}

fn named(names: &[&str]) -> Vec<PackStream> {
    names
        .iter()
        .enumerate()
        .map(|(i, n)| stream(i + 1, Some(n)))
        .collect()
}

#[test]
fn occurrence_keys_unique_names_unchanged() {
    let s = named(&["A", "B", "C"]);
    assert_eq!(occurrence_keys(&s), tracks(&["A", "B", "C"]));
}

#[test]
fn occurrence_keys_two_same_names() {
    let n = "VO_c_TololoDorm_Bedroom_01_Idle";
    let s = named(&[n, n]);
    assert_eq!(occurrence_keys(&s), tracks(&[n, &format!("{n} #2")]));
}

#[test]
fn occurrence_keys_five_interleaved() {
    let h = "VO_Peri_Series_Hitted";
    let s = named(&[h, "X", h, "Y", h, h, "Z", h]);
    assert_eq!(
        occurrence_keys(&s),
        tracks(&[
            h,
            "X",
            &format!("{h} #2"),
            "Y",
            &format!("{h} #3"),
            &format!("{h} #4"),
            "Z",
            &format!("{h} #5"),
        ])
    );
}

#[test]
fn occurrence_keys_case_insensitive_grouping() {
    let s = named(&["A", "a"]);
    assert_eq!(occurrence_keys(&s), tracks(&["A", "a #2"]));
}

#[test]
fn occurrence_keys_unnamed_keep_index_without_collision() {
    let s = vec![stream(1, None), stream(2, None), stream(7, Some(""))];
    assert_eq!(occurrence_keys(&s), tracks(&["#1", "#2", "#7"]));
}

#[test]
fn occurrence_keys_empty_slice() {
    assert!(occurrence_keys(&[]).is_empty());
}

#[test]
fn occurrence_keys_first_name_only() {
    let s = named(&["A; B", "A"]);
    assert_eq!(occurrence_keys(&s), tracks(&["A", "A #2"]));
}

#[test]
fn occurrence_positions_second_only() {
    let s = named(&["X", "Y", "X"]);
    let got = occurrence_positions(&s, &set(&["X #2"]));
    assert_eq!(got, BTreeSet::from([2usize]));
}

#[test]
fn occurrence_positions_plain_is_first_only() {
    let s = named(&["X", "Y", "X"]);
    let got = occurrence_positions(&s, &set(&["X"]));
    assert_eq!(got, BTreeSet::from([0usize]));
}

#[test]
fn occurrence_positions_both() {
    let s = named(&["X", "Y", "X"]);
    let got = occurrence_positions(&s, &set(&["X", "X #2"]));
    assert_eq!(got, BTreeSet::from([0usize, 2]));
}

#[test]
fn occurrence_positions_case_insensitive() {
    let s = named(&["X", "Y", "X"]);
    let got = occurrence_positions(&s, &set(&["x #2"]));
    assert_eq!(got, BTreeSet::from([2usize]));
}

#[test]
fn occurrence_positions_empty_keys() {
    let s = named(&["X", "X"]);
    assert!(occurrence_positions(&s, &BTreeSet::new()).is_empty());
}

#[test]
fn occurrence_positions_absent_key_ignored() {
    let s = named(&["X", "Y"]);
    let got = occurrence_positions(&s, &set(&["Y", "ZZZ", "X #2"]));
    assert_eq!(got, BTreeSet::from([1usize]));
}

#[test]
fn toggle_pack_absent_becomes_all() {
    let mut s = Selections::default();
    s.toggle_pack("p");
    assert_eq!(s.get("p"), Some(&PackSelection::All));
    assert_eq!(s.state("p"), CheckState::All);
}

#[test]
fn toggle_pack_all_removes() {
    let mut s = Selections::default();
    s.toggle_pack("p");
    s.toggle_pack("p");
    assert_eq!(s.get("p"), None);
    assert_eq!(s.state("p"), CheckState::None);
    assert!(s.is_empty());
}

#[test]
fn toggle_pack_partial_becomes_all() {
    let all = tracks(&["a", "b", "c"]);
    let mut s = Selections::default();
    s.toggle_track("p", "a", &all);
    assert_eq!(s.state("p"), CheckState::Partial);
    s.toggle_pack("p");
    assert_eq!(s.state("p"), CheckState::All);
    assert_eq!(s.get("p"), Some(&PackSelection::All));
}

#[test]
fn toggle_track_from_absent_selects_one() {
    let all = tracks(&["a", "b", "c"]);
    let mut s = Selections::default();
    s.toggle_track("p", "a", &all);
    assert_eq!(s.state("p"), CheckState::Partial);
    assert_eq!(s.get("p"), Some(&PackSelection::Tracks(set(&["a"]))));
    assert!(s.is_track_selected("p", "a"));
    assert!(!s.is_track_selected("p", "b"));
}

#[test]
fn selecting_remaining_tracks_ends_in_all() {
    let all = tracks(&["a", "b", "c"]);
    let mut s = Selections::default();
    s.toggle_track("p", "a", &all);
    s.toggle_track("p", "b", &all);
    assert_eq!(s.state("p"), CheckState::Partial);
    s.toggle_track("p", "c", &all);
    assert_eq!(s.state("p"), CheckState::All);
    assert_eq!(s.get("p"), Some(&PackSelection::All));
}

#[test]
fn toggle_track_on_all_deselects_just_that_track() {
    let all = tracks(&["a", "b", "c"]);
    let mut s = Selections::default();
    s.toggle_pack("p");
    s.toggle_track("p", "b", &all);
    assert_eq!(s.state("p"), CheckState::Partial);
    assert_eq!(s.get("p"), Some(&PackSelection::Tracks(set(&["a", "c"]))));
    assert!(!s.is_track_selected("p", "b"));
    assert!(s.is_track_selected("p", "a"));
}

#[test]
fn is_track_selected_true_for_all_pack() {
    let mut s = Selections::default();
    s.toggle_pack("p");
    assert!(s.is_track_selected("p", "anything"));
}

#[test]
fn is_track_selected_false_for_absent_pack() {
    let s = Selections::default();
    assert!(!s.is_track_selected("p", "a"));
}

#[test]
fn deselecting_only_track_removes_pack() {
    let all = tracks(&["a", "b"]);
    let mut s = Selections::default();
    s.toggle_track("p", "a", &all);
    s.toggle_track("p", "a", &all);
    assert_eq!(s.state("p"), CheckState::None);
    assert_eq!(s.get("p"), None);
    assert!(s.is_empty());
}

#[test]
fn single_track_pack_toggles_all_then_removed() {
    let all = tracks(&["only"]);
    let mut s = Selections::default();
    s.toggle_track("p", "only", &all);
    assert_eq!(s.state("p"), CheckState::All);
    s.toggle_track("p", "only", &all);
    assert_eq!(s.state("p"), CheckState::None);
    assert!(s.is_empty());
}

#[test]
fn packs_are_independent() {
    let all = tracks(&["a", "b"]);
    let mut s = Selections::default();
    s.toggle_pack("p");
    s.toggle_track("q", "a", &all);
    assert_eq!(s.state("p"), CheckState::All);
    assert_eq!(s.state("q"), CheckState::Partial);
    s.toggle_pack("p");
    assert_eq!(s.state("p"), CheckState::None);
    assert_eq!(s.state("q"), CheckState::Partial);
    assert!(!s.is_empty());
}

#[test]
fn counts_over_mix() {
    let all = tracks(&["a", "b", "c", "d", "e"]);
    let mut s = Selections::default();
    s.toggle_pack("p1");
    s.toggle_pack("p2");
    s.toggle_track("p3", "a", &all);
    s.toggle_track("p3", "b", &all);
    s.toggle_track("p3", "c", &all);
    assert_eq!(s.counts(), (2, 3));
}

#[test]
fn counts_empty() {
    assert_eq!(Selections::default().counts(), (0, 0));
}

#[test]
fn clear_empties() {
    let mut s = Selections::default();
    s.toggle_pack("p");
    s.toggle_pack("q");
    assert!(!s.is_empty());
    s.clear();
    assert!(s.is_empty());
    assert_eq!(s.state("p"), CheckState::None);
    assert_eq!(s.counts(), (0, 0));
}
