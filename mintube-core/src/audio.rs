use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymphError;
use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

use crate::innertube::{
    audio_cache_dir, audio_cache_part_path, cached_audio_for, commit_audio_cache_part,
    fetch_hls_segments, strip_id3v2, CachedUrl,
};

const FIRST_CHUNK_BYTES: u64 = 64 * 1024;
const NEXT_CHUNK_BYTES: u64 = 256 * 1024;
const PREBUFFER_MAX_SAMPLES: usize = 48_000; // ~0.5s stereo PCM (192 KB instead of 768 KB)
const WINDOW_BACK_BYTES: u64 = 512 * 1024; // Keep 512 KB behind cursor for small seeks / probes
const WINDOW_AHEAD_BYTES: u64 = 1024 * 1024; // Pause downloader when 1 MB ahead of cursor
const WINDOW_TRIM_STEP: usize = 256 * 1024; // Batch front compaction to avoid O(n) drain per read
const SEEK_WAIT_AHEAD_BYTES: u64 = 512 * 1024; // Wait for in-flight sequential chunk instead of aborting

struct SharedBuffer {
    base: u64,
    data: Vec<u8>,
    read_pos: u64,
    content_length: Option<u64>,
    generation: u64,
    desired_offset: Option<u64>,
    eof: bool,
    failed: bool,
    fail_reason: Option<String>,
}

impl SharedBuffer {
    fn end(&self) -> u64 {
        self.base + self.data.len() as u64
    }

    fn trim_behind_cursor(&mut self) {
        let keep_from = self.read_pos.saturating_sub(WINDOW_BACK_BYTES);
        if keep_from > self.base {
            let drop_n = ((keep_from - self.base) as usize).min(self.data.len());
            if drop_n >= WINDOW_TRIM_STEP {
                self.data.drain(..drop_n);
                self.base += drop_n as u64;
                // Keep capacity bounded after long streams so RSS stays flat.
                let cap_limit = (WINDOW_BACK_BYTES + WINDOW_AHEAD_BYTES + NEXT_CHUNK_BYTES) as usize;
                if self.data.capacity() > cap_limit * 2 {
                    self.data.shrink_to(cap_limit);
                }
            }
        }
    }

    fn jump_to(&mut self, offset: u64) {
        self.generation = self.generation.wrapping_add(1);
        self.base = offset;
        self.read_pos = offset;
        self.data.clear();
        self.eof = false;
        self.failed = false;
        self.fail_reason = None;
        self.desired_offset = Some(offset);
    }
}

struct HttpProgressiveSource {
    shared: Arc<(Mutex<SharedBuffer>, Condvar)>,
    pos: u64,
    cancel: Arc<AtomicBool>,
}

impl Read for HttpProgressiveSource {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let (lock, cv) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Ok(0);
            }
            // If cursor fell outside the retained window (e.g. concurrent reset), re-request.
            if self.pos < guard.base {
                guard.jump_to(self.pos);
                cv.notify_all();
            }
            let buf_end = guard.end();
            if self.pos < buf_end {
                let rel = (self.pos - guard.base) as usize;
                let avail = &guard.data[rel..];
                let n = avail.len().min(out.len());
                out[..n].copy_from_slice(&avail[..n]);
                self.pos += n as u64;
                guard.read_pos = self.pos;
                guard.trim_behind_cursor();
                cv.notify_all();
                return Ok(n);
            }
            if let Some(total) = guard.content_length {
                if self.pos >= total {
                    return Ok(0);
                }
            }
            if guard.eof || guard.failed {
                return Ok(0);
            }
            let (g, _) = cv
                .wait_timeout(guard, Duration::from_millis(100))
                .unwrap_or_else(|e| e.into_inner());
            guard = g;
        }
    }
}

impl Seek for HttpProgressiveSource {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let (lock, cv) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let target: i64 = match pos {
            SeekFrom::Start(n) => n as i64,
            SeekFrom::Current(d) => self.pos as i64 + d,
            SeekFrom::End(d) => {
                let total = guard.content_length.unwrap_or_else(|| guard.end()) as i64;
                total + d
            }
        };
        if target < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "negative seek"));
        }
        let target_u = target as u64;
        if let Some(total) = guard.content_length {
            if target_u >= total {
                self.pos = target_u;
                guard.read_pos = target_u;
                return Ok(target_u);
            }
        }
        // In-window seek: instant 0-RTT hit!
        if target_u >= guard.base && target_u <= guard.end() {
            self.pos = target_u;
            guard.read_pos = target_u;
            guard.trim_behind_cursor();
            cv.notify_all();
            return Ok(target_u);
        }
        // Near-ahead seek (e.g. MP4 box/moof probe skipping a few KB): let the in-flight sequential
        // chunk finish instead of aborting & re-issuing a new HTTP Range request!
        let near_ahead = target_u > guard.end() && target_u <= guard.end().saturating_add(SEEK_WAIT_AHEAD_BYTES);
        if !near_ahead {
            // Real out-of-window seek (big skip forward or rewind past retained 512 KB): jump window via Range.
            guard.jump_to(target_u);
        }
        self.pos = target_u;
        guard.read_pos = target_u;
        cv.notify_all();

        let deadline = Instant::now() + Duration::from_secs(10);
        while target_u >= guard.end()
            && !guard.eof
            && !guard.failed
            && !self.cancel.load(Ordering::Relaxed)
            && Instant::now() < deadline
        {
            let (g, _) = cv
                .wait_timeout(guard, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner());
            guard = g;
        }
        Ok(target_u)
    }
}

impl MediaSource for HttpProgressiveSource {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        self.shared
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .content_length
    }
}

#[derive(Debug, Clone, Default)]
pub struct PlaybackSnapshot {
    pub playing: bool,
    pub paused: bool,
    pub muted: bool,
    pub finished: bool,
    pub position_secs: u64,
    pub position_ms: u64,
    pub duration_secs: u64,
    pub first_audio_ms: Option<u64>,
    pub volume_pct: u32,
    pub eq: [f32; 3],
    pub wave: [f32; 16],
    pub error: Option<String>,
}

const WAVE_BARS: usize = 16;

