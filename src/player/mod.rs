//! Audio playback: one output stream, decoded clips and the helpers the
//! player bar needs (waveform, position, story voice lookup).

pub mod engine;
pub mod load;
pub mod lookup;
pub mod peaks;
pub mod resample;
pub mod timing;

#[cfg(test)]
#[allow(clippy::chunks_exact_to_as_chunks, clippy::field_reassign_with_default)]
mod tests;

/// A decoded clip at the output device's sample rate.
pub struct Clip {
    /// Unique for the life of the program, so caches never mistake a new
    /// clip for an old one.
    pub id: u64,
    /// Interleaved samples, `channels` per frame.
    pub samples: Vec<f32>,
    pub channels: u16,
    pub sample_rate: u32,
    /// Frames that could not be decoded and are silent.
    pub failed_frames: usize,
}

impl Clip {
    pub fn new(samples: Vec<f32>, channels: u16, sample_rate: u32, failed_frames: usize) -> Self {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            samples,
            channels,
            sample_rate,
            failed_frames,
        }
    }

    pub fn frames(&self) -> u64 {
        (self.samples.len() / usize::from(self.channels.max(1))) as u64
    }

    pub fn bytes(&self) -> usize {
        self.samples.len() * std::mem::size_of::<f32>()
    }
}
