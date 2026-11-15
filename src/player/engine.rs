//! The output stream and the lock-free hand-over to its callback.
//!
//! One WASAPI shared-mode stream stays open and plays silence while idle,
//! because opening a stream takes tens of milliseconds. The callback takes no
//! locks and allocates nothing: the clip to play arrives through an
//! `ArcSwapOption`, and every other control is an atomic. The callback never
//! drops the last reference to a playback; [`Engine`] keeps each published
//! playback until only it holds it.

use super::Clip;
use super::timing::audible_frame;
use arc_swap::ArcSwapOption;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, Device, FromSample, OutputCallbackInfo, SampleFormat, SizedSample, StreamConfig,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Requested device buffer, in frames (10 ms at 48 kHz).
const BUFFER_FRAMES: u32 = 480;
/// Length of every fade and gain ramp.
const RAMP_SECONDS: f32 = 0.005;
/// Longest time the position is extrapolated past the last callback.
const MAX_EXTRAPOLATION: Duration = Duration::from_millis(100);

/// A clip and the frame to start it at, published to the callback.
pub struct Playback {
    pub id: u64,
    pub clip: Arc<Clip>,
    pub start: u64,
}

/// Where to pick a clip up again after a rate change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resume {
    pub seconds: f64,
    pub paused: bool,
}

/// State shared by the engine and the stream callback.
struct Shared {
    slot: ArcSwapOption<Playback>,
    paused: AtomicBool,
    /// Target gain as `f32` bits.
    gain: AtomicU32,
    /// Playback whose position is reported below.
    position_id: AtomicU64,
    /// Clip frame at the start of the last buffer written.
    position: AtomicU64,
    /// Time from the last callback until its first frame is heard.
    latency_ns: AtomicU64,
    /// When the last callback ran, on `clock`.
    callback_ns: AtomicU64,
    /// Last playback that reached its end.
    ended_id: AtomicU64,
    /// The active stream reported an error and has to be rebuilt.
    failed: AtomicBool,
    /// Generation of the stream allowed to play and report. Every opened
    /// stream gets its own; any other stream writes silence and touches
    /// nothing shared, so an old and a new stream never play together.
    active_generation: AtomicU64,
    /// Last generation handed out.
    last_generation: AtomicU64,
    clock: Instant,
}

impl Shared {
    fn now_ns(&self) -> u64 {
        u64::try_from(self.clock.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }
}

/// An open output stream.
pub struct Output {
    _stream: Option<cpal::Stream>,
    generation: u64,
    pub sample_rate: u32,
    /// Name of the device actually used.
    pub device_name: String,
    /// A device was asked for by name but is not present; the default is used.
    pub missing: bool,
}

/// Name of a device as shown and saved.
pub fn device_name(device: &Device) -> Option<String> {
    device
        .description()
        .ok()
        .map(|description| description.name().to_owned())
}

/// Names of every output device, in system order.
pub fn output_devices() -> Vec<String> {
    let host = cpal::default_host();
    host.output_devices()
        .map(|devices| devices.filter_map(|device| device_name(&device)).collect())
        .unwrap_or_default()
}

/// Name of the system default output device.
pub fn default_device_name() -> Option<String> {
    cpal::default_host()
        .default_output_device()
        .as_ref()
        .and_then(device_name)
}

/// Plays clips through one output stream. Lives on the UI thread; opening a
/// stream ([`Engine::open`]) can run anywhere, its result is installed here.
pub struct Engine {
    shared: Arc<Shared>,
    output: Option<Output>,
    current: Option<Arc<Playback>>,
    /// The frame heard when playback was paused.
    paused_at: Option<u64>,
    /// Published playbacks the callback may still hold.
    retired: Vec<Arc<Playback>>,
    next_id: u64,
}

/// A handle that can open streams on another thread.
#[derive(Clone)]
pub struct Opener {
    shared: Arc<Shared>,
}

impl Opener {
    /// Opens a stream on `device` (`None`: the system default) that plays
    /// what the engine publishes.
    pub fn open(&self, device: Option<&str>) -> Result<Output, String> {
        let host = cpal::default_host();
        let mut missing = false;
        let named = device.and_then(|name| {
            let found = host.output_devices().ok()?.find(|candidate| {
                device_name(candidate).is_some_and(|candidate| candidate == name)
            });
            missing = found.is_none();
            found
        });
        let device = match named {
            Some(device) => device,
            None => {
                missing = device.is_some();
                host.default_output_device().ok_or_else(|| {
                    tr!("没有可用的音频输出设备", "No audio output device").to_owned()
                })?
            }
        };
        let device_name = device_name(&device).unwrap_or_default();
        let supported = device
            .default_output_config()
            .map_err(|error| error.to_string())?;
        let format = supported.sample_format();
        let mut config: StreamConfig = supported.into();
        config.buffer_size = BufferSize::Fixed(BUFFER_FRAMES);
        // Silent until installed: its generation is not active yet.
        let generation = self.shared.last_generation.fetch_add(1, Ordering::AcqRel) + 1;
        let stream = match self.build(&device, &config, format, generation) {
            Ok(stream) => stream,
            Err(_) => {
                config.buffer_size = BufferSize::Default;
                self.build(&device, &config, format, generation)?
            }
        };
        stream.play().map_err(|error| error.to_string())?;
        Ok(Output {
            _stream: Some(stream),
            generation,
            sample_rate: config.sample_rate,
            device_name,
            missing,
        })
    }

