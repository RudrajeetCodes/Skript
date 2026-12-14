use fs2::FileExt;
use std::{
    env,
    fs::{File, OpenOptions},
    io,
    path::PathBuf,
};

pub struct InstanceLock {
    _file: File,
}

impl InstanceLock {
    pub fn acquire() -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let runtime_dir =
            env::var_os("XDG_RUNTIME_DIR")
                .ok_or("XDG_RUNTIME_DIR is not set")?;

        let lock_path = PathBuf::from(runtime_dir)
            .join("skript.lock");

        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;

        match file.try_lock_exclusive() {
            Ok(()) => {
                println!("[Skript] Instance lock acquired.");
                Ok(Self { _file: file })
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                Err("Skript is already running.".into())
            }
            Err(error) => Err(error.into()),
        }
    }
}