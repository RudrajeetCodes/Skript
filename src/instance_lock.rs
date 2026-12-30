use fs2::FileExt;
use std::{
    env, fs,
    fs::{File, OpenOptions},
    io,
    path::PathBuf,
};

#[cfg(windows)]
pub const WINDOWS_CONTROL_ADDR: &str = "127.0.0.1:47891";

pub struct InstanceLock {
    _file: File,
}

impl InstanceLock {
    fn runtime_dir() -> Result<PathBuf, Box<dyn std::error::Error + Send + Sync>> {
        #[cfg(windows)]
        {
            if let Some(local) = env::var_os("LOCALAPPDATA") {
                return Ok(PathBuf::from(local).join("Skript"));
            }
            if let Some(temp) = env::var_os("TEMP") {
                return Ok(PathBuf::from(temp).join("Skript"));
            }
            return Ok(env::temp_dir().join("Skript"));
        }

        #[cfg(not(windows))]
        {
            Ok(PathBuf::from(
                env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is not set")?,
            ))
        }
    }

    #[cfg(unix)]
    pub fn control_socket_path() -> Result<PathBuf, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Self::runtime_dir()?.join("skript-control.sock"))
    }

    pub fn acquire() -> Result<Option<Self>, Box<dyn std::error::Error + Send + Sync>> {
        let runtime_dir = Self::runtime_dir()?;
        fs::create_dir_all(&runtime_dir)?;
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

                #[cfg(unix)]
                let connected = {
                    use std::io::Write;

                    let socket_path = Self::control_socket_path()?;
                    let mut connected = false;

                    // Allow the existing instance time to become ready.
                    for _ in 0..20 {
                        if let Ok(mut stream) =
                            std::os::unix::net::UnixStream::connect(&socket_path)
                        {
                            stream.write_all(b"SHOW_SETTINGS\n")?;
                            connected = true;
                            break;
                        }

                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }

                    connected
                };

                #[cfg(windows)]
                let connected = {
                    use std::io::Write;

                    let mut connected = false;

                    // Allow the existing instance time to become ready.
                    for _ in 0..20 {
                        if let Ok(mut stream) =
                            std::net::TcpStream::connect(WINDOWS_CONTROL_ADDR)
                        {
                            stream.write_all(b"SHOW_SETTINGS\n")?;
                            connected = true;
                            break;
                        }

                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }

                    connected
                };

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
