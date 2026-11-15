//! Waveform overview of a clip.

/// `[min, max]` of the channel mean in each of `buckets` equal slices of the
/// clip. Bucket `b` covers frames `b * n / buckets .. (b + 1) * n / buckets`;
/// an empty bucket is `[0, 0]` and a trailing partial frame is ignored.
pub fn peaks(samples: &[f32], channels: u16, buckets: usize) -> Vec<[f32; 2]> {
    let channels = usize::from(channels.max(1));
    let frames = samples.len() / channels;
    (0..buckets)
        .map(|bucket| {
            let start = bucket * frames / buckets;
            let end = (bucket + 1) * frames / buckets;
            let mut range: Option<[f32; 2]> = None;
            for frame in samples[start * channels..end * channels].chunks_exact(channels) {
                let value = frame.iter().sum::<f32>() / channels as f32;
                range = Some(match range {
                    Some([low, high]) => [low.min(value), high.max(value)],
                    None => [value, value],
                });
            }
            range.unwrap_or([0.0, 0.0])
        })
        .collect()
}

/// Each bucket's largest absolute value as a share of the clip's largest,
/// so the loudest point is 1. A silent clip gives all zeros.
pub fn normalized(buckets: &[[f32; 2]]) -> Vec<f32> {
    let amplitudes: Vec<f32> = buckets
        .iter()
        .map(|[low, high]| low.abs().max(high.abs()))
        .collect();
    let loudest = amplitudes
        .iter()
        .fold(0f32, |loudest, value| loudest.max(*value));
    if !loudest.is_finite() || loudest <= f32::EPSILON {
        return vec![0.; amplitudes.len()];
    }
    amplitudes.iter().map(|value| value / loudest).collect()
}

#[cfg(test)]
mod normalized_tests {
    use super::normalized;

    #[test]
    fn the_loudest_bucket_reaches_one() {
        let shares = normalized(&[[-0.05, 0.02], [-0.01, 0.1], [0.0, 0.0]]);
        assert_eq!(shares, [0.5, 1.0, 0.0]);
    }

    #[test]
    fn silence_stays_flat() {
        assert_eq!(normalized(&[[0.0, 0.0], [-0.0, 0.0]]), [0.0, 0.0]);
        assert!(normalized(&[]).is_empty());
    }
}