    fn build(
        &self,
        device: &Device,
        config: &StreamConfig,
        format: SampleFormat,
        generation: u64,
    ) -> Result<cpal::Stream, String> {
        match format {
            SampleFormat::F32 => self.build_typed::<f32>(device, config, generation),
            SampleFormat::I16 => self.build_typed::<i16>(device, config, generation),
            SampleFormat::I32 => self.build_typed::<i32>(device, config, generation),
            SampleFormat::U16 => self.build_typed::<u16>(device, config, generation),
            other => Err(tr!(
                "不支持的输出采样格式：{}",
                "Unsupported output sample format: {}",
                other
            )),
        }
    }

    fn build_typed<T: SizedSample + FromSample<f32>>(
        &self,
        device: &Device,
        config: &StreamConfig,
        generation: u64,
    ) -> Result<cpal::Stream, String> {
        let mut callback = Callback::new(
            self.shared.clone(),
            generation,
            config.sample_rate,
            usize::from(config.channels),
        );
        let shared = self.shared.clone();
        device
            .build_output_stream(
                *config,
                move |data: &mut [T], info: &OutputCallbackInfo| callback.fill(data, info),
                move |_| {
                    if shared.active_generation.load(Ordering::Acquire) == generation {
                        shared.failed.store(true, Ordering::Release);
                    }
                },
                None,
            )
            .map_err(|error| error.to_string())
    }
}

impl Engine {
    pub fn new(volume: f32) -> Self {
        let shared = Arc::new(Shared {
            slot: ArcSwapOption::empty(),
            paused: AtomicBool::new(false),
            gain: AtomicU32::new(volume.clamp(0.0, 1.0).to_bits()),
            position_id: AtomicU64::new(0),
            position: AtomicU64::new(0),
            latency_ns: AtomicU64::new(0),
            callback_ns: AtomicU64::new(0),
            ended_id: AtomicU64::new(0),
            failed: AtomicBool::new(false),
            active_generation: AtomicU64::new(0),
            last_generation: AtomicU64::new(0),
            clock: Instant::now(),
        });
        Self {
            shared,
            output: None,
            current: None,
            paused_at: None,
            retired: Vec::new(),
            next_id: 1,
        }
    }

    pub fn opener(&self) -> Opener {
        Opener {
            shared: self.shared.clone(),
        }
    }

    pub fn output(&self) -> Option<&Output> {
        self.output.as_ref()
    }

