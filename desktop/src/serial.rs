use crate::{
    SettingsWindow,
    actions::{self, Action, Bindings},
};
use futures_util::StreamExt;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};
use tokio::{
    io::{self, AsyncWriteExt},
    runtime::Handle,
    sync::mpsc,
    task::JoinHandle,
    time::{interval, timeout},
};
use tokio_serial::{SerialPort, SerialPortBuilderExt, SerialPortType};
use tokio_util::codec::{FramedRead, LinesCodec};

const VID: u16 = 0xc0de;
const PID: u16 = 0xcafe;
const BAUD: u32 = 115_200;
const LOG_LIMIT: usize = 200;

#[derive(PartialEq, Eq)]
enum Mode {
    Auto,
    Manual(String),
    Paused,
}

enum Command {
    Auto,
    Manual(String),
    Disconnect,
    Refresh,
    Select(String),
    Send(String, String),
    SetAction(String, String, String),
}

enum Event {
    Opened,
    Line(String),
    Closed(String),
}

struct Session {
    id: u64,
    path: String,
    connected: bool,
    sender: mpsc::Sender<String>,
    task: JoinHandle<()>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn model(values: Vec<String>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(
        values
            .into_iter()
            .map(SharedString::from)
            .collect::<Vec<_>>(),
    ))
}

fn append(log: &mut VecDeque<String>, line: String) {
    log.push_back(line);

    while log.len() > LOG_LIMIT {
        log.pop_front();
    }
}

fn discover() -> Result<(Vec<String>, BTreeMap<String, String>), String> {
    let ports = tokio_serial::available_ports().map_err(|e| e.to_string())?;

    let mut names = Vec::new();
    let mut devices = BTreeMap::new();

    for port in ports {
        if !port.port_name.starts_with("/dev/ttyS") {
            names.push(port.port_name.clone());
        }

        if let SerialPortType::UsbPort(info) = port.port_type {
            if info.vid == VID && info.pid == PID {
                if let Some(uid) = info.serial_number {
                    if !uid.is_empty() {
                        devices.entry(uid).or_insert(port.port_name);
                    }
                }
            }
        }
    }

    names.sort();
    names.dedup();

    Ok((names, devices))
}

async fn run_port(
    path: &str,
    key: &str,
    id: u64,
    mut commands: mpsc::Receiver<String>,
    events: &mpsc::Sender<(String, u64, Event)>,
) -> String {
    let mut port = match tokio_serial::new(path, BAUD).open_native_async() {
        Ok(port) => port,
        Err(e) => return format!("Connection failed: {e}"),
    };

    let _ = port.write_data_terminal_ready(true);

    let (reader, mut writer) = io::split(port);
    let mut reader = FramedRead::new(reader, LinesCodec::new_with_max_length(1024));

    if events.send((key.into(), id, Event::Opened)).await.is_err() {
        return "Manager stopped".into();
    }

    loop {
        let line = tokio::select! {
            incoming = reader.next() => {
                match incoming {
                    Some(Ok(line)) => format!("RX > {line}"),
                    Some(Err(e)) => return format!("Read error: {e}"),
                    None => return "Disconnected".into(),
                }
            }

            outgoing = commands.recv() => {
                let Some(command) = outgoing else {
                    return "Disconnected".into();
                };

                let packet = format!("{command}\n");

                match timeout(
                    Duration::from_secs(5),
                    writer.write_all(packet.as_bytes())
                ).await {
                    Ok(Ok(())) => format!("TX > {command}"),
                    Ok(Err(e)) => return format!("Write error: {e}"),
                    Err(_) => return "Write timeout".into(),
                }
            }
        };

        if events
            .send((key.into(), id, Event::Line(line)))
            .await
            .is_err()
        {
            return "Manager stopped".into();
        }
    }
}

