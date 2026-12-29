//! Kaldi-compatible 80-dimensional log-mel filterbank extractor for 16 kHz mono audio.
use rustfft::{num_complex::Complex, Fft, FftPlanner};
use std::collections::VecDeque;
use std::f32::consts::PI;
use std::sync::Arc;

pub const SAMPLE_RATE: u32 = 16_000;
const FRAME_LEN: usize = 400; // 25 ms at 16 kHz
const FRAME_SHIFT: usize = 160; // 10 ms at 16 kHz
const FFT_SIZE: usize = 512;
pub const NUM_MEL_BINS: usize = 80;
const PREEMPH: f32 = 0.97;
const LOW_FREQ: f32 = 20.0;
const HIGH_FREQ: f32 = 7_600.0;

fn mel_scale(hz: f32) -> f32 {
    1127.0 * (1.0 + hz / 700.0).ln()
}

pub struct KaldiFbank {
    window: [f32; FRAME_LEN],
    mel_bins: Vec<(usize, Vec<f32>)>,
    fft: Arc<dyn Fft<f32>>,
    buf: Vec<f32>,
    pub frames: VecDeque<[f32; NUM_MEL_BINS]>,
}

impl Default for KaldiFbank {
    fn default() -> Self {
        Self::new()
    }
}

impl KaldiFbank {
    pub fn new() -> Self {
        // Povey window: Hann^0.85, matching Kaldi / kaldi-native-fbank.
        let mut window = [0.0f32; FRAME_LEN];
        let step = 2.0 * PI / (FRAME_LEN - 1) as f32;
        for (i, slot) in window.iter_mut().enumerate() {
            *slot = (0.5 - 0.5 * (step * i as f32).cos()).powf(0.85);
        }

        let mel_low = mel_scale(LOW_FREQ);
        let mel_high = mel_scale(HIGH_FREQ);
        let mel_delta = (mel_high - mel_low) / (NUM_MEL_BINS + 1) as f32;
        let fft_bin_width = SAMPLE_RATE as f32 / FFT_SIZE as f32;

        let mut mel_bins = Vec::with_capacity(NUM_MEL_BINS);
        for bin in 0..NUM_MEL_BINS {
            let left_mel = mel_low + bin as f32 * mel_delta;
            let center_mel = mel_low + (bin + 1) as f32 * mel_delta;
            let right_mel = mel_low + (bin + 2) as f32 * mel_delta;
            let mut first = None;
            let mut weights = Vec::new();
            for k in 0..(FFT_SIZE / 2) {
                let mel = mel_scale(fft_bin_width * k as f32);
                let up = (mel - left_mel) / (center_mel - left_mel);
                let down = (right_mel - mel) / (right_mel - center_mel);
                let w = up.min(down);
                if w > 0.0 {
                    if first.is_none() {
                        first = Some(k);
                    }
                    weights.push(w);
                } else if first.is_some() {
                    break;
                }
            }
            mel_bins.push((first.unwrap_or(0), weights));
        }

        let mut planner = FftPlanner::new();
        let fft = planner.plan_fft_forward(FFT_SIZE);

        Self {
            window,
            mel_bins,
            fft,
            buf: Vec::new(),
            frames: VecDeque::new(),
        }
    }

