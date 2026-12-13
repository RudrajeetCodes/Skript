
use rubato::{FftFixedInOut, Resampler};
use std::error::Error;

use crate::audio::RecordedAudio;

pub const TARGET_SAMPLE_RATE: u32 = 16_000;

pub struct ProcessedAudio {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    pub channels: u16,
}

impl ProcessedAudio {
    pub fn duration_seconds(&self) -> f32 {
        if self.sample_rate == 0 {
            return 0.0;
        }

        self.samples.len() as f32 / self.sample_rate as f32
    }
}

pub fn preprocess(audio: &RecordedAudio) -> Result<ProcessedAudio, Box<dyn Error>> {
    if audio.sample_rate == 0 {
        return Err("Invalid input sample rate".into());
    }

    if audio.channels == 0 {
        return Err("Invalid input channel count".into());
    }

    if audio.samples.is_empty() {
        return Err("Cannot process empty audio".into());
    }

    let channels = audio.channels as usize;

    if audio.samples.len() % channels != 0 {
        return Err("Audio sample count is not aligned with channel count".into());
    }

    if audio.samples.iter().any(|sample| !sample.is_finite()) {
        return Err("Audio contains invalid sample values".into());
    }

    // Step 1: Downmix interleaved audio to mono.
    let mut mono = Vec::with_capacity(audio.samples.len() / channels);

    for frame in audio.samples.chunks_exact(channels) {
        let sum: f32 = frame.iter().sum();
        mono.push(sum / channels as f32);
    }

    // Step 2: Skip resampling if audio is already 16 kHz.
    if audio.sample_rate == TARGET_SAMPLE_RATE {
        return Ok(ProcessedAudio {
            samples: mono,
            sample_rate: TARGET_SAMPLE_RATE,
            channels: 1,
        });
    }

    // Step 3: Create the resampler.
    let mut resampler = FftFixedInOut::<f32>::new(
        audio.sample_rate as usize,
        TARGET_SAMPLE_RATE as usize,
        1024,
        1,
    )?;

    let input_frames = resampler.input_frames_next();
    let output_frames = resampler.output_frames_next();
    let output_delay = resampler.output_delay();

    let mut output = Vec::new();

    // Step 4: Process input chunks, padding the final chunk.
    for chunk in mono.chunks(input_frames) {
        let mut input = vec![0.0_f32; input_frames];
        input[..chunk.len()].copy_from_slice(chunk);

        let input_channels = [input.as_slice()];
        let mut output_channels = [vec![0.0_f32; output_frames]];

        resampler.process_into_buffer(
            &input_channels,
            &mut output_channels,
            None,
        )?;

        output.extend_from_slice(&output_channels[0]);
    }

    // Step 5: Flush the resampler with silence.
    let silence = vec![0.0_f32; input_frames];
    let input_channels = [silence.as_slice()];
    let mut output_channels = [vec![0.0_f32; output_frames]];

    resampler.process_into_buffer(
        &input_channels,
        &mut output_channels,
        None,
    )?;

    output.extend_from_slice(&output_channels[0]);

    // Step 6: Compensate for resampler delay.
    if output.len() < output_delay {
        return Err("Resampler produced insufficient output".into());
    }

    output.drain(..output_delay);

    // Step 7: Trim padded samples.
    let expected_length =
        ((mono.len() as u64 * TARGET_SAMPLE_RATE as u64
            + audio.sample_rate as u64 / 2)
            / audio.sample_rate as u64) as usize;

    if output.len() < expected_length {
        return Err("Resampler output is shorter than expected".into());
    }

    output.truncate(expected_length);

    Ok(ProcessedAudio {
        samples: output,
        sample_rate: TARGET_SAMPLE_RATE,
        channels: 1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_stereo_44100_to_mono_16000() {
        let audio = RecordedAudio {
            samples: vec![0.25; 44_100 * 2],
            sample_rate: 44_100,
            channels: 2,
        };

        let processed = preprocess(&audio).unwrap();

        assert_eq!(processed.sample_rate, 16_000);
        assert_eq!(processed.channels, 1);
        assert_eq!(processed.samples.len(), 16_000);
        assert!((processed.duration_seconds() - 1.0).abs() < 0.001);
    }

    #[test]
    fn converts_mono_48000_to_16000() {
        let audio = RecordedAudio {
            samples: vec![0.25; 48_000],
            sample_rate: 48_000,
            channels: 1,
        };

        let processed = preprocess(&audio).unwrap();

        assert_eq!(processed.samples.len(), 16_000);
        assert_eq!(processed.sample_rate, 16_000);
    }

    #[test]
    fn preserves_existing_16000_hz_audio() {
        let audio = RecordedAudio {
            samples: vec![0.5; 16_000],
            sample_rate: 16_000,
            channels: 1,
        };

        let processed = preprocess(&audio).unwrap();

        assert_eq!(processed.samples.len(), 16_000);
        assert_eq!(processed.samples[0], 0.5);
    }

    #[test]
    fn rejects_empty_audio() {
        let audio = RecordedAudio {
            samples: vec![],
            sample_rate: 44_100,
            channels: 2,
        };

        assert!(preprocess(&audio).is_err());
    }

    #[test]
    fn rejects_invalid_sample_values() {
        let audio = RecordedAudio {
            samples: vec![0.5, f32::NAN],
            sample_rate: 44_100,
            channels: 1,
        };

        assert!(preprocess(&audio).is_err());
    }

    #[test]
    fn rejects_misaligned_channel_data() {
        let audio = RecordedAudio {
            samples: vec![0.1, 0.2, 0.3],
            sample_rate: 44_100,
            channels: 2,
        };

        assert!(preprocess(&audio).is_err());
    }

    #[test]
    fn preserves_audio_signal_after_resampling() {
        let sample_rate = 44_100_u32;
        let frequency = 440.0_f32;

        let samples: Vec<f32> = (0..sample_rate)
            .flat_map(|i| {
                let value = (2.0 * std::f32::consts::PI
                    * frequency
                    * i as f32
                    / sample_rate as f32)
                    .sin()
                    * 0.5;

                [value, value]
            })
            .collect();

        let audio = RecordedAudio {
            samples,
            sample_rate,
            channels: 2,
        };

        let processed = preprocess(&audio).unwrap();

        let rms = (
            processed.samples.iter()
                .map(|sample| sample * sample)
                .sum::<f32>()
                / processed.samples.len() as f32
        ).sqrt();

        assert!((rms - 0.3535).abs() < 0.05);
        assert_eq!(processed.samples.len(), 16_000);
    }
}
