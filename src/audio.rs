use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, SampleFormat, Stream, StreamConfig};

use std::error::Error;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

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

        self.samples.len() as f32 / self.sample_rate as f32 / self.channels as f32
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

pub fn list_input_devices() -> Vec<String> {
    let host = cpal::default_host();

    host.input_devices()
        .map(|devices| devices.filter_map(|device| device.name().ok()).collect())
        .unwrap_or_default()
}

pub fn input_device_names() -> Vec<String> {
    // On Linux CPAL may use its ALSA host, which exposes ALSA plugin aliases
    // such as `default`, `sysdefault` and `surround*` as if they were devices.
    // Prefer PipeWire's user-facing source list when available; it contains
    // actual capture sources and their readable descriptions.
    #[cfg(target_os = "linux")]
    if let Ok(output) = std::process::Command::new("pactl")
        .args(["list", "sources"])
        .output()
    {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            let mut names = vec!["Default Microphone".to_owned()];
            let mut current_name: Option<String> = None;
            let mut description: Option<String> = None;
            let flush = |name: &mut Option<String>, desc: &mut Option<String>, out: &mut Vec<String>| {
                let Some(name_value) = name.take() else { return };
                // Monitor sources are playback loopbacks, not microphones.
                if name_value.ends_with(".monitor") { desc.take(); return; }
                let label = desc.take().filter(|value| !value.trim().is_empty()).unwrap_or(name_value);
                if !out.iter().any(|existing| existing == &label) { out.push(label); }
            };
            for line in text.lines() {
                let trimmed = line.trim();
                if let Some(value) = trimmed.strip_prefix("Name: ") {
                    flush(&mut current_name, &mut description, &mut names);
                    current_name = Some(value.to_owned());
                } else if let Some(value) = trimmed.strip_prefix("Description: ") {
                    description = Some(value.to_owned());
                }
            }
            flush(&mut current_name, &mut description, &mut names);
            if names.len() > 1 { return names; }
        }
    }

    // Keep a conservative fallback for systems without pactl. Omit common
    // ALSA routing aliases that do not identify a physical/user source.
    let mut names = vec!["Default Microphone".to_owned()];
    for name in list_input_devices() {
        let alias = name == "default" || name == "sysdefault"
            || name.starts_with("sysdefault:") || name.starts_with("front:")
            || name.starts_with("surround") || name.starts_with("dmix:")
            || name.starts_with("plughw:") || name.starts_with("hw:");
        if !alias && !names.iter().any(|existing| existing == &name) { names.push(name); }
    }
    names
}

fn capture_samples(
    buffer: &Mutex<Vec<f32>>,
    level: &AtomicU32,
    data: impl IntoIterator<Item = f32>,
) {
    let converted: Vec<f32> = data.into_iter().collect();

    if converted.is_empty() {
        return;
    }

    let sum_squares: f32 = converted.iter().map(|sample| sample * sample).sum();
    let rms = (sum_squares / converted.len() as f32).sqrt();

    level.store(rms.to_bits(), Ordering::Relaxed);

    if let Ok(mut samples) = buffer.lock() {
        samples.extend(converted);
    }
}

pub struct AudioRecorder {
    stream: Option<Stream>,
    samples: Arc<Mutex<Vec<f32>>>,
    level: Arc<AtomicU32>,
    sample_rate: u32,
    channels: u16,
}

impl AudioRecorder {
    pub fn start() -> Result<Self, Box<dyn Error>> {
        Self::start_with_device(None)
    }

    pub fn start_with_device(selected_device: Option<&str>) -> Result<Self, Box<dyn Error>> {
        let host = cpal::default_host();

        let device: Device = match selected_device {
            Some(name) => host
                .input_devices()?
                .find(|device| {
                    device
                        .name()
                        .map(|device_name| device_name == name)
                        .unwrap_or(false)
                })
                .ok_or("Selected microphone not found")?,

            None => host
                .default_input_device()
                .ok_or("No microphone input device found")?,
        };

        let supported_config = device.default_input_config()?;

        let sample_format = supported_config.sample_format();
        let config: StreamConfig = supported_config.into();

        let sample_rate = config.sample_rate.0;
        let channels = config.channels;

        let samples = Arc::new(Mutex::new(Vec::<f32>::new()));
        let level = Arc::new(AtomicU32::new(0.0f32.to_bits()));

        let error_callback = |error| {
            eprintln!("[Skript] Audio stream error: {error}");
        };

        let stream = match sample_format {
            SampleFormat::F32 => {
                let samples_clone = Arc::clone(&samples);
                let level_clone = Arc::clone(&level);

                device.build_input_stream(
                    &config,
                    move |data: &[f32], _| {
                        capture_samples(&samples_clone, &level_clone, data.iter().copied());
                    },
                    error_callback,
                    None,
                )?
            }

            SampleFormat::I16 => {
                let samples_clone = Arc::clone(&samples);
                let level_clone = Arc::clone(&level);

                device.build_input_stream(
                    &config,
                    move |data: &[i16], _| {
                        capture_samples(
                            &samples_clone,
                            &level_clone,
                            data.iter().map(|&s| s as f32 / i16::MAX as f32),
                        );
                    },
                    error_callback,
                    None,
                )?
            }

            SampleFormat::U16 => {
                let samples_clone = Arc::clone(&samples);
                let level_clone = Arc::clone(&level);

                device.build_input_stream(
                    &config,
                    move |data: &[u16], _| {
                        capture_samples(
                            &samples_clone,
                            &level_clone,
                            data.iter()
                                .map(|&s| (s as f32 / u16::MAX as f32) * 2.0 - 1.0),
                        );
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
            "[Skript] Recording from '{}' ({} Hz, {} channel(s)).",
            device
                .name()
                .unwrap_or_else(|_| "Unknown device".to_string()),
            sample_rate,
            channels
        );

        Ok(Self {
            stream: Some(stream),
            samples,
            level,
            sample_rate,
            channels,
        })
    }

    pub fn level_handle(&self) -> Arc<AtomicU32> {
        Arc::clone(&self.level)
    }

    pub fn stop(mut self) -> RecordedAudio {
        self.stream.take();

        self.level.store(0.0f32.to_bits(), Ordering::Relaxed);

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
