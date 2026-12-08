use parking_lot::Mutex;
use std::collections::VecDeque;

/// Stereo 48kHz f32 PCM ring buffer shared between capture/loopback producers and render mixers.
/// Supports multiple readers (consumers) if needed by keeping a rolling buffer per source,
/// or a dedicated consumer queue per route.
pub const TARGET_SAMPLE_RATE: u32 = 48_000;
pub const TARGET_CHANNELS: usize = 2;

/// ~200ms capacity at 48kHz stereo = 19,200 f32 samples
const MAX_BUFFER_SAMPLES: usize = 48_000 * 2 / 5;

pub struct AudioRing {
    buf: Mutex<VecDeque<f32>>,
}

impl AudioRing {
    pub fn new() -> Self {
        Self {
            buf: Mutex::new(VecDeque::with_capacity(MAX_BUFFER_SAMPLES)),
        }
    }

    /// Push stereo 48kHz f32 samples into the ring, dropping oldest samples if full.
    pub fn push(&self, samples: &[f32]) {
        let mut q = self.buf.lock();
        for &s in samples {
            if q.len() >= MAX_BUFFER_SAMPLES {
                q.pop_front();
            }
            q.push_back(s);
        }
    }

    /// Pop up to `out.len()` samples, zero-padding if underrun.
    pub fn pop_into(&self, out: &mut [f32]) -> usize {
        let mut q = self.buf.lock();
        let avail = q.len().min(out.len());
        for slot in &mut out[..avail] {
            *slot = q.pop_front().unwrap_or(0.0);
        }
        for slot in &mut out[avail..] {
            *slot = 0.0;
        }
        avail
    }

    /// Peek/read the latest `out.len()` samples without starving other readers,
    /// OR pop cleanly. For multi-destination fan-out we give each destination its own AudioRing.
    pub fn clear(&self) {
        self.buf.lock().clear();
    }
}

/// Convert arbitrary channel count and sample rate f32 interleaved frames to 48kHz stereo f32.
pub fn convert_to_48k_stereo(
    input: &[f32],
    in_channels: usize,
    in_rate: u32,
    out: &mut Vec<f32>,
) {
    out.clear();
    if input.is_empty() || in_channels == 0 || in_rate == 0 {
        return;
    }

    let in_frames = input.len() / in_channels;
    if in_frames == 0 {
        return;
    }

    if in_rate == TARGET_SAMPLE_RATE {
        out.reserve(in_frames * 2);
        for f in 0..in_frames {
            let base = f * in_channels;
            let l = input[base];
            let r = if in_channels >= 2 {
                input[base + 1]
            } else {
                l
            };
            out.push(l);
            out.push(r);
        }
        return;
    }

    // Linear interpolation resampler to 48kHz stereo
    let ratio = in_rate as f64 / TARGET_SAMPLE_RATE as f64;
    let out_frames = ((in_frames as f64) / ratio).round().max(1.0) as usize;
    out.reserve(out_frames * 2);

    for of in 0..out_frames {
        let src_pos = of as f64 * ratio;
        let idx0 = (src_pos.floor() as usize).min(in_frames - 1);
        let idx1 = (idx0 + 1).min(in_frames - 1);
        let frac = (src_pos - idx0 as f64) as f32;

        let b0 = idx0 * in_channels;
        let b1 = idx1 * in_channels;

        let l0 = input[b0];
        let l1 = input[b1];
        let r0 = if in_channels >= 2 { input[b0 + 1] } else { l0 };
        let r1 = if in_channels >= 2 { input[b1 + 1] } else { l1 };

        out.push(l0 + (l1 - l0) * frac);
        out.push(r0 + (r1 - r0) * frac);
    }
}

/// Compute peak + RMS level in [0.0, 1.0] for VU meters
pub fn compute_vu_level(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sum_sq = 0.0f32;
    let mut peak = 0.0f32;
    for &s in samples {
        let a = s.abs();
        if a > peak {
            peak = a;
        }
        sum_sq += s * s;
    }
    let rms = (sum_sq / samples.len() as f32).sqrt();
    // Blend RMS and peak for a responsive meter
    (rms * 0.65 + peak * 0.35).clamp(0.0, 1.0)
}

/// Convert UI slider volume `v` in `[0.0, 2.0]` to decibels:
/// - `0.0`        -> `-inf` dB (silence)
/// - `0.0..=1.0`  -> logarithmic attenuation `-48 dB .. 0 dB`
/// - `1.0..=2.0`  -> logarithmic boost `0 dB .. +36 dB` (up to ~63.1x)
#[inline]
pub fn volume_to_db(vol: f32) -> f32 {
    if vol <= 0.005 {
        f32::NEG_INFINITY
    } else if vol <= 1.0 {
        -48.0 * (1.0 - vol)
    } else {
        36.0 * (vol - 1.0).min(1.0)
    }
}

/// Convert decibels in `[-48.0, +36.0]` back to stored volume `v` in `[0.0, 2.0]`.
#[inline]
pub fn db_to_volume(db: f32) -> f32 {
    if db <= -47.9 {
        0.0
    } else if db <= 0.0 {
        (1.0 + db / 48.0).clamp(0.0, 1.0)
    } else {
        (1.0 + db / 36.0).clamp(1.0, 2.0)
    }
}

/// Convert stored volume `v` in `[0.0, 2.0]` to finite slider dB in `[-48.0, +36.0]`.
#[inline]
pub fn volume_to_slider_db(vol: f32) -> f32 {
    if vol <= 0.005 {
        -48.0
    } else {
        volume_to_db(vol).clamp(-48.0, 36.0)
    }
}

/// Convert UI slider volume `v` in `[0.0, 2.0]` to linear amplitude gain using logarithmic dB scaling.
#[inline]
pub fn volume_to_gain(vol: f32) -> f32 {
    if vol <= 0.005 {
        return 0.0;
    }
    let db = volume_to_db(vol);
    10.0_f32.powf(db / 20.0)
}

/// Format slider dB in `[-48.0, +36.0]` as Russian dB string (`"-∞ дБ"`, `"-12.0 дБ"`, `"0.0 дБ"`, `"+18.0 дБ"`).
pub fn format_slider_db(db: f64) -> String {
    if db <= -47.9 {
        "-∞ дБ".to_string()
    } else if db >= 0.05 {
        format!("+{db:.1} дБ")
    } else if db <= -0.05 {
        format!("{db:.1} дБ")
    } else {
        "0.0 дБ".to_string()
    }
}

/// Smooth soft-clipper / brickwall limiter around -0.5 dBFS (~0.96).
/// Completely transparent for signals below 0.85.
#[inline]
pub fn apply_soft_limiter(sample: f32) -> f32 {
    const THRESHOLD: f32 = 0.85;
    const CEILING: f32 = 0.96;
    let abs = sample.abs();
    if abs <= THRESHOLD {
        sample
    } else {
        let excess = abs - THRESHOLD;
        let headroom = CEILING - THRESHOLD;
        let shaped = THRESHOLD + headroom * (excess / headroom).tanh();
        shaped.copysign(sample)
    }
}
