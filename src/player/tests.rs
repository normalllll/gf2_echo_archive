use super::lookup::{story_sources, stream_position};
use super::peaks::peaks;
use super::resample::resample;
use super::timing::audible_frame;
use crate::audio::PackStream;
use crate::catalog::SourceInfo;
use crate::settings::{PlayerSettings, Settings};
use std::path::{Path, PathBuf};
use std::time::Duration;

// ---- peaks ----

#[test]
fn peaks_mono_known_values() {
    let samples = [0.1, -0.5, 0.3, 0.9, -0.2, 0.4];
    let result = peaks(&samples, 1, 3);
    assert_eq!(result, vec![[-0.5, 0.1], [0.3, 0.9], [-0.2, 0.4]]);
}

#[test]
fn peaks_mono_uneven_bucket_boundaries() {
    // n = 5, buckets = 2: bucket 0 = frames 0..2, bucket 1 = frames 2..5.
    let samples = [0.5, -0.5, 0.25, 0.75, -0.25];
    let result = peaks(&samples, 1, 2);
    assert_eq!(result, vec![[-0.5, 0.5], [-0.25, 0.75]]);
}

#[test]
fn peaks_stereo_mixes_to_mean() {
    // L=1.0, R=-1.0 -> 0.0; L=0.5, R=0.25 -> 0.375.
    let samples = [1.0, -1.0, 0.5, 0.25];
    let result = peaks(&samples, 2, 2);
    assert_eq!(result, vec![[0.0, 0.0], [0.375, 0.375]]);
}

#[test]
fn peaks_more_buckets_than_frames_leaves_empty_buckets_zero() {
    // n = 2, buckets = 4: ranges 0..0, 0..1, 1..1, 1..2.
    let samples = [0.5, -0.5];
    let result = peaks(&samples, 1, 4);
    assert_eq!(
        result,
        vec![[0.0, 0.0], [0.5, 0.5], [0.0, 0.0], [-0.5, -0.5]]
    );
}

#[test]
fn peaks_zero_buckets_is_empty() {
    assert!(peaks(&[0.1, 0.2], 1, 0).is_empty());
    assert!(peaks(&[], 2, 0).is_empty());
}

#[test]
fn peaks_empty_input_gives_zero_buckets() {
    assert_eq!(peaks(&[], 1, 3), vec![[0.0, 0.0]; 3]);
    assert_eq!(peaks(&[], 2, 5), vec![[0.0, 0.0]; 5]);
}

#[test]
fn peaks_ignores_trailing_partial_frame() {
    // Stereo with 5 samples: only two whole frames; the last 9.0 is ignored.
    let samples = [0.5, 0.5, -0.5, -0.5, 9.0];
    let result = peaks(&samples, 2, 2);
    assert_eq!(result, vec![[0.5, 0.5], [-0.5, -0.5]]);
}

// ---- timing ----

#[test]
fn audible_frame_zero_latency_is_written() {
    assert_eq!(audible_frame(12345, Duration::ZERO, 48000), 12345);
}

#[test]
fn audible_frame_subtracts_latency_in_frames() {
    assert_eq!(audible_frame(1000, Duration::from_millis(10), 48000), 520);
}

#[test]
fn audible_frame_rounds_half_away_from_zero() {
    // 5 ms at 44100 Hz = 220.5 frames, rounds to 221.
    assert_eq!(audible_frame(1000, Duration::from_micros(5000), 44100), 779);
}

#[test]
fn audible_frame_rounds_to_nearest() {
    // 1 ms at 44100 Hz = 44.1 frames -> 44; 1.2 ms = 52.92 -> 53.
    assert_eq!(audible_frame(1000, Duration::from_millis(1), 44100), 956);
    assert_eq!(audible_frame(1000, Duration::from_micros(1200), 44100), 947);
}

#[test]
fn audible_frame_saturates_at_zero() {
    assert_eq!(audible_frame(100, Duration::from_millis(10), 48000), 0);
    assert_eq!(audible_frame(0, Duration::from_secs(1), 48000), 0);
}

// ---- lookup ----

fn stream(index: usize, cue: Option<&str>) -> PackStream {
    PackStream {
        index,
        cue_name: cue.map(str::to_string),
    }
}

