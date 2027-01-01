//! How fast the engine is on this computer, measured with a public test recording.

use crate::TinyAsrEngine;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};
use wordflow_core::audio::Resampler;
use wordflow_core::speech::{Draft, SpeechEngine, SpeechModel};

#[derive(Clone, Debug)]
pub struct Speed {
    pub threads: usize,
    pub load: Duration,
    pub median: Duration,
    pub worst: Duration,
}

/// `samples` is 16 kHz mono speech in English.
pub fn measure(model: &SpeechModel, vad: &Path, samples: &[f32], threads: usize) -> Result<Speed, String> {
    let mut engine = TinyAsrEngine::new(vad.into(), threads);
    let start = Instant::now();
    engine.load(model).map_err(|error| error.to_string())?;
    let load = start.elapsed();
    let mut times = Vec::new();
    for _ in 0..7 {
        // A pause between runs, as between real dictations: the cores slow down when idle.
        thread::sleep(Duration::from_millis(150));
        let start = Instant::now();
        engine.transcribe(samples, "en", &[], &Draft::default()).map_err(|error| error.to_string())?;
        times.push(start.elapsed());
    }
    times.sort();
    Ok(Speed { threads, load, median: times[times.len() / 2], worst: times[times.len() - 1] })
}

/// Reads the one WAV file that is installed with the app (16 bit, mono) as 16 kHz.
pub fn recording(file: &Path) -> Option<Vec<f32>> {
    let bytes = std::fs::read(file).ok()?;
    let rate = u32::from_le_bytes(bytes.get(24..28)?.try_into().ok()?);
    let start = bytes.windows(4).position(|four| four == b"data")? + 8;
    let value = |two: &[u8]| f32::from(i16::from_le_bytes([two[0], two[1]])) / 32_768.0;
    let samples: Vec<f32> = bytes.get(start..)?.chunks_exact(2).map(value).collect();
    let mut output = Vec::new();
    let mut resampler = Resampler::new(rate);
    resampler.push(&samples, &mut output);
    resampler.finish(&mut output);
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_test_recording() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/jfk.wav");
        let samples = recording(&file).unwrap();
        assert!((10 * 16_000..12 * 16_000).contains(&samples.len()), "{}", samples.len());
        assert!(recording(Path::new("/none")).is_none());
    }
}