struct AudioShared {
    paused: AtomicBool,
    muted: AtomicBool,
    finished: AtomicBool,
    pos_ms: AtomicU64,
    dur_ms: AtomicU64,
    first_audio_ms: AtomicU64,
    volume_bits: AtomicU32, // f32::to_bits
    eq_bits: [AtomicU32; 3],
    wave_bits: [AtomicU32; WAVE_BARS],
    wave_idx: AtomicU32,
    pending_seek_secs: Mutex<Option<i64>>,
    error: Mutex<Option<String>>,
}

fn new_atomic_array<const N: usize>() -> [AtomicU32; N] {
    std::array::from_fn(|_| AtomicU32::new(0.0f32.to_bits()))
}

pub struct AudioEngine {
    cancel: Arc<AtomicBool>,
    shared: Arc<AudioShared>,
    worker: Option<thread::JoinHandle<()>>,
    volume_pct: u32,
    muted: bool,
}

impl AudioEngine {
    pub fn new(volume_pct: u32) -> Self {
        let clamped = volume_pct.min(100);
        Self {
            cancel: Arc::new(AtomicBool::new(true)),
            shared: Arc::new(AudioShared {
                paused: AtomicBool::new(false),
                muted: AtomicBool::new(false),
                finished: AtomicBool::new(false),
                pos_ms: AtomicU64::new(0),
                dur_ms: AtomicU64::new(0),
                first_audio_ms: AtomicU64::new(u64::MAX),
                volume_bits: AtomicU32::new((clamped as f32 / 100.0).to_bits()),
                eq_bits: new_atomic_array(),
                wave_bits: new_atomic_array(),
                wave_idx: AtomicU32::new(0),
                pending_seek_secs: Mutex::new(None),
                error: Mutex::new(None),
            }),
            worker: None,
            volume_pct: clamped,
            muted: false,
        }
    }

