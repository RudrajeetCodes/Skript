
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, SampleFormat, Stream, StreamConfig};
use std::error::Error;
use std::path::Path;

pub struct RecordedAudio {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    pub channels: u16,
}

impl RecordedAudio {
    pub fn duration_seconds(&self) -> f32 {
        if self.channels == 0 || self.sample_rate == 0 {
            return 0.0;
        }

        self.samples.len() as f32
            / self.sample_rate as f32
            / self.channels as f32
    }

    pub fn save_wav(&self, path: &Path) -> Result<(), Box<dyn Error>> {
        let spec = hound::WavSpec {
            channels: self.channels,
            sample_rate: self.sample_rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };

        let mut writer = hound::WavWriter::create(path, spec)?;

        for &sample in &self.samples {
            let sample = sample.clamp(-1.0, 1.0);
            let pcm_sample = (sample * i16::MAX as f32) as i16;
            writer.write_sample(pcm_sample)?;
        }

        writer.finalize()?;

        Ok(())
    }
}

pub struct AudioRecorder {
    stream: Option<Stream>,
    samples: std::sync::Arc<std::sync::Mutex<Vec<f32>>>,
    sample_rate: u32,
    channels: u16,
}

impl AudioRecorder {
    pub fn start() -> Result<Self, Box<dyn Error>> {
        let host = cpal::default_host();

        let device: Device = host
            .default_input_device()
            .ok_or("No microphone input device found")?;

        let supported_config = device.default_input_config()?;

        let sample_format = supported_config.sample_format();
        let config: StreamConfig = supported_config.into();

        let sample_rate = config.sample_rate.0;
        let channels = config.channels;

        let samples = std::sync::Arc::new(std::sync::Mutex::new(Vec::<f32>::new()));
        let samples_clone = std::sync::Arc::clone(&samples);

        let error_callback = |error| {
            eprintln!("[Skript] Audio stream error: {error}");
        };

        let stream = match sample_format {
            SampleFormat::F32 => {
                device.build_input_stream(
                    &config,
                    move |data: &[f32], _| {
                        if let Ok(mut buffer) = samples_clone.lock() {
                            buffer.extend_from_slice(data);
                        }
                    },
                    error_callback,
                    None,
                )?
            }

            SampleFormat::I16 => {
                device.build_input_stream(
                    &config,
                    move |data: &[i16], _| {
                        if let Ok(mut buffer) = samples_clone.lock() {
                            buffer.extend(
                                data.iter().map(|&s| s as f32 / i16::MAX as f32),
                            );
                        }
                    },
                    error_callback,
                    None,
                )?
            }

            SampleFormat::U16 => {
                device.build_input_stream(
                    &config,
                    move |data: &[u16], _| {
                        if let Ok(mut buffer) = samples_clone.lock() {
                            buffer.extend(data.iter().map(|&s| {
                                (s as f32 / u16::MAX as f32) * 2.0 - 1.0
                            }));
                        }
                    },
                    error_callback,
                    None,
                )?
            }

            format => {
                return Err(format!("Unsupported microphone format: {format:?}").into());
            }
        };

        stream.play()?;

        println!(
            "[Skript] Microphone recording started ({} Hz, {} channel(s)).",
            sample_rate, channels
        );

        Ok(Self {
            stream: Some(stream),
            samples,
            sample_rate,
            channels,
        })
    }

    pub fn stop(mut self) -> RecordedAudio {
        self.stream.take();

        let captured_samples = self
            .samples
            .lock()
            .map(|buffer| buffer.clone())
            .unwrap_or_default();

        RecordedAudio {
            samples: captured_samples,
            sample_rate: self.sample_rate,
            channels: self.channels,
        }
    }
}
