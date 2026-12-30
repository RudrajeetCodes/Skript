use std::fs;
use std::process::Command;

#[derive(Debug, Clone)]
pub struct SystemInfo {
    pub cpu_name: String,
    pub cpu_cores: String,
    pub memory_total: String,
    pub memory_available: String,
    pub gpu_name: String,
    pub gpu_vram: String,
    pub integrated_gpu: String,
    pub os_name: String,
    pub kernel_version: String,
}

pub fn collect() -> SystemInfo {
    let cpu_name = read_cpu_name();
    let cpu_cores = std::thread::available_parallelism()
        .map(|n| n.get().to_string())
        .unwrap_or_else(|_| "Unknown".into());

    let (memory_total, memory_available) = read_memory();
    let (gpu_name, gpu_vram) = read_nvidia_gpu();
    let integrated_gpu = read_integrated_gpu();

    let os_name = read_os_name();
    let kernel_version = command_output("uname", &["-r"]);

    SystemInfo {
        cpu_name,
        cpu_cores,
        memory_total,
        memory_available,
        gpu_name,
        gpu_vram,
        integrated_gpu,
        os_name,
        kernel_version,
    }
}

fn read_cpu_name() -> String {
    let Ok(contents) = fs::read_to_string("/proc/cpuinfo") else {
        return "Unknown CPU".into();
    };

    contents
        .lines()
        .find_map(|line| {
            line.strip_prefix("model name")
                .and_then(|value| value.split_once(':'))
                .map(|(_, value)| value.trim().to_string())
        })
        .unwrap_or_else(|| "Unknown CPU".into())
}

fn read_memory() -> (String, String) {
    let Ok(contents) = fs::read_to_string("/proc/meminfo") else {
        return ("Unknown".into(), "Unknown".into());
    };

    let mut total = None;
    let mut available = None;

    for line in contents.lines() {
        if let Some(value) = line.strip_prefix("MemTotal:") {
            total = parse_kib(value);
        } else if let Some(value) = line.strip_prefix("MemAvailable:") {
            available = parse_kib(value);
        }
    }

    (
        total.map(format_gib).unwrap_or_else(|| "Unknown".into()),
        available
            .map(format_gib)
            .unwrap_or_else(|| "Unknown".into()),
    )
}

fn parse_kib(value: &str) -> Option<u64> {
    value.split_whitespace().next()?.parse().ok()
}

fn format_gib(kib: u64) -> String {
    format!("{:.1} GiB", kib as f64 / 1_048_576.0)
}

fn hide_console_window(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    #[cfg(not(windows))]
    let _ = command;
}

fn read_nvidia_gpu() -> (String, String) {
    let mut command = Command::new("nvidia-smi");
    command.args([
        "--query-gpu=name,memory.total",
        "--format=csv,noheader",
    ]);
    hide_console_window(&mut command);
    let output = command.output();

    let Ok(output) = output else {
        return ("NVIDIA GPU unavailable".into(), "Unknown".into());
    };

    if !output.status.success() {
        return ("NVIDIA GPU unavailable".into(), "Unknown".into());
    }

    let output = String::from_utf8_lossy(&output.stdout);
    let Some(line) = output.lines().next() else {
        return ("NVIDIA GPU unavailable".into(), "Unknown".into());
    };

    let mut parts = line.splitn(2, ',');
    let name = parts.next().unwrap_or("Unknown").trim().to_string();
    let vram = parts
        .next()
        .map(|value| value.trim().to_string())
        .unwrap_or_else(|| "Unknown".into());

    (name, vram)
}

fn read_integrated_gpu() -> String {
    let output = command_output("lspci", &[]);

    output
        .lines()
        .find(|line| {
            let line = line.to_lowercase();
            line.contains("vga compatible controller")
                && line.contains("intel")
        })
        .and_then(|line| line.split_once(": ").map(|(_, name)| name.to_string()))
        .unwrap_or_else(|| "Not detected".into())
}

fn read_os_name() -> String {
    let Ok(contents) = fs::read_to_string("/etc/os-release") else {
        return "Unknown Linux".into();
    };

    contents
        .lines()
        .find_map(|line| {
            line.strip_prefix("PRETTY_NAME=")
                .map(|value| value.trim_matches('"').to_string())
        })
        .unwrap_or_else(|| "Unknown Linux".into())
}

fn command_output(command: &str, args: &[&str]) -> String {
    Command::new(command)
        .args(args)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .unwrap_or_default()
}