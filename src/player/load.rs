//! Decoding clips for playback, with the opened-pack and decoded-clip caches.
//! Runs on background threads; the caches are behind mutexes that the audio
//! callback never touches.

use super::Clip;
use super::lookup::stream_position;
use super::resample::try_resample;
use crate::audio::{Pack, read_pack};
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

/// Opened packs kept, by file.
const PACK_CACHE: usize = 8;
/// Decoded samples kept, in bytes.
const CLIP_CACHE_BYTES: usize = 64 << 20;

#[derive(Clone, PartialEq, Eq)]
struct ClipKey {
    pack: PackKey,
    position: usize,
    sample_rate: u32,
}

/// A pack file as it was when read: a changed file is read again.
#[derive(Clone, PartialEq, Eq)]
struct PackKey {
    path: PathBuf,
    bytes: u64,
    modified: Option<SystemTime>,
}

impl PackKey {
    fn of(path: &Path) -> Self {
        let metadata = path.metadata().ok();
        Self {
            path: path.to_owned(),
            bytes: metadata.as_ref().map_or(0, |metadata| metadata.len()),
            modified: metadata.and_then(|metadata| metadata.modified().ok()),
        }
    }
}

#[derive(Default)]
pub struct Loader {
    /// Most recently used last.
    packs: Mutex<Vec<(PackKey, Arc<Pack>)>>,
    /// Most recently used last.
    clips: Mutex<Vec<(ClipKey, Arc<Clip>)>>,
}

impl Loader {
    /// Forgets every opened pack and decoded clip.
    pub fn clear(&self) {
        self.packs.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.clips.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    pub fn pack(&self, path: &Path) -> Result<Arc<Pack>> {
        let key = PackKey::of(path);
        {
            let mut packs = self.packs.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(index) = packs.iter().position(|(cached, _)| *cached == key) {
                let entry = packs.remove(index);
                let pack = entry.1.clone();
                packs.push(entry);
                return Ok(pack);
            }
        }
        let pack = Arc::new(read_pack(path)?);
        let mut packs = self.packs.lock().unwrap_or_else(|e| e.into_inner());
        packs.retain(|(cached, _)| cached.path != path);
        packs.push((key, pack.clone()));
        if packs.len() > PACK_CACHE {
            packs.remove(0);
        }
        Ok(pack)
    }

    /// The first of `packs` that has a stream named `cue`, and its position.
    pub fn find_cue(&self, packs: &[PathBuf], cue: &str) -> Result<Option<(PathBuf, usize)>> {
        let mut first_error = None;
        for path in packs {
            match self.pack(path) {
                Ok(pack) => {
                    if let Some(position) = stream_position(&pack.streams, cue) {
                        return Ok(Some((path.clone(), position)));
                    }
                }
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(None),
        }
    }

    /// Stream `position` of the pack at `path`, at `sample_rate`.
    pub fn clip(&self, path: &Path, position: usize, sample_rate: u32) -> Result<Arc<Clip>> {
        let key = ClipKey {
            pack: PackKey::of(path),
            position,
            sample_rate,
        };
        {
            let mut clips = self.clips.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(index) = clips.iter().position(|(cached, _)| *cached == key) {
                let entry = clips.remove(index);
                let clip = entry.1.clone();
                clips.push(entry);
                return Ok(clip);
            }
        }
        let decoded = self.pack(path)?.decode_samples(position)?;
        let channels = u16::try_from(decoded.channels.max(1)).unwrap_or(u16::MAX);
        let samples = try_resample(&decoded.samples, channels, decoded.sample_rate, sample_rate)
            .map_err(anyhow::Error::msg)?;
        let clip = Arc::new(Clip::new(
            samples,
            channels,
            sample_rate,
            decoded.failed_frames,
        ));
        let mut clips = self.clips.lock().unwrap_or_else(|e| e.into_inner());
        clips.retain(|(cached, _)| *cached != key);
        clips.push((key, clip.clone()));
        let mut total: usize = clips.iter().map(|(_, clip)| clip.bytes()).sum();
        // The newest clip stays even when it alone is over the limit.
        while total > CLIP_CACHE_BYTES && clips.len() > 1 {
            total -= clips.remove(0).1.bytes();
        }
        Ok(clip)
    }
}
