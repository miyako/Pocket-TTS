//! Output devices and real-time playback through CPAL.
//!
//! The canonical stream (mono `f32` at the model rate) is resampled to the device rate on the
//! producer thread, then handed to the device callback through a bounded lock-free ring. The
//! callback only pops samples and duplicates them across channels: no inference, I/O, locking
//! or allocation happens there.

use crate::protocol::{Code, Failure};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Seconds of device-rate audio the playback ring holds.
pub const RING_SECONDS: f64 = 2.0;
/// The device must consume something within this time while the ring is full.
pub const STALL_TIMEOUT: Duration = Duration::from_secs(5);
/// Input samples per resampler chunk (10 ms at 24 kHz).
const RESAMPLER_CHUNK: usize = 240;

/// A streaming mono resampler. The fixed-size FFT resampler is fed whole chunks; the remaining
/// samples and the FFT delay are emitted by `flush`.
struct Resampler {
    inner: rubato::FftFixedInOut<f32>,
    pending: VecDeque<f32>,
    buffer: Vec<Vec<f32>>,
    skip: usize,
    total_in: u64,
    emitted: u64,
}

impl Resampler {
    fn new(source_rate: usize, device_rate: usize) -> Result<Self, String> {
        use rubato::Resampler as _;
        let inner = rubato::FftFixedInOut::<f32>::new(source_rate, device_rate, RESAMPLER_CHUNK, 1)
            .map_err(|e| e.to_string())?;
        let buffer = inner.output_buffer_allocate(true);
        let skip = inner.output_delay();
        Ok(Self {
            inner,
            pending: VecDeque::new(),
            buffer,
            skip,
            total_in: 0,
            emitted: 0,
        })
    }

    fn process(
        &mut self,
        full: bool,
        input: Option<&[f32]>,
        out: &mut Vec<f32>,
    ) -> Result<(), String> {
        use rubato::Resampler as _;
        let made = match input {
            Some(data) => {
                let chunk = data.to_vec();
                let result = if full {
                    self.inner
                        .process_into_buffer(&[chunk], &mut self.buffer, None)
                } else {
                    self.inner
                        .process_partial_into_buffer(Some(&[chunk]), &mut self.buffer, None)
                };
                result.map_err(|e| e.to_string())?.1
            }
            None => {
                self.inner
                    .process_partial_into_buffer(None::<&[Vec<f32>]>, &mut self.buffer, None)
                    .map_err(|e| e.to_string())?
                    .1
            }
        };
        let data = &self.buffer[0][..made];
        let drop = self.skip.min(data.len());
        self.skip -= drop;
        out.extend_from_slice(&data[drop..]);
        self.emitted += (data.len() - drop) as u64;
        Ok(())
    }

    fn expected_out(&self) -> u64 {
        use rubato::Resampler as _;
        let input = self.inner.input_frames_next() as u128;
        let output = self.inner.output_frames_next() as u128;
        ((self.total_in as u128 * output + input / 2) / input) as u64
    }

    fn push(&mut self, pcm: &[f32]) -> Result<Vec<f32>, String> {
        use rubato::Resampler as _;
        self.pending.extend(pcm.iter().copied());
        self.total_in += pcm.len() as u64;
        let need = self.inner.input_frames_next();
        let mut out = Vec::new();
        while self.pending.len() >= need {
            let chunk: Vec<f32> = self.pending.drain(..need).collect();
            self.process(true, Some(&chunk), &mut out)?;
        }
        Ok(out)
    }

    fn flush(&mut self) -> Result<Vec<f32>, String> {
        let want = self.expected_out();
        let already = self.emitted;
        let mut out = Vec::new();
        if !self.pending.is_empty() {
            let chunk: Vec<f32> = self.pending.drain(..).collect();
            self.process(false, Some(&chunk), &mut out)?;
        }
        let mut guard = 0;
        while self.emitted < want && guard < 8 {
            self.process(false, None, &mut out)?;
            guard += 1;
        }
        let keep = want.saturating_sub(already).min(out.len() as u64) as usize;
        out.truncate(keep);
        Ok(out)
    }
}