    pub fn stop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
        self.shared.finished.store(false, Ordering::Relaxed);
        self.shared.error.lock().unwrap_or_else(|e| e.into_inner()).take();
    }

    fn reset_shared(&mut self) -> (Arc<AtomicBool>, Arc<AudioShared>) {
        self.stop();
        let cancel = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(AudioShared {
            paused: AtomicBool::new(false),
            muted: AtomicBool::new(self.muted),
            finished: AtomicBool::new(false),
            pos_ms: AtomicU64::new(0),
            dur_ms: AtomicU64::new(0),
            first_audio_ms: AtomicU64::new(u64::MAX),
            volume_bits: AtomicU32::new((self.volume_pct as f32 / 100.0).to_bits()),
            eq_bits: new_atomic_array(),
            wave_bits: new_atomic_array(),
            wave_idx: AtomicU32::new(0),
            pending_seek_secs: Mutex::new(None),
            error: Mutex::new(None),
        });
        self.cancel = Arc::clone(&cancel);
        self.shared = Arc::clone(&shared);
        (cancel, shared)
    }

    /// Drops the current song, leaving nothing to play.
    pub fn clear(&mut self) {
        self.reset_shared();
    }

    pub fn play(&mut self, stream: CachedUrl, resolve_ms: u128) {
        self.play_inner(None, stream, resolve_ms);
    }

    pub fn play_with_cache(&mut self, track_id: String, stream: CachedUrl, resolve_ms: u128) {
        self.play_inner(Some(track_id), stream, resolve_ms);
    }

    fn play_inner(&mut self, cache_track_id: Option<String>, stream: CachedUrl, resolve_ms: u128) {
        let (cancel, shared) = self.reset_shared();
        let handle = thread::spawn(move || {
            if let Err(err) =
                run_remote_playback(cache_track_id, stream, resolve_ms, cancel, Arc::clone(&shared))
            {
                *shared.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(err);
            }
            shared.finished.store(true, Ordering::Relaxed);
        });
        self.worker = Some(handle);
    }

    pub fn play_local(&mut self, path: PathBuf) {
        let (cancel, shared) = self.reset_shared();
        let handle = thread::spawn(move || {
            if let Err(err) = run_local_playback(path, cancel, Arc::clone(&shared)) {
                *shared.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(err);
            }
            shared.finished.store(true, Ordering::Relaxed);
        });
        self.worker = Some(handle);
    }

    pub fn toggle_pause(&self) {
        let prev = self.shared.paused.load(Ordering::Relaxed);
        self.shared.paused.store(!prev, Ordering::Relaxed);
    }

    pub fn pause(&self) {
        self.shared.paused.store(true, Ordering::Relaxed);
    }

    pub fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        self.shared.muted.store(self.muted, Ordering::Relaxed);
    }

    pub fn seek_relative(&self, delta_secs: i64) {
        *self
            .shared
            .pending_seek_secs
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(delta_secs);
    }

    pub fn adjust_volume(&mut self, delta: i32) -> u32 {
        self.volume_pct = (self.volume_pct as i32 + delta).clamp(0, 100) as u32;
        self.shared
            .volume_bits
            .store((self.volume_pct as f32 / 100.0).to_bits(), Ordering::Relaxed);
        self.volume_pct
    }

    pub fn snapshot(&self) -> PlaybackSnapshot {
        let fa = self.shared.first_audio_ms.load(Ordering::Relaxed);
        let eq = std::array::from_fn(|i| f32::from_bits(self.shared.eq_bits[i].load(Ordering::Relaxed)));
        let head = self.shared.wave_idx.load(Ordering::Relaxed) as usize;
        let wave = std::array::from_fn(|i| {
            let slot = (head + i) % WAVE_BARS;
            f32::from_bits(self.shared.wave_bits[slot].load(Ordering::Relaxed))
        });
        let pos_ms = self.shared.pos_ms.load(Ordering::Relaxed);
        PlaybackSnapshot {
            playing: self.worker.is_some() && !self.shared.finished.load(Ordering::Relaxed),
            paused: self.shared.paused.load(Ordering::Relaxed),
            muted: self.muted,
            finished: self.shared.finished.load(Ordering::Relaxed),
            position_secs: pos_ms / 1000,
            position_ms: pos_ms,
            duration_secs: self.shared.dur_ms.load(Ordering::Relaxed) / 1000,
            first_audio_ms: (fa != u64::MAX).then_some(fa),
            volume_pct: self.volume_pct,
            eq,
            wave,
            error: self.shared.error.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        }
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

fn spawn_downloader(
    url: String,
    user_agent: String,
    initial_len: Option<u64>,
    cancel: Arc<AtomicBool>,
) -> Arc<(Mutex<SharedBuffer>, Condvar)> {
    let shared = Arc::new((
        Mutex::new(SharedBuffer {
            base: 0,
            data: Vec::with_capacity(128 * 1024),
            read_pos: 0,
            content_length: initial_len,
            generation: 0,
            desired_offset: None,
            eof: false,
            failed: false,
            fail_reason: None,
        }),
        Condvar::new(),
    ));
    let dl_shared = Arc::clone(&shared);
    thread::spawn(move || {
        let agent = crate::http::Client::new();
        let mut offset: u64 = 0;
        let mut total_len: Option<u64> = initial_len;
        let mut buf = vec![0u8; 64 * 1024];

        // YouTube throttles non-Range GETs to ~27 KB/s; Range chunks stream at full speed (~6+ MB/s).
        loop {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let my_gen = {
                let (lock, cv) = &*dl_shared;
                let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    if let Some(jump) = guard.desired_offset.take() {
                        offset = jump;
                    }
                    if let Some(t) = total_len {
                        if offset >= t {
                            guard.eof = true;
                            cv.notify_all();
                            // Wait for cancel or a rewind seek.
                            let (g, _) = cv
                                .wait_timeout(guard, Duration::from_millis(200))
                                .unwrap_or_else(|e| e.into_inner());
                            guard = g;
                            continue;
                        }
                    }
                    if guard.eof || guard.failed {
                        let (g, _) = cv
                            .wait_timeout(guard, Duration::from_millis(200))
                            .unwrap_or_else(|e| e.into_inner());
                        guard = g;
                        continue;
                    }
                    // Apply backpressure so we keep a bounded sliding window ahead of the reader.
                    let ahead = guard.end().saturating_sub(guard.read_pos);
                    if ahead >= WINDOW_AHEAD_BYTES {
                        let (g, _) = cv
                            .wait_timeout(guard, Duration::from_millis(120))
                            .unwrap_or_else(|e| e.into_inner());
                        guard = g;
                        continue;
                    }
                    break guard.generation;
                }
            };

            let chunk_size = if offset == 0 {
                FIRST_CHUNK_BYTES
            } else {
                NEXT_CHUNK_BYTES
            };
            let end = match total_len {
                Some(t) => (offset + chunk_size - 1).min(t - 1),
                None => offset + chunk_size - 1,
            };
            let mut resp_opt = None;
            for attempt in 0..2 {
                match agent
                    .get(&url)
                    .set("User-Agent", &user_agent)
                    .set("Range", &format!("bytes={offset}-{end}"))
                    .call()
                {
                    Ok(r) if attempt == 0 && (r.status() == 429 || r.status() >= 500) => {
                        thread::sleep(Duration::from_millis(250));
                    }
                    Ok(r) => {
                        resp_opt = Some(r);
                        break;
                    }
                    Err(_) if attempt == 0 => {
                        thread::sleep(Duration::from_millis(250));
                    }
                    Err(_) => break,
                }
            }
            let Some(resp) = resp_opt else {
                let (lock, cv) = &*dl_shared;
                let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                if guard.generation == my_gen {
                    guard.failed = true;
                    cv.notify_all();
                }
                continue;
            };
            if total_len.is_none() {
                if let Some(cr) = resp.header("Content-Range") {
                    if let Some(t) = cr.rsplit('/').next().and_then(|s| s.parse::<u64>().ok()) {
                        total_len = Some(t);
                        let (lock, cv) = &*dl_shared;
                        lock.lock().unwrap_or_else(|e| e.into_inner()).content_length = Some(t);
                        cv.notify_all();
                    }
                }
            }
            let status = resp.status();
            if status >= 400 {
                let (lock, cv) = &*dl_shared;
                let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                if guard.generation == my_gen {
                    guard.failed = true;
                    guard.fail_reason = Some(format!("stream HTTP {status}"));
                    cv.notify_all();
                }
                continue;
            }
            let mut reader = resp.into_reader();
            let mut got_this_chunk = 0u64;
            let mut aborted_by_seek = false;
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let (lock, cv) = &*dl_shared;
                        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        if guard.generation != my_gen {
                            aborted_by_seek = true;
                            break;
                        }
                        guard.data.extend_from_slice(&buf[..n]);
                        cv.notify_all();
                        got_this_chunk += n as u64;
                    }
                    Err(_) => {
                        let (lock, cv) = &*dl_shared;
                        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        if guard.generation == my_gen {
                            guard.failed = true;
                            cv.notify_all();
                        }
                        aborted_by_seek = true;
                        break;
                    }
                }
            }
            if aborted_by_seek {
                continue;
            }
            offset += got_this_chunk;
            if got_this_chunk == 0 || status == 200 {
                let (lock, cv) = &*dl_shared;
                let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                if guard.generation == my_gen {
                    guard.eof = true;
                    cv.notify_all();
                }
            }
        }
    });
    shared
}

fn update_meter(shared: &AudioShared, target: [f32; 3], overall: f32) {
    for i in 0..3 {
        let prev = f32::from_bits(shared.eq_bits[i].load(Ordering::Relaxed));
        let alpha = if target[i] > prev { 0.62 } else { 0.18 };
        let next = prev + (target[i] - prev) * alpha;
        shared.eq_bits[i].store(next.to_bits(), Ordering::Relaxed);
    }
    let idx = (shared.wave_idx.load(Ordering::Relaxed) as usize) % WAVE_BARS;
    shared.wave_bits[idx].store(overall.to_bits(), Ordering::Relaxed);
    shared.wave_idx.store(((idx + 1) % WAVE_BARS) as u32, Ordering::Relaxed);
}

