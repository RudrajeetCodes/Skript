
use rubato::{FftFixedInOut, Resampler};
use std::error::Error;

use crate::audio::RecordedAudio;

pub const TARGET_SAMPLE_RATE: u32 = 16_000;

const TARGET_RMS: f32 = 0.20;
const MAX_GAIN: f32 = 3.0;
const MIN_GAIN: f32 = 0.5;
const SILENCE_THRESHOLD: f32 = 0.01;
const PEAK_CEILING: f32 = 0.95;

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

struct AudioLevels {
    rms: f32,
    peak: f32,
    silence_percent: f32,
}

fn analyze_levels(samples: &[f32]) -> AudioLevels {
    if samples.is_empty() {
        return AudioLevels {
            rms: 0.0,
            peak: 0.0,
            silence_percent: 100.0,
        };
    }

    let sum_squares: f64 = samples
        .iter()
        .map(|sample| (*sample as f64).powi(2))
        .sum();

    let rms = (sum_squares / samples.len() as f64).sqrt() as f32;

    let peak = samples
        .iter()
        .map(|sample| sample.abs())
        .fold(0.0_f32, f32::max);

    let silent_samples = samples
        .iter()
        .filter(|sample| sample.abs() < SILENCE_THRESHOLD)
        .count();

    let silence_percent =
        silent_samples as f32 / samples.len() as f32 * 100.0;

    AudioLevels {
        rms,
        peak,
        silence_percent,
    }
}

fn normalize_audio(samples: &mut [f32]) -> f32 {
    if samples.is_empty() {
        return 1.0;
    }

    // Step 1: Remove DC offset.
    let mean = samples.iter().sum::<f32>() / samples.len() as f32;

    for sample in samples.iter_mut() {
        *sample -= mean;
    }

    // Step 2: Estimate RMS using active samples only.
    let active_samples: Vec<f32> = samples
        .iter()
        .copied()
        .filter(|sample| sample.abs() >= SILENCE_THRESHOLD)
        .collect();

    if active_samples.is_empty() {
        return 1.0;
    }

    let active_rms = (
        active_samples
            .iter()
            .map(|sample| (*sample as f64).powi(2))
            .sum::<f64>()
            / active_samples.len() as f64
    ).sqrt() as f32;

    if active_rms <= 0.0001 {
        return 1.0;
    }

    // Step 3: Calculate conservative gain.
    let gain = (TARGET_RMS / active_rms)
        .clamp(MIN_GAIN, MAX_GAIN);

    // Step 4: Apply gain and soft limiting.
    for sample in samples.iter_mut() {
        let amplified = *sample * gain;

        *sample = PEAK_CEILING
            * (amplified / PEAK_CEILING).tanh();
    }

    gain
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

    let input_levels = analyze_levels(&mono);

    println!("[Audio] Input RMS: {:.4}", input_levels.rms);
    println!("[Audio] Input peak: {:.4}", input_levels.peak);
    println!(
        "[Audio] Near-silence: {:.1}%",
        input_levels.silence_percent
    );

    // Step 2: Normalize microphone volume.
    let applied_gain = normalize_audio(&mut mono);

    let normalized_levels = analyze_levels(&mono);

    println!("[Audio] Applied gain: {:.2}x", applied_gain);
    println!("[Audio] Output RMS: {:.4}", normalized_levels.rms);
    println!("[Audio] Output peak: {:.4}", normalized_levels.peak);

    // Step 3: Skip resampling if audio is already 16 kHz.
    if audio.sample_rate == TARGET_SAMPLE_RATE {
        return Ok(ProcessedAudio {
            samples: mono,
            sample_rate: TARGET_SAMPLE_RATE,
            channels: 1,
        });
    }

    // Step 4: Create the resampler.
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

    // Step 5: Process input chunks, padding the final chunk.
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

    // Step 6: Flush the resampler with silence.
    let silence = vec![0.0_f32; input_frames];
    let input_channels = [silence.as_slice()];
    let mut output_channels = [vec![0.0_f32; output_frames]];

    resampler.process_into_buffer(
        &input_channels,
        &mut output_channels,
        None,
    )?;

    output.extend_from_slice(&output_channels[0]);

    // Step 7: Compensate for resampler delay.
    if output.len() < output_delay {
        return Err("Resampler produced insufficient output".into());
    }

    output.drain(..output_delay);

    // Step 8: Trim padded samples.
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
    fn analyzes_audio_levels() {
        let samples = vec![0.0, 0.5, -0.5, 0.0];
        let levels = analyze_levels(&samples);

        assert!((levels.rms - 0.3535).abs() < 0.001);
        assert_eq!(levels.peak, 0.5);
        assert_eq!(levels.silence_percent, 50.0);
    }

    #[test]
    fn normalization_limits_peak() {
        let mut samples = vec![0.5, -0.5, 1.06, -1.06];

        normalize_audio(&mut samples);

        let peak = samples
            .iter()
            .map(|sample| sample.abs())
            .fold(0.0_f32, f32::max);

        assert!(peak <= PEAK_CEILING);
    }

    #[test]
    fn normalization_preserves_silence() {
        let mut samples = vec![0.0; 1000];

        let gain = normalize_audio(&mut samples);

        assert_eq!(gain, 1.0);
        assert!(samples.iter().all(|sample| *sample == 0.0));
    }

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

        assert_eq!(processed.samples.len(), 16_000);
        assert!(processed.samples.iter().all(|s| s.abs() <= 1.0));
    }
}