    pub fn push_samples(&mut self, samples: &[f32]) {
        self.buf.extend_from_slice(samples);
        let mut fft_buf = [Complex::new(0.0f32, 0.0f32); FFT_SIZE];
        let mut windowed = [0.0f32; FRAME_LEN];
        let mut power = [0.0f32; FFT_SIZE / 2 + 1];

        while self.buf.len() >= FRAME_LEN {
            let frame = &self.buf[..FRAME_LEN];
            let mean = frame.iter().sum::<f32>() / FRAME_LEN as f32;
            for (dst, &src) in windowed.iter_mut().zip(frame) {
                *dst = src - mean;
            }
            for i in (1..FRAME_LEN).rev() {
                windowed[i] -= PREEMPH * windowed[i - 1];
            }
            windowed[0] -= PREEMPH * windowed[0];

            for i in 0..FRAME_LEN {
                fft_buf[i] = Complex::new(windowed[i] * self.window[i], 0.0);
            }
            fft_buf[FRAME_LEN..].fill(Complex::new(0.0, 0.0));
            self.fft.process(&mut fft_buf);

            for (p, c) in power.iter_mut().zip(&fft_buf[..=FFT_SIZE / 2]) {
                *p = c.norm_sqr();
            }

            let mut feat = [0.0f32; NUM_MEL_BINS];
            for (b, (first, weights)) in self.mel_bins.iter().enumerate() {
                let mut energy = 0.0f32;
                for (j, &w) in weights.iter().enumerate() {
                    energy += power[first + j] * w;
                }
                feat[b] = energy.max(f32::EPSILON).ln();
            }
            self.frames.push_back(feat);
            self.buf.drain(..FRAME_SHIFT);
        }
    }

    pub fn reset(&mut self) {
        self.buf.clear();
        self.frames.clear();
    }
}

/// Streaming 85 Hz rumble high-pass filter + speech-gated capped AGC for 16 kHz mono audio.
/// Lifts quiet Windows laptop microphones (-24 to -30 dB) into the GigaSpeech Zipformer's
/// training amplitude (~0.11 RMS) while keeping silence/steady fan hum un-amplified.
pub struct WakeAudioFrontend {
    hp_prev_in: f32,
    hp_prev_out: f32,
    hp_alpha: f32,
    noise_floor: f32,
    speech_env: f32,
    gain: f32,
    hangover_frames: u8,
    last_rms: f32,
    frame_buf: Vec<f32>,
}

impl Default for WakeAudioFrontend {
    fn default() -> Self {
        Self::new()
    }
}

impl WakeAudioFrontend {
    pub fn new() -> Self {
        // 1-pole high-pass ~85 Hz at 16 kHz: alpha = 1 / (1 + 2*pi*fc/fs)
        let rc = 1.0 / (2.0 * PI * 85.0);
        let dt = 1.0 / SAMPLE_RATE as f32;
        let hp_alpha = rc / (rc + dt);
        Self {
            hp_prev_in: 0.0,
            hp_prev_out: 0.0,
            hp_alpha,
            noise_floor: 0.002,
            speech_env: 0.004,
            gain: 1.0,
            hangover_frames: 0,
            last_rms: 0.0,
            frame_buf: Vec::with_capacity(320),
        }
    }

    pub fn last_rms(&self) -> f32 {
        self.last_rms
    }

    pub fn current_gain(&self) -> f32 {
        self.gain
    }

    pub fn reset(&mut self) {
        self.hp_prev_in = 0.0;
        self.hp_prev_out = 0.0;
        self.noise_floor = 0.002;
        self.speech_env = 0.004;
        self.gain = 1.0;
        self.hangover_frames = 0;
        self.last_rms = 0.0;
        self.frame_buf.clear();
    }