fn build_output_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    pcm: Arc<(Mutex<VecDeque<f32>>, Condvar)>,
    shared: Arc<AudioShared>,
    device_lost: Arc<AtomicBool>,
    out_channels: usize,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let mut lp = 0.0f32;
    let mut prev_s = 0.0f32;
    let mut wave_accum = 0u32;
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _| {
                if shared.paused.load(Ordering::Relaxed) {
                    for s in data.iter_mut() {
                        *s = T::EQUILIBRIUM;
                    }
                    update_meter(&shared, [0.0; 3], 0.0);
                    return;
                }
                let vol = if shared.muted.load(Ordering::Relaxed) {
                    0.0
                } else {
                    f32::from_bits(shared.volume_bits.load(Ordering::Relaxed))
                };
                let (lock, cv) = &*pcm;
                let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
                let mut sum_all = 0.0f32;
                let mut sum_low = 0.0f32;
                let mut sum_mid = 0.0f32;
                let mut sum_hi = 0.0f32;
                let mut n = 0usize;
                for frame in data.chunks_mut(out_channels) {
                    let mut mono = 0.0f32;
                    for slot in frame.iter_mut() {
                        let raw = q.pop_front().unwrap_or(0.0);
                        mono += raw;
                        let sample = raw * vol;
                        *slot = T::from_sample(sample.clamp(-1.0, 1.0));
                    }
                    mono /= out_channels.max(1) as f32;
                    // Lightweight 1-pole split: lowpass ≈ bass, band ≈ mid, delta ≈ sparkle.
                    lp += 0.08 * (mono - lp);
                    let mid = mono - lp;
                    let hi = mono - prev_s;
                    prev_s = mono;
                    sum_all += mono * mono;
                    sum_low += lp * lp;
                    sum_mid += mid * mid;
                    sum_hi += hi * hi;
                    n += 1;
                }
                cv.notify_all();
                if n > 0 {
                    let nf = n as f32;
                    let gain = if shared.muted.load(Ordering::Relaxed) { 0.0 } else { 1.0 };
                    let low = ((sum_low / nf).sqrt() * 4.2 * gain).clamp(0.0, 1.0);
                    let mid = ((sum_mid / nf).sqrt() * 4.8 * gain).clamp(0.0, 1.0);
                    let hi = ((sum_hi / nf).sqrt() * 5.6 * gain).clamp(0.0, 1.0);
                    let all = ((sum_all / nf).sqrt() * 3.6 * gain).clamp(0.0, 1.0);
                    wave_accum = wave_accum.wrapping_add(1);
                    if wave_accum % 3 == 0 {
                        update_meter(&shared, [low, mid, hi], all);
                    } else {
                        for (i, target) in [low, mid, hi].into_iter().enumerate() {
                            let prev = f32::from_bits(shared.eq_bits[i].load(Ordering::Relaxed));
                            let alpha = if target > prev { 0.62 } else { 0.20 };
                            shared.eq_bits[i].store((prev + (target - prev) * alpha).to_bits(), Ordering::Relaxed);
                        }
                    }
                }
            },
            move |_err| {
                device_lost.store(true, Ordering::Relaxed);
            },
            None,
        )
        .map_err(|e| format!("audio stream failed: {e}"))
}

fn open_default_output(
    pcm: &Arc<(Mutex<VecDeque<f32>>, Condvar)>,
    shared: &Arc<AudioShared>,
    device_lost: &Arc<AtomicBool>,
) -> Result<(cpal::Stream, u32, usize, String), String> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| "no audio output device".to_owned())?;
    let name = device.name().unwrap_or_default();
    let supported = device
        .default_output_config()
        .map_err(|e| format!("output config failed: {e}"))?;
    let out_rate = supported.sample_rate().0;
    let out_channels = supported.channels() as usize;
    let sample_format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let stream = match sample_format {
        SampleFormat::F32 => build_output_stream::<f32>(
            &device,
            &config,
            Arc::clone(pcm),
            Arc::clone(shared),
            Arc::clone(device_lost),
            out_channels,
        )?,
        SampleFormat::I16 => build_output_stream::<i16>(
            &device,
            &config,
            Arc::clone(pcm),
            Arc::clone(shared),
            Arc::clone(device_lost),
            out_channels,
        )?,
        SampleFormat::U16 => build_output_stream::<u16>(
            &device,
            &config,
            Arc::clone(pcm),
            Arc::clone(shared),
            Arc::clone(device_lost),
            out_channels,
        )?,
        other => return Err(format!("unsupported output format: {other:?}")),
    };
    device_lost.store(false, Ordering::Relaxed);
    if !shared.paused.load(Ordering::Relaxed) {
        stream.play().map_err(|e| format!("play failed: {e}"))?;
    }
    Ok((stream, out_rate, out_channels, name))
}

fn run_remote_playback(
    cache_track_id: Option<String>,
    stream: CachedUrl,
    resolve_ms: u128,
    cancel: Arc<AtomicBool>,
    shared: Arc<AudioShared>,
) -> Result<(), String> {
    if let Some(hls_url) = stream.hls_url {
        return run_hls_playback(
            cache_track_id,
            hls_url,
            stream.user_agent,
            stream.duration_secs,
            resolve_ms,
            cancel,
            shared,
        );
    }
    let t_start = Instant::now();
    let http_buf = spawn_downloader(
        stream.url,
        stream.user_agent,
        stream.content_length,
        Arc::clone(&cancel),
    );
    let err_buf = Arc::clone(&http_buf);
    let source = HttpProgressiveSource {
        shared: http_buf,
        pos: 0,
        cancel: Arc::clone(&cancel),
    };
    let mut hint = Hint::new();
    if stream.mime.contains("mp4") {
        hint.with_extension("m4a");
    } else if stream.mime.contains("aac") {
        hint.with_extension("aac");
    } else if stream.mime.contains("mpeg") {
        hint.with_extension("mp3");
    } else if stream.mime.contains("ogg") {
        hint.with_extension("ogg");
    }
    decode_and_play(Box::new(source), hint, resolve_ms, t_start, cancel, shared).map_err(|e| {
        if let Some(reason) = err_buf
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .fail_reason
            .clone()
        {
            reason
        } else {
            e
        }
    })
}

struct HlsPrefetchState {
    cur_seg: usize,
    cached: HashMap<usize, Vec<u8>>,
    error: Option<String>,
}

struct CachePartWriter {
    track_id: String,
    part_path: PathBuf,
    file: Option<File>,
    next_seg: usize,
    committed: bool,
}