#[test]
fn stream_position_exact_match() {
    let streams = [
        stream(1, Some("VO_Main_01_0001")),
        stream(2, Some("VO_Main_01_0002")),
    ];
    assert_eq!(stream_position(&streams, "VO_Main_01_0002"), Some(1));
}

#[test]
fn stream_position_matches_second_joined_name() {
    let streams = [stream(1, Some("Other")), stream(2, Some("A; B"))];
    assert_eq!(stream_position(&streams, "B"), Some(1));
    assert_eq!(stream_position(&streams, "A"), Some(1));
}

#[test]
fn stream_position_is_ascii_case_insensitive() {
    let streams = [stream(1, Some("VO_Main_01_0004"))];
    assert_eq!(stream_position(&streams, "vo_main_01_0004"), Some(0));
    assert_eq!(stream_position(&streams, "VO_MAIN_01_0004"), Some(0));
}

#[test]
fn stream_position_prefix_is_not_a_match() {
    let streams = [stream(1, Some("VO_Main_01_0004_Female"))];
    assert_eq!(stream_position(&streams, "VO_Main_01_0004"), None);
}

#[test]
fn stream_position_none_when_absent_or_unnamed() {
    let streams = [stream(1, None), stream(2, Some("X"))];
    assert_eq!(stream_position(&streams, "Y"), None);
    assert_eq!(stream_position(&[], "X"), None);
}

#[test]
fn stream_position_empty_cue_never_matches() {
    let streams = [
        stream(1, None),
        stream(2, Some("")),
        stream(3, Some("A; ; B")),
    ];
    assert_eq!(stream_position(&streams, ""), None);
}

#[test]
fn stream_position_first_duplicate_wins() {
    let streams = [
        stream(1, Some("Z")),
        stream(2, Some("Dup")),
        stream(3, Some("dup")),
    ];
    assert_eq!(stream_position(&streams, "DUP"), Some(1));
}

fn source(name: &str) -> SourceInfo {
    SourceInfo::from_path(Path::new(name), 10).expect("classifiable file name")
}

#[test]
fn story_sources_selects_cn_not_jp() {
    let sources = [
        source("VO_Chapter_22_EP3_CN.awb"),
        source("VO_Chapter_22_EP3_JP.awb"),
    ];
    assert_eq!(story_sources(&sources, "VO_Chapter_22_EP3", "CN"), vec![0]);
    assert_eq!(story_sources(&sources, "VO_Chapter_22_EP3", "JP"), vec![1]);
}

#[test]
fn story_sources_bank_is_case_insensitive_and_ascending() {
    let sources = [
        source("VO_Chapter_22_EP3_CN.awb"),
        source("VO_Chapter_22_EP4_CN.awb"),
        source("VO_Chapter_22_EP3_CN.acb"),
    ];
    assert_eq!(
        story_sources(&sources, "vo_chapter_22_ep3", "CN"),
        vec![0, 2]
    );
}

#[test]
fn story_sources_excludes_character_category() {
    let sources = [source("VO_Peri_CN.awb"), source("VO_Chapter_22_EP3_CN.awb")];
    assert!(story_sources(&sources, "VO_Peri", "CN").is_empty());
}

#[test]
fn story_sources_unknown_language_is_empty() {
    let sources = [
        source("VO_Chapter_22_EP3_CN.awb"),
        source("VO_Chapter_22_EP3_JP.awb"),
    ];
    assert!(story_sources(&sources, "VO_Chapter_22_EP3", "KR").is_empty());
}

// ---- resample ----

fn sine(frequency: f32, rate: u32, frames: usize, channels: usize, silent_right: bool) -> Vec<f32> {
    let mut out = Vec::with_capacity(frames * channels);
    for i in 0..frames {
        let value =
            (2.0 * std::f64::consts::PI * frequency as f64 * i as f64 / rate as f64).sin() as f32;
        for c in 0..channels {
            out.push(if silent_right && c == 1 { 0.0 } else { value });
        }
    }
    out
}

fn assert_frame_count(output_len: usize, channels: usize, input_frames: usize, from: u32, to: u32) {
    assert_eq!(output_len % channels, 0);
    let expected = (input_frames as f64 * to as f64 / from as f64).round();
    let tolerance = (expected * 0.01).max(64.0);
    let actual = (output_len / channels) as f64;
    assert!(
        (actual - expected).abs() <= tolerance,
        "frames {actual} vs expected {expected}"
    );
}

