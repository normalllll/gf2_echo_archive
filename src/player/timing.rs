//! Where the listener is in a clip.

use std::time::Duration;

/// Frames already heard: `written` minus the output latency in frames,
/// rounded to the nearest frame (halves away from zero), never below zero.
pub fn audible_frame(written: u64, latency: Duration, sample_rate: u32) -> u64 {
    let scaled = latency.as_nanos() * u128::from(sample_rate);
    let frames = (scaled + 500_000_000) / 1_000_000_000;
    written.saturating_sub(u64::try_from(frames).unwrap_or(u64::MAX))
}