impl CachePartWriter {
    fn open(track_id: String) -> Option<Self> {
        if cached_audio_for(&track_id).is_some() {
            return None;
        }
        let dir = audio_cache_dir();
        if std::fs::symlink_metadata(&dir)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            return None;
        }
        std::fs::create_dir_all(&dir).ok()?;
        let part_path = audio_cache_part_path(&track_id)?;
        let file = File::create(&part_path).ok()?;
        Some(Self {
            track_id,
            part_path,
            file: Some(file),
            next_seg: 0,
            committed: false,
        })
    }

    fn write_seg(&mut self, seg_idx: usize, bytes: &[u8]) {
        use std::io::Write;
        if seg_idx != self.next_seg {
            self.abort();
            return;
        }
        let Some(f) = self.file.as_mut() else {
            return;
        };
        if f.write_all(bytes).is_ok() {
            self.next_seg += 1;
        } else {
            self.abort();
        }
    }

    fn abort(&mut self) {
        self.file = None;
        if !self.committed {
            let _ = std::fs::remove_file(&self.part_path);
        }
    }

    fn commit(mut self, total_segs: usize) {
        if self.next_seg != total_segs || self.file.is_none() {
            return;
        }
        self.file = None;
        if commit_audio_cache_part(&self.track_id, "aac", &self.part_path).is_ok() {
            self.committed = true;
        }
    }
}

impl Drop for CachePartWriter {
    fn drop(&mut self) {
        if !self.committed {
            self.file = None;
            let _ = std::fs::remove_file(&self.part_path);
        }
    }
}

