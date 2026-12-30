#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::thread;

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let Some(_instance_lock) = skript::instance_lock::InstanceLock::acquire()? else {
        return Ok(());
    };

    let (command_tx, command_rx) = tokio::sync::mpsc::unbounded_channel();
    let (ui_tx, ui_rx) = std::sync::mpsc::channel();

    let backend = thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("Failed to create Skript runtime");

        runtime.block_on(async move {
            #[cfg(unix)]
            let control_task = {
                let socket_path = skript::instance_lock::InstanceLock::control_socket_path()
                    .expect("Could not determine control socket path");

                if socket_path.exists() {
                    let _ = std::fs::remove_file(&socket_path);
                }

                let listener = match tokio::net::UnixListener::bind(&socket_path) {
                    Ok(listener) => listener,
                    Err(error) => {
                        eprintln!("[Skript] Could not start control socket: {error}");
                        return;
                    }
                };

                println!("[Skript] Instance control socket ready.");

                let ui_sender = ui_tx.clone();

                tokio::spawn(async move {
                    loop {
                        let (mut stream, _) = match listener.accept().await {
                            Ok(connection) => connection,
                            Err(error) => {
                                eprintln!("[Skript] Control socket error: {error}");
                                break;
                            }
                        };

                        use tokio::io::AsyncReadExt;

                        let mut message = String::new();

                        if stream.read_to_string(&mut message).await.is_ok()
                            && message.trim() == "SHOW_SETTINGS"
                        {
                            println!("[Skript] Received Settings activation request.");

                            let _ = ui_sender.send(skript::hotkey::UiEvent::ShowSettings);
                        }
                    }
                })
            };

            #[cfg(windows)]
            let control_task = {
                let addr = skript::instance_lock::WINDOWS_CONTROL_ADDR;
                let listener = match tokio::net::TcpListener::bind(addr).await {
                    Ok(listener) => listener,
                    Err(error) => {
                        eprintln!("[Skript] Could not start control socket: {error}");
                        return;
                    }
                };

                println!("[Skript] Instance control socket ready.");

                let ui_sender = ui_tx.clone();

                tokio::spawn(async move {
                    loop {
                        let (mut stream, _) = match listener.accept().await {
                            Ok(connection) => connection,
                            Err(error) => {
                                eprintln!("[Skript] Control socket error: {error}");
                                break;
                            }
                        };

                        use tokio::io::AsyncReadExt;

                        let mut message = String::new();

                        if stream.read_to_string(&mut message).await.is_ok()
                            && message.trim() == "SHOW_SETTINGS"
                        {
                            println!("[Skript] Received Settings activation request.");

                            let _ = ui_sender.send(skript::hotkey::UiEvent::ShowSettings);
                        }
                    }
                })
            };

            if let Err(error) = skript::hotkey::run_with_commands(command_rx, ui_tx).await {
                eprintln!("[Skript] Backend error: {error}");
            }

            control_task.abort();

            #[cfg(unix)]
            if let Ok(socket_path) =
                skript::instance_lock::InstanceLock::control_socket_path()
            {
                let _ = std::fs::remove_file(&socket_path);
            }
        });
    });

    let ui_result = skript::app::run_settings(command_tx.clone(), ui_rx);

    let _ = command_tx.send(skript::hotkey::BackendCommand::Quit);

    let _ = backend.join();

    ui_result?;

    Ok(())
}