fn device_id(device: &cpal::Device) -> Option<String> {
    device.id().ok().map(|id| id.to_string())
}

fn device_name(device: &cpal::Device) -> String {
    device
        .description()
        .map(|d| d.name().to_string())
        .unwrap_or_else(|_| "unknown".into())
}

/// Every output device of the default host, as structured data.
pub fn list_devices() -> Result<Value, Failure> {
    let host = cpal::default_host();
    let default = host.default_output_device().as_ref().and_then(device_id);
    let devices = host.output_devices().map_err(|e| {
        Failure::new(
            Code::AudioDeviceError,
            format!("cannot enumerate output devices: {e}"),
        )
    })?;
    let mut list = vec![];
    for device in devices {
        let Some(id) = device_id(&device) else {
            continue;
        };
        let mut entry = json!({
            "id": id,
            "name": device_name(&device),
            "is_default": default.as_deref() == Some(id.as_str()),
        });
        if let Ok(config) = device.default_output_config() {
            entry["channels"] = json!(config.channels());
            entry["sample_rate"] = json!(config.sample_rate());
            entry["sample_format"] = json!(config.sample_format().to_string());
        }
        list.push(entry);
    }
    Ok(json!({"host": host.id().name(), "default": default, "devices": list}))
}

/// Find the requested device. A device that is not present is an error: there is no silent
/// fallback to another device.
pub fn open_device(spec: &str) -> Result<cpal::Device, Failure> {
    let host = cpal::default_host();
    if spec == "default" {
        return host.default_output_device().ok_or_else(|| {
            Failure::new(Code::AudioDeviceNotFound, "no default output device").with("device", spec)
        });
    }
    let id = spec.parse::<cpal::DeviceId>().map_err(|e| {
        Failure::new(Code::AudioDeviceNotFound, format!("not a device id: {e}"))
            .with("device", spec)
    })?;
    host.device_by_id(&id).ok_or_else(|| {
        Failure::new(
            Code::AudioDeviceNotFound,
            "the requested output device is not available",
        )
        .with("device", spec)
    })
}

struct Shared {
    /// Device-rate samples the callback has taken from the ring.
    played: AtomicU64,
    /// Callbacks that found the ring empty while the producer was still feeding.
    underruns: AtomicU64,
    feeding: AtomicBool,
    error: Mutex<Option<String>>,
}

/// One job's playback stream. Created and dropped on the producer thread.
pub struct Playback {
    stream: Option<cpal::Stream>,
    prod: HeapProd<f32>,
    resampler: Option<Resampler>,
    shared: Arc<Shared>,
    pub device_id: String,
    pub device_name: String,
    pub device_rate: u32,
    pub channels: u16,
    capacity: usize,
}

fn fill<T: SizedSample + FromSample<f32>>(
    data: &mut [T],
    channels: usize,
    cons: &mut HeapCons<f32>,
    shared: &Shared,
) {
    let mut starved = false;
    let mut taken = 0u64;
    for frame in data.chunks_mut(channels) {
        let value = match cons.try_pop() {
            Some(s) => {
                taken += 1;
                s
            }
            None => {
                starved = true;
                0.0
            }
        };
        let value = T::from_sample(value);
        for sample in frame.iter_mut() {
            *sample = value;
        }
    }
    if taken > 0 {
        shared.played.fetch_add(taken, Ordering::Release);
    }
    if starved
        && shared.feeding.load(Ordering::Acquire)
        && shared.played.load(Ordering::Acquire) > 0
    {
        shared.underruns.fetch_add(1, Ordering::Relaxed);
    }
}

