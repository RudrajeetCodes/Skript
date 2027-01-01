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

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, PartialEq, Eq)]
struct CaptureDevice {
    source: String,
    port: Option<String>,
    label: String,
    active: bool,
}

#[cfg(target_os = "linux")]
fn parse_pactl_sources(text: &str) -> Vec<CaptureDevice> {
    #[derive(Default)]
    struct Port {
        id: String,
        label: String,
        available: bool,
    }

    #[derive(Default)]
    struct Source {
        name: Option<String>,
        description: Option<String>,
        active_port: Option<String>,
        ports: Vec<Port>,
        is_monitor: bool,
    }

    fn flush(source: &mut Source, devices: &mut Vec<CaptureDevice>) {
        let Some(name) = source.name.take() else {
            *source = Source::default();
            return;
        };
        let description = source.description.take();
        let active_port = source.active_port.take();
        let ports = std::mem::take(&mut source.ports);
        let is_monitor = source.is_monitor || name.ends_with(".monitor");
        *source = Source::default();

        if is_monitor {
            return;
        }

        let active_id = active_port.as_deref().map(|value| {
            value
                .split_once(": ")
                .map(|(id, _)| id)
                .unwrap_or(value)
                .trim()
        });

        let mut added_port = false;
        for port in ports.iter().filter(|port| port.available) {
            let label = port.label.trim();
            if label.is_empty() {
                continue;
            }
            added_port = true;
            let active = active_id == Some(port.id.as_str());
            if !devices.iter().any(|device| device.label == label) {
                devices.push(CaptureDevice {
                    source: name.clone(),
                    port: Some(port.id.clone()),
                    label: label.to_owned(),
                    active,
                });
            }
        }

        if added_port {
            return;
        }

        let active_label = active_port.and_then(|active| {
            if let Some((_, rest)) = active.split_once(": ") {
                return Some(
                    rest.split(" (type:")
                        .next()
                        .unwrap_or(rest)
                        .trim()
                        .to_owned(),
                );
            }
            ports
                .into_iter()
                .find(|port| port.id == active)
                .map(|port| port.label)
        });
        let label = active_label
            .filter(|value| !value.trim().is_empty())
            .or_else(|| description.filter(|value| !value.trim().is_empty()))
            .unwrap_or_else(|| name.clone());
        if !devices.iter().any(|device| device.label == label) {
            devices.push(CaptureDevice {
                source: name,
                port: None,
                label,
                active: true,
            });
        }
    }

    let mut devices = Vec::new();
    let mut current = Source::default();

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Source #") {
            flush(&mut current, &mut devices);
            continue;
        }

        if let Some(value) = trimmed.strip_prefix("Name: ") {
            current.name = Some(value.to_owned());
        } else if let Some(value) = trimmed.strip_prefix("Description: ") {
            current.description = Some(value.to_owned());
        } else if let Some(value) = trimmed.strip_prefix("Monitor of Sink: ") {
            current.is_monitor = value.trim() != "n/a";
        } else if let Some(value) = trimmed.strip_prefix("Active Port: ") {
            current.active_port = Some(value.trim().to_owned());
        } else if let Some((port, rest)) = trimmed.split_once(": ") {
            if rest.contains(" (type:") {
                if let Some(label) = rest.split(" (type:").next() {
                    let label = label.trim();
                    if !label.is_empty() {
                        current.ports.push(Port {
                            id: port.trim().to_owned(),
                            label: label.to_owned(),
                            available: !rest.contains("not available"),
                        });
                    }
                }
            }
        }
    }
    flush(&mut current, &mut devices);

    devices
}

#[cfg(target_os = "linux")]
fn pactl_capture_devices_checked() -> Option<Vec<CaptureDevice>> {
    std::process::Command::new("pactl")
        .args(["list", "sources"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| parse_pactl_sources(&String::from_utf8_lossy(&output.stdout)))
}

#[cfg(target_os = "linux")]
fn pactl_capture_devices() -> Vec<CaptureDevice> {
    pactl_capture_devices_checked().unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn run_pactl(args: &[&str]) {
    let _ = std::process::Command::new("pactl")
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

#[cfg(target_os = "linux")]
fn activate_pactl_input(label: &str) {
    let Some(device) = pactl_capture_devices_checked()
        .unwrap_or_default()
        .into_iter()
        .find(|device| device.label == label)
    else {
        return;
    };

    let current_default = std::process::Command::new("pactl")
        .arg("get-default-source")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned());

    if current_default.as_deref() != Some(device.source.as_str()) {
        run_pactl(&["set-default-source", &device.source]);
    }

    if let Some(port) = device.port.filter(|_| !device.active) {
        run_pactl(&["set-source-port", &device.source, &port]);
    }
}

/// Friendly label for the source PipeWire/PulseAudio currently uses by default.
pub fn default_input_device_name() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let devices = pactl_capture_devices();
        if let Ok(output) = std::process::Command::new("pactl")
            .args(["get-default-source"])
            .output()
        {
            if output.status.success() {
                let default_source = String::from_utf8_lossy(&output.stdout).trim().to_owned();
                if let Some(device) = devices
                    .iter()
                    .find(|device| device.source == default_source && device.active)
                    .or_else(|| devices.iter().find(|device| device.source == default_source))
                {
                    return Some(device.label.clone());
                }
            }
        }
        if let Some(device) = devices.into_iter().next() {
            return Some(device.label);
        }
    }

    #[cfg(not(target_os = "linux"))]
    {
        let host = cpal::default_host();
        if let Some(device) = host.default_input_device() {
            if let Ok(name) = device.name() {
                if !name.trim().is_empty() {
                    return Some(name);
                }
            }
        }
    }

    input_device_names().into_iter().next()
}