    /// Makes a newly opened stream the one that plays, and closes the old
    /// one. The current clip continues where it is heard now, paused if it
    /// was; a clip that ended stays ended. Clips are decoded for one rate, so
    /// when the rate changes the slot is emptied and where to resume is
    /// returned for a new decode at the new rate.
    pub fn install(&mut self, output: Output) -> Option<Resume> {
        let same_rate = self
            .output
            .as_ref()
            .is_none_or(|old| old.sample_rate == output.sample_rate);
        // Read while the old stream is still the active one.
        let position = self.position();
        let paused = self.paused();
        let ended = self.ended();
        // Cleared first, so an error of the new stream right after it becomes
        // active is kept.
        self.shared.failed.store(false, Ordering::Release);
        self.shared
            .active_generation
            .store(output.generation, Ordering::Release);
        self.output = Some(output);
        let current = self.current.clone()?;
        let frame = position.unwrap_or(current.start);
        match (same_rate, ended) {
            // Nothing to continue; the ended playback keeps its id.
            (true, true) => None,
            (true, false) => {
                self.publish(current.clip.clone(), frame);
                if paused {
                    self.paused_at = Some(frame);
                }
                None
            }
            (false, _) => {
                self.stop();
                // An ended clip is decoded again ready to replay from the start.
                Some(if ended {
                    Resume {
                        seconds: 0.,
                        paused: true,
                    }
                } else {
                    Resume {
                        seconds: frame as f64 / f64::from(current.clip.sample_rate.max(1)),
                        paused,
                    }
                })
            }
        }
    }

    /// Closes the stream (after a device error or before a device change).
    pub fn close(&mut self) {
        self.shared.active_generation.store(0, Ordering::Release);
        self.output = None;
    }

    /// The stream reported an error since the last check.
    pub fn failed(&self) -> bool {
        self.output.is_some() && self.shared.failed.load(Ordering::Acquire)
    }

    /// Starts `clip` at `start` (frames), or holds it there paused, and
    /// returns the playback's id.
    pub fn play(&mut self, clip: Arc<Clip>, start: u64, paused: bool) -> u64 {
        self.paused_at = paused.then_some(start);
        self.shared.paused.store(paused, Ordering::Release);
        self.publish(clip, start)
    }

    /// Jumps within the current clip.
    pub fn seek(&mut self, frame: u64) {
        if let Some(current) = self.current.clone() {
            let frame = frame.min(current.clip.frames());
            self.publish(current.clip.clone(), frame);
            if self.paused_at.is_some() {
                self.paused_at = Some(frame);
            }
        }
    }

    pub fn stop(&mut self) {
        self.current = None;
        self.paused_at = None;
        self.shared.slot.store(None);
        self.collect();
    }

    /// Pausing keeps the frame heard at that moment; resuming starts there.
    pub fn set_paused(&mut self, paused: bool) {
        if paused == self.paused() {
            return;
        }
        if paused {
            self.paused_at = self.position();
            self.shared.paused.store(true, Ordering::Release);
        } else {
            let resume = self.paused_at.take();
            if let (Some(frame), Some(current)) = (resume, self.current.clone()) {
                // The new playback is picked up at once: the fade is at zero.
                self.publish(current.clip.clone(), frame);
            }
            self.shared.paused.store(false, Ordering::Release);
        }
    }

    pub fn paused(&self) -> bool {
        self.shared.paused.load(Ordering::Acquire)
    }

    pub fn set_gain(&self, gain: f32) {
        self.shared
            .gain
            .store(gain.clamp(0.0, 1.0).to_bits(), Ordering::Release);
    }

    pub fn current(&self) -> Option<&Arc<Playback>> {
        self.current.as_ref()
    }

    /// The current playback reached its end.
    pub fn ended(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|current| self.shared.ended_id.load(Ordering::Acquire) == current.id)
    }

    /// Frame of the current clip being heard now.
    pub fn position(&self) -> Option<u64> {
        let current = self.current.as_ref()?;
        let frames = current.clip.frames();
        if self.shared.ended_id.load(Ordering::Acquire) == current.id {
            return Some(frames);
        }
        if let Some(frame) = self.paused_at {
            return Some(frame.min(frames));
        }
        if self.shared.position_id.load(Ordering::Acquire) != current.id {
            return Some(current.start);
        }
        let written = self.shared.position.load(Ordering::Acquire);
        let rate = current.clip.sample_rate;
        let latency = Duration::from_nanos(self.shared.latency_ns.load(Ordering::Acquire));
        let since = self
            .shared
            .now_ns()
            .saturating_sub(self.shared.callback_ns.load(Ordering::Acquire));
        let elapsed = Duration::from_nanos(since).min(MAX_EXTRAPOLATION);
        let advanced = written + (elapsed.as_nanos() * u128::from(rate) / 1_000_000_000) as u64;
        Some(
            audible_frame(advanced, latency, rate)
                .max(current.start)
                .min(frames),
        )
    }