fn build<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut cons: HeapCons<f32>,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, cpal::Error> {
    let channels = config.channels.max(1) as usize;
    let data_shared = shared.clone();
    let error_shared = shared;
    device.build_output_stream(
        config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            fill(data, channels, &mut cons, &data_shared)
        },
        move |err: cpal::Error| {
            use cpal::ErrorKind as K;
            let fatal = matches!(
                err.kind(),
                K::DeviceNotAvailable
                    | K::StreamInvalidated
                    | K::DeviceBusy
                    | K::PermissionDenied
                    | K::ResourceExhausted
            );
            eprintln!("pocket-tts-cli: audio stream: {err}");
            if fatal {
                if let Ok(mut slot) = error_shared.error.lock() {
                    slot.get_or_insert_with(|| err.to_string());
                }
            }
        },
        None,
    )
}

impl Playback {
    /// Open `spec` for mono input at `source_rate` Hz and start the (silent) stream.
    pub fn open(spec: &str, source_rate: u32) -> Result<Self, Failure> {
        let device = open_device(spec)?;
        let id = device_id(&device).unwrap_or_else(|| spec.to_string());
        let name = device_name(&device);
        let supported = device.default_output_config().map_err(|e| {
            Failure::new(
                Code::AudioDeviceError,
                format!("cannot query the device format: {e}"),
            )
            .with("device", id.clone())
        })?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.config();
        let device_rate = config.sample_rate;
        let capacity = ((device_rate as f64 * RING_SECONDS) as usize).max(4096);
        let (prod, cons) = HeapRb::<f32>::new(capacity).split();
        let shared = Arc::new(Shared {
            played: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            feeding: AtomicBool::new(true),
            error: Mutex::new(None),
        });
        use cpal::SampleFormat as F;
        let stream = match format {
            F::F32 => build::<f32>(&device, config.clone(), cons, shared.clone()),
            F::F64 => build::<f64>(&device, config.clone(), cons, shared.clone()),
            F::I16 => build::<i16>(&device, config.clone(), cons, shared.clone()),
            F::I32 => build::<i32>(&device, config.clone(), cons, shared.clone()),
            F::I8 => build::<i8>(&device, config.clone(), cons, shared.clone()),
            F::U8 => build::<u8>(&device, config.clone(), cons, shared.clone()),
            F::U16 => build::<u16>(&device, config.clone(), cons, shared.clone()),
            F::U32 => build::<u32>(&device, config.clone(), cons, shared.clone()),
            other => {
                return Err(Failure::new(
                    Code::AudioDeviceError,
                    format!("unsupported device sample format {other}"),
                )
                .with("device", id));
            }
        }
        .map_err(|e| {
            Failure::new(
                Code::AudioDeviceError,
                format!("cannot open the output stream: {e}"),
            )
            .with("device", id.clone())
        })?;
        stream.play().map_err(|e| {
            Failure::new(
                Code::AudioDeviceError,
                format!("cannot start the output stream: {e}"),
            )
            .with("device", id.clone())
        })?;
        let resampler = if device_rate == source_rate {
            None
        } else {
            Some(
                Resampler::new(source_rate as usize, device_rate as usize).map_err(|e| {
                    Failure::new(
                        Code::AudioDeviceError,
                        format!("cannot create the resampler: {e}"),
                    )
                })?,
            )
        };
        Ok(Self {
            stream: Some(stream),
            prod,
            resampler,
            shared,
            device_id: id,
            device_name: name,
            device_rate,
            channels: config.channels,
            capacity,
        })
    }

    pub fn played_samples(&self) -> u64 {
        self.shared.played.load(Ordering::Acquire)
    }

    pub fn underruns(&self) -> u64 {
        self.shared.underruns.load(Ordering::Relaxed)
    }

    fn check_device(&self) -> Result<(), Failure> {
        match self.shared.error.lock().ok().and_then(|e| e.clone()) {
            Some(message) => Err(Failure::new(
                Code::AudioDeviceError,
                format!("the output device failed: {message}"),
            )
            .with("device", self.device_id.clone())),
            None => Ok(()),
        }
    }

