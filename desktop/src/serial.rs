use crate::SettingsWindow;
use futures_util::StreamExt;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{self, AsyncWriteExt},
    runtime::Handle,
    sync::mpsc,
    task::JoinHandle,
    time::timeout,
};
use tokio_serial::{SerialPort, SerialPortBuilderExt};
use tokio_util::codec::{FramedRead, LinesCodec};

const BAUD_RATE: u32 = 115_200;
const LOG_LIMIT: usize = 50;

struct Session {
    task: JoinHandle<()>,
    sender: mpsc::Sender<String>,
}

fn refresh(window: &SettingsWindow) {
    match tokio_serial::available_ports() {
        Ok(ports) => {
            let mut names: Vec<SharedString> =
                ports.into_iter().map(|p| p.port_name.into()).collect();

            names.sort();

            window.set_serial_ports(ModelRc::new(VecModel::from(names)));
        }
        Err(e) => {
            window.set_serial_status(format!("Enumeration failed: {e}").into());
        }
    }
}

fn append_log(log: &mut VecDeque<String>, line: String) {
    log.push_back(line);

    while log.len() > LOG_LIMIT {
        log.pop_front();
    }
}

fn log_text(log: &VecDeque<String>) -> String {
    log.iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn setup(window: &SettingsWindow, runtime: Handle) {
    let session = Rc::new(RefCell::new(None::<Session>));
    let generation = Arc::new(AtomicU64::new(0));

    refresh(window);

    let port_file = dirs::config_dir()
        .expect("Config directory not found")
        .join("home-assistant-bridge/serial-port");

    if let Ok(saved) = std::fs::read_to_string(&port_file) {
        window.set_serial_path(saved.trim().into());
    }

    let weak = window.as_weak();

    window.on_refresh_ports(move || {
        if let Some(window) = weak.upgrade() {
            refresh(&window);
        }
    });

    let weak = window.as_weak();
    let active = session.clone();
    let counter = generation.clone();

    window.on_connect_serial(move |path| {
        let id = counter.fetch_add(1, Ordering::SeqCst) + 1;

        if let Some(old) = active.borrow_mut().take() {
            old.task.abort();
        }

        let weak = weak.clone();
        let counter = counter.clone();
        let path = path.to_string();

        if let Err(e) = std::fs::write(&port_file, &path) {
            eprintln!("Cannot save serial port: {e}");
        }

        if let Some(window) = weak.upgrade() {
            window.set_serial_connected(false);
            window.set_serial_status("Connecting...".into());
            window.set_serial_log("".into());
            window.set_command_error("".into());
        }

        let (sender, mut receiver) = mpsc::channel::<String>(32);

        let task = runtime.spawn(async move {
            let publish = |connected: bool, status: String, log: String| {
                let counter = counter.clone();

                let _ = weak.upgrade_in_event_loop(move |window| {
                    if counter.load(Ordering::SeqCst) == id {
                        window.set_serial_connected(connected);
                        window.set_serial_status(status.into());
                        window.set_serial_log(log.into());
                    }
                });
            };

            let mut port = match tokio_serial::new(&path, BAUD_RATE).open_native_async() {
                Ok(port) => port,
                Err(e) => {
                    publish(false, format!("Connection failed: {e}"), String::new());
                    return;
                }
            };

            let _ = port.write_data_terminal_ready(true);

            let (reader, mut writer) = io::split(port);
            let mut reader = FramedRead::new(reader, LinesCodec::new_with_max_length(1024));

            let mut log = VecDeque::new();
            let status = format!("Connected: {path} @ {BAUD_RATE}");

            publish(true, status.clone(), String::new());

            let final_status = loop {
                tokio::select! {
                    incoming = reader.next() => {
                        match incoming {
                            Some(Ok(line)) => {
                                append_log(&mut log, format!("RX > {line}"));
                            }
                            Some(Err(e)) => {
                                break format!("Read error: {e}");
                            }
                            None => break "Disconnected".into(),
                        }
                    }

                    outgoing = receiver.recv() => {
                        let Some(command) = outgoing else {
                            break "Disconnected".into();
                        };

                        let packet = format!("{command}\n");

                        match timeout(
                            Duration::from_secs(5),
                            writer.write_all(packet.as_bytes())
                        ).await {
                            Ok(Ok(())) => {
                                eprintln!("TX written: {} bytes", packet.len());
                                append_log(&mut log, format!("TX > {command}"));
                            }
                            Ok(Err(e)) => {
                                break format!("Write error: {e}");
                            }
                            Err(_) => break "Write timeout".into(),
                        }
                    }
                }

                publish(true, status.clone(), log_text(&log));
            };

            publish(false, final_status, log_text(&log));
        });

        *active.borrow_mut() = Some(Session { task, sender });
    });

    let weak = window.as_weak();
    let active = session.clone();

    window.on_send_command(move |command| {
        if let Some(window) = weak.upgrade() {
            if let Some(session) = active.borrow().as_ref() {
                match session.sender.try_send(command.to_string()) {
                    Ok(()) => {
                        eprintln!("TX queued: {} bytes", command.len());
                        window.set_command_text("".into());
                        window.set_command_error("".into());
                    }
                    Err(e) => {
                        window.set_command_error(format!("Send failed: {e}").into());
                    }
                }
            }
        }
    });

    let weak = window.as_weak();

    window.on_disconnect_serial(move || {
        generation.fetch_add(1, Ordering::SeqCst);

        if let Some(old) = session.borrow_mut().take() {
            old.task.abort();
        }

        if let Some(window) = weak.upgrade() {
            window.set_serial_connected(false);
            window.set_serial_status("Disconnected".into());
        }
    });
}