    fn publish(&mut self, clip: Arc<Clip>, start: u64) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let playback = Arc::new(Playback { id, clip, start });
        self.retired.push(playback.clone());
        self.current = Some(playback.clone());
        self.shared.slot.store(Some(playback));
        self.collect();
        id
    }

    /// Drops playbacks only the engine still holds.
    fn collect(&mut self) {
        let current = self.current.as_ref().map(|current| current.id);
        self.retired
            .retain(|playback| Some(playback.id) == current || Arc::strong_count(playback) > 1);
    }

    /// Called now and then from the UI thread to release finished clips.
    pub fn tidy(&mut self) {
        self.collect();
    }
}

/// The audio thread's side.
struct Callback {
    shared: Arc<Shared>,
    /// Plays only while this is the active generation.
    generation: u64,
    channels: usize,
    playing: Option<Arc<Playback>>,
    frame: u64,
    ended: bool,
    /// Fade envelope for pause, resume and clip changes, 0 to 1.
    fade: f32,
    gain: f32,
    step: f32,
}

impl Callback {
    fn new(shared: Arc<Shared>, generation: u64, sample_rate: u32, channels: usize) -> Self {
        let gain = f32::from_bits(shared.gain.load(Ordering::Acquire));
        Self {
            shared,
            generation,
            channels: channels.max(1),
            playing: None,
            frame: 0,
            ended: false,
            fade: 0.0,
            gain,
            step: 1.0 / (sample_rate.max(1) as f32 * RAMP_SECONDS),
        }
    }

    fn fill<T: SizedSample + FromSample<f32>>(
        &mut self,
        data: &mut [T],
        info: &OutputCallbackInfo,
    ) {
        let shared = self.shared.clone();
        if shared.active_generation.load(Ordering::Acquire) != self.generation {
            // Not installed yet, or replaced: silence, and nothing shared.
            data.fill(T::EQUILIBRIUM);
            return;
        }
        let timestamp = info.timestamp();
        let latency = timestamp
            .playback
            .saturating_duration_since(timestamp.callback);
        let wanted = shared.slot.load();
        let wanted_id = wanted.as_ref().map_or(0, |playback| playback.id);
        let mut switching = wanted_id != self.playing_id();
        let paused = shared.paused.load(Ordering::Acquire);
        let target_gain = f32::from_bits(shared.gain.load(Ordering::Acquire));
        if !switching {
            shared.position.store(self.frame, Ordering::Release);
            shared.position_id.store(wanted_id, Ordering::Release);
            shared.latency_ns.store(
                u64::try_from(latency.as_nanos()).unwrap_or(u64::MAX),
                Ordering::Release,
            );
            shared.callback_ns.store(shared.now_ns(), Ordering::Release);
        }
        for out in data.chunks_mut(self.channels) {
            if switching && (self.fade <= 0.0 || self.playing.is_none() || self.ended) {
                // Cloning bumps a count; the engine keeps every playback alive
                // until the callback has let go of it.
                self.playing = (*wanted).clone();
                self.frame = self.playing.as_ref().map_or(0, |playback| playback.start);
                self.ended = false;
                self.fade = 0.0;
                switching = false;
            }
            let audible = self.playing.is_some() && !self.ended;
            let fade_target = if switching || paused || !audible {
                0.0
            } else {
                1.0
            };
            let advancing = audible && (self.fade > 0.0 || fade_target > 0.0);
            self.fade = approach(self.fade, fade_target, self.step);
            self.gain = approach(self.gain, target_gain, self.step);
            let level = self.fade * self.gain;
            let (left, right) = match (&self.playing, advancing) {
                (Some(playback), true) => {
                    let clip = &playback.clip;
                    let channels = usize::from(clip.channels.max(1));
                    let at = self.frame as usize * channels;
                    if at + channels <= clip.samples.len() {
                        self.frame += 1;
                        let left = clip.samples[at];
                        let right = if channels > 1 {
                            clip.samples[at + 1]
                        } else {
                            left
                        };
                        (left * level, right * level)
                    } else {
                        self.ended = true;
                        shared.ended_id.store(playback.id, Ordering::Release);
                        (0.0, 0.0)
                    }
                }
                _ => (0.0, 0.0),
            };
            let mono = self.playing.as_ref().is_some_and(|p| p.clip.channels <= 1);
            for (channel, sample) in out.iter_mut().enumerate() {
                let value = match (self.channels, channel) {
                    (1, _) => (left + right) * 0.5,
                    (_, 0) => left,
                    (_, 1) => right,
                    _ if mono => left,
                    _ => 0.0,
                };
                *sample = T::from_sample(value);
            }
        }
    }