fn crossings(samples: &[f32]) -> usize {
    samples
        .windows(2)
        .filter(|w| w[0] <= 0.0 && w[1] > 0.0)
        .count()
}

#[test]
fn resample_same_rate_is_identity() {
    let input = vec![0.1, -0.2, 0.3, 0.4, -0.5, 0.6];
    assert_eq!(resample(&input, 2, 48000, 48000), input);
}

#[test]
fn resample_mono_frame_count_up_and_down() {
    let input = sine(440.0, 44100, 44100, 1, false);
    let up = resample(&input, 1, 44100, 48000);
    assert_frame_count(up.len(), 1, 44100, 44100, 48000);
    let down = resample(&input, 1, 44100, 22050);
    assert_frame_count(down.len(), 1, 44100, 44100, 22050);
}

#[test]
fn resample_sine_keeps_frequency_and_amplitude() {
    let input = sine(440.0, 44100, 44100, 1, false);
    let output = resample(&input, 1, 44100, 48000);
    let len = output.len();
    let middle = &output[len / 10..len - len / 10];
    let cycles = crossings(middle) as f64 / (middle.len() as f64 / len as f64);
    assert!((cycles - 440.0).abs() <= 3.0, "cycles {cycles}");
    let peak = output.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    assert!((0.9..=1.1).contains(&peak), "peak {peak}");
}

#[test]
fn resample_stereo_channels_are_independent() {
    let input = sine(440.0, 44100, 44100, 2, true);
    let output = resample(&input, 2, 44100, 48000);
    assert_frame_count(output.len(), 2, 44100, 44100, 48000);
    let right_peak = output
        .chunks_exact(2)
        .fold(0.0f32, |m, f| m.max(f[1].abs()));
    assert!(right_peak < 0.01, "right peak {right_peak}");
    let left_peak = output
        .chunks_exact(2)
        .fold(0.0f32, |m, f| m.max(f[0].abs()));
    assert!((0.9..=1.1).contains(&left_peak), "left peak {left_peak}");
}

// ---- player settings ----

fn temp_file(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "gf2_player_settings_{}_{}.json",
        label,
        std::process::id()
    ))
}

#[test]
fn player_settings_defaults() {
    let player = PlayerSettings::default();
    assert_eq!(player.volume, 0.8);
    assert!(!player.muted);
    assert_eq!(player.output_device, None);
    assert!(!player.autoplay_next);
}

#[test]
fn settings_without_player_key_load_default_player() {
    let path = temp_file("missing");
    std::fs::write(&path, r#"{"sidebar_collapsed":true}"#).unwrap();
    let settings = Settings::load_from(&path);
    std::fs::remove_file(&path).unwrap();
    let default = PlayerSettings::default();
    assert_eq!(settings.player.volume, default.volume);
    assert_eq!(settings.player.muted, default.muted);
    assert_eq!(settings.player.output_device, default.output_device);
    assert_eq!(settings.player.autoplay_next, default.autoplay_next);
    assert!(settings.sidebar_collapsed);
}

#[test]
fn player_settings_round_trip() {
    let path = temp_file("roundtrip");
    let mut settings = Settings::default();
    settings.player = PlayerSettings {
        volume: 0.35,
        muted: true,
        output_device: Some("Speakers (Realtek)".to_string()),
        autoplay_next: true,
    };
    settings.save_to(&path).unwrap();
    let loaded = Settings::load_from(&path);
    std::fs::remove_file(&path).unwrap();
    assert!((loaded.player.volume - 0.35).abs() < 1e-6);
    assert!(loaded.player.muted);
    assert_eq!(
        loaded.player.output_device.as_deref(),
        Some("Speakers (Realtek)")
    );
    assert!(loaded.player.autoplay_next);
}

#[test]
fn wrong_typed_player_falls_back_without_touching_other_fields() {
    let path = temp_file("wrongtype");
    std::fs::write(&path, r#"{"player":"loud","sidebar_collapsed":true}"#).unwrap();
    let settings = Settings::load_from(&path);
    std::fs::remove_file(&path).unwrap();
    let default = PlayerSettings::default();
    assert_eq!(settings.player.volume, default.volume);
    assert_eq!(settings.player.muted, default.muted);
    assert_eq!(settings.player.output_device, default.output_device);
    assert_eq!(settings.player.autoplay_next, default.autoplay_next);
    assert!(settings.sidebar_collapsed);
}
