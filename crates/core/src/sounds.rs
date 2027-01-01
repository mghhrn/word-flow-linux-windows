//! Two short sounds, made here: one when a recording really starts, one when it ends.

use std::f32::consts::TAU;

const RATE: u32 = 44_100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    Start,
    End,
}

impl Sound {
    /// A complete WAV file: 16 bit, mono.
    pub fn wav(self) -> Vec<u8> {
        // Rising when it starts, falling when it ends.
        let notes = match self {
            Sound::Start => [660.0, 880.0],
            Sound::End => [660.0, 495.0],
        };
        let each = RATE as usize * 70 / 1000;
        let mut samples = Vec::with_capacity(2 * each);
        for note in notes {
            samples.extend((0..each).map(|i| {
                let time = i as f32 / RATE as f32;
                // Soft at both edges, so that it does not click.
                let edge = (i.min(each - 1 - i) as f32 / (RATE as f32 * 0.006)).min(1.0);
                let tone = (TAU * note * time).sin() + 0.25 * (2.0 * TAU * note * time).sin();
                (tone * edge * (-time * 18.0).exp() * 0.16 * 32_767.0) as i16
            }));
        }
        let size = samples.len() as u32 * 2;
        let mut file = Vec::with_capacity(44 + size as usize);
        file.extend(b"RIFF");
        file.extend((36 + size).to_le_bytes());
        file.extend(b"WAVEfmt ");
        file.extend(16u32.to_le_bytes());
        file.extend([1u16, 1].into_iter().flat_map(u16::to_le_bytes)); // plain numbers, one channel
        file.extend([RATE, RATE * 2].into_iter().flat_map(u32::to_le_bytes));
        file.extend([2u16, 16].into_iter().flat_map(u16::to_le_bytes));
        file.extend(b"data");
        file.extend(size.to_le_bytes());
        file.extend(samples.into_iter().flat_map(i16::to_le_bytes));
        file
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_quiet_and_without_a_click() {
        for sound in [Sound::Start, Sound::End] {
            let wav = sound.wav();
            assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize, wav.len() - 8);
            assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize, wav.len() - 44);
            let samples: Vec<i16> = wav[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
            assert!(samples.len() < RATE as usize / 5);
            assert!(samples.iter().all(|s| s.unsigned_abs() < 8_000));
            assert!(samples.iter().any(|s| s.unsigned_abs() > 1_000));
            assert_eq!((samples[0], *samples.last().unwrap()), (0, 0));
        }
        assert_ne!(Sound::Start.wav(), Sound::End.wav());
    }
}