    /// Processes arbitrary-length 16 kHz mono input into high-passed, AGC-normalized samples.
    pub fn process(&mut self, samples: &[f32], out: &mut Vec<f32>) {
        out.clear();
        out.reserve(samples.len());
        const FRAME: usize = 320; // 20 ms at 16 kHz
        for &s in samples {
            let hp = self.hp_alpha * (self.hp_prev_out + s - self.hp_prev_in);
            self.hp_prev_in = s;
            self.hp_prev_out = hp;
            self.frame_buf.push(hp);
            if self.frame_buf.len() >= FRAME {
                let sq: f32 = self.frame_buf.iter().map(|&x| x * x).sum();
                let rms = (sq / self.frame_buf.len() as f32).sqrt();
                self.last_rms = rms;

                if rms < self.noise_floor {
                    self.noise_floor += (rms - self.noise_floor) * 0.25;
                } else if rms < self.noise_floor * 1.8 {
                    self.noise_floor += (rms - self.noise_floor) * 0.015;
                }
                self.noise_floor = self.noise_floor.clamp(0.0005, 0.05);

                let speech_gate = (self.noise_floor * 2.1).max(0.0018);
                let is_speech = rms > speech_gate;
                if is_speech {
                    self.hangover_frames = 12; // ~240 ms hold across consonant gaps inside "ko-ko"
                    let env_alpha = if rms > self.speech_env { 0.55 } else { 0.08 };
                    self.speech_env += (rms - self.speech_env) * env_alpha;
                    let target_gain = (0.11 / self.speech_env.max(0.003)).clamp(0.5, 16.0);
                    let g_alpha = if target_gain < self.gain { 0.55 } else { 0.50 };
                    self.gain += (target_gain - self.gain) * g_alpha;
                } else if self.hangover_frames > 0 {
                    self.hangover_frames -= 1;
                } else {
                    self.gain += (1.0 - self.gain) * 0.06;
                }

                let g = self.gain;
                for &x in &self.frame_buf {
                    out.push((x * g).clamp(-0.98, 0.98));
                }
                self.frame_buf.clear();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_produces_expected_frame_count_and_finite_features() {
        let mut fbank = KaldiFbank::new();
        fbank.push_samples(&vec![0.0; 16_000]);
        assert_eq!(fbank.frames.len(), 98);
        for frame in &fbank.frames {
            assert!(frame.iter().all(|v| v.is_finite()));
        }
    }

    #[test]
    fn pure_tone_concentrates_energy_in_expected_mel_band() {
        let mut fbank = KaldiFbank::new();
        let low_tone: Vec<f32> = (0..1600)
            .map(|i| (2.0 * PI * 400.0 * i as f32 / SAMPLE_RATE as f32).sin() * 0.5)
            .collect();
        fbank.push_samples(&low_tone);
        let low_peak = fbank.frames[0]
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0;

        fbank.reset();
        let high_tone: Vec<f32> = (0..1600)
            .map(|i| (2.0 * PI * 4000.0 * i as f32 / SAMPLE_RATE as f32).sin() * 0.5)
            .collect();
        fbank.push_samples(&high_tone);
        let high_peak = fbank.frames[0]
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0;

        assert!(
            high_peak > low_peak + 20,
            "expected 4 kHz bin ({high_peak}) well above 400 Hz bin ({low_peak})"
        );
    }

    #[test]
    fn wake_frontend_boosts_quiet_speech_without_amplifying_silence() {
        let mut fe = WakeAudioFrontend::new();
        let mut out = Vec::new();

        // Feed 0.5s of silence -> gain stays near 1.0
        fe.process(&vec![0.0; 8_000], &mut out);
        assert!(fe.current_gain() < 1.2, "silence should not boost gain: {}", fe.current_gain());

        // Feed 0.5s of steady very quiet hum (amp 0.001, below 0.0018 gate) -> gain stays restrained
        let hum: Vec<f32> = (0..8_000)
            .map(|i| (2.0 * PI * 60.0 * i as f32 / SAMPLE_RATE as f32).sin() * 0.001)
            .collect();
        fe.process(&hum, &mut out);
        assert!(fe.current_gain() < 1.3, "quiet hum should not pump gain: {}", fe.current_gain());

        // Feed 0.6s of quiet 440 Hz speech-level signal (peak 0.015, RMS ~0.0106) -> boosted strongly
        let quiet_speech: Vec<f32> = (0..9_600)
            .map(|i| (2.0 * PI * 440.0 * i as f32 / SAMPLE_RATE as f32).sin() * 0.015)
            .collect();
        fe.process(&quiet_speech, &mut out);
        let tail = &out[out.len() - 3_200..];
        let out_rms = (tail.iter().map(|&x| x * x).sum::<f32>() / tail.len() as f32).sqrt();
        assert!(
            out_rms > 0.075 && out_rms < 0.16,
            "expected quiet speech lifted near 0.11 RMS, got {out_rms:.4} (gain={:.2})",
            fe.current_gain()
        );
    }
}