fn run_hls_playback(
    cache_track_id: Option<String>,
    hls_url: String,
    user_agent: String,
    duration_secs: Option<u64>,
    resolve_ms: u128,
    cancel: Arc<AtomicBool>,
    shared: Arc<AudioShared>,
) -> Result<(), String> {
    let t_start = Instant::now();
    let init_agent = crate::http::Client::new();
    let segments = fetch_hls_segments(&init_agent, &hls_url, &user_agent)?;
    if cancel.load(Ordering::Relaxed) {
        return Ok(());
    }

    let mut seg_starts_ms = Vec::with_capacity(segments.len() + 1);
    let mut cum_secs = 0.0_f64;
    seg_starts_ms.push(0u64);
    for seg in &segments {
        cum_secs += seg.duration_secs;
        seg_starts_ms.push((cum_secs * 1000.0).round() as u64);
    }
    let total_dur_ms = seg_starts_ms
        .last()
        .copied()
        .unwrap_or(0)
        .max(duration_secs.unwrap_or(0) * 1000);
    shared.dur_ms.store(total_dur_ms, Ordering::Relaxed);

    let prefetch = Arc::new((
        Mutex::new(HlsPrefetchState {
            cur_seg: 0,
            cached: HashMap::new(),
            error: None,
        }),
        Condvar::new(),
    ));

    let pf_state = Arc::clone(&prefetch);
    let pf_cancel = Arc::clone(&cancel);
    let pf_segs = segments.clone();
    let pf_ua = user_agent.clone();
    thread::spawn(move || {
        let agent = crate::http::Client::new();
        const LOOKAHEAD: usize = 3;
        loop {
            if pf_cancel.load(Ordering::Relaxed) {
                break;
            }
            let next_idx = {
                let (lock, cv) = &*pf_state;
                let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    if pf_cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    let cur = g.cur_seg;
                    g.cached.retain(|&k, _| k >= cur && k < cur + LOOKAHEAD + 1);
                    let end = (cur + LOOKAHEAD).min(pf_segs.len());
                    if let Some(missing) = (cur..end).find(|i| !g.cached.contains_key(i)) {
                        break missing;
                    }
                    let (ng, _) = cv
                        .wait_timeout(g, Duration::from_millis(120))
                        .unwrap_or_else(|e| e.into_inner());
                    g = ng;
                }
            };

            let seg_url = &pf_segs[next_idx].url;
            let mut fetched: Result<Vec<u8>, String> = Err("segment fetch failed".to_owned());
            for attempt in 0..2 {
                if pf_cancel.load(Ordering::Relaxed) {
                    return;
                }
                match agent.get(seg_url).set("User-Agent", &pf_ua).call() {
                    Ok(resp) => {
                        let status = resp.status();
                        if status >= 400 {
                            fetched = Err(format!("HLS segment HTTP {status}"));
                            if attempt == 0 && (status == 429 || status >= 500) {
                                thread::sleep(Duration::from_millis(250));
                                continue;
                            }
                            break;
                        }
                        let mut raw = Vec::new();
                        match resp.into_reader().read_to_end(&mut raw) {
                            Ok(_) => {
                                let adts = strip_id3v2(&raw).to_vec();
                                fetched = Ok(adts);
                                break;
                            }
                            Err(e) => {
                                fetched = Err(format!("HLS read failed: {e}"));
                                if attempt == 0 {
                                    thread::sleep(Duration::from_millis(250));
                                    continue;
                                }
                            }
                        }
                    }
                    Err(e) => {
                        fetched = Err(e);
                        if attempt == 0 {
                            thread::sleep(Duration::from_millis(250));
                            continue;
                        }
                    }
                }
            }

            let (lock, cv) = &*pf_state;
            let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
            match fetched {
                Ok(bytes) => {
                    if next_idx >= g.cur_seg && next_idx < g.cur_seg + LOOKAHEAD + 1 {
                        g.cached.insert(next_idx, bytes);
                    }
                }
                Err(e) => {
                    if next_idx == g.cur_seg {
                        g.error = Some(e);
                    }
                }
            }
            cv.notify_all();
        }
    });

    let pcm: Arc<(Mutex<VecDeque<f32>>, Condvar)> =
        Arc::new((Mutex::new(VecDeque::with_capacity(PREBUFFER_MAX_SAMPLES)), Condvar::new()));
    let device_lost = Arc::new(AtomicBool::new(false));
    let (first_stream, mut out_rate, mut out_channels, mut active_dev) =
        open_default_output(&pcm, &shared, &device_lost)?;
    let mut cpal_stream = Some(first_stream);
    let mut stream_paused = shared.paused.load(Ordering::Relaxed);
    let mut last_dev_check = Instant::now();
    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    let mut recorded_first = false;

    let mut seg_idx: usize = 0;
    let mut skip_ms: u64 = 0;
    let mut cache_writer = cache_track_id.and_then(CachePartWriter::open);

    let locate_seg = |target_ms: u64| -> (usize, u64) {
        let idx = seg_starts_ms
            .partition_point(|&s| s <= target_ms)
            .saturating_sub(1)
            .min(segments.len().saturating_sub(1));
        let start = seg_starts_ms[idx];
        (idx, target_ms.saturating_sub(start))
    };

    while seg_idx < segments.len() && !cancel.load(Ordering::Relaxed) {
        // Apply pending seek before fetching next segment
        if let Some(delta) = shared
            .pending_seek_secs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            if let Some(cw) = cache_writer.as_mut() {
                cw.abort();
            }
            cache_writer = None;
            let cur_ms = shared.pos_ms.load(Ordering::Relaxed) as i64;
            let target_ms = (cur_ms + delta * 1000).clamp(0, total_dur_ms as i64) as u64;
            let (ns, nskip) = locate_seg(target_ms);
            seg_idx = ns;
            skip_ms = nskip;
            pcm.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
            shared.pos_ms.store(target_ms, Ordering::Relaxed);
            let (lock, cv) = &*prefetch;
            let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
            g.cur_seg = seg_idx;
            g.error = None;
            cv.notify_all();
        }

        // Wait for current segment bytes from prefetcher
        let seg_bytes = loop {
            if cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            if shared
                .pending_seek_secs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some()
            {
                break None;
            }
            let (lock, cv) = &*prefetch;
            let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(bytes) = g.cached.remove(&seg_idx) {
                g.cur_seg = seg_idx + 1;
                cv.notify_all();
                break Some(bytes);
            }
            if let Some(err) = g.error.take() {
                return Err(err);
            }
            let (ng, _) = cv
                .wait_timeout(g, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner());
            drop(ng);
        };
        let Some(seg_bytes) = seg_bytes else {
            continue;
        };
        if seg_bytes.is_empty() {
            seg_idx += 1;
            skip_ms = 0;
            continue;
        }
        if let Some(cw) = cache_writer.as_mut() {
            cw.write_seg(seg_idx, &seg_bytes);
        }

        let mss = MediaSourceStream::new(Box::new(Cursor::new(seg_bytes)), Default::default());
        let mut hint = Hint::new();
        hint.with_extension("aac");
        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions {
                    enable_gapless: true,
                    ..Default::default()
                },
                &MetadataOptions::default(),
            )
            .map_err(|e| format!("HLS probe failed: {e}"))?;
        let mut format = probed.format;
        let track = format
            .default_track()
            .ok_or_else(|| "no audio track in HLS segment".to_owned())?;
        let track_id = track.id;
        let codec_params = track.codec_params.clone();
        let time_base = codec_params.time_base;
        let mut decoder = symphonia::default::get_codecs()
            .make(&codec_params, &DecoderOptions::default())
            .map_err(|e| format!("decoder init failed: {e}"))?;

        let seg_start_ms = seg_starts_ms[seg_idx];
        let mut decoded_frames_in_seg: u64 = 0;
        let mut jumped_by_seek = false;

        if !cancel.load(Ordering::Relaxed) && seg_idx == segments.len() {
        if let Some(cw) = cache_writer.take() {
            cw.commit(segments.len());
        }
    }

    while !cancel.load(Ordering::Relaxed) {
            let want_paused = shared.paused.load(Ordering::Relaxed);
            if want_paused != stream_paused {
                stream_paused = want_paused;
                if want_paused {
                    if let Some(ref s) = cpal_stream {
                        let _ = s.pause();
                    }
                    update_meter(&shared, [0.0; 3], 0.0);
                } else {
                    let cur_dev = cpal::default_host()
                        .default_output_device()
                        .and_then(|d| d.name().ok())
                        .unwrap_or_default();
                    if cpal_stream.is_none()
                        || device_lost.load(Ordering::Relaxed)
                        || (!cur_dev.is_empty() && cur_dev != active_dev)
                    {
                        drop(cpal_stream.take());
                        pcm.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
                        let (ns, nr, nc, nn) = open_default_output(&pcm, &shared, &device_lost)?;
                        cpal_stream = Some(ns);
                        out_rate = nr;
                        out_channels = nc;
                        active_dev = nn;
                    } else if let Some(ref s) = cpal_stream {
                        let _ = s.play();
                    }
                }
            }
            if want_paused {
                thread::sleep(Duration::from_millis(40));
                continue;
            }
            if cpal_stream.is_none()
                || device_lost.load(Ordering::Relaxed)
                || last_dev_check.elapsed() >= Duration::from_millis(1500)
            {
                last_dev_check = Instant::now();
                let cur_dev = cpal::default_host()
                    .default_output_device()
                    .and_then(|d| d.name().ok())
                    .unwrap_or_default();
                if cpal_stream.is_none()
                    || device_lost.load(Ordering::Relaxed)
                    || (!cur_dev.is_empty() && cur_dev != active_dev)
                {
                    drop(cpal_stream.take());
                    pcm.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
                    if let Ok((ns, nr, nc, nn)) = open_default_output(&pcm, &shared, &device_lost) {
                        cpal_stream = Some(ns);
                        out_rate = nr;
                        out_channels = nc;
                        active_dev = nn;
                        stream_paused = false;
                    } else {
                        thread::sleep(Duration::from_millis(120));
                        continue;
                    }
                }
            }
            if let Some(delta) = shared
                .pending_seek_secs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                let cur_ms = shared.pos_ms.load(Ordering::Relaxed) as i64;
                let target_ms = (cur_ms + delta * 1000).clamp(0, total_dur_ms as i64) as u64;
                let (ns, nskip) = locate_seg(target_ms);
                seg_idx = ns;
                skip_ms = nskip;
                pcm.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
                shared.pos_ms.store(target_ms, Ordering::Relaxed);
                let (lock, cv) = &*prefetch;
                let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
                g.cur_seg = seg_idx;
                g.error = None;
                cv.notify_all();
                jumped_by_seek = true;
                break;
            }

            let packet = match format.next_packet() {
                Ok(p) => p,
                Err(SymphError::IoError(e)) if e.kind() == io::ErrorKind::UnexpectedEof => break,
                Err(SymphError::ResetRequired) => {
                    decoder.reset();
                    continue;
                }
                Err(_) => break,
            };
            if packet.track_id() != track_id {
                continue;
            }
            let decoded = match decoder.decode(&packet) {
                Ok(d) => d,
                Err(SymphError::DecodeError(_)) => continue,
                Err(_) => break,
            };
            let spec = *decoded.spec();
            let src_rate = spec.rate.max(1);
            let src_ch = spec.channels.count().max(1);
            let frames = decoded.frames() as u64;

            let rel_ms = if let Some(tb) = time_base {
                let ts = tb.calc_time(packet.ts());
                ts.seconds * 1000 + (ts.frac * 1000.0) as u64
            } else {
                decoded_frames_in_seg * 1000 / src_rate as u64
            };
            decoded_frames_in_seg += frames;

            if rel_ms < skip_ms {
                continue;
            }
            shared
                .pos_ms
                .store((seg_start_ms + rel_ms).min(total_dur_ms), Ordering::Relaxed);

            let buf = sample_buf.get_or_insert_with(|| SampleBuffer::new(decoded.capacity() as u64, spec));
            if buf.capacity() < decoded.frames() * src_ch {
                *buf = SampleBuffer::new(decoded.capacity() as u64, spec);
            }
            buf.copy_interleaved_ref(decoded);
            let src = buf.samples();

            let src_frames = src.len() / src_ch;
            let out_frames = if src_rate == out_rate {
                src_frames
            } else {
                ((src_frames as u64 * out_rate as u64) / src_rate as u64) as usize
            };

            let (lock, cv) = &*pcm;
            let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
            while q.len() >= PREBUFFER_MAX_SAMPLES && !cancel.load(Ordering::Relaxed) {
                let (g, _) = cv
                    .wait_timeout(q, Duration::from_millis(20))
                    .unwrap_or_else(|e| e.into_inner());
                q = g;
            }
            for of in 0..out_frames {
                let sf_f = if src_rate == out_rate {
                    of as f64
                } else {
                    of as f64 * (src_rate as f64 / out_rate as f64)
                };
                let sf = (sf_f as usize).min(src_frames.saturating_sub(1));
                for oc in 0..out_channels {
                    let sc = oc.min(src_ch - 1);
                    q.push_back(src[sf * src_ch + sc]);
                }
            }
            if !recorded_first && !q.is_empty() {
                recorded_first = true;
                let total_ms = resolve_ms as u64 + t_start.elapsed().as_millis() as u64;
                shared.first_audio_ms.store(total_ms, Ordering::Relaxed);
            }
        }

        if !jumped_by_seek {
            seg_idx += 1;
            skip_ms = 0;
        }
    }

    if !cancel.load(Ordering::Relaxed) && seg_idx == segments.len() {
        if let Some(cw) = cache_writer.take() {
            cw.commit(segments.len());
        }
    }

    drain_tail(&pcm, &shared, &cancel, cpal_stream.as_ref(), stream_paused);
    Ok(())
}