    /// Wait until the ring has room or is drained, failing on device error, cancellation or a
    /// device that stops consuming.
    fn wait(
        &self,
        done: impl Fn(&Self) -> bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), Failure> {
        let mut last = self.played_samples();
        let mut since = Instant::now();
        while !done(self) {
            self.check_device()?;
            if cancelled() {
                return Err(Failure::new(Code::Cancelled, "cancelled"));
            }
            let played = self.played_samples();
            if played != last {
                last = played;
                since = Instant::now();
            } else if since.elapsed() > STALL_TIMEOUT {
                return Err(Failure::new(
                    Code::AudioBackpressure,
                    "the output device stopped consuming audio",
                )
                .with("device", self.device_id.clone())
                .with("queued_samples", self.prod.occupied_len()));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    fn enqueue(&mut self, samples: &[f32], cancelled: &dyn Fn() -> bool) -> Result<(), Failure> {
        let mut offset = 0;
        while offset < samples.len() {
            offset += self.prod.push_slice(&samples[offset..]);
            if offset < samples.len() {
                self.wait(|p| p.prod.vacant_len() > 0, cancelled)?;
            }
        }
        self.check_device()
    }

    /// Queue canonical PCM. Blocks while the ring is full, which pauses generation upstream:
    /// audio is never dropped to keep up.
    pub fn push(&mut self, pcm: &[f32], cancelled: &dyn Fn() -> bool) -> Result<(), Failure> {
        match self.resampler.as_mut() {
            Some(r) => {
                let out = r.push(pcm).map_err(|e| {
                    Failure::new(Code::AudioDeviceError, format!("resampling failed: {e}"))
                })?;
                self.enqueue(&out, cancelled)
            }
            None => self.enqueue(pcm, cancelled),
        }
    }

    /// Queue the resampler tail and wait until the device has played everything.
    pub fn drain(&mut self, cancelled: &dyn Fn() -> bool) -> Result<(), Failure> {
        if let Some(r) = self.resampler.as_mut() {
            let tail = r.flush().map_err(|e| {
                Failure::new(Code::AudioDeviceError, format!("resampling failed: {e}"))
            })?;
            self.enqueue(&tail, cancelled)?;
        }
        self.shared.feeding.store(false, Ordering::Release);
        self.wait(|p| p.prod.occupied_len() == 0, cancelled)?;
        // The last callback's buffer is still in the device; let it play out.
        let tail_ms = (self.capacity as u64).min(self.device_rate as u64 / 5) * 1000
            / self.device_rate.max(1) as u64;
        std::thread::sleep(Duration::from_millis(tail_ms.min(200)));
        Ok(())
    }

    /// Stop immediately, discarding anything queued.
    pub fn stop(&mut self) {
        self.shared.feeding.store(false, Ordering::Release);
        if let Some(stream) = self.stream.take() {
            let _ = stream.pause();
        }
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_duplicates_mono_and_counts_underruns() {
        let (mut prod, mut cons) = HeapRb::<f32>::new(16).split();
        let shared = Shared {
            played: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            feeding: AtomicBool::new(true),
            error: Mutex::new(None),
        };
        prod.push_slice(&[0.5, -0.5]);
        let mut out = [0f32; 6];
        fill(&mut out, 2, &mut cons, &shared);
        assert_eq!(out, [0.5, 0.5, -0.5, -0.5, 0.0, 0.0]);
        assert_eq!(shared.played.load(Ordering::Relaxed), 2);
        assert_eq!(shared.underruns.load(Ordering::Relaxed), 1);
        let mut out = [0i16; 2];
        prod.push_slice(&[1.0]);
        fill(&mut out, 2, &mut cons, &shared);
        assert_eq!(out, [i16::MAX, i16::MAX]);
        shared.feeding.store(false, Ordering::Relaxed);
        fill(&mut out, 2, &mut cons, &shared);
        assert_eq!(
            shared.underruns.load(Ordering::Relaxed),
            1,
            "no underrun after feeding ends"
        );
    }

    #[test]
    fn unknown_device_ids_are_not_found() {
        let err = open_device("not-a-device-id").err().unwrap();
        assert_eq!(err.code, Code::AudioDeviceNotFound);
        assert_eq!(err.details["device"], "not-a-device-id");
    }
}