fn fallback_input_device_names() -> Vec<String> {
    // Keep a conservative fallback for systems without PipeWire/PulseAudio.
    // Omit ALSA routing aliases that do not identify a physical/user source.
    let mut names = Vec::new();
    for name in list_input_devices() {
        let alias = name == "default"
            || name == "pipewire"
            || name == "pulse"
            || name == "sysdefault"
            || name.starts_with("sysdefault:")
            || name.starts_with("front:")
            || name.starts_with("surround")
            || name.starts_with("dmix:")
            || name.starts_with("plughw:")
            || name.starts_with("hw:");
        if !alias && !names.iter().any(|existing| existing == &name) {
            names.push(name);
        }
    }

    if names.is_empty() {
        names.push("Default Microphone".to_owned());
    }
    names
}

pub fn input_device_names() -> Vec<String> {
    // On Linux CPAL may use its ALSA host, which exposes ALSA plugin aliases
    // such as `default`, `sysdefault` and `surround*` as if they were devices.
    // Prefer genuine PipeWire/PulseAudio input ports (for example "Internal
    // Microphone" and "Headset Microphone") and hide unavailable jack ports.
    #[cfg(target_os = "linux")]
    {
        let devices = pactl_capture_devices();
        if !devices.is_empty() {
            return devices.into_iter().map(|device| device.label).collect();
        }
    }

    fallback_input_device_names()
}

/// Refresh-safe variant used by the Settings live watcher. Returns `None`
/// when the audio server cannot be queried, so a transient failure does not
/// replace the real device list with the fallback placeholder.
pub fn refresh_input_device_names() -> Option<Vec<String>> {
    #[cfg(target_os = "linux")]
    {
        let devices = pactl_capture_devices_checked()?;
        if !devices.is_empty() {
            return Some(devices.into_iter().map(|device| device.label).collect());
        }
    }

    Some(fallback_input_device_names())
}

fn capture_samples(
    buffer: &Mutex<Vec<f32>>,
    level: &AtomicU32,
    data: impl IntoIterator<Item = f32>,
) {
    let mut data = data.into_iter();
    let (lower, _) = data.size_hint();
    let mut sum_squares = 0.0f32;
    let mut count = 0usize;

    match buffer.lock() {
        Ok(mut samples) => {
            samples.reserve(lower);
            for sample in data.by_ref() {
                sum_squares += sample * sample;
                samples.push(sample);
                count += 1;
            }
        }
        Err(_) => {
            for sample in data {
                sum_squares += sample * sample;
                count += 1;
            }
        }
    }

    if count > 0 {
        let rms = (sum_squares / count as f32).sqrt();
        level.store(rms.to_bits(), Ordering::Relaxed);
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

        #[cfg(target_os = "linux")]
        if let Some(name) = selected_device {
            activate_pactl_input(name);
        }

        let device: Device = match selected_device {
            Some(name) => host
                .input_devices()?
                .find(|device| {
                    device
                        .name()
                        .map(|device_name| device_name == name)
                        .unwrap_or(false)
                })
                .or_else(|| host.default_input_device())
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



#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    #[test]
    fn pactl_sources_list_available_input_ports_and_skip_monitors() {
        let sample = r#"
Source #55
	State: SUSPENDED
	Name: alsa_output.pci-0000_00_1f.3.analog-stereo.monitor
	Description: Monitor of Built-in Audio Analog Stereo
	Monitor of Sink: alsa_output.pci-0000_00_1f.3.analog-stereo
	Ports:
		analog-output-speaker: Speakers (type: Speaker, priority: 10000)
	Active Port: analog-output-speaker

Source #56
	State: SUSPENDED
	Name: alsa_input.pci-0000_00_1f.3.analog-stereo
	Description: Built-in Audio Analog Stereo
	Monitor of Sink: n/a
	Ports:
		analog-input-internal-mic: Internal Microphone (type: Mic, priority: 8900, availability group: Legacy 1, availability unknown)
		analog-input-headset-mic: Headset Microphone (type: Headset, priority: 8800, availability group: Legacy 2, availability unknown)
	Active Port: analog-input-headset-mic

Source #60
	State: RUNNING
	Name: alsa_input.usb-USB_Microphone-00.analog-mono
	Description: USB Microphone Analog Mono
	Monitor of Sink: n/a
	Active Port: analog-input-mic
"#;
        let devices = super::parse_pactl_sources(sample);
        let labels: Vec<&str> = devices.iter().map(|device| device.label.as_str()).collect();
        assert_eq!(
            labels,
            vec!["Internal Microphone", "Headset Microphone", "USB Microphone Analog Mono"]
        );
        assert_eq!(devices[1].source, "alsa_input.pci-0000_00_1f.3.analog-stereo");
        assert_eq!(devices[1].port.as_deref(), Some("analog-input-headset-mic"));
        assert!(devices[1].active);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn pactl_sources_hide_unplugged_ports_and_use_description_fallback() {
        let sample = r#"
Source #56
	Name: alsa_input.pci-0000_00_1f.3.analog-stereo
	Description: Built-in Audio Analog Stereo
	Monitor of Sink: n/a
	Ports:
		analog-input-internal-mic: Internal Microphone (type: Mic, priority: 8900, availability group: Legacy 1, availability unknown)
		analog-input-headset-mic: Headset Microphone (type: Headset, priority: 8800, availability group: Legacy 2, not available)
	Active Port: analog-input-internal-mic

Source #61
	Name: alsa_input.usb-headset
	Description: USB Headset
	Monitor of Sink: n/a
"#;
        let devices = super::parse_pactl_sources(sample);
        let labels: Vec<&str> = devices.iter().map(|device| device.label.as_str()).collect();
        assert_eq!(labels, vec!["Internal Microphone", "USB Headset"]);
    }
}