pub fn setup(
    window: &SettingsWindow,
    runtime: Handle,
    action_tx: mpsc::Sender<Action>,
    mut bindings: Bindings,
) {
    let port_file = dirs::config_dir()
        .expect("Config directory not found")
        .join("misty-bridge/serial-port");

    if let Ok(saved) = std::fs::read_to_string(&port_file) {
        window.set_serial_path(saved.trim().into());
    }

    let (tx, mut commands) = mpsc::unbounded_channel::<Command>();

    let sender = tx.clone();
    window.on_auto_connect(move || {
        let _ = sender.send(Command::Auto);
    });

    let sender = tx.clone();
    window.on_connect_serial(move |path| {
        let _ = sender.send(Command::Manual(path.to_string()));
    });

    let sender = tx.clone();
    window.on_disconnect_serial(move || {
        let _ = sender.send(Command::Disconnect);
    });

    let sender = tx.clone();
    window.on_refresh_ports(move || {
        let _ = sender.send(Command::Refresh);
    });

    let sender = tx.clone();
    window.on_select_device(move |uid| {
        let _ = sender.send(Command::Select(uid.to_string()));
    });

    let sender = tx.clone();
    window.on_set_action(move |uid, input, action| {
        let _ = sender.send(Command::SetAction(
            uid.to_string(),
            input.to_string(),
            action.to_string(),
        ));
    });

    window.on_send_command(move |uid, command| {
        let _ = tx.send(Command::Send(uid.to_string(), command.to_string()));
    });

    let weak = window.as_weak();

    runtime.spawn(async move {
        let mut mode = Mode::Auto;
        let mut action_status = "Changes are saved automatically".to_owned();
        let mut sessions = BTreeMap::<String, Session>::new();
        let mut errors = BTreeMap::<String, String>::new();
        let mut log = VecDeque::new();

        let mut ports = Vec::<String>::new();
        let mut previous_ports = Vec::<String>::new();
        let mut previous_devices = Vec::<String>::new();
        let mut previous_index = -2;

        let mut preferred = None::<String>;
        let mut scan_error = None::<String>;
        let mut next_id = 0u64;

        let (event_tx, mut events) = mpsc::channel::<(String, u64, Event)>(128);

        let mut ticker = interval(Duration::from_secs(2));

        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    let discovered = match discover() {
                        Ok((names, devices)) => {
                            ports = names;
                            scan_error = None;
                            Some(devices)
                        }
                        Err(e) => {
                            scan_error = Some(e);
                            None
                        }
                    };

                    let desired = match &mode {
                        Mode::Auto => discovered,
                        Mode::Manual(path) => Some(BTreeMap::from([
                            (format!("Manual: {path}"), path.clone())
                        ])),
                        Mode::Paused => Some(BTreeMap::new()),
                    };

                    if let Some(desired) = desired {
                        sessions.retain(|key, session| {
                            desired.get(key) == Some(&session.path)
                        });

                        errors.retain(|key, _| desired.contains_key(key));

                        for (key, path) in desired {
                            if sessions.contains_key(&key) {
                                continue;
                            }

                            next_id += 1;
                            let id = next_id;

                            let (sender, receiver) = mpsc::channel(32);
                            let worker_path = path.clone();
                            let worker_key = key.clone();
                            let event_tx = event_tx.clone();

                            let task = tokio::spawn(async move {
                                let result = run_port(
                                    &worker_path,
                                    &worker_key,
                                    id,
                                    receiver,
                                    &event_tx,
                                ).await;

                                let _ = event_tx.send((
                                    worker_key,
                                    id,
                                    Event::Closed(result),
                                )).await;
                            });

                            sessions.insert(key, Session {
                                id,
                                path,
                                connected: false,
                                sender,
                                task,
                            });
                        }
                    }
                }

                command = commands.recv() => {
                    let Some(command) = command else { break; };

                    let new_mode = match command {
                        Command::Auto => Some(Mode::Auto),

                        Command::Manual(path) => {
                            let path = path.trim().to_owned();

                            if path.is_empty() {
                                None
                            } else {
                                let _ = std::fs::write(&port_file, &path);
                                Some(Mode::Manual(path))
                            }
                        }

                        Command::Disconnect => Some(Mode::Paused),

                        Command::Refresh => {
                            ticker.reset_immediately();
                            None
                        }

                        Command::Select(uid) => {
                            preferred = Some(uid);
                            None
                        }

                        Command::SetAction(uid, input, label) => {
                            action_status = match Action::from_label(&label) {
                                Some(action) => match bindings.set(
                                    &uid, &input, action
                                ) {
                                    Ok(()) => "Assignments saved".into(),
                                    Err(e) => format!("Save failed: {e}"),
                                },
                                None => "Invalid action".into(),
                            };

                            None
                        }

                        Command::Send(uid, command) => {
                            let result = match sessions.get(&uid) {
                                Some(session) if session.connected => {
                                    session.sender.try_send(command.clone())
                                        .map_err(|e| e.to_string())
                                }
                                _ => Err("Device not connected".into()),
                            };

                            let _ = weak.upgrade_in_event_loop(move |window| {
                                match result {
                                    Ok(()) => {
                                        if window.get_command_text().as_str()
                                            == command.as_str()
                                        {
                                            window.set_command_text("".into());
                                        }
                                        window.set_command_error("".into());
                                    }
                                    Err(e) => {
                                        window.set_command_error(e.into());
                                    }
                                }
                            });

                            None
                        }
                    };

                    if let Some(new_mode) = new_mode {
                        if mode != new_mode {
                            sessions.clear();
                            errors.clear();
                            preferred = None;
                            mode = new_mode;
                        }

                        ticker.reset_immediately();
                    }
                }

                event = events.recv() => {
                    let Some((key, id, event)) = event else { break; };

                    if sessions.get(&key).map(|s| s.id) != Some(id) {
                        continue;
                    }

                    match event {
                        Event::Opened => {
                            if let Some(session) = sessions.get_mut(&key) {
                                session.connected = true;
                            }

                            errors.remove(&key);
                            append(&mut log, format!("[{key}] Connected"));
                        }

                        Event::Line(line) => {
                            append(&mut log, format!("[{key}] {line}"));

                            if mode == Mode::Auto {
                                if let Some(input) = line
                                    .strip_prefix("RX > ")
                                    .and_then(|s| s.strip_suffix(" PRESS"))
                                {
                                    if actions::INPUTS.contains(&input) {
                                        let action = bindings.get(&key, input);

                                        if action != Action::Disabled {
                                            match action_tx.try_send(action) {
                                                Ok(()) => append(
                                                    &mut log,
                                                    format!("[{key}] ACTION > {action:?}")
                                                ),
                                                Err(e) => append(
                                                    &mut log,
                                                    format!("[{key}] ACTION ERROR > {e}")
                                                ),
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        Event::Closed(reason) => {
                            sessions.remove(&key);

                            if errors.get(&key) != Some(&reason) {
                                append(
                                    &mut log,
                                    format!("[{key}] {reason}"),
                                );
                            }

                            errors.insert(key, reason);
                        }
                    }
                }
            }

            let devices: Vec<String> = sessions
                .iter()
                .filter(|(_, s)| s.connected)
                .map(|(key, _)| key.clone())
                .collect();

            let index = match &preferred {
                Some(uid) => devices
                    .iter()
                    .position(|key| key == uid)
                    .map(|i| i as i32)
                    .unwrap_or(-1),
                None if !devices.is_empty() => 0,
                None => -1,
            };

            let status = match &mode {
                Mode::Auto => format!("Automatic | {} connected", devices.len()),
                Mode::Manual(_) => format!("Manual | {} connected", devices.len()),
                Mode::Paused => "Disconnected | Automatic mode paused".into(),
            };

            let status = if let Some(error) = errors.values().next() {
                format!("{status} | {error}")
            } else if let Some(error) = &scan_error {
                format!("{status} | Enumeration: {error}")
            } else {
                status
            };

            let text = log
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("\n");

            let ports_changed = ports != previous_ports;
            let devices_changed = devices != previous_devices;
            let index_changed = index != previous_index;

            previous_ports = ports.clone();
            previous_devices = devices.clone();
            previous_index = index;

            let names = ports.clone();
            let uid = devices
                .get(index as usize)
                .filter(|uid| actions::valid_uid(uid))
                .cloned()
                .unwrap_or_default();

            let values = bindings.indices(&uid);
            let assignment_status = action_status.clone();

            if weak
                .upgrade_in_event_loop(move |window| {
                    if ports_changed {
                        window.set_serial_ports(model(names));
                    }

                    if devices_changed {
                        window.set_active_devices(model(devices));
                    }

                    if devices_changed || index_changed {
                        window.set_active_device_index(index);
                    }

                    window.set_action_uid(uid.into());
                    window.set_action_d0(values[0]);
                    window.set_action_d1(values[1]);
                    window.set_action_d2(values[2]);
                    window.set_action_d3(values[3]);
                    window.set_action_status(assignment_status.into());

                    window.set_serial_connected(index >= 0);
                    window.set_serial_status(status.into());
                    window.set_serial_log(text.into());
                })
                .is_err()
            {
                break;
            }
        }
    });
}
