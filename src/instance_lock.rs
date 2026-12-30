use fs2::FileExt;
use std::{
    env,
    fs::{File, OpenOptions},
    io::{self, Write},
    path::PathBuf,
    thread,
    time::Duration,
};

pub struct InstanceLock {
    _file: File,
}

impl InstanceLock {
    fn runtime_dir() -> Result<PathBuf, Box<dyn std::error::Error + Send + Sync>> {
        Ok(PathBuf::from(
            env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is not set")?,
        ))
    }

    pub fn control_socket_path() -> Result<PathBuf, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Self::runtime_dir()?.join("skript-control.sock"))
    }

    pub fn acquire() -> Result<Option<Self>, Box<dyn std::error::Error + Send + Sync>> {
        let runtime_dir = Self::runtime_dir()?;
        let lock_path = runtime_dir.join("skript.lock");

        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;

        match file.try_lock_exclusive() {
            Ok(()) => {
                println!("[Skript] Instance lock acquired.");
                Ok(Some(Self { _file: file }))
            }

            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                println!("[Skript] Existing instance detected. Opening Settings...");

                let socket_path = Self::control_socket_path()?;
                let mut connected = false;

                // Allow the existing instance time to become ready.
                #[cfg(unix)]
                for _ in 0..20 {
                    if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(&socket_path) {
                        stream.write_all(b"SHOW_SETTINGS\n")?;
                        connected = true;
                        break;
                    }

                    thread::sleep(Duration::from_millis(50));
                }

                if connected {
                    println!("[Skript] Settings activation sent.");
                    Ok(None)
                } else {
                    Err("Skript is already running, but its control socket is unavailable.".into())
                }
            }

            Err(error) => Err(error.into()),
        }
    }
}
