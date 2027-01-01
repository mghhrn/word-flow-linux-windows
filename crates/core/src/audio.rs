//! What a recording is, apart from the device it comes from.

use crate::splitter::SAMPLE_RATE;
use std::f64::consts::PI;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Records into memory. The device runs only between `start` and `stop`.
pub trait AudioRecording: Send + Sync {
    /// Turns the microphone on. Returns once it is open, which is before sound arrives.
    fn start(&self, microphone: &Microphone) -> Result<(), RecorderError>;
    /// The audio up to now as 16 kHz mono, while the recording goes on.
    fn so_far(&self) -> Vec<f32>;
    /// Turns the microphone off and returns the audio as 16 kHz mono.
    fn stop(&self) -> Vec<f32>;
    /// Turns the microphone off and throws the audio away.
    fn cancel(&self);
    /// The current voice level, 0 to 1.
    fn level(&self) -> f32;
    /// Whether sound is arriving. A Bluetooth microphone can take a while after `start`.
    fn is_hearing(&self) -> bool;
}

/// Which microphone to use. If the chosen one is missing, the system's is used.
#[derive(Clone, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Microphone {
    /// Whatever the system uses at the moment.
    #[default]
    System,
    BuiltIn,
    /// The system's stable identifier, never its name.
    Device(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecorderError {
    NoMicrophone,
    CannotStart,
}

/// How long pure silence may last before it counts as a muted microphone instead of one waking up.
/// A Bluetooth headset was seen to need about a second.
pub const PATIENCE: Duration = Duration::from_secs(2);

/// Notices when sound really arrives. Times count from any fixed moment.
#[derive(Clone, Copy, Debug, Default)]
pub struct Hearing {
    first_arrival: Option<Duration>,
    has_sound: bool,
}

impl Hearing {
    /// Real microphones always carry some noise, so exact zeros mean that one is still waking up.
    pub fn arrived(&mut self, rms: f32, now: Duration) {
        self.first_arrival.get_or_insert(now);
        self.has_sound |= rms > 0.0;
    }

    pub fn is_hearing(&self, now: Duration) -> bool {
        self.has_sound || self.first_arrival.is_some_and(|first| now.saturating_sub(first) >= PATIENCE)
    }
}

/// Maps speech loudness, roughly -55 to -15 dBFS, to 0…1.
pub fn meter(rms: f32) -> f32 {
    ((20.0 * rms.max(1e-7).log10() + 55.0) / 40.0).clamp(0.0, 1.0)
}

/// Averages interleaved channels into `mono` and returns the loudness. Interfaces with many inputs carry the microphone
/// on the first pair, so the others are left out.
pub fn mix_down(interleaved: &[f32], channels: usize, mono: &mut Vec<f32>) -> f32 {
    let channels = channels.max(1);
    let used = channels.min(2);
    let mut energy = 0.0;
    let mut frames = 0;
    for frame in interleaved.chunks_exact(channels) {
        let value = frame[..used].iter().sum::<f32>() / used as f32;
        energy += value * value;
        frames += 1;
        mono.push(value);
    }
    (energy / frames.max(1) as f32).sqrt()
}

/// Converts mono audio of any rate to 16 kHz, a block at a time, with a windowed-sinc low-pass filter.
pub struct Resampler {
    /// Output position `n` lies at input position `n * step / phases`.
    step: usize,
    phases: usize,
    /// Filter weights, `taps` for each phase. Empty when the rate is right already.
    weights: Vec<f32>,
    taps: usize,
    /// Input not fully used yet. Starts with silence, so the first output is centred on the first input.
    pending: Vec<f32>,
    /// Where the next output lies, in 1/phases of an input sample from the start of `pending`.
    position: usize,
}

impl Resampler {
    /// Zero crossings of the sinc on each side. Enough for a transition band from 7.2 to 8 kHz.
    const LOBES: f64 = 32.0;
    /// Kaiser window with about 80 dB of attenuation.
    const BETA: f64 = 7.86;

    pub fn new(rate: u32) -> Resampler {
        let rate = (rate as usize).max(1);
        let divisor = gcd(rate, SAMPLE_RATE);
        let (step, phases) = (rate / divisor, SAMPLE_RATE / divisor);
        if step == phases {
            return Resampler { step, phases, weights: Vec::new(), taps: 0, pending: Vec::new(), position: 0 };
        }
        // Cycles per input sample. A little below half the lower rate, so the filter is closed where aliasing begins.
        let cutoff = 0.5 * 0.95 * (SAMPLE_RATE as f64 / rate as f64).min(1.0);
        let half = (Self::LOBES / (2.0 * cutoff)).ceil();
        let taps = 2 * half as usize;
        let mut weights = Vec::with_capacity(taps * phases);
        for phase in 0..phases {
            let fraction = phase as f64 / phases as f64;
            let row: Vec<f64> = (0..taps)
                .map(|i| {
                    let x = i as f64 - (half - 1.0) - fraction;
                    let edge = (1.0 - (x / half).powi(2)).max(0.0).sqrt();
                    2.0 * cutoff * sinc(2.0 * cutoff * x) * bessel(Self::BETA * edge) / bessel(Self::BETA)
                })
                .collect();
            let sum: f64 = row.iter().sum();
            weights.extend(row.iter().map(|w| (w / sum) as f32));
        }
        Resampler { step, phases, weights, taps, pending: vec![0.0; taps / 2 - 1], position: 0 }
    }

    pub fn push(&mut self, samples: &[f32], output: &mut Vec<f32>) {
        if self.taps == 0 {
            return output.extend_from_slice(samples);
        }
        self.pending.extend_from_slice(samples);
        loop {
            let (start, phase) = (self.position / self.phases, self.position % self.phases);
            let Some(input) = self.pending.get(start..start + self.taps) else { break };
            let weights = &self.weights[phase * self.taps..][..self.taps];
            output.push(input.iter().zip(weights).map(|(a, b)| a * b).sum());
            self.position += self.step;
        }
        let used = (self.position / self.phases).min(self.pending.len());
        self.pending.drain(..used);
        self.position -= used * self.phases;
    }

    /// The last few milliseconds, which were waiting for what follows.
    pub fn finish(mut self, output: &mut Vec<f32>) {
        let tail = vec![0.0; self.taps / 2];
        self.push(&tail, output);
    }
}

/// What arrives from the microphone during one recording. In memory only.
pub struct Capture {
    begin: Instant,
    incoming: Mutex<Incoming>,
    /// What was already turned into 16 kHz.
    done: Mutex<Done>,
}

#[derive(Default)]
struct Incoming {
    /// Mono at the rate of the microphone. The rate can change when another microphone takes over.
    pieces: Vec<(u32, Vec<f32>)>,
    hearing: Hearing,
    level: f32,
}

#[derive(Default)]
struct Done {
    resampler: Option<(u32, Resampler)>,
    samples: Vec<f32>,
}

impl Default for Capture {
    fn default() -> Self {
        Capture { begin: Instant::now(), incoming: Mutex::default(), done: Mutex::default() }
    }
}

impl Capture {
    /// Called for every few milliseconds of sound. Only copies.
    pub fn arrived(&self, interleaved: &[f32], channels: usize, rate: u32) {
        let mut incoming = self.incoming.lock().unwrap();
        if incoming.pieces.last().is_none_or(|(last, _)| *last != rate) {
            incoming.pieces.push((rate, Vec::new()));
        }
        let rms = mix_down(interleaved, channels, &mut incoming.pieces.last_mut().expect("just added").1);
        incoming.hearing.arrived(rms, self.begin.elapsed());
        incoming.level = meter(rms);
    }

    pub fn so_far(&self) -> Vec<f32> {
        self.resampled().samples.clone()
    }

    /// Everything that was heard. Call it once, after the microphone is closed.
    pub fn finish(&self) -> Vec<f32> {
        let mut done = self.resampled();
        let mut samples = std::mem::take(&mut done.samples);
        if let Some((_, resampler)) = done.resampler.take() {
            resampler.finish(&mut samples);
        }
        samples
    }

    pub fn level(&self) -> f32 {
        self.incoming.lock().unwrap().level
    }

    pub fn is_hearing(&self) -> bool {
        self.incoming.lock().unwrap().hearing.is_hearing(self.begin.elapsed())
    }

    fn resampled(&self) -> MutexGuard<'_, Done> {
        let mut done = self.done.lock().unwrap();
        let pieces = std::mem::take(&mut self.incoming.lock().unwrap().pieces);
        let Done { resampler, samples } = &mut *done;
        for (rate, piece) in pieces {
            if resampler.as_ref().is_none_or(|(before, _)| *before != rate)
                && let Some((_, old)) = resampler.replace((rate, Resampler::new(rate)))
            {
                old.finish(samples);
            }
            resampler.as_mut().expect("just set").1.push(&piece, samples);
        }
        done
    }
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}