    fn playing_id(&self) -> u64 {
        self.playing.as_ref().map_or(0, |playback| playback.id)
    }
}

fn approach(value: f32, target: f32, step: f32) -> f32 {
    if value < target {
        (value + step).min(target)
    } else {
        (value - step).max(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpal::{OutputStreamTimestamp, StreamInstant};

    fn clip(frames: usize, rate: u32) -> Arc<Clip> {
        Arc::new(Clip::new(vec![0.5; frames], 1, rate, 0))
    }

    fn fake_output(engine: &Engine, rate: u32) -> Output {
        Output {
            _stream: None,
            generation: engine.shared.last_generation.fetch_add(1, Ordering::AcqRel) + 1,
            sample_rate: rate,
            device_name: String::new(),
            missing: false,
        }
    }

    fn info() -> OutputCallbackInfo {
        OutputCallbackInfo::new(OutputStreamTimestamp {
            callback: StreamInstant::new(0, 0),
            playback: StreamInstant::new(0, 1_000_000),
        })
    }

    #[test]
    fn a_stream_that_is_not_active_is_silent_and_reports_nothing() {
        let mut engine = Engine::new(1.0);
        let output = fake_output(&engine, 48000);
        let generation = output.generation;
        let id = engine.play(clip(4800, 48000), 0, false);
        // Opened but not installed yet.
        let mut callback = Callback::new(engine.shared.clone(), generation, 48000, 2);
        let mut data = vec![1.0f32; 960];
        callback.fill(&mut data, &info());
        callback.fill(&mut data, &info());
        assert!(data.iter().all(|sample| *sample == 0.0));
        assert_eq!(engine.shared.position_id.load(Ordering::Acquire), 0);
        assert!(callback.playing.is_none());

        engine.install(output);
        callback.fill(&mut data, &info());
        assert!(data.iter().any(|sample| *sample != 0.0));
        callback.fill(&mut data, &info());
        assert_eq!(engine.shared.position_id.load(Ordering::Acquire), id + 1);
        assert_eq!(engine.shared.position.load(Ordering::Acquire), 480);
    }

    #[test]
    fn installing_a_new_stream_silences_the_old_one() {
        let mut engine = Engine::new(1.0);
        let first = fake_output(&engine, 48000);
        let mut old = Callback::new(engine.shared.clone(), first.generation, 48000, 1);
        engine.install(first);
        engine.play(clip(48000, 48000), 0, false);
        let mut data = vec![0.0f32; 480];
        old.fill(&mut data, &info());
        old.fill(&mut data, &info());
        let reported = engine.shared.position.load(Ordering::Acquire);

        let second = fake_output(&engine, 48000);
        engine.install(second);
        old.fill(&mut data, &info());
        assert!(data.iter().all(|sample| *sample == 0.0));
        assert_eq!(engine.shared.position.load(Ordering::Acquire), reported);
    }

    #[test]
    fn install_continues_the_clip_where_it_is_heard() {
        let mut engine = Engine::new(1.0);
        let first = fake_output(&engine, 48000);
        engine.install(first);
        engine.play(clip(48000, 48000), 1200, false);
        let second = fake_output(&engine, 48000);
        assert_eq!(engine.install(second), None);
        let current = engine.current().unwrap();
        assert_eq!(current.start, 1200);
        assert_eq!(engine.position(), Some(1200));
    }

    #[test]
    fn install_at_another_rate_asks_for_a_new_decode() {
        let mut engine = Engine::new(1.0);
        let first = fake_output(&engine, 48000);
        engine.install(first);
        engine.play(clip(48000, 48000), 24000, false);
        let second = fake_output(&engine, 44100);
        assert_eq!(
            engine.install(second),
            Some(Resume {
                seconds: 0.5,
                paused: false
            })
        );
        assert!(engine.current().is_none());
        assert!(engine.shared.slot.load().is_none());
    }

    #[test]
    fn pause_keeps_the_heard_frame_and_resume_starts_there() {
        let mut engine = Engine::new(1.0);
        let id = engine.play(clip(48000, 48000), 3000, false);
        engine.set_paused(true);
        assert!(engine.paused());
        assert_eq!(engine.position(), Some(3000));
        engine.seek(9000);
        assert_eq!(engine.position(), Some(9000));
        engine.set_paused(false);
        assert!(!engine.paused());
        let current = engine.current().unwrap();
        assert!(current.id > id);
        assert_eq!(current.start, 9000);
    }

    #[test]
    fn a_rate_change_while_paused_resumes_paused() {
        let mut engine = Engine::new(1.0);
        let first = fake_output(&engine, 48000);
        engine.install(first);
        engine.play(clip(48000, 48000), 12000, false);
        engine.set_paused(true);
        let second = fake_output(&engine, 44100);
        assert_eq!(
            engine.install(second),
            Some(Resume {
                seconds: 0.25,
                paused: true
            })
        );
        // The new decode is published held at its position.
        engine.play(clip(44100, 44100), 11025, true);
        assert!(engine.paused());
        assert_eq!(engine.position(), Some(11025));
    }

    #[test]
    fn an_ended_clip_stays_ended_across_a_same_rate_install() {
        let mut engine = Engine::new(1.0);
        let first = fake_output(&engine, 48000);
        let generation = first.generation;
        engine.install(first);
        let id = engine.play(clip(100, 48000), 0, false);
        let mut callback = Callback::new(engine.shared.clone(), generation, 48000, 1);
        let mut data = vec![0.0f32; 480];
        callback.fill(&mut data, &info());
        assert!(engine.ended());
        let second = fake_output(&engine, 48000);
        assert_eq!(engine.install(second), None);
        assert!(engine.ended());
        assert_eq!(engine.current().unwrap().id, id);
        assert_eq!(engine.position(), Some(100));
    }

    #[test]
    fn an_ended_clip_at_another_rate_is_decoded_again_from_the_start() {
        let mut engine = Engine::new(1.0);
        let first = fake_output(&engine, 48000);
        let generation = first.generation;
        engine.install(first);
        engine.play(clip(100, 48000), 0, false);
        let mut callback = Callback::new(engine.shared.clone(), generation, 48000, 1);
        let mut data = vec![0.0f32; 480];
        callback.fill(&mut data, &info());
        let second = fake_output(&engine, 44100);
        assert_eq!(
            engine.install(second),
            Some(Resume {
                seconds: 0.,
                paused: true
            })
        );
    }

    #[test]
    fn installing_clears_an_old_failure() {
        let mut engine = Engine::new(1.0);
        let first = fake_output(&engine, 48000);
        engine.install(first);
        engine.shared.failed.store(true, Ordering::Release);
        assert!(engine.failed());
        let second = fake_output(&engine, 48000);
        engine.install(second);
        assert!(!engine.failed());
    }

    #[test]
    fn clip_ids_are_unique() {
        let first = Clip::new(Vec::new(), 1, 48000, 0);
        let second = Clip::new(Vec::new(), 1, 48000, 0);
        assert_ne!(first.id, second.id);
    }
}
