//! Sample-rate conversion of a whole clip, done once at decode time.

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

const CHUNK: usize = 1024;

/// Converts interleaved samples from `from` Hz to `to` Hz; the same rate
/// returns the input unchanged. A conversion that fails returns the input
/// too; [`try_resample`] reports the failure instead.
#[cfg_attr(not(test), allow(dead_code))]
pub fn resample(samples: &[f32], channels: u16, from: u32, to: u32) -> Vec<f32> {
    try_resample(samples, channels, from, to).unwrap_or_else(|_| samples.to_vec())
}

/// Converts interleaved samples from `from` Hz to `to` Hz, or says why it
/// cannot.
pub fn try_resample(
    samples: &[f32],
    channels: u16,
    from: u32,
    to: u32,
) -> Result<Vec<f32>, String> {
    let channels = usize::from(channels.max(1));
    let frames = samples.len() / channels;
    if from == to || frames == 0 {
        return Ok(samples.to_vec());
    }
    if from == 0 || to == 0 {
        return Err(tr!(
            "无效的采样率：{} → {}",
            "Invalid sample rate: {} → {}",
            from,
            to
        ));
    }
    let failed = |error: String| {
        tr!(
            "无法将 {} Hz 转换为 {} Hz：{}",
            "Cannot convert {} Hz to {} Hz: {}",
            from,
            to,
            error
        )
    };
    let mut resampler = Fft::<f32>::new(
        from as usize,
        to as usize,
        CHUNK,
        channels,
        FixedSync::Input,
    )
    .map_err(|error| failed(error.to_string()))?;
    let input = InterleavedSlice::new(&samples[..frames * channels], channels, frames)
        .map_err(|error| failed(error.to_string()))?;
    let output = resampler
        .process_all(&input, frames, None)
        .map_err(|error| failed(error.to_string()))?;
    Ok(output.take_data())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zero_rate_is_an_error_not_a_mislabelled_clip() {
        assert!(try_resample(&[0.1, 0.2], 1, 0, 48000).is_err());
        assert!(try_resample(&[0.1, 0.2], 1, 44100, 0).is_err());
        assert_eq!(
            try_resample(&[0.1, 0.2], 1, 44100, 44100),
            Ok(vec![0.1, 0.2])
        );
    }
}