fn sinc(x: f64) -> f64 {
    if x == 0.0 { 1.0 } else { (PI * x).sin() / (PI * x) }
}

/// Modified Bessel function of the first kind, order 0.
fn bessel(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0, 1.0);
    for k in 1..40 {
        term *= (x / 2.0 / k as f64).powi(2);
        sum += term;
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(frequency: f64, rate: u32) -> Vec<f32> {
        (0..rate).map(|i| ((2.0 * PI * frequency * i as f64 / rate as f64).sin() * 0.5) as f32).collect()
    }

    fn resample(samples: &[f32], rate: u32, block: usize) -> Vec<f32> {
        let mut resampler = Resampler::new(rate);
        let mut output = Vec::new();
        samples.chunks(block).for_each(|block| resampler.push(block, &mut output));
        resampler.finish(&mut output);
        output
    }

    const RATES: [u32; 5] = [44_100, 48_000, 24_000, 16_000, 96_000];

    #[test]
    fn resampling_keeps_length_and_pitch() {
        for rate in RATES {
            let result = resample(&tone(440.0, rate), rate, usize::MAX);
            assert!(result.len().abs_diff(16_000) < 40, "{rate}: {}", result.len());
            let crossings = result.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
            assert!(crossings.abs_diff(440) <= 2, "{rate}: {crossings}");
            let peak = result.iter().copied().fold(0.0f32, f32::max);
            assert!((peak - 0.5).abs() < 0.03, "{rate}: {peak}");
        }
    }

    /// Sound above 8 kHz must disappear instead of turning into a wrong tone.
    #[test]
    fn resampling_removes_what_cannot_be_kept() {
        for rate in [44_100, 48_000, 24_000, 96_000] {
            let result = resample(&tone(10_000.0, rate), rate, usize::MAX);
            let peak = result[200..15_800].iter().fold(0.0f32, |peak, s| peak.max(s.abs()));
            assert!(peak < 0.001, "{rate}: {peak}");
        }
    }

    #[test]
    fn block_size_changes_nothing() {
        for rate in RATES {
            let samples = tone(1234.0, rate);
            assert_eq!(resample(&samples, rate, 441), resample(&samples, rate, usize::MAX));
        }
    }

    #[test]
    fn meter_follows_loudness() {
        assert_eq!(meter(0.0), 0.0);
        assert_eq!(meter(1.0), 1.0);
        assert!(meter(0.01) < meter(0.05));
    }

    #[test]
    fn hears_only_once_sound_arrives() {
        let ms = Duration::from_millis;
        let mut hearing = Hearing::default();
        assert!(!hearing.is_hearing(ms(5000))); // nothing arrived at all
        hearing.arrived(0.0, ms(0));
        assert!(!hearing.is_hearing(ms(1500))); // still waking up
        assert!(hearing.is_hearing(ms(2000))); // muted: don't wait for ever
        hearing.arrived(0.0001, ms(510));
        assert!(hearing.is_hearing(ms(510)));
    }

    #[test]
    fn only_the_first_two_channels_count() {
        let mut mono = Vec::new();
        mix_down(&[0.2, 0.4, 9.0, -0.2, -0.4, 9.0], 3, &mut mono);
        assert_eq!(mono, [0.3, -0.3].map(|v: f32| v));
        mono.clear();
        mix_down(&[0.5, 0.25], 1, &mut mono);
        assert_eq!(mono, [0.5, 0.25]);
    }
    #[test]
    fn a_change_of_rate_loses_nothing() {
        let capture = Capture::default();
        assert!(!capture.is_hearing());
        capture.arrived(&vec![0.1; 9_600], 2, 48_000); // 0.1 s, stereo
        assert!(capture.so_far().len() > 1_000);
        capture.arrived(&vec![0.1; 4_410], 1, 44_100); // 0.1 s, mono
        assert!(capture.is_hearing() && capture.level() > 0.0);
        let samples = capture.finish();
        assert!((3_195..=3_205).contains(&samples.len()), "{}", samples.len());
    }
}