/// Waits for the buffered end of a song to be heard. A pause holds it, so the song does not end.
fn drain_tail(
    pcm: &(Mutex<VecDeque<f32>>, Condvar),
    shared: &AudioShared,
    cancel: &AtomicBool,
    stream: Option<&cpal::Stream>,
    mut stream_paused: bool,
) {
    while !cancel.load(Ordering::Relaxed) {
        let paused = shared.paused.load(Ordering::Relaxed);
        if paused != stream_paused {
            stream_paused = paused;
            if let Some(s) = stream {
                if paused {
                    let _ = s.pause();
                } else {
                    let _ = s.play();
                }
            }
        }
        if !paused && pcm.0.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
            break;
        }
        thread::sleep(Duration::from_millis(40));
    }
}

fn run_local_playback(
    path: PathBuf,
    cancel: Arc<AtomicBool>,
    shared: Arc<AudioShared>,
) -> Result<(), String> {
    let t_start = Instant::now();
    let file = File::open(&path).map_err(|e| format!("open failed: {e}"))?;
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
        hint.with_extension(ext);
    }
    decode_and_play(Box::new(file), hint, 0, t_start, cancel, shared)
}

fn decode_and_play(
    source: Box<dyn MediaSource>,
    hint: Hint,
    resolve_ms: u128,
    t_start: Instant,
    cancel: Arc<AtomicBool>,
    shared: Arc<AudioShared>,
) -> Result<(), String> {
    let mss = MediaSourceStream::new(source, Default::default());
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions {
                enable_gapless: true,
                ..Default::default()
            },
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("probe failed: {e}"))?;

    let mut format = probed.format;
    let track = format
        .default_track()
        .ok_or_else(|| "no audio track found".to_owned())?;
    let track_id = track.id;
    let codec_params = track.codec_params.clone();
    let time_base = codec_params.time_base;
    if let (Some(tb), Some(n_frames)) = (time_base, codec_params.n_frames) {
        let dur = tb.calc_time(n_frames);
        shared
            .dur_ms
            .store(dur.seconds * 1000 + (dur.frac * 1000.0) as u64, Ordering::Relaxed);
    }

    let mut decoder = symphonia::default::get_codecs()
        .make(&codec_params, &DecoderOptions::default())
        .map_err(|e| format!("decoder init failed: {e}"))?;

    let pcm: Arc<(Mutex<VecDeque<f32>>, Condvar)> =
        Arc::new((Mutex::new(VecDeque::with_capacity(PREBUFFER_MAX_SAMPLES)), Condvar::new()));
    let device_lost = Arc::new(AtomicBool::new(false));
    let (first_stream, mut out_rate, mut out_channels, mut active_dev) =
        open_default_output(&pcm, &shared, &device_lost)?;
    let mut cpal_stream = Some(first_stream);
    let mut stream_paused = shared.paused.load(Ordering::Relaxed);
    let mut last_dev_check = Instant::now();

    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    let mut recorded_first = false;

    while !cancel.load(Ordering::Relaxed) {
        // Release/reacquire OS audio stream on pause so BT multipoint headphones can switch cleanly.
        let want_paused = shared.paused.load(Ordering::Relaxed);
        if want_paused != stream_paused {
            stream_paused = want_paused;
            if want_paused {
                if let Some(ref s) = cpal_stream {
                    let _ = s.pause();
                }
                update_meter(&shared, [0.0; 3], 0.0);
            } else {
                let cur_dev = cpal::default_host()
                    .default_output_device()
                    .and_then(|d| d.name().ok())
                    .unwrap_or_default();
                if cpal_stream.is_none()
                    || device_lost.load(Ordering::Relaxed)
                    || (!cur_dev.is_empty() && cur_dev != active_dev)
                {
                    drop(cpal_stream.take());
                    pcm.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
                    let (ns, nr, nc, nn) = open_default_output(&pcm, &shared, &device_lost)?;
                    cpal_stream = Some(ns);
                    out_rate = nr;
                    out_channels = nc;
                    active_dev = nn;
                } else if let Some(ref s) = cpal_stream {
                    let _ = s.play();
                }
            }
        }
        if want_paused {
            thread::sleep(Duration::from_millis(40));
            continue;
        }
        // Hot-swap output device seamlessly when headphones connect/disconnect or default changes.
        if cpal_stream.is_none()
            || device_lost.load(Ordering::Relaxed)
            || last_dev_check.elapsed() >= Duration::from_millis(1500)
        {
            last_dev_check = Instant::now();
            let cur_dev = cpal::default_host()
                .default_output_device()
                .and_then(|d| d.name().ok())
                .unwrap_or_default();
            if cpal_stream.is_none()
                || device_lost.load(Ordering::Relaxed)
                || (!cur_dev.is_empty() && cur_dev != active_dev)
            {
                drop(cpal_stream.take());
                pcm.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
                if let Ok((ns, nr, nc, nn)) = open_default_output(&pcm, &shared, &device_lost) {
                    cpal_stream = Some(ns);
                    out_rate = nr;
                    out_channels = nc;
                    active_dev = nn;
                    stream_paused = false;
                } else {
                    thread::sleep(Duration::from_millis(120));
                    continue;
                }
            }
        }
        if let Some(delta) = shared
            .pending_seek_secs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let cur = shared.pos_ms.load(Ordering::Relaxed) as i64 / 1000;
            let dur = shared.dur_ms.load(Ordering::Relaxed) as i64 / 1000;
            let target = (cur + delta).max(0).min(if dur > 0 { dur } else { i64::MAX });
            if format
                .seek(
                    SeekMode::Coarse,
                    SeekTo::Time {
                        time: Time::new(target as u64, 0.0),
                        track_id: Some(track_id),
                    },
                )
                .is_ok()
            {
                decoder.reset();
                pcm.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
                shared.pos_ms.store(target as u64 * 1000, Ordering::Relaxed);
            }
        }

        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphError::IoError(e)) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(SymphError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(_) => break,
        };
        if packet.track_id() != track_id {
            continue;
        }
        if let Some(tb) = time_base {
            let ts = tb.calc_time(packet.ts());
            shared
                .pos_ms
                .store(ts.seconds * 1000 + (ts.frac * 1000.0) as u64, Ordering::Relaxed);
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymphError::DecodeError(_)) => continue,
            Err(_) => break,
        };
        let spec = *decoded.spec();
        let src_rate = spec.rate;
        let src_ch = spec.channels.count().max(1);
        let buf = sample_buf.get_or_insert_with(|| SampleBuffer::new(decoded.capacity() as u64, spec));
        if buf.capacity() < decoded.frames() * src_ch {
            *buf = SampleBuffer::new(decoded.capacity() as u64, spec);
        }
        buf.copy_interleaved_ref(decoded);
        let src = buf.samples();

        // Simple nearest/linear rate + channel adaptation to match the OS output device.
        let src_frames = src.len() / src_ch;
        let out_frames = if src_rate == out_rate {
            src_frames
        } else {
            ((src_frames as u64 * out_rate as u64) / src_rate.max(1) as u64) as usize
        };

        let (lock, cv) = &*pcm;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        while q.len() >= PREBUFFER_MAX_SAMPLES && !cancel.load(Ordering::Relaxed) {
            let (g, _) = cv
                .wait_timeout(q, Duration::from_millis(20))
                .unwrap_or_else(|e| e.into_inner());
            q = g;
        }
        for of in 0..out_frames {
            let sf_f = if src_rate == out_rate {
                of as f64
            } else {
                of as f64 * (src_rate as f64 / out_rate as f64)
            };
            let sf = (sf_f as usize).min(src_frames.saturating_sub(1));
            for oc in 0..out_channels {
                let sc = oc.min(src_ch - 1);
                q.push_back(src[sf * src_ch + sc]);
            }
        }
        if !recorded_first && !q.is_empty() {
            recorded_first = true;
            let total_ms = resolve_ms as u64 + t_start.elapsed().as_millis() as u64;
            shared.first_audio_ms.store(total_ms, Ordering::Relaxed);
        }
    }

    // Drain tail samples before finishing.
    drain_tail(&pcm, &shared, &cancel, cpal_stream.as_ref(), stream_paused);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sliding_window_trims_and_jumps_on_seek() {
        let mut buf = SharedBuffer {
            base: 0,
            data: vec![7u8; 1024 * 1024],
            read_pos: 900 * 1024,
            content_length: Some(5 * 1024 * 1024),
            generation: 0,
            desired_offset: None,
            eof: false,
            failed: false,
            fail_reason: None,
        };
        buf.trim_behind_cursor();
        assert_eq!(buf.base, 900 * 1024 - WINDOW_BACK_BYTES);
        assert_eq!(buf.end(), 1024 * 1024);

        let old_gen = buf.generation;
        buf.jump_to(2 * 1024 * 1024);
        assert_eq!(buf.generation, old_gen.wrapping_add(1));
        assert_eq!(buf.base, 2 * 1024 * 1024);
        assert_eq!(buf.data.len(), 0);
        assert_eq!(buf.desired_offset, Some(2 * 1024 * 1024));
    }
}
