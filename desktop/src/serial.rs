#[path = "alarm_link.rs"]
pub(crate) mod alarm_link;

use crate::{
    SettingsWindow,
    actions::{self, Action, Bindings, DirectBinding, HomeRequest},
    ha_catalog::{Catalog, GROUP_ACTIONS, GROUP_LABELS, Target},
    home_assistant::Manager,
};
use futures_util::StreamExt;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{self, AsyncWriteExt},
    runtime::Handle,
    sync::mpsc,
    task::JoinHandle,
    time::{interval, timeout},
};
use tokio_serial::{SerialPort, SerialPortBuilderExt, SerialPortType};
use tokio_util::codec::FramedRead;

#[path = "transport.rs"]
mod transport;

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
    IrCapture(bool),
    SetControllerEnabled(String, bool),
    FirmwareUpdate(String, String),
    SetUartLogMirror(bool),
    SetConsoleVerbose(bool),
    MonitorConnect(String, u32),
    MonitorDisconnect,
    MonitorSend(String),
    Tray(crate::tray_actions::TrayAction),
    ClearLog,
    Auto,
    Manual(String),
    Disconnect,
    Refresh,
    Select(String),
    Send(String, String),
    IrRecord(String, bool),
    IrRepeat(String, String),
    SetHomeAction(String, String, String, String, String, bool),
    SetIrAction(String, String, String, String, bool, bool),
    SetScript(String, String, String, String, bool),
    NamedScriptSubmit(String, String, String, i32),
    MacroEdit(String, i32, i32, i32, String, String),
    IrLinkEdit(String, String, bool, String, bool, i32),
    IrLinkRun(String, crate::ir_links::Target),
    RfLinkEdit(String, String, String, i32, String, bool),
    ScriptFinished(String, String),
}

enum Event {
    Opened,
    Line(String),
    Closed(String),
}

struct Session {
    alarm_uid: String,
    calibration_status: &'static str,
    calibration_poll: Option<Instant>,
    display_profile: Option<[String; 7]>,
    rtc_status: Option<(&'static str, Instant)>,
    rtc_poll: Option<Instant>,
    display_poll: Option<Instant>,
    memory_report: Option<[u32; 4]>,
    memory_requested: Option<Instant>,
    rtc_sync_sent: bool,
    bme_poll: Option<Instant>,
    bme_data: Option<(String, i32, u32, u32)>,
    bme_error: bool,
    bme_received: Option<Instant>,
    firmware: crate::firmware_check::Check,
    id: u64,
    path: String,
    connected: bool,
    sender: mpsc::Sender<String>,
    task: JoinHandle<()>,
}

fn update_target(
    uid: &str, enabled: bool, detected: bool, session: Option<&Session>,
    devices: &[crate::firmware_update::Device], required: &semver::Version,
) -> Option<crate::firmware_update::Target> {
    let eligible = session.filter(|s| {
        s.connected && s.firmware.supports_image(uid)
            && s.firmware.installed.as_ref().is_some_and(|v| !v.cmp_precedence(required).is_gt())
    });
    crate::firmware_update::target(uid, enabled, detected || session.is_some(), eligible.map(|s| s.id), devices)
}

impl Drop for Session {
    fn drop(&mut self) {
        alarm_link::closed(&self.alarm_uid, self.id);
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

#[derive(Default)]
struct ConsoleLog {
    lines: VecDeque<String>,
    normal: VecDeque<String>,
    pending: VecDeque<String>,
}

impl ConsoleLog {
    fn iter(&self, verbose: bool) -> impl Iterator<Item = &String> {
        if verbose { &self.lines } else { &self.normal }.iter()
    }

    fn clear(&mut self) {
        self.lines.clear();
        self.normal.clear();
        self.pending.clear();
    }
}

const MIRROR_PREFIX: &str = "UART TX [Bridge Log] ";

fn append(log: &mut ConsoleLog, line: String) {
    let message = line
        .split_once("] ")
        .map_or(line.as_str(), |(_, message)| message);

    let reflected = message.starts_with("RX >") && message.contains("[Bridge Log] ");

    let service_noise = [
        "TX > PUBLIC ROW ",
        "RX > OK PUBLIC",
        "TX > HA STATUS ",
        "RX > OK HA STATUS",
        "TX > AI STATUS ",
        "RX > OK AI STATUS",
        "TX > STATS ",
        "RX > OK STATS",
        "TX > BUZZER STOP",
        "RX > OK BUZZER STOP",
    ].iter().any(|prefix| message.starts_with(*prefix));

    if !reflected && !service_noise {
        log.normal.push_back(line.clone());
        while log.normal.len() > LOG_LIMIT {
            log.normal.pop_front();
        }
    }

    if !reflected && !service_noise
        && !matches!(message, "RX > OK UART TX" | "RX > ERR UART TX")
        && !message.starts_with("UART MIRROR ERROR >") {
        log.pending.push_back(line.clone());

        while log.pending.len() > LOG_LIMIT {
            log.pending.pop_front();
        }
    }

    log.lines.push_back(line);

    while log.lines.len() > LOG_LIMIT {
        log.lines.pop_front();
    }
}

fn mirror_frames(line: &str) -> Vec<String> {
    let mut frames = Vec::new();
    let mut frame = MIRROR_PREFIX.to_owned();

    for ch in line.chars() {
        let ch = if ch == '\n' || ch == '\r' { ' ' } else { ch };

        if frame.len() + ch.len_utf8() > 128 {
            frames.push(frame);
            frame = MIRROR_PREFIX.to_owned();
        }

        frame.push(ch);
    }

    frames.push(frame);
    frames
}

struct DispatchContext<'a> {
    action_tx: &'a mpsc::Sender<HomeRequest>,
    modes: &'a mut crate::pc::Modes,
    general: &'a crate::general::General,
    log: &'a mut ConsoleLog,
}

fn dispatch(
    action: Action,
    direct: Option<DirectBinding>,
    rf2: bool,
    uid: &str,
    session: Option<&Session>,
    context: DispatchContext<'_>,
) {
    let DispatchContext { action_tx, modes, general, log } = context;
    let result: Result<String, String> = match action {
        Action::Pc(crate::pc::PcAction::ToggleMode) => modes
            .toggle(uid)
            .map(|enabled| format!("Key mode: {}", if enabled { "F1-F12" } else { "Numbers" })),

        Action::Pc(pc) => match (session, pc.command(modes.get(uid))) {
            (Some(session), Some(command)) if session.connected => session
                .sender
                .try_send(command.to_owned())
                .map(|_| format!("HID queued: {command}"))
                .map_err(|e| e.to_string()),

            _ => Err("HID controller not available".into()),
        },

        Action::Direct => match direct {
            Some(binding) => {
                let description = format!("{} / {}", binding.entity, binding.service);
                action_tx
                    .try_send(HomeRequest::Direct(binding))
                    .map(|_| description)
                    .map_err(|e| e.to_string())
            }
            None => Err("Missing direct device assignment".into()),
        },
        _ => action_tx
            .try_send(HomeRequest::Group(action, rf2))
            .map(|_| format!("{action:?}"))
            .map_err(|e| e.to_string()),
    };

    match result {
        Ok(message) => {
            if action == Action::Pc(crate::pc::PcAction::ToggleMode) {
                general.play_action();
            }
            append(log, format!("[{uid}] ACTION > {message}"));
        }
        Err(e) => append(log, format!("[{uid}] ACTION ERROR > {e}")),
    }
}

fn run_script(
    entry: &crate::scripts::Entry,
    uid: &str,
    log: &mut ConsoleLog,
    reports: &mpsc::UnboundedSender<Command>,
) -> Result<(), String> {
    let sender = reports.clone();
    let key = uid.to_owned();
    let result = crate::scripts::execute(entry, move |message| {
        let _ = sender.send(Command::ScriptFinished(key, message));
    });
    let message = match &result {
        Ok(()) => "ACTION > Script started".to_owned(),
        Err(e) => format!("ACTION ERROR > {e}"),
    };
    append(log, format!("[{uid}] {message}"));
    result
}

fn script_model(rows: Vec<crate::scripts::Row>) -> ModelRc<crate::ScriptBindingRow> {
    ModelRc::new(VecModel::from(
        rows.into_iter()
            .map(|row| crate::ScriptBindingRow {
                input: row.input.into(),
                code: row.code.into(),
                note: row.note.into(),
                command: row.command.into(),
            })
            .collect::<Vec<_>>(),
    ))
}

#[derive(Default)]
struct Controllers {
    ports: BTreeMap<String, String>,
    ambiguous: std::collections::BTreeSet<String>,
}
impl Controllers {
    fn add(&mut self, uid: String, path: String) {
        if self.ambiguous.contains(&uid) { return; }
        if self.ports.get(&uid).is_some_and(|p| *p != path) {
            self.ports.remove(&uid);
            self.ambiguous.insert(uid);
        } else {
            self.ports.insert(uid, path);
        }
    }
}

fn read_disabled(path: &std::path::Path) -> std::io::Result<std::collections::BTreeSet<String>> {
    use std::io::{Error, ErrorKind};
    let data = match std::fs::read(path) {
        Ok(data) => data,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Default::default()),
        Err(e) => return Err(e),
    };
    let ids: Vec<String> = serde_json::from_slice(&data)
        .map_err(|e| Error::new(ErrorKind::InvalidData, e))?;
    if ids.iter().any(|uid| !actions::valid_uid(uid)) {
        return Err(Error::new(ErrorKind::InvalidData, "Invalid controller UID"));
    }
    Ok(ids.into_iter().map(|id| id.to_ascii_uppercase()).collect())
}

#[test]
fn missing_exclusions_are_distinct_from_invalid_settings() {
    let root = std::env::temp_dir().join(format!("misty-exclude-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let file = root.join("disabled-controllers.json");
    assert!(read_disabled(&file).unwrap().is_empty());
    for bad in ["[", "null", r#"["bad"]"#] {
        std::fs::write(&file, bad).unwrap();
        assert!(read_disabled(&file).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), bad);
    }
    std::fs::write(&file, r#"["abcdef0123456789abcdef01"]"#).unwrap();
    assert!(read_disabled(&file).unwrap().contains("ABCDEF0123456789ABCDEF01"));
    std::fs::remove_dir_all(root).unwrap();
}

fn discover() -> Result<(Vec<String>, Controllers), String> {
    let ports = tokio_serial::available_ports().map_err(|e| e.to_string())?;
    let mut names = BTreeMap::new();
    let mut devices = Controllers::default();

    for directory in ["/dev/serial/by-id", "/dev/serial/by-path"] {
        if let Ok(entries) = std::fs::read_dir(directory) {
            for entry in entries.flatten() {
                let path = entry.path();

                if let Ok(real) = path.canonicalize() {
                    names
                        .entry(real)
                        .or_insert_with(|| path.to_string_lossy().into_owned());
                }
            }
        }
    }

    for port in ports {
        if !port.port_name.starts_with("/dev/ttyS")
            && let Ok(real) = std::fs::canonicalize(&port.port_name) {
                names.entry(real).or_insert_with(|| port.port_name.clone());
            }

        if let SerialPortType::UsbPort(info) = port.port_type
            && info.vid == VID && info.pid == PID
                && let Some(uid) = info.serial_number
                    && actions::valid_uid(&uid) {
                        devices.add(uid,port.port_name);
                    }
    }

    if let Ok(entries) = std::fs::read_dir("/dev") {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();

            if (name.starts_with("ttyUSB") || name.starts_with("ttyACM"))
                && let Ok(real) = entry.path().canonicalize() {
                    names
                        .entry(real)
                        .or_insert_with(|| entry.path().to_string_lossy().into_owned());
                }
        }
    }

    let mut names: Vec<String> = names.into_values().collect();
    names.sort();
    names.dedup();

    Ok((names, devices))
}

async fn run_port(
    path: &str,
    key: &str,
    id: u64,
    baud: u32,
    controller: bool,
    mut commands: mpsc::Receiver<String>,
    events: &mpsc::Sender<(String, u64, Event)>,
) -> String {
    let mut port = match tokio_serial::new(path, baud).open_native_async() {
        Ok(port) => port,
        Err(e) => return format!("Connection failed: {e}"),
    };

    if controller {
        let _ = port.write_data_terminal_ready(true);
    }

    let mut uart_responses = transport::Replies::default();
    let (reader, mut writer) = io::split(port);
    let mut reader = FramedRead::new(reader, transport::Lines::default());

    if events.send((key.into(), id, Event::Opened)).await.is_err() {
        return "Manager stopped".into();
    }

    loop {
        let line = tokio::select! {
            incoming = reader.next() => {
                match incoming {
                    Some(Ok(line)) => {
                        if controller && alarm_link::response(key, id, &line) { continue; }
                        if controller
                            && matches!(line.as_str(), "OK UART TX" | "ERR UART TX")
                            && uart_responses.mirrored()
                        {
                            if line == "OK UART TX" {
                                continue;
                            }

                            format!("UART MIRROR ERROR > {line}")
                        } else {
                            format!("RX > {line}")
                        }
                    }
                    Some(Err(e)) => return format!("Read error: {e}"),
                    None => return "Disconnected".into(),
                }
            }

            outgoing = commands.recv() => {
                let Some(command) = outgoing else {
                    return "Disconnected".into();
                };

                let mirrored = controller
                    && command.starts_with(MIRROR_PREFIX);

                let packet = format!("{command}\n");

                match timeout(
                    Duration::from_secs(5),
                    writer.write_all(packet.as_bytes())
                ).await {
                    Ok(Ok(())) => {
                        if controller && command.starts_with("UART TX ")
                            && command.len() <= 128
                        {
                            uart_responses.record(mirrored);
                        }

                        if mirrored || (controller && command.starts_with("ALARM RPC ")) {
                            continue;
                        }

                        format!("TX > {command}")
                    }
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

#[derive(Clone, Debug, PartialEq, Eq)]
struct HomeRow {
    input: String,
    code: String,
    note: String,
    target_index: i32,
    action_index: i32,
}

fn home_row(
    bindings: &Bindings,
    uid: &str,
    input: &str,
    code: &str,
    note: &str,
    catalog: &Catalog,
) -> HomeRow {
    let action = bindings.get(uid, input);
    let (target_index, action_index) = if action == Action::Direct {
        bindings
            .direct(uid, input)
            .and_then(|binding| {
                let key = if catalog.server == binding.server
                    && catalog.targets.iter().any(|t| t.entity == binding.entity)
                {
                    binding.entity.clone()
                } else {
                    unavailable_key(&binding)
                };
                let index = catalog.targets.iter().position(|t| t.entity == key)?;
                let service = catalog.targets[index]
                    .actions
                    .iter()
                    .position(|a| a.service == binding.service);
                Some((
                    index as i32 + GROUP_LABELS.len() as i32,
                    service.map(|i| i as i32).unwrap_or(-1),
                ))
            })
            .unwrap_or((-1, -1))
    } else {
        (i32::from(bindings.group_rf2(uid, input)), action.index())
    };
    HomeRow {
        input: input.into(),
        code: code.into(),
        note: note.into(),
        target_index,
        action_index,
    }
}

fn unavailable_key(binding: &DirectBinding) -> String {
    // Synthetic UI-only key; it cannot be a valid HA entity ID.
    format!("{}\n{}", binding.server, binding.entity)
}

fn retain_unavailable(catalog: &mut Catalog, binding: DirectBinding) {
    if catalog.server == binding.server
        && catalog.targets.iter().any(|t| t.entity == binding.entity)
    {
        return;
    }
    let key = unavailable_key(&binding);
    if !catalog.targets.iter().any(|t| t.entity == key) {
        catalog.targets.push(Target {
            entity: key,
            label: format!("Unavailable: {} ({})", binding.entity, binding.server),
            actions: Vec::new(),
        });
    }
}

fn home_model(rows: Vec<HomeRow>) -> ModelRc<crate::HomeBindingRow> {
    ModelRc::new(VecModel::from(
        rows.into_iter()
            .map(|row| crate::HomeBindingRow {
                input: row.input.into(),
                code: row.code.into(),
                note: row.note.into(),
                target_index: row.target_index,
                action_index: row.action_index,
            })
            .collect::<Vec<_>>(),
    ))
}

pub struct SetupServices {
    pub ha: Arc<Manager>,
    pub ai: tokio::sync::watch::Receiver<String>,
    pub public_ip: tokio::sync::watch::Receiver<Arc<Vec<String>>>,
    pub scripts: crate::scripts::Scripts,
}

pub fn setup(
    window: &SettingsWindow,
    tray: &crate::BridgeTray,
    runtime: Handle,
    action_tx: mpsc::Sender<HomeRequest>,
    mut bindings: Bindings,
    general: crate::general::General,
    services: SetupServices,
) -> Result<(), Box<dyn std::error::Error>> {
    let SetupServices { ha, ai, public_ip, mut scripts } = services;
    let groups: Vec<(String, Vec<String>)> = crate::pc::GROUPS
        .iter()
        .map(|(name, items)| {
            (
                name.trim_start_matches("PC - ").to_owned(),
                items.iter().map(|(_, label)| (*label).to_owned()).collect(),
            )
        })
        .collect();

    window.set_category_options(model(groups.iter().map(|(name, _)| name.clone()).collect()));

    window.set_action_groups(ModelRc::new(VecModel::from(
        groups
            .into_iter()
            .map(|(_, labels)| crate::ActionGroup {
                labels: model(labels),
            })
            .collect::<Vec<_>>(),
    )));

    let port_file = crate::general::config_dir().join("serial-port");

    if let Ok(saved) = std::fs::read_to_string(&port_file) {
        window.set_serial_path(saved.trim().into());
    }

    let (tx, mut commands) = mpsc::unbounded_channel::<Command>();

    let mut named_scripts = crate::scripts::NamedScripts::load()?;

    let mut macro_store = crate::macros::Store::load()?;

    let mut ir_links = crate::ir_links::Links::load()?;

    let sender = tx.clone();
    window.on_ir_link_edit(move |uid, code, is_macro, id, increase, op| {
        let _ = sender.send(Command::IrLinkEdit(
            uid.to_string(),
            code.to_string(),
            is_macro,
            id.to_string(),
            increase,
            op,
        ));
    });

    let sender = tx.clone();
    window.on_rf_edit(move |uid, input, note, category, target, action, test| {
        let command = match category {
            0 | 1 => Command::SetHomeAction(
                uid.to_string(),
                input.to_string(),
                note.to_string(),
                target.to_string(),
                action.to_string(),
                test,
            ),
            _ => Command::RfLinkEdit(
                uid.to_string(),
                input.to_string(),
                note.to_string(),
                category,
                target.to_string(),
                test,
            ),
        };

        let _ = sender.send(command);
    });

    let sender = tx.clone();
    let picker_window = window.as_weak();

    window.on_macro_find_selection(move |key| {
        use slint::Model as _;

        if let Some(window) = picker_window.upgrade() {
            let groups = window.get_macro_catalog_groups();

            for ci in 0..groups.row_count() {
                let Some(group) = groups.row_data(ci) else {
                    continue;
                };

                for ti in 0..group.targets.row_count() {
                    let Some(target) = group.targets.row_data(ti) else {
                        continue;
                    };

                    for ai in 0..target.keys.row_count() {
                        if target.keys.row_data(ai)
                            .is_some_and(|k| k == key)
                        {
                            return crate::MacroSelection {
                                category_index: ci as i32 + 1,
                                target_index: ti as i32 + 1,
                                action_index: ai as i32 + 1,
                            };
                        }
                    }
                }
            }
        }

        crate::MacroSelection {
            category_index: 0,
            target_index: 0,
            action_index: 0,
        }
    });

    window.on_macro_command(move |id, op, step, index, value, key| {
        let _ = sender.send(Command::MacroEdit(
            id.to_string(),
            op,
            step,
            index,
            value.to_string(),
            key.to_string(),
        ));
    });

    let sender = tx.clone();
    window.on_named_script_submit(move |id, name, command, operation| {
        let _ = sender.send(Command::NamedScriptSubmit(
            id.to_string(),
            name.to_string(),
            command.to_string(),
            operation,
        ));
    });

    let tray_sender = tx.clone();
    crate::tray_actions::attach(window, tray, ha.clone(), general.clone(), move |action| {
        let _ = tray_sender.send(Command::Tray(action));
    })?;

    // Both control groups have explicit target indices, before HA entities.
    window.set_home_targets(model(
        GROUP_LABELS.iter().map(|s| (*s).to_owned()).collect(),
    ));
    window.set_home_target_groups(ModelRc::new(VecModel::from(
        GROUP_LABELS
            .iter()
            .map(|_| crate::ActionGroup {
                labels: model(GROUP_ACTIONS.iter().map(|s| (*s).to_owned()).collect()),
            })
            .collect::<Vec<_>>(),
    )));
    let sender = tx.clone();
    window.on_set_home_action(move |uid, input, note, target, action| {
        let _ = sender.send(Command::SetHomeAction(
            uid.to_string(),
            input.to_string(),
            note.to_string(),
            target.to_string(),
            action.to_string(),
            false,
        ));
    });

    let sender = tx.clone();
    window.on_test_home_action(move |uid, input, note, target, action| {
        let _ = sender.send(Command::SetHomeAction(
            uid.to_string(),
            input.to_string(),
            note.to_string(),
            target.to_string(),
            action.to_string(),
            true,
        ));
    });
    let sender = tx.clone();
    window.on_test_ir_action(move |uid, code, action, note, computer| {
        let _ = sender.send(Command::SetIrAction(
            uid.to_string(),
            code.to_string(),
            action.to_string(),
            note.to_string(),
            computer,
            true,
        ));
    });
    let sender = tx.clone();
    window.on_set_script(move |uid, input, note, command, test| {
        let _ = sender.send(Command::SetScript(
            uid.to_string(),
            input.to_string(),
            note.to_string(),
            command.to_string(),
            test,
        ));
    });

    let sender = tx.clone();
    window.on_clear_log(move || {
        let _ = sender.send(Command::ClearLog);
    });

    let initial_connect = general.connect_enabled();
    window.set_connect_enabled(initial_connect);

    let sender = tx.clone();
    let preferences = general.clone();
    let connect_window = window.as_weak();

    window.on_set_connect_enabled(
        move |enabled| match preferences.set_connect_enabled(enabled) {
            Ok(()) => {
                let _ = sender.send(if enabled {
                    Command::Auto
                } else {
                    Command::Disconnect
                });
            }
            Err(e) => {
                if let Some(w) = connect_window.upgrade() {
                    w.set_connect_enabled(preferences.connect_enabled());
                    w.set_command_error(format!("Save failed: {e}").into());
                }
            }
        },
    );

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
    window.on_ir_capture_control({
        let sender = tx.clone();
        move |enabled| {
            let _ = sender.send(Command::IrCapture(enabled));
        }
    });

    window.on_set_ir_action(move |uid, code, action, note, computer| {
        let _ = sender.send(Command::SetIrAction(
            uid.to_string(),
            code.to_string(),
            action.to_string(),
            note.to_string(),
            computer,
            false,
        ));
    });

    let sender = tx.clone();
    window.on_monitor_connect(move |path, baud| {
        if let Ok(baud) = baud.parse::<u32>() {
            let _ = sender.send(Command::MonitorConnect(path.to_string(), baud));
        }
    });

    let sender = tx.clone();
    window.on_monitor_disconnect(move || {
        let _ = sender.send(Command::MonitorDisconnect);
    });

    let sender = tx.clone();
    window.on_monitor_send(move |command| {
        let _ = sender.send(Command::MonitorSend(command.to_string()));
    });

    let mirror_file = crate::general::config_dir().join("uart-log-mirror");

    let mut mirror_enabled =
        std::fs::read_to_string(&mirror_file).is_ok_and(|value| value.trim() == "true");

    window.set_uart_log_mirror(mirror_enabled);
    crate::barograph::setup(&window);

    let mut console_verbose = false;
    let sender = tx.clone();
    window.on_set_console_verbose(move |enabled| {
        let _ = sender.send(Command::SetConsoleVerbose(enabled));
    });

    let sender = tx.clone();
    window.on_set_uart_log_mirror(move |enabled| {
        let _ = sender.send(Command::SetUartLogMirror(enabled));
    });

    let sender = tx.clone();
    window.on_firmware_update(move |uid, key| {
        let _ = sender.send(Command::FirmwareUpdate(uid.to_string(), key.to_string()));
    });

    let sender = tx.clone();
    window.on_set_controller_enabled(move |uid, enabled| {
        let _ = sender.send(Command::SetControllerEnabled(uid.to_string(), enabled));
    });

    let record_sender = tx.clone();
    window.on_ir_record(move |uid, enabled| {
        let _ = record_sender.send(Command::IrRecord(uid.to_string(), enabled));
    });

    let repeat_sender = tx.clone();
    let repeat_weak = window.as_weak();
    window.on_ir_transmit(move |code| {
        if let Some(w) = repeat_weak.upgrade() {
            let _ = repeat_sender.send(Command::IrRepeat(
                w.get_action_uid().to_string(), code.to_string()
            ));
        }
    });

    let eeprom_weak = window.as_weak();
    window.on_eeprom_transfer(move |uid, upload| {
        let Some(w) = eeprom_weak.upgrade() else { return; };
        if w.get_eeprom_busy() { return; }
        let uid = uid.to_string();
        let Some(selected) = alarm_link::selection(&uid) else {
            w.set_eeprom_status("EEPROM not detected".into());
            return;
        };
        let size = selected.size;
        let dialog = rfd::FileDialog::new().add_filter("EEPROM binary", &["bin"]);
        let path = if upload { dialog.pick_file() } else {
            dialog.set_file_name(format!("Misty-Bridge-{uid}-EEPROM.bin")).save_file()
        };
        let Some(path) = path else { return; };
        if upload && rfd::MessageDialog::new().set_title("Restore EEPROM")
            .set_description(format!("Replace all {size} bytes on {uid}, including alarms, calibration and barograph history? A backup will be saved first."))
            .set_buttons(rfd::MessageButtons::OkCancel).show() != rfd::MessageDialogResult::Ok { return; }
        w.set_eeprom_status_generation(w.get_eeprom_status_generation().wrapping_add(1));
        w.set_eeprom_busy(true);
        w.set_eeprom_status("Preparing EEPROM transfer...".into());
        let weak = w.as_weak();
        std::thread::spawn(move || {
            let result = alarm_link::eeprom_transfer(&uid,selected,&path,upload,|message| {
                let _ = weak.upgrade_in_event_loop(move |w| w.set_eeprom_status(message.into()));
            });
            let _ = weak.upgrade_in_event_loop(move |w| {
                w.set_eeprom_busy(false);
                match result {
                    Ok(message) => {
                        let message: slint::SharedString = message.into();
                        w.set_eeprom_status(message.clone());
                        let generation = w.get_eeprom_status_generation();
                        let weak = w.as_weak();
                        slint::Timer::single_shot(Duration::from_secs(5), move || {
                            if let Some(w) = weak.upgrade() {
                                if !w.get_eeprom_busy()
                                    && w.get_eeprom_status_generation() == generation
                                    && w.get_eeprom_status() == message
                                {
                                    w.set_eeprom_status("".into());
                                }
                            }
                        });
                    }
                    Err(e) => w.set_eeprom_status(format!("Error: {e}").into()),
                }
            });
        });
    });

    let eeprom_weak = window.as_weak();
    window.on_eeprom_format(move |uid| {
        let Some(w) = eeprom_weak.upgrade() else { return; };
        if w.get_eeprom_busy() { return; }
        let uid = uid.to_string();
        let Some(selected) = alarm_link::selection(&uid) else {
            w.set_eeprom_status("EEPROM not detected".into());
            return;
        };
        let size = selected.size;
        if rfd::MessageDialog::new()
            .set_title("Format EEPROM")
            .set_level(rfd::MessageLevel::Warning)
            .set_description(format!("EEPROM will be reset. All {size} bytes of stored data on {uid}, including alarms, calibration and barograph history, will be erased. A backup will be saved first."))
            .set_buttons(rfd::MessageButtons::OkCancel).show() != rfd::MessageDialogResult::Ok { return; }
        w.set_eeprom_status_generation(w.get_eeprom_status_generation().wrapping_add(1));
        w.set_eeprom_busy(true);
        w.set_eeprom_status("Preparing EEPROM format...".into());
        let weak = w.as_weak();
        std::thread::spawn(move || {
            let result = alarm_link::eeprom_format(&uid, selected, |message| {
                let _ = weak.upgrade_in_event_loop(move |w| w.set_eeprom_status(message.into()));
            });
            let _ = weak.upgrade_in_event_loop(move |w| {
                w.set_eeprom_busy(false);
                match result {
                    Ok(message) => {
                        let message: slint::SharedString = message.into();
                        w.set_eeprom_status(message.clone());
                        let generation = w.get_eeprom_status_generation();
                        let weak = w.as_weak();
                        slint::Timer::single_shot(Duration::from_secs(5), move || {
                            if let Some(w) = weak.upgrade() {
                                if !w.get_eeprom_busy()
                                    && w.get_eeprom_status_generation() == generation
                                    && w.get_eeprom_status() == message
                                {
                                    w.set_eeprom_status("".into());
                                }
                            }
                        });
                    }
                    Err(e) => w.set_eeprom_status(format!("Error: {e}").into()),
                }
            });
        });
    });

    let script_reports = tx.clone();
    window.on_send_command(move |uid, command| {
        let _ = tx.send(Command::Send(uid.to_string(), command.to_string()));
    });

    let weak = window.as_weak();

    runtime.spawn(async move {
        let mut mode = if initial_connect {
            Mode::Auto
        } else {
            Mode::Paused
        };
        let mut key_modes = crate::pc::Modes::load(
            port_file.with_file_name("key-modes.json")
        );
        let mut previous_scripts = None::<(String, Vec<crate::scripts::Row>, Vec<crate::scripts::Row>)>;
        let mut previous_named_scripts = None;
        let mut previous_macro_view = None;
        let mut previous_rf_view = None;
        let mut previous_rf_computer = None;
        let mut previous_ir_links = None;
        let mut ir_link_status = String::new();

        let mut previous_macro_sources = None;
        let mut macro_status = String::new();

        let mut previous_tray_sources = None;
        let mut previous_tray_catalog = None::<Catalog>;
        let mut previous_home = None::<(String, Catalog, Vec<HomeRow>, Vec<HomeRow>)>;
        let mut previous_ir_rows =
            None::<(String, Vec<(String, String, Action)>)>;

        let mut last_rf = BTreeMap::<String, String>::new();
        let mut ir_seen = BTreeMap::<String, (String, Instant)>::new();
        let mut ir_capture_enabled = true;
        let mut ir_verify = BTreeMap::<String, (String, u8)>::new();
        struct IrRepeatState {
            uid: String,
            id: u64,
            code: String,
            next: Instant,
            pending: Option<Instant>,
            running: bool,
        }
        let mut ir_repeat: Option<IrRepeatState> = None;
        let mut ir_repeat_tick = interval(Duration::from_millis(10));
        ir_repeat_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        let mut ir_record: Option<(String, Instant, Option<(String, u8)>)> = None;
        let mut ir_record_cooldown: Option<(String, Instant)> = None;

        let mut action_status = "".to_owned();
        let mut sessions = BTreeMap::<String, Session>::new();
        let mut errors = BTreeMap::<String, String>::new();
        let mut log = ConsoleLog::default();

        let mut ports = Vec::<String>::new();
        let mut previous_ports = Vec::<String>::new();

        let mut previous_firmware_rows = None;
        let mut previous_eeprom_rows = None;

        let disabled_file = port_file.with_file_name("disabled-controllers.json");

        let (mut disabled, mut disabled_error) = match read_disabled(&disabled_file) {
            Ok(ids) => (ids, None),
            Err(e) => (Default::default(), Some(e)),
        };

        let mut detected = Controllers::default();
        let mut scan_valid = false;

        let mut firmware_cache =
            BTreeMap::<String, (String, String, String, i32, i32)>::new();
        let mut previous_dfu = Vec::new();
        let mut update = None::<crate::firmware_update::Job>;
        let mut update_status = String::new();

        let required = semver::Version::parse(
            crate::firmware_check::REQUIRED
        ).unwrap();
        let mut previous_devices = Vec::<String>::new();
        let mut previous_index = -2;

        let mut preferred = None::<String>;
        let mut scan_error = None::<String>;
        let mut next_id = 0u64;

        let (event_tx, mut events) = mpsc::channel::<(String, u64, Event)>(128);

        let mut monitor = None::<(
            String, u64, mpsc::Sender<String>, JoinHandle<()>
        )>;

        let mut monitor_id = 0u64;
        let mut monitor_connected = false;
        let mut monitor_status = "Disconnected".to_owned();

        let (monitor_events_tx, mut monitor_events) =
            mpsc::channel::<(String, u64, Event)>(128);

        let mut ticker = interval(Duration::from_secs(2));
        let mut telemetry = crate::telemetry::Collector::default();
        let mut public_sent = BTreeMap::<
            String, (mpsc::Sender<String>, Arc<Vec<String>>)
        >::new();

        type SentStatus = BTreeMap<
            String, (mpsc::Sender<String>, String, Instant)
        >;

        let mut ha_sent = SentStatus::new();
        let mut ai_sent = SentStatus::new();
        let mut local_sent = SentStatus::new();

        let mut local_cache = None::<String>;
        let mut local_checked = None::<Instant>;

        let mut telemetry_tick = interval(Duration::from_secs(5));
        telemetry_tick.set_missed_tick_behavior(
            tokio::time::MissedTickBehavior::Skip
        );


        loop {
            tokio::select! {
                _ = ir_repeat_tick.tick(), if ir_repeat.is_some() => {
                    let mut end = false;
                    let mut message = None;
                    if let Some(r) = ir_repeat.as_mut() {
                        let now = Instant::now();
                        let session = sessions.get(&r.uid)
                            .filter(|s| s.connected && s.id == r.id);
                        if session.is_none() {
                            end = true;
                            message = Some("Controller disconnected");
                        } else if update.as_ref().is_some_and(|job| job.uid == r.uid) {
                            end = true;
                            message = Some("Firmware update");
                        } else if r.pending.is_some_and(|deadline| now >= deadline) {
                            end = true;
                            if r.running { message = Some("IR response timeout"); }
                        } else if r.pending.is_none() {
                            if !r.running {
                                end = true;
                            } else if now >= r.next
                                && let Some(session) = session
                                && session.sender.try_send(
                                    format!("IR SEND BURST {}", r.code)
                                ).is_ok() {
                                    r.pending = Some(now + Duration::from_secs(3));
                                }
                        }
                    }
                    if end {
                        ir_repeat = None;
                        let _ = weak.upgrade_in_event_loop(move |w| {
                            w.set_ir_transmitting_code("".into());
                            if let Some(message) = message {
                                w.set_ir_tx_status(message.into());
                            }
                        });
                    }
                }

                _ = telemetry_tick.tick() => {
                    let supported = |session: &Session| {
                        session.connected
                            && session.firmware.installed.as_ref()
                                .is_some_and(|v| v >= &semver::Version::new(0, 0, 3))
                    };

                    for sent in [&mut ha_sent, &mut ai_sent, &mut local_sent] {
                        sent.retain(|uid, (sender, _, _)| {
                            sessions.get(uid).is_some_and(|session|
                                supported(session)
                                    && session.sender.same_channel(sender)
                            )
                        });
                    }

                    let send_status = |
                        sent: &mut SentStatus,
                        uid: &String,
                        session: &Session,
                        command: &String,
                        period: Option<u64>,
                    | {
                        let due = sent.get(uid).is_none_or(|(_, old, time)| {
                            old != command || period.is_some_and(|secs|
                                time.elapsed() >= Duration::from_secs(secs)
                            )
                        });

                        if due && session.sender.try_send(command.clone()).is_ok() {
                            sent.insert(uid.clone(), (
                                session.sender.clone(),
                                command.clone(),
                                Instant::now(),
                            ));
                        }
                    };

                    let ha_command = ha.display_command();
                    let ai_command = ai.borrow().clone();

                    let new_session = sessions.iter().any(|(uid, session)|
                        supported(session) && !local_sent.contains_key(uid)
                    );

                    if sessions.values().any(supported)
                        && (new_session || local_checked.is_none_or(|time|
                            time.elapsed() >= Duration::from_secs(30)
                        ))
                        && let Ok(command) = tokio::task::spawn_blocking(
                            crate::public_ip::local_command
                        ).await {
                            local_cache = Some(command);
                            local_checked = Some(Instant::now());
                        }

                    for (uid, session) in &sessions {
                        if !supported(session) {
                            continue;
                        }

                        send_status(&mut ha_sent, uid, session, &ha_command, Some(10));
                        send_status(&mut ai_sent, uid, session, &ai_command, Some(20));

                        if let Some(command) = &local_cache {
                            send_status(&mut local_sent, uid, session, command, None);
                        }
                    }

                    let frames = public_ip.borrow().clone();

                    public_sent.retain(|uid, (sender, _)| {
                        sessions.get(uid).is_some_and(|s|
                            s.connected && s.sender.same_channel(sender)
                        )
                    });

                    for (uid, session) in &sessions {
                        if !supported(session) {
                            continue;
                        }

                        let sent = public_sent.get(uid)
                            .is_some_and(|(_, old)| Arc::ptr_eq(old, &frames));

                        if !sent
                            && let Ok(permits) =
                                session.sender.try_reserve_many(frames.len())
                            {
                                for (permit, frame) in permits.zip(frames.iter()) {
                                    permit.send(frame.clone());
                                }

                                public_sent.insert(
                                    uid.clone(),
                                    (session.sender.clone(), frames.clone())
                                );
                            }
                    }

                    if sessions.values().any(supported) {
                        if let Some(command) = telemetry.sample() {
                            for session in sessions.values().filter(|s| supported(s)) {
                                let _ = session.sender.try_send(command.clone());
                            }
                        }
                    } else {
                        telemetry = crate::telemetry::Collector::default();
                    }
                }

                _ = ticker.tick() => {
                    if ir_record.as_ref().is_some_and(|(uid, until, _)| {
                        Instant::now() >= *until
                            || !sessions.get(uid).is_some_and(|s| s.connected)
                    }) {
                        ir_record = None;

                        let _ = weak.upgrade_in_event_loop(move |w| {
                            w.set_ir_recording(false);
                            w.set_ir_tx_status("".into());
                        });
                    }


                    let dfu = crate::firmware_update::scan();

                    for device in &dfu {
                        if !previous_dfu.contains(device) {
                            append(&mut log, format!(
                                "[{}] Compatible DFU detected at {} | Firmware: {} bytes",
                                device.uid,
                                device.port,
                                crate::firmware_update::IMAGE.len()
                            ));
                        }
                    }

                    previous_dfu = dfu;

                    let discovered = match discover() {
                        Ok((names, devices)) => {
                            ports = names;
                            detected = devices;
                            scan_valid = true;
                            scan_error = detected.ambiguous.first().map(|id| format!("Duplicate controller UID {id}"));
                            Some(detected.ports.clone())
                        }
                        Err(e) => {
                            scan_valid = false;
                            scan_error = Some(e);
                            None
                        }
                    };

                    if disabled_error.is_some() {
                        match read_disabled(&disabled_file) {
                            Ok(ids) => {
                                disabled = ids;
                                disabled_error = None;
                            }
                            Err(e) => disabled_error = Some(e),
                        }
                    }
                    let desired = match &mode {
                        Mode::Auto => discovered.map(|mut devices| {
                            devices.retain(|uid, _| disabled_error.is_none() && !disabled.contains(&uid.to_ascii_uppercase()));
                            devices
                        }),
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

                            let (sender, receiver) = mpsc::channel(64);
                            let worker_path = path.clone();
                            let worker_key = key.clone();
                            let event_tx = event_tx.clone();

                            let task = tokio::spawn(async move {
                                let result = run_port(
                                    &worker_path,
                                    &worker_key,
                                    id,
                                    BAUD,
                                    true,
                                    receiver,
                                    &event_tx,
                                ).await;

                                let _ = event_tx.send((
                                    worker_key,
                                    id,
                                    Event::Closed(result),
                                )).await;
                            });

                            sessions.insert(key.clone(), Session {
                                alarm_uid: key,
        calibration_status: "Not reported",
        calibration_poll: None,
        display_profile: None,
        rtc_status: None,
        rtc_poll: None,
        display_poll: None,
    memory_report: None,
    memory_requested: None,
    rtc_sync_sent: false,
                                bme_poll: None,
                                bme_data: None,
                                bme_error: false,
                                bme_received: None,
                                firmware: crate::firmware_check::Check::new(),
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

                        Command::Tray(action) => {
                            general.stop_alarm_audio();
                            alarm_link::stop_all();
                            use crate::tray_actions::TrayAction;
                            match action {

                                TrayAction::Binding { uid, input, computer } => {
                                    let action = if computer {
                                        bindings.get_pc(&uid, &input)
                                    } else {
                                        bindings.get(&uid, &input)
                                    };

                                    if action == Action::Disabled
                                        || matches!(action, Action::Pc(_)) != computer
                                    {
                                        append(&mut log, format!(
                                            "[{uid}] TRAY ERROR > Action unavailable"
                                        ));
                                    } else if computer && !sessions.get(&uid)
                                        .is_some_and(|session| session.connected)
                                    {
                                        append(&mut log, format!(
                                            "[{uid}] TRAY ERROR > Controller not connected"
                                        ));
                                    } else {
                                        dispatch(
                                            action,
                                            bindings.direct(&uid, &input),
                                            bindings.group_rf2(&uid, &input),
                                            &uid,
                                            sessions.get(&uid),
                                            DispatchContext { action_tx: &action_tx, modes: &mut key_modes, general: &general, log: &mut log },
                                        );
                                    }
                                }

                                TrayAction::Direct(binding) => {
                                    dispatch(Action::Direct, Some(binding), false,
                                        "TRAY", None, DispatchContext { action_tx: &action_tx, modes: &mut key_modes, general: &general, log: &mut log });
                                }
                                TrayAction::Group { action, rf2 } => {
                                    dispatch(action, None, rf2,
                                        "MACRO", None, DispatchContext { action_tx: &action_tx, modes: &mut key_modes, general: &general, log: &mut log });
                                }
                                TrayAction::Computer { .. } => {}
                                TrayAction::NamedScript { id } => {
                                    if let Some(entry) = named_scripts.get(&id) {
                                        let _ = run_script(
                                            entry, &format!("Script / {}", entry.note),
                                            &mut log, &script_reports
                                        );
                                    } else {
                                        append(&mut log,
                                            "[TRAY] Script not found".into()
                                        );
                                    }
                                }

                                TrayAction::Script { uid, input } => {
                                    if let Some(entry) = scripts.get(&uid, &input) {
                                        let _ = run_script(entry, &uid, &mut log, &script_reports);
                                    } else {
                                        append(&mut log, format!("[{uid}] TRAY ERROR > Script not found"));
                                    }
                                }
                            }
                            None
                        }

                        Command::MonitorConnect(path, baud) => {
                            if monitor.is_none() {
                                use std::os::unix::fs::FileTypeExt;

                                let resolved = std::fs::canonicalize(&path).ok();

                                let allowed = resolved.as_ref().is_some_and(|device| {
                                    device.starts_with("/dev")
                                        && std::fs::metadata(device)
                                            .is_ok_and(|m| m.file_type().is_char_device())
                                        && tokio_serial::available_ports()
                                            .is_ok_and(|ports| !ports.iter().any(|port| {
                                                std::fs::canonicalize(&port.port_name)
                                                    .ok().as_ref() == Some(device)
                                                    && matches!(
                                                        &port.port_type,
                                                        SerialPortType::UsbPort(info)
                                                            if info.vid == VID && info.pid == PID
                                                    )
                                            }))
                                        && !sessions.values().any(|s| {
                                            std::fs::canonicalize(&s.path)
                                                .ok().as_ref() == Some(device)
                                        })
                                });

                                if !allowed || baud == 0 {
                                    monitor_status =
                                        "Port unavailable or reserved".into();
                                } else {
                                    monitor_id = monitor_id.wrapping_add(1);

                                    let id = monitor_id;
                                    let worker_path = path.clone();
                                    let event_tx = monitor_events_tx.clone();
                                    let (sender, receiver) = mpsc::channel(64);

                                    monitor_status = "Connecting...".into();

                                    let task = tokio::spawn(async move {
                                        let result = run_port(
                                            &worker_path, &worker_path,
                                            id, baud, false, receiver, &event_tx
                                        ).await;

                                        let _ = event_tx.send((
                                            worker_path, id, Event::Closed(result)
                                        )).await;
                                    });

                                    monitor = Some((path, id, sender, task));
                                }
                            }
                            None
                        }

                        Command::MonitorDisconnect => {
                            if let Some((path, _, _, task)) = monitor.take() {
                                task.abort();
                                append(&mut log, format!(
                                    "[Serial {path}] Disconnected"
                                ));
                            }

                            monitor_connected = false;
                            monitor_status = "Disconnected".into();
                            None
                        }

                        Command::MonitorSend(command) => {
                            let result = match &monitor {
                                Some((_, _, sender, _)) if monitor_connected =>
                                    sender.try_send(command.clone())
                                        .map_err(|e| e.to_string()),
                                _ => Err("Serial port not connected".into()),
                            };

                            if let Err(ref error) = result {
                                append(&mut log, format!("TX ERROR > {error}"));
                            }

                            let _ = weak.upgrade_in_event_loop(move |window| {
                                match result {
                                    Ok(()) => {
                                        window.set_command_text("".into());
                                        window.set_command_error("".into());
                                    }
                                    Err(e) => window.set_command_error(e.into()),
                                }
                            });

                            None
                        }

                        Command::SetConsoleVerbose(enabled) => {
                            console_verbose = enabled;
                            None
                        }
                        Command::SetUartLogMirror(enabled) => {
                            mirror_enabled = enabled;
                            log.pending.clear();

                            if let Err(e) = crate::general::atomic_write(
                                &mirror_file, enabled.to_string().as_bytes(), 0o600
                            ) {
                                append(&mut log, format!(
                                    "UART MIRROR ERROR > Settings: {e}"
                                ));
                            }

                            None
                        }

                        Command::ClearLog => {
                            log.clear();
                            None
                        }

                        Command::SetControllerEnabled(uid, enabled) => {
                            if disabled_error.is_none() && actions::valid_uid(&uid)
                                && update.as_ref().is_none_or(|job| job.uid != uid)
                            {
                                let mut next = disabled.clone();

                                if enabled {
                                    if mode != Mode::Auto {
                                        next.extend(detected.ports.keys().map(|uid| uid.to_ascii_uppercase()));
                                    }
                                    next.remove(&uid.to_ascii_uppercase());
                                } else {
                                    next.insert(uid.to_ascii_uppercase());
                                }

                                let saved = serde_json::to_vec_pretty(&next)
                                    .map_err(|e| e.to_string())
                                    .and_then(|data| {
                                        crate::general::atomic_write(&disabled_file, &data, 0o600)
                                            .map_err(|e| e.to_string())
                                    });

                                match saved {
                                    Ok(()) => {
                                        disabled = next;

                                        if !enabled {
                                            sessions.remove(&uid);
                                        } else if mode != Mode::Auto
                                            && general.set_connect_enabled(true).is_ok() {
                                                mode = Mode::Auto;
                                            }

                                        ticker.reset_immediately();
                                    }
                                    Err(e) => {
                                        append(&mut log, format!(
                                            "Controller settings error: {e}"
                                        ));
                                    }
                                }
                            }
                            None
                        }

                        Command::Auto => Some(Mode::Auto),

                        Command::Manual(path) => {
                            let path = path.trim().to_owned();

                            if path.is_empty() {
                                None
                            } else {
                                if let Err(e) = crate::general::atomic_write(&port_file, path.as_bytes(), 0o600) {
                                    append(&mut log, format!("Port settings error: {e}"));
                                }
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

                        Command::IrCapture(enabled) => {
                            ir_capture_enabled = enabled;
                            ir_verify.clear();
                            action_status.clear();
                            None
                        }

                        Command::SetIrAction(uid, code, label, note, computer, test) => {
                            let result = (|| -> Result<(), String> {
                                if !sessions.get(&uid).is_some_and(|s| s.connected) { return Err("Controller not connected".into()); }
                                let input = actions::ir_key(&code).ok_or("Invalid IR code")?;
                                let action = Action::from_label(&label).ok_or("Invalid action")?;
                                let note = if note.trim().is_empty() {
                                    label.clone()
                                } else {
                                    note
                                };

                                if action != Action::Disabled && matches!(action, Action::Pc(_)) != computer { return Err("Invalid action for this tab".into()); }
                                let existing = if computer { bindings.get_pc(&uid, &input) } else { bindings.get(&uid, &input) };
                                if action != Action::Disabled && existing == Action::Disabled && !ir_verify.get(&uid).is_some_and(|(code, count)| *count == 3 && actions::ir_key(code).as_deref() == Some(input.as_str())) {
                                    return Err("Confirm this IR code three times".into());
                                }
                                if test && action != Action::Disabled { dispatch(action, None, false, &uid, sessions.get(&uid), DispatchContext { action_tx: &action_tx, modes: &mut key_modes, general: &general, log: &mut log }); }
                                if test { return Ok(()); }
                                if computer { bindings.set_pc_ir(&uid, &input, action, &note) } else { bindings.set_ir(&uid, &input, action, &note) }.map_err(|e| e.to_string())?;
                                Ok(())
                            })();
                            action_status = result.err().unwrap_or_default();
                            None
                        }

                        Command::SetHomeAction(uid, input, note, target, label, test) => {
                            let result = (|| -> Result<(), String> {
                                if !actions::valid_uid(&uid) || !sessions.get(&uid).is_some_and(|s| s.connected) {
                                    return Err("Controller not connected".into());
                                }
                                let is_ir = input.strip_prefix("IR1 NEC ").and_then(actions::ir_key).as_deref() == Some(input.as_str());
                                if !is_ir && !actions::INPUTS.contains(&input.as_str()) {
                                    return Err("Invalid input".into());
                                }

                                let note = if is_ir && note.trim().is_empty() {
                                    format!("{target} / {label}")
                                } else {
                                    note
                                };
                                let existing = bindings.get(&uid, &input);
                                if is_ir && existing == Action::Disabled {
                                    let confirmed = ir_verify.get(&uid).is_some_and(|(code, count)| {
                                        *count == 3 && actions::ir_key(code).as_deref() == Some(input.as_str())
                                    });
                                    if !confirmed { return Err("Confirm this IR code three times".into()); }
                                }
                                if test && is_ir {
                                    let request = if let Some(group) = GROUP_LABELS.iter()
                                        .position(|value| *value == target.as_str())
                                    {
                                        let action = Action::from_label(&label)
                                            .filter(|a| !matches!(
                                                a, Action::Pc(_) | Action::Direct | Action::Disabled
                                            ))
                                            .ok_or("Invalid group action")?;

                                        HomeRequest::Group(action, group == 1)
                                    } else {
                                        HomeRequest::Direct(
                                            ha.resolve_direct(&target, &label)?
                                        )
                                    };

                                    return action_tx.try_send(request)
                                        .map_err(|e| e.to_string());
                                }

                                if target == "Unassigned" && label == "Disabled" {
                                    let rf2 = bindings.group_rf2(&uid, &input);
                                    bindings.set_group(
                                        &uid, &input, Action::Disabled, &note, rf2
                                    ).map_err(|e| e.to_string())
                                } else if let Some(group) = GROUP_LABELS.iter().position(|label| *label == target.as_str()) {
                                    let action = Action::from_label(&label)
                                        .filter(|a| !matches!(a, Action::Pc(_) | Action::Direct))
                                        .ok_or_else(|| "Invalid group action".to_owned())?;
                                    bindings.set_group(&uid, &input, action, &note, group == 1)
                                        .map_err(|e| e.to_string())
                                } else {
                                    let binding = ha.resolve_direct(&target, &label)?;
                                    bindings.set_direct(&uid, &input, binding, &note).map_err(|e| e.to_string())
                                }
                            })();
                            if test && result.is_ok() && !input.starts_with("IR1 NEC ") {
                                let action = bindings.get(&uid, &input);
                                if action != Action::Disabled { dispatch(action, bindings.direct(&uid, &input), bindings.group_rf2(&uid, &input), &uid, sessions.get(&uid), DispatchContext { action_tx: &action_tx, modes: &mut key_modes, general: &general, log: &mut log }); }
                            }
                            action_status = result.err().unwrap_or_default();
                            None
                        }

                        Command::NamedScriptSubmit(id, name, command, operation) => {
                            let result = (|| -> Result<(), String> {
                                match operation {
                                    0 => named_scripts.put(
                                        &id,
                                        crate::scripts::NamedScripts::entry(
                                            &name, &command
                                        )?
                                    ),
                                    1 => {
                                        let entry = crate::scripts::NamedScripts::entry(
                                            &name, &command
                                        )?;
                                        run_script(
                                            &entry, &format!("Script / {}", entry.note),
                                            &mut log, &script_reports
                                        )
                                    }
                                    2 => named_scripts.remove(&id),
                                    _ => Err("Invalid script operation".into()),
                                }
                            })();

                            if result.is_ok() && operation == 0 && id.is_empty() {
                                let _ = weak.upgrade_in_event_loop(move |window| {
                                    if window.get_new_script_name().as_str() == name.as_str()
                                        && window.get_new_script_command().as_str() == command.as_str()
                                    {
                                        window.set_new_script_name("".into());
                                        window.set_new_script_command("".into());
                                    }
                                });
                            }

                            action_status = result.err().unwrap_or_default();
                            None
                        }

                        Command::MacroEdit(id, op, step, index, value, key) => {
                            let sources = crate::macros::sources_with_catalog(
                &bindings, &named_scripts, &ha.catalog()
            );

                            match macro_store.edit_row(&id, crate::macros::MacroEdit {
                                op, step, index, value: &value, key: &key,
                            }, &sources) {
                                Ok(actions) => {
                                    macro_status.clear();

                                    if op == 0 {
                                        let _ = weak.upgrade_in_event_loop(
                                            move |window| {
                                                if window.get_macro_name().as_str()
                                                    == value.as_str()
                                                {
                                                    window.set_macro_name("".into());
                                                    window.set_macro_create_reset(
                                                        window.get_macro_create_reset()
                                                            .wrapping_add(1)
                                                    );

                                                }
                                            }
                                        );
                                    }

                                    if !actions.is_empty() {
                                        append(&mut log, format!(
                                            "[Macro] Queued {} actions",
                                            actions.len()
                                        ));
                                    }

                                    for action in actions {
                                        let _ = script_reports.send(
                                            Command::Tray(action)
                                        );
                                    }
                                }
                                Err(e) => macro_status = e,
                            }

                            None
                        }

                        Command::RfLinkEdit(uid, input, note, category, id, test) => {
                            let result = (|| -> Result<(), String> {
                                if !sessions.get(&uid)
                                    .is_some_and(|s| s.connected)
                                    || !actions::INPUTS.contains(&input.as_str())
                                {
                                    return Err("Invalid RF input or controller".into());
                                }

                                let target = match category {
                                    2 => {
                                        named_scripts.get(&id)
                                            .ok_or("Script not found")?;
                                        crate::ir_links::Target::Script(id)
                                    }
                                    3 => {
                                        let (id, increase) =
                                            match id.strip_suffix(":decrease") {
                                                Some(raw) => (raw.to_owned(), false),
                                                None => (id, true),
                                            };
                                        if !macro_store.choices().iter()
                                            .any(|(key, _)| key == &id)
                                        {
                                            return Err("Macro not found".into());
                                        }

                                        crate::ir_links::Target::Macro {
                                            id, increase,
                                        }
                                    }
                                    4 => {
                                        if !bindings.tray_sources().1.iter()
                                            .any(|(_, key)| key == &id)
                                        {
                                            return Err("Computer action not found".into());
                                        }

                                        crate::ir_links::Target::Computer(id)
                                    }
                                    _ => return Err("Invalid category".into()),
                                };

                                if test {
                                    for action in target.resolve(
                                        &bindings, &named_scripts, &mut macro_store
                                    )? {
                                        let _ = script_reports.send(
                                            Command::Tray(action)
                                        );
                                    }
                                } else {
                                    bindings.set_rf_link(
                                        &uid, &input, target, &note
                                    )?;
                                }

                                Ok(())
                            })();

                            action_status = result.err().unwrap_or_default();
                            None
                        }

                        Command::IrLinkRun(uid, target) => {
                            match target.resolve(
                                &bindings, &named_scripts, &mut macro_store
                            ) {
                                Ok(actions) => {
                                    for action in actions {
                                        let _ = script_reports.send(
                                            Command::Tray(action)
                                        );
                                    }
                                }
                                Err(e) => append(&mut log, format!(
                                    "[{uid}] IR ACTION ERROR > {e}"
                                )),
                            }
                            None
                        }

                        Command::IrLinkEdit(uid, code, is_macro, id, increase, op) => {
                            let result = (|| -> Result<(), String> {
                                let target = if is_macro {
                                    crate::ir_links::Target::Macro { id, increase }
                                } else {
                                    crate::ir_links::Target::Script(id)
                                };

                                match op {
                                    18 => {
                                        let alias = match &target {
                                            crate::ir_links::Target::Macro { id, .. }
                                            | crate::ir_links::Target::Script(id) => id.as_str(),
                                            _ => return Err("Invalid IR target".into()),
                                        };
                                        let (new_code, alias) =
                                            alias.split_once('\n')
                                                .unwrap_or((&code, alias));

                                        ir_links.rename(
                                            &uid, &code, is_macro,
                                            crate::ir_links::RenameEdit { new_code, alias, increase },
                                            &macro_store
                                        )?;
                                    }

                                    17 => {
                                        if !is_macro {
                                            return Err("Invalid macro binding".into());
                                        }
                                        ir_links.set_direction(
                                            &uid, &code, increase
                                        )?;
                                    }

                                    0 => {
                                        if !sessions.get(&uid)
                                            .is_some_and(|s| s.connected)
                                        {
                                            return Err("Controller not connected".into());
                                        }

                                        if !ir_verify.get(&uid).is_some_and(
                                            |(seen, count)| *count == 3
                                                && actions::ir_key(seen)
                                                    == actions::ir_key(&code)
                                        ) {
                                            return Err("Confirm IR code three times".into());
                                        }

                                        match &target {
                                            crate::ir_links::Target::Computer(_) => {
                                                return Err("Invalid IR target".into());
                                            }
                                            crate::ir_links::Target::Script(id) => {
                                                named_scripts.get(id)
                                                    .ok_or("Script not found")?;
                                            }
                                            crate::ir_links::Target::Macro { id, .. } => {
                                                if !macro_store.choices().iter()
                                                    .any(|(key, _)| key == id)
                                                {
                                                    return Err("Macro not found".into());
                                                }
                                            }
                                        }

                                        ir_links.set(
                                            &uid, &code, is_macro, Some(target)
                                        )?;
                                    }

                                    1 | 3 => {
                                        let target = if op == 3 {
                                            ir_links.targets(&uid, &code)
                                                .into_iter()
                                                .find(|t| t.is_macro() == is_macro)
                                                .ok_or("Assignment not found")?
                                        } else {
                                            target
                                        };

                                        for action in target.resolve(
                                            &bindings, &named_scripts, &mut macro_store
                                        )? {
                                            let _ = script_reports.send(
                                                Command::Tray(action)
                                            );
                                        }
                                    }

                                    2 => ir_links.set(
                                        &uid, &code, is_macro, None
                                    )?,

                                    _ => return Err("Invalid operation".into()),
                                }

                                Ok(())
                            })();

                            if op == 0 && result.is_ok() {
                                ir_verify.remove(&uid);

                                let _ = weak.upgrade_in_event_loop(move |window| {
                                    if window.get_action_uid().as_str() == uid.as_str() {
                                        window.set_ir_link_index(0);
                                        window.set_ir_last_code("".into());
                                        window.set_ir_confirmations(0);
                                        window.set_ir_progress("0/3".into());

                                    }
                                });
                            }

                            ir_link_status = result.err().unwrap_or_default();
                            None
                        }

                        Command::ScriptFinished(uid, message) => {
                            if message.starts_with("Script completed: ") {
                                general.play_action();
                            }
                            append(&mut log, format!("[{uid}] {message}"));
                            None
                        }

                        Command::SetScript(uid, input, note, command, test) => {
                            let result = (|| -> Result<(), String> {
                                if !sessions.get(&uid).is_some_and(|s| s.connected) { return Err("Controller not connected".into()); }
                                if input.starts_with("IR1 NEC ") && !command.trim().is_empty() && scripts.get(&uid, &input).is_none()
                                    && !ir_verify.get(&uid).is_some_and(|(code, count)| *count == 3 && actions::ir_key(code).as_deref() == Some(input.as_str())) {
                                    return Err("Confirm this IR code three times".into());
                                }
                                scripts.set(&uid, &input, &note, &command)?;
                                if test {
                                    let entry = scripts.get(&uid, &input).ok_or("No command assigned")?;
                                    run_script(entry, &uid, &mut log, &script_reports)?;
                                }
                                Ok(())
                            })();
                            action_status = result.err().unwrap_or_default();
                            None
                        }

                        Command::FirmwareUpdate(uid, key) => {
                            use crate::firmware_update::{Job, Target, controller_port};
                            if update.is_some() { continue; }
                            let target = update_target(
                                &uid, scan_valid && mode == Mode::Auto && disabled_error.is_none() && !disabled.contains(&uid.to_ascii_uppercase())
                                    && !detected.ambiguous.contains(&uid),
                                detected.ports.contains_key(&uid), sessions.get(&uid),
                                &previous_dfu, &required,
                            ).filter(|t| t.key(&uid) == key);
                            update_status.clear();
                            update = match target {
                                Some(Target::Application(_)) => sessions.get_mut(&uid).and_then(|s| {
                                    let port = controller_port(&s.path, &uid)?;
                                    if let Err(e) = alarm_link::request_bootloader(&uid, s.id) {
                                        update_status = e;
                                        return None;
                                    }
                                    s.connected = false;
                                    Some(Job::waiting(uid.clone(), port))
                                }),
                                Some(Target::Recovery(device)) => Some(Job::from_dfu(device)),
                                None => None,
                            };
                            if update.is_none() {
                                if update_status.is_empty() {
                                    update_status = "Controller changed or unavailable. Select it again.".into();
                                }
                                append(&mut log, format!("[{uid}] {update_status}"));
                            }
                            None
                        }

                        Command::IrRepeat(uid, code) => {
                            let mut active = String::new();
                            let message = if let Some(r) = ir_repeat.as_mut() {
                                if r.running {
                                    r.running = false;
                                    "Stopped"
                                } else {
                                    "Finishing previous packet"
                                }
                            } else if ir_record.is_some() {
                                "Recording in progress"
                            } else if let Some(code) = crate::ir_transceiver::normalize(&code) {
                                if let Some(session) = sessions.get(&uid).filter(|s| s.connected) {
                                    active = code.clone();
                                    ir_repeat = Some(IrRepeatState {
                                        uid, id: session.id, code,
                                        next: Instant::now(), pending: None, running: true,
                                    });
                                    "Transmitting continuously"
                                } else {
                                    "Controller not connected"
                                }
                            } else {
                                "Invalid NEC code"
                            };
                            let _ = weak.upgrade_in_event_loop(move |w| {
                                w.set_ir_transmitting_code(active.into());
                                w.set_ir_tx_status(message.into());
                            });
                            None
                        }

                        Command::IrRecord(uid, enabled) => {
                            let (recording, message) = if !enabled {
                                ir_record = None;
                                (false, "")
                            } else if sessions.get(&uid).is_some_and(|s| s.connected) {
                                ir_record = Some((
                                    uid, Instant::now() + Duration::from_secs(60), None
                                ));
                                (true, "Waiting for IR code... | Test 0/3")
                            } else {
                                ir_record = None;
                                (false, "Controller not connected")
                            };

                            let _ = weak.upgrade_in_event_loop(move |w| {
                                w.set_ir_recording(recording);
                                w.set_ir_tx_status(message.into());
                            });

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

                            if let Err(ref error) = result {
                                append(&mut log, format!("TX ERROR > {error}"));
                            }

                            let _ = weak.upgrade_in_event_loop(move |window| {
                                if command.starts_with("BUZZER PLAY ")
                                    && let Err(ref error) = result {
                                        window.set_schedule_status(format!("Alarm test failed: {error}").into());
                                    }
                                if command.starts_with("IR SEND NEC ") {
                                    window.set_ir_tx_status(match &result {
                                        Ok(()) => "Waiting for controller...".into(),
                                        Err(e) => e.clone().into(),
                                    });
                                }

                                match result {
                                    Ok(()) => {
                                        if window.get_command_text().as_str()
                                            == command.as_str()
                                            || command.strip_prefix("UART TX ")
                                                == Some(window.get_command_text().as_str())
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

                event = monitor_events.recv() => {
                    if let Some((path, id, event)) = event
                        && monitor.as_ref().is_some_and(|m| m.1 == id) {
                            match event {
                                Event::Opened => {
                                    monitor_connected = true;
                                    monitor_status = "Connected".into();
                                    append(&mut log, format!(
                                        "[Serial {path}] Connected"
                                    ));
                                }

                                Event::Line(line) => {
                                    append(&mut log, format!(
                                        "[Serial {path}] {line}"
                                    ));
                                }

                                Event::Closed(reason) => {
                                    monitor.take();
                                    monitor_connected = false;
                                    monitor_status = reason.clone();
                                    append(&mut log, format!(
                                        "[Serial {path}] {reason}"
                                    ));
                                }

                            }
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
                                alarm_link::opened(&key, id, session.sender.clone());
        session.calibration_status = "Not reported";
        session.calibration_poll = None;
        session.display_profile = None;
        session.rtc_status = None;
        session.rtc_poll = None;
        session.display_poll = None;
    session.memory_report = None;
    session.memory_requested = None;
    session.rtc_sync_sent = false;
                                session.firmware = crate::firmware_check::Check::new();
                            }

                            ir_seen.remove(&key);
                            ir_verify.remove(&key);
                            errors.remove(&key);
                            append(&mut log, format!("[{key}] Connected"));

                        }

                        Event::Line(line) => {
                            if line == "RX > ERR BUZZER PLAY" || line == "RX > ERR BUZZER BUSY" {
                                let error = line.clone();
                                let _ = weak.upgrade_in_event_loop(move |w| {
                                    w.set_schedule_status(error.into());
                                });
                            }
                            if line == "RX > BUZZER END" {
                                general.stop_alarm_audio();
                                continue;
                            }
                            if line == "RX > BUZZER PULSE" {
                                general.play_alarm_pulse();
                                // Pulse events are audio notifications, not console noise.
                                continue;
                            }
    if let Some(data) = line.strip_prefix("RX > MEM DATA ")
        && let Some(session) = sessions.get_mut(&key)
        && let Ok(values) = data.split_whitespace()
            .map(str::parse::<u32>)
            .collect::<Result<Vec<_>, _>>()
        && let [fu, ft, ru, rt] = values.as_slice()
        && *ft > 0 && *rt > 0
        && fu <= ft && ru <= rt
    {
        session.memory_report = Some([*fu, *ft, *ru, *rt]);
    }

    if let Some(session) = sessions.get_mut(&key) {
                                match line.as_str() {
                                    "RX > OK TOUCH CAL START" | "RX > TOUCH CAL RUNNING" => {
        session.calibration_status = "Running";
    }
    "RX > TOUCH CAL CAPTURED" => {
        session.calibration_status = "Captured";
    }
    "RX > TOUCH CAL REQUIRED" | "RX > OK TOUCH CAL CANCEL" => {
        session.calibration_status = "Required";
    }
    "RX > BOOTLOADER MISTY V1" => {
                                        session.firmware.marked = Some(true);
                                        session.firmware.dfu_version = 1;
                                    }
                                    "RX > BOOTLOADER MISTY V2" => {
                                        session.firmware.marked = Some(true);
                                        session.firmware.dfu_version = 2;
                                    }
                                    "RX > BOOTLOADER LEGACY" => {
                                        session.firmware.marked = Some(false);
                                    }
                                    _ => {}
                                }

                                match line.as_str() {
                                    "RX > OK RTC SET" => {
                                        session.rtc_poll = None;
                                    }
                                    "RX > RTC DS3231 READY" => {
                                        session.rtc_status = Some(("Detected", Instant::now()));
                                    }
                                    "RX > RTC DS3231 UNSYNCED" => {
                                        session.rtc_status = Some(("Unsynced", Instant::now()));
                                    }
                                    "RX > ERR RTC NOT FOUND" => {
                                        session.rtc_status = Some(("Not detected", Instant::now()));
                                    }
                                    _ => {}
                                }

                                if let Some(data) = line.strip_prefix("RX > DISPLAY CONFIG ") {
                                    let fields: Vec<&str> = data.split('|').collect();
                                    if fields.iter().all(|v| !v.is_empty() && v.len() <= 64) {
                                        match fields.as_slice() {
                                            [driver, orientation, frequency, touch] => {
                                                session.display_profile = Some([
                                                    (*driver).into(), (*orientation).into(), (*frequency).into(),
                                                    (*touch).into(), String::new(), String::new(), String::new(),
                                                ]);
                                            }
                                            [driver, orientation, frequency, touch, touch_freq, lcd_on, touch_on]
                                                if matches!(*lcd_on, "0" | "1") && matches!(*touch_on, "0" | "1") => {
                                                session.display_profile = Some([
                                                    (*driver).into(), (*orientation).into(), (*frequency).into(),
                                                    (*touch).into(), (*touch_freq).into(), (*lcd_on).into(), (*touch_on).into(),
                                                ]);
                                                previous_firmware_rows = None;
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                                if let Some(data) = line.strip_prefix("RX > BME DATA ") {
                                    let values: Vec<_> = data.split_whitespace().collect();

                                    if values.len() == 4
                                        && let (Ok(t), Ok(h), Ok(p)) = (
                                            values[1].parse::<i32>(),
                                            values[2].parse::<u32>(),
                                            values[3].parse::<u32>(),
                                        ) {
                                            session.bme_data = Some((
                                                values[0].to_owned(), t, h, p
                                            ));
                                            session.bme_error = false;
                                            session.bme_received = Some(Instant::now());
                                        }
                                } else if line.starts_with("RX > ERR BME280") {
                                    session.bme_data = None;
                                    session.bme_error = true;
                                }
                            }

                            if let Some(version) =
                                crate::firmware_check::parse_info(&line)
                                && let Some(session) = sessions.get_mut(&key) {
                                    session.firmware.identify(version);
                                }

                            append(&mut log, format!("[{key}] {line}"));

                            if ir_record.as_ref().is_some_and(|(uid, until, _)| {
                                uid == &key && Instant::now() < *until
                            }) {
                                if let Some(code) = line.strip_prefix("RX > IR1 NEC ")
                                    .and_then(|s| s.strip_suffix(" PRESS"))
                                    .and_then(crate::ir_transceiver::normalize)
                                {
                                    let candidate = &mut ir_record.as_mut().unwrap().2;

                                    let count = candidate.as_ref()
                                        .filter(|(previous, _)| previous == &code)
                                        .map_or(1, |(_, count)| *count + 1);

                                    *candidate = Some((code.clone(), count));

                                    if count < 3 {
                                        let _ = weak.upgrade_in_event_loop(move |w| {
                                            w.set_ir_tx_status(
                                                format!("Waiting for IR code... | Test {count}/3").into()
                                            );
                                        });
                                        continue;
                                    }

                                    ir_record = None;
                                    ir_record_cooldown = Some((
                                        key.clone(),
                                        Instant::now() + Duration::from_millis(600)
                                    ));

                                    let _ = weak.upgrade_in_event_loop(move |w| {
                                        w.set_ir_tx_code(code.into());
                                        w.set_ir_tx_name("".into());
                                        w.set_ir_recording(false);
                                        w.set_ir_tx_status("Code captured | Test 3/3".into());
                                    });
                                    continue;
                                }

                                if line.starts_with("RX > IR1 NEC ") {
                                    continue;
                                }
                            }

                            if line.starts_with("RX > IR1 NEC ")
                                && ir_record_cooldown.as_ref().is_some_and(|(uid, until)| {
                                    uid == &key && Instant::now() < *until
                                })
                            {
                                continue;
                            }

                            if matches!(line.as_str(), "RX > OK IR SEND" | "RX > ERR IR SEND") {
                                let ok = line == "RX > OK IR SEND";
                                if let Some(r) = ir_repeat.as_mut().filter(|r| {
                                    r.uid == key && r.id == id && r.pending.is_some()
                                }) {
                                    r.pending = None;
                                    r.next = Instant::now() + Duration::from_millis(980);
                                    if !ok {
                                        ir_repeat = None;
                                        let _ = weak.upgrade_in_event_loop(move |w| {
                                            w.set_ir_transmitting_code("".into());
                                            w.set_ir_tx_status("Transmission failed".into());
                                        });
                                    }
                                } else if ir_repeat.is_none() {
                                    let uid = key.clone();
                                    let _ = weak.upgrade_in_event_loop(move |w| {
                                        if w.get_action_uid().as_str() == uid.as_str() {
                                            w.set_ir_tx_status(
                                                if ok { "Transmitted" } else { "Transmission failed" }.into()
                                            );
                                        }
                                    });
                                }
                            }


                            if mode == Mode::Auto {
                                if line == "RX > OK HID" { general.play_action(); }
                                if let Some(input) = line
                                    .strip_prefix("RX > ")
                                    .and_then(|s| s.strip_suffix(" PRESS"))
                                {
                                    if let Some(code) = input.strip_prefix("IR1 NEC ")
                                        && let Some(input) = actions::ir_key(code) {
                                            let code = input.trim_start_matches("IR1 NEC ").to_owned();
                                            let now = Instant::now();

                                            let repeated = ir_seen.get(&key)
                                                .is_some_and(|(previous, time)| {
                                                    previous == &code
                                                        && time.elapsed() < Duration::from_millis(250)
                                                });

                                            ir_seen.insert(
                                                key.clone(), (code.clone(), now)
                                            );

                                            if !repeated {
                                                general.play_key();
                                                }
                                            if !repeated && ir_capture_enabled {
                                                let entry = ir_verify
                                                    .entry(key.clone())
                                                    .or_insert((code.clone(), 0));

                                                if entry.0 != code {
                                                    *entry = (code.clone(), 0);
                                                }

                                                entry.1 = (entry.1 + 1).min(3);

                                            }

                                            let home = bindings.get(&key, &input);
                                            let pc = bindings.get_pc(&key, &input);
                                            let script = scripts.get(&key, &input);
                                            let linked = ir_links.targets(&key, &code);

                                            if home != Action::Disabled
                                                || pc != Action::Disabled
                                                || script.is_some()
                                                || !linked.is_empty()
                                            {
                                                if let Some(session) = sessions.get(&key) {
                                                    let _ = session.sender.try_send(format!("IR KNOWN {code}"));
                                                }
                                                if !repeated {
                                                    for action in [home, pc] {
                                                        if action != Action::Disabled {
                                                            dispatch(action, bindings.direct(&key, &input), bindings.group_rf2(&key, &input), &key, sessions.get(&key), DispatchContext { action_tx: &action_tx, modes: &mut key_modes, general: &general, log: &mut log });
                                                        }
                                                    }
                                                    if let Some(entry) = script { let _ = run_script(entry, &key, &mut log, &script_reports); }
                                                    for target in linked {
                                                        let _ = script_reports.send(
                                                            Command::IrLinkRun(
                                                                key.clone(), target
                                                            )
                                                        );
                                                    }
                                                }
                                            }
                                        }

                                    if actions::INPUTS.contains(&input) {
                                        last_rf.insert(
                                            key.clone(), input.to_owned()
                                        );

                                        general.play_key();

                                        if let Some(target) =
                                            bindings.rf_link(&key, input)
                                        {
                                            let _ = script_reports.send(
                                                Command::IrLinkRun(
                                                    key.clone(), target.clone()
                                                )
                                            );
                                        } else {
                                            let action = bindings.get(&key, input);

                                            if action != Action::Disabled {
                                                dispatch(
                                                    action,
                                                    bindings.direct(&key, input),
                                                    bindings.group_rf2(&key, input),
                                                    &key, sessions.get(&key),
                                                    DispatchContext { action_tx: &action_tx, modes: &mut key_modes, general: &general, log: &mut log },
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        Event::Closed(reason) => {
                            eprintln!("Controller {key} connection closed: {reason}");
                            sessions.remove(&key);
                            ir_seen.remove(&key);
                            ir_verify.remove(&key);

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


            for session in sessions.values_mut() {
                if session.connected
                    && session.firmware.should_probe_bootloader()
                    && session.sender.try_send("BOOTLOADER INFO".into()).is_ok()
                {
                    session.firmware.bootloader_probed();
                }

                if session.connected && session.firmware.should_probe()
                    && session.sender.try_send("INFO".into()).is_ok() {
                        session.firmware.probed();
                    }
            }

            for session in sessions.values_mut() {
                if session.connected
                    && session.firmware.installed.as_ref()
                        .is_some_and(|v| v >= &semver::Version::new(0, 0, 3))
                    && session.bme_poll.is_none_or(|t| {
                        t.elapsed() >= Duration::from_secs(60)
                    })
                    && session.sender.try_send("BME READ".into()).is_ok() {
                        session.bme_poll = Some(Instant::now());
                    }
            }


            if let Some(job) = update.as_mut() {
                let ready = sessions.get(&job.uid).is_some_and(|session| {
                    session.connected
                        && session.firmware.supports_image(&job.uid)
                        && session.firmware.installed.as_ref() == Some(&required)
                        && crate::firmware_update::controller_port(
                            &session.path, &job.uid
                        ).as_ref() == Some(&job.port)
                });

                if let Some(result) = job.advance(&previous_dfu, ready).await {
                    update_status = match result {
                        Ok(()) => "Firmware updated successfully".into(),
                        Err(e) => format!("Update failed: {e}"),
                    };

                    append(&mut log, format!(
                        "[{}] {}", job.uid, update_status
                    ));

                    if sessions.get(&job.uid).is_some_and(|s| !s.connected) {
                        sessions.remove(&job.uid);
                        ticker.reset_immediately();
                    }
                    update = None;
                }
            }

            for (uid, session) in &sessions {
                if session.connected {
                    let (installed, latest, status, level) =
                        session.firmware.display();

                    firmware_cache.insert(uid.clone(), (
                        installed, latest, status, level,
                        session.firmware.bootloader_state()
                    ));
                }
            }

            let mut row_uids: std::collections::BTreeSet<String> =
                detected.ports.keys().cloned().collect();

            row_uids.extend(previous_dfu.iter().map(|d| d.uid.clone()));

            if let Some(job) = &update {
                row_uids.insert(job.uid.clone());
            }

            for session in sessions.values_mut() {
                if session.connected
                    && !session.rtc_sync_sent
                    && session.firmware.installed.as_ref()
                        .is_some_and(|v| v >= &semver::Version::new(0, 0, 3))
                {
                    let command = chrono::Local::now()
                        .format("RTC SET %Y %m %d %H %M %S")
                        .to_string();

                    if session.sender.try_send(command).is_ok() {
                        session.rtc_sync_sent = true;
                    }
                }
            }

            for session in sessions.values_mut() {
        if session.connected
            && session.memory_report.is_none()
            && session.memory_requested.is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
            && session.firmware.installed.as_ref()
                .is_some_and(|v| v >= &semver::Version::new(0, 0, 3))
            && session.sender.try_send("MEM INFO".into()).is_ok()
        {
            session.memory_requested = Some(Instant::now());
        }
    }

    for session in sessions.values_mut() {
        if session.connected
            && session.firmware.installed.is_some()
            && (session.calibration_poll.is_none()
                || (session.calibration_status == "Not reported"
                    && session.calibration_poll.is_some_and(|t| t.elapsed() >= Duration::from_secs(30)))
                || (session.calibration_status == "Running"
                    && session.calibration_poll.is_some_and(
                        |t| t.elapsed() >= Duration::from_secs(2))))
            && session.sender.try_send("TOUCH CAL INFO".into()).is_ok()
        {
            session.calibration_poll = Some(Instant::now());
        }
    }

    // A profile describes the firmware configuration, not SPI device detection.
    for session in sessions.values_mut() {
        if session.connected
            && session.firmware.installed.as_ref()
                .is_some_and(|v| v >= &semver::Version::new(0, 0, 4))
            && session.display_profile.is_none()
            && session.display_poll.is_none_or(|t| t.elapsed() >= Duration::from_secs(10))
            && session.sender.try_send("DISPLAY INFO".into()).is_ok()
        {
            session.display_poll = Some(Instant::now());
        }
    }

    if update.is_none() {
        for session in sessions.values_mut() {
            if session.connected
                && session.rtc_poll.is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
                && session.sender.try_send("RTC INFO".into()).is_ok()
            {
                session.rtc_poll = Some(Instant::now());
            }
        }
    }

    let firmware_rows = row_uids.into_iter().map(|uid| {
        let rtc_status = sessions.get(&uid)
            .filter(|s| s.connected)
            .map_or("Disconnected", |s| {
                s.rtc_status
                    .filter(|(_, t)| t.elapsed() < Duration::from_secs(90))
                    .map_or("Not reported", |(status, _)| status)
            });
        let display_profile = sessions.get(&uid)
            .filter(|s| s.connected)
            .and_then(|s| s.display_profile.clone());
        let platform = sessions.get(&uid)
            .filter(|s| s.connected)
            .and_then(|s| s.firmware.identity.as_ref())
            .map_or("Unknown", |info| info.platform.name());

        let calibration_status = sessions.get(&uid)
            .filter(|s| s.connected)
            .map_or("Disconnected", |s| s.calibration_status);

        let bme = match sessions.get(&uid) {
            Some(s) if s.connected => {
                if s.bme_error {
                    ("Read error", None)
                } else if s.bme_received.is_some_and(
                    |t| t.elapsed() < Duration::from_secs(90)
                ) {
                    ("Ready", s.bme_data.clone())
                } else if s.bme_received.is_some() {
                    ("Stale", None)
                } else {
                    ("Not reported", None)
                }
            }
            _ => ("Disconnected", None),
        };

        let memory = sessions.get(&uid)
            .filter(|s| s.connected)
            .and_then(|s| s.memory_report);

                let connected = sessions.get(&uid)
                    .is_some_and(|session| session.connected);

                let enabled = mode == Mode::Auto && disabled_error.is_none() && !disabled.contains(&uid.to_ascii_uppercase());

                let updating = update.as_ref()
                    .is_some_and(|job| job.uid == uid);

                let (installed, latest, mut status, mut level, mut bootloader) =
                    firmware_cache.get(&uid).cloned().unwrap_or_else(|| (
                        "Unknown".into(),
                        crate::firmware_check::REQUIRED.into(),
                        "Checking...".into(), 0, 0
                    ));

                if !connected {
                    status = "Disconnected".into();
                    level = 0;
                }

                if previous_dfu.iter().any(|d| d.uid == uid) {
                    bootloader = 1;
                    status = "DFU mode".into();
                }

                if let Some(job) = update.as_ref().filter(|j| j.uid == uid) {
                    status = job.status().0.into();
                    level = 3;
                }

                let update_key = update_target(&uid, enabled && scan_valid && !detected.ambiguous.contains(&uid),
                    detected.ports.contains_key(&uid), sessions.get(&uid), &previous_dfu, &required)
                    .map(|t| t.key(&uid)).unwrap_or_default();
                (uid, installed, latest, status, level,
                    connected, enabled, bootloader, updating, memory, (calibration_status, platform, display_profile, rtc_status, update_key), bme)
            }).collect::<Vec<_>>();

            let eeprom_rows = firmware_rows.iter().filter_map(|row| {
                let uid = &row.0;
                if !row.5 || row.8 { return None; }
                alarm_link::probe_eeprom(uid);
                let (address, used, size, map, regions) = alarm_link::eeprom_info(uid)?;
                Some((uid.clone(), address, used, size, map, regions))
            }).collect::<Vec<_>>();
            let eeprom_changed = previous_eeprom_rows.as_ref() != Some(&eeprom_rows);
            if eeprom_changed { previous_eeprom_rows = Some(eeprom_rows.clone()); }
            let firmware_changed =
                previous_firmware_rows.as_ref() != Some(&firmware_rows);

            if firmware_changed {
                previous_firmware_rows = Some(firmware_rows.clone());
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
                    .unwrap_or(if devices.is_empty() { -1 } else { 0 }),
                None if !devices.is_empty() => 0,
                None => -1,
            };

            let status = match &mode {
                Mode::Auto => format!("Automatic | {} connected", devices.len()),
                Mode::Manual(_) => format!("Manual | {} connected", devices.len()),
                Mode::Paused => "Disconnected | Automatic mode paused".into(),
            };

            let status = if let Some(error) = &disabled_error {
                format!("{status} | Automatic connection blocked: disabled-controllers.json: {error}")
            } else if let Some(error) = errors.values().next() {
                format!("{status} | {error}")
            } else if let Some(error) = &scan_error {
                format!("{status} | Enumeration: {error}")
            } else {
                status
            };

            let mut dropped = 0usize;

            for line in log.pending.drain(..) {
                if !mirror_enabled {
                    continue;
                }

                if let Some(session) = devices.get(index as usize)
                    .and_then(|uid| sessions.get(uid))
                    .filter(|s| s.connected)
                    .filter(|s| s.firmware.installed.as_ref()
                        .is_some_and(|v| v >= &semver::Version::new(0, 0, 2)))
                {
                    for frame in mirror_frames(&line) {
                        if session.sender.try_send(frame).is_err() {
                            dropped += 1;
                        }
                    }
                }
            }

            if dropped != 0 {
                append(&mut log, format!(
                    "UART MIRROR ERROR > {dropped} frames dropped"
                ));
            }

            let text = log.iter(console_verbose)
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

            let last_rf_input = last_rf.get(&uid)
                .cloned().unwrap_or_default();

            let (ir_code, ir_count) = ir_verify.get(&uid)
                .map(|(code, count)| (code.clone(), *count as i32))
                .unwrap_or_default();
            let ir_progress = format!("{ir_count}/3");

            let macro_sources = crate::macros::sources_with_catalog(
                &bindings, &named_scripts, &ha.catalog()
            );

            let macro_view = macro_store.view(
                &macro_sources, &macro_status
            );

            let macro_sources_changed =
                previous_macro_sources.as_ref() != Some(&macro_sources);

            let macro_view_changed =
                previous_macro_view.as_ref() != Some(&macro_view);

            if macro_sources_changed {
                previous_macro_sources = Some(macro_sources.clone());
            }

            if macro_view_changed {
                previous_macro_view = Some(macro_view.clone());
            }

            let named_rows = named_scripts.rows();

            let ir_snapshot = (
                named_rows.iter().map(|row|
                    (row.input.clone(), row.note.clone())
                ).collect::<Vec<_>>(),
                macro_store.choices(),
                ir_links.rows(&uid, &named_scripts, &macro_store, false),
                ir_links.rows(&uid, &named_scripts, &macro_store, true),
                ir_link_status.clone(),
            );

            let ir_links_changed =
                previous_ir_links.as_ref() != Some(&ir_snapshot);

            if ir_links_changed {
                previous_ir_links = Some(ir_snapshot.clone());
            }

            let named_changed =
                previous_named_scripts.as_ref() != Some(&named_rows);

            if named_changed {
                previous_named_scripts = Some(named_rows.clone());
            }

            let (script_rf, script_ir) = scripts.rows(&uid);
            let script_snapshot = (uid.clone(), script_rf.clone(), script_ir.clone());
            let scripts_changed = previous_scripts.as_ref() != Some(&script_snapshot);
            if scripts_changed { previous_scripts = Some(script_snapshot); }
            let ir_rows = bindings.ir_rows(&uid);


            let tray_sources = bindings.tray_sources();
            let tray_sources_changed =
                previous_tray_sources.as_ref() != Some(&tray_sources);

            if tray_sources_changed {
                previous_tray_sources = Some(tray_sources.clone());
            }

            let tray_catalog = ha.catalog();
            let tray_catalog_changed =
                previous_tray_catalog.as_ref() != Some(&tray_catalog);

            if tray_catalog_changed {
                previous_tray_catalog = Some(tray_catalog.clone());
            }

            let mut catalog = tray_catalog.clone();
            // Preserve the saved entity's identity while disconnected or absent.
            // Synthetic entries are never used by Manager to resolve or execute actions.
            for input in actions::INPUTS {
                if let Some(binding) = bindings.direct(&uid, input) {
                    retain_unavailable(&mut catalog, binding);
                }
            }
            for (code, _, _) in &ir_rows {
                if let Some(binding) = bindings.direct(&uid, &format!("IR1 NEC {code}")) {
                    retain_unavailable(&mut catalog, binding);
                }
            }
            let rf_rows = actions::INPUTS.iter().map(|input| home_row(&bindings, &uid, input, input, bindings.note(&uid, input), &catalog)).collect::<Vec<_>>();
            let home_ir = ir_rows.iter().filter(|(_, _, action)| !matches!(action, Action::Pc(_)))
                .map(|(code, note, _)| home_row(&bindings, &uid, &format!("IR1 NEC {code}"), code, note, &catalog))
                .collect::<Vec<_>>();
            let computer_choices = bindings.tray_sources().1;

            let rf_computer_changed =
                previous_rf_computer.as_ref() != Some(&computer_choices);

            if rf_computer_changed {
                previous_rf_computer = Some(computer_choices.clone());
            }

            let macro_choices = macro_store.choices();

            let rf_view = rf_rows.iter().map(|row| {
                let (category, target, action) =
                    match bindings.rf_link(&uid, &row.input) {
                        Some(crate::ir_links::Target::Computer(id)) => (
                            4,
                            computer_choices.iter()
                                .position(|(_, key)| key == id)
                                .map(|i| i as i32 + 1).unwrap_or(0),
                            0,
                        ),

                        Some(crate::ir_links::Target::Script(id)) => (
                            2,
                            named_rows.iter().position(|r| &r.input == id)
                                .map(|i| i as i32 + 1).unwrap_or(0),
                            0,
                        ),

                        Some(crate::ir_links::Target::Macro { id, increase }) => (
                            3,
                            macro_choices.iter().position(|(key, _)| key == id)
                                .map(|i| i as i32 + 1).unwrap_or(0),
                            if *increase { 0 } else { 1 },
                        ),

                        None if bindings.get(&uid, &row.input)
                            == Action::Disabled => (0, 0, 0),

                        None => (
                            1,
                            if row.target_index >= 2 {
                                row.target_index - 1
                            } else { -1 },
                            if row.target_index >= 2 {
                                row.action_index
                            } else { -1 },
                        ),
                    };

                (row.clone(), category, target, action)
            }).collect::<Vec<_>>();

            let rf_view_changed =
                previous_rf_view.as_ref() != Some(&rf_view);

            if rf_view_changed {
                previous_rf_view = Some(rf_view.clone());
            }

            let home_snapshot = (uid.clone(), catalog.clone(), rf_rows.clone(), home_ir.clone());
            let home_changed = previous_home.as_ref() != Some(&home_snapshot);
            let catalog_changed = previous_home.as_ref().is_none_or(|(_, old, _, _)| old != &catalog);
            if home_changed { previous_home = Some(home_snapshot); }

            let ir_changed = previous_ir_rows.as_ref()
                != Some(&(uid.clone(), ir_rows.clone()));

            if ir_changed {
                previous_ir_rows = Some((uid.clone(), ir_rows.clone()));
            }
            let key_mode = if key_modes.get(&uid) {
                "F1-F12"
            } else {
                "Numbers"
            };

            let bootloader_state = sessions.get(&uid)
                .map_or(0, |session| session.firmware.bootloader_state());


            let update_ready = update.is_none()
                && sessions.get(&uid).is_some_and(|session| {
                    session.connected
                        && session.firmware.supports_image(&uid)
                        && session.firmware.installed.as_ref()
                            .is_some_and(|v| v <= &required)
                        && crate::firmware_update::controller_port(
                            &session.path, &uid
                        ).is_some()
                });

            let update_running = update.is_some();

            let (update_message, update_progress) = match &update {
                Some(job) => {
                    let (message, progress) = job.status();
                    (message.to_owned(), progress)
                }
                None => (update_status.clone(), 0.0),
            };

            let assignment_status = action_status.clone();
            let monitor_active = monitor.is_some();
            let monitor_status_ui = monitor_status.clone();


            if weak
                .upgrade_in_event_loop(move |window| {
                    if ports_changed {
                        window.set_serial_ports(model(names));
                    }


                    if eeprom_changed {
                        window.set_eeprom_rows(ModelRc::new(VecModel::from(eeprom_rows.into_iter().map(|(uid,address,used,size,map,regions)| {
                                let sections = [("0000-007F:System",128usize), ("0080-00BF:Display",64),
                                    ("00C0-01FF:Reserved",320), ("0200-03FF:RF 315/433",512),
                                    ("0400-07FF:Schedules",1024), ("0800-0BFF:IR Remote",1024),
                                    ("0C00-0FFF:Barograph",1024)];
                                let labels: Vec<slint::SharedString> = sections.iter().enumerate().map(|(i,(_name,cap))| {
                                    if let Some(values) = regions {
                                        format!("{}/{cap} B", values[i]).into()
                                    } else {
                                        format!("—/{cap} B").into()
                                    }
                                }).collect();
                                let fractions: Vec<f32> = sections.iter().enumerate().map(|(i,(_,cap))| {
                                    regions.map_or(0.0, |v| v[i] as f32 / *cap as f32)
                                }).collect();
                            crate::EepromRow {
                                uid: uid.into(), address: address.into(),
                                model: format!("AT24C{}",size/128).into(),
                                capacity_label: format!("{size} B").into(),
                                    region_labels: ModelRc::new(VecModel::from(labels)),
                                    region_fractions: ModelRc::new(VecModel::from(fractions)),
                                    regions_reported: regions.is_some(),
                                map_label: if map == 0 {
                                    "Map unknown".into()
                                } else {
                                    format!("Map v{map}").into()
                                },
                                usage: format!("{} / {size} bytes ({:.1}%)", used, used as f64 * 100.0 / size as f64).into(),
                                usage_fraction: (used as f32 / size as f32).clamp(0.0, 1.0),
                            }
                        }).collect::<Vec<_>>())));
                    }
                    if firmware_changed {
                        window.set_firmware_rows(ModelRc::new(VecModel::from(
                            firmware_rows.into_iter().map(
                                |(uid, installed, latest, status, level, connected, enabled, bootloader, updating, memory, (calibration_status, platform, display_profile, rtc_status, update_key), bme)| {
                                    crate::FirmwareRow {
        update_key: update_key.into(),
        platform: platform.into(),
        calibration_status: calibration_status.into(),
        rtc_status: rtc_status.into(),
        display_reported: display_profile.is_some(),
        display_configurable: display_profile.as_ref().is_some_and(|p| !p[5].is_empty()),
        display_enabled: display_profile.as_ref().is_some_and(|p| p[5] != "0"),
        touch_enabled: display_profile.as_ref().is_some_and(|p| p[6] != "0"),
        touch_frequency: display_profile.as_ref().filter(|p| !p[4].is_empty()).map_or("Not reported", |p| p[4].as_str()).into(),
        display_model: display_profile.as_ref().map_or("Not reported", |p| p[0].as_str()).into(),
        display_orientation: display_profile.as_ref().map_or("Not reported", |p| p[1].as_str()).into(),
        display_frequency: display_profile.as_ref().map_or("Not reported", |p| p[2].as_str()).into(),
        display_touch: display_profile.as_ref().map_or("Not reported", |p| p[3].as_str()).into(),
        bme_status: bme.0.into(),
        bme_address: bme.1.as_ref()
            .map_or_else(|| "-".into(), |v| v.0.clone()).into(),
        bme_temperature: bme.1.as_ref()
            .map_or_else(|| "-".into(), |v| format!("{:.2} °C", v.1 as f64 / 100.0)).into(),
        bme_humidity: bme.1.as_ref()
            .map_or_else(|| "-".into(), |v| format!("{:.2} %", v.2 as f64 / 100.0)).into(),
        bme_pressure: bme.1.as_ref()
            .map_or_else(|| "-".into(), |v| format!("{:.2} hPa", v.3 as f64 / 100.0)).into(),

        flash_usage: memory.map_or(0.0, |m| m[0] as f32 / m[1] as f32),
        ram_usage: memory.map_or(0.0, |m| m[2] as f32 / m[3] as f32),
        flash_text: memory.map_or_else(
            || "Not reported".to_owned(),
            |m| format!("{:.1} / {:.0} KiB ({:.1}%)",
                m[0] as f64 / 1024.0,
                m[1] as f64 / 1024.0,
                m[0] as f64 * 100.0 / m[1] as f64)
        ).into(),
        ram_text: memory.map_or_else(
            || "Not reported".to_owned(),
            |m| format!("{:.1} / {:.0} KiB ({:.1}%)",
                m[2] as f64 / 1024.0,
                m[3] as f64 / 1024.0,
                m[2] as f64 * 100.0 / m[3] as f64)
        ).into(),

                                        connected,
                                        connect_enabled: enabled,
                                        bootloader,
                                        updating,
                                        uid: uid.into(),
                                        installed: installed.into(),
                                        latest: latest.into(),
                                        status: status.into(),
                                        level,
                                    }
                                }
                            ).collect::<Vec<_>>()
                        )));
                    }

                    if devices_changed {
                        window.set_active_devices(model(devices));
                    }

                    if devices_changed || index_changed {
                        window.set_active_device_index(index);
                    }

                    if window.get_ir_last_code().as_str() != ir_code.as_str()
                        || window.get_action_uid().as_str() != uid.as_str() {
                        window.set_ir_edit_code(ir_code.clone().into());
                        window.set_computer_edit_code(ir_code.clone().into());
                        window.set_ir_edit_note("".into());
                        window.set_computer_edit_note("".into());
                        window.set_script_edit_note("".into());
                        window.set_script_edit_command("".into());
                    }
                    window.set_last_rf_input(last_rf_input.into());
                    window.set_ir_last_code(ir_code.into());
                    window.set_ir_progress(ir_progress.into());
                    window.set_ir_confirmations(ir_count);
                    if ir_changed {
                        let computer_rows = ir_rows.into_iter().filter(|(_, _, action)| matches!(action, Action::Pc(_))).collect::<Vec<_>>();

                        let make_model = |rows: Vec<(String, String, Action)>| {
                            ModelRc::new(VecModel::from(rows.into_iter()
                                .map(|(code, note, action)| crate::IrAssignment {
                                    code: code.into(),
                                    note: note.into(),
                                    action_index: action.index(),
                                })
                                .collect::<Vec<_>>()))
                        };

                        window.set_computer_ir_assignments(make_model(computer_rows));
                    }



                    if tray_sources_changed {
                        let (home, computer) = tray_sources;

                        window.set_tray_import_home_keys(model(
                            home.iter().map(|(_, key)| key.clone()).collect()
                        ));

                        window.set_tray_import_home_labels(model(
                            home.into_iter().map(|(label, _)| label).collect()
                        ));

                        window.set_tray_import_computer_keys(model(
                            computer.iter().map(|(_, key)| key.clone()).collect()
                        ));

                        window.set_tray_import_computer_labels(model(
                            computer.into_iter().map(|(label, _)| label).collect()
                        ));
                    }

                    if tray_catalog_changed {
                        let targets = tray_catalog.targets.iter()
                            .filter(|target| !target.actions.is_empty())
                            .collect::<Vec<_>>();

                        let labels = targets.iter()
                            .map(|target| target.label.clone())
                            .collect();

                        let groups = targets.iter()
                            .map(|target| crate::ActionGroup {
                                labels: model(target.actions.iter()
                                    .map(|action| action.label.clone())
                                    .collect()),
                            })
                            .collect::<Vec<_>>();

                        window.set_tray_home_groups(
                            ModelRc::new(VecModel::from(groups))
                        );
                        window.set_tray_home_targets(model(labels));
                    }

                    if catalog_changed {
                        let receiver_labels = std::iter::once(
                            "Unassigned".to_owned()
                        ).chain(
                            catalog.targets.iter().map(|t| t.label.clone())
                        ).collect();

                        let receiver_groups = std::iter::once(
                            crate::ActionGroup {
                                labels: model(vec!["Disabled".to_owned()]),
                            }
                        ).chain(
                            catalog.targets.iter().map(|t| crate::ActionGroup {
                                labels: model(t.actions.iter()
                                    .map(|a| a.label.clone()).collect()),
                            })
                        ).collect::<Vec<_>>();

                        window.set_receiver_groups(
                            ModelRc::new(VecModel::from(receiver_groups))
                        );
                        window.set_receiver_targets(model(receiver_labels));

                        let labels = GROUP_LABELS.iter().map(|s| (*s).to_owned()).chain(catalog.targets.iter().map(|t| t.label.clone())).collect();
                        let groups = GROUP_LABELS.iter().map(|_| crate::ActionGroup {
                            labels: model(GROUP_ACTIONS.iter().map(|s| (*s).to_owned()).collect()),
                        }).chain(catalog.targets.iter().map(|t| crate::ActionGroup {
                            labels: model(t.actions.iter().map(|a| a.label.clone()).collect()),
                        })).collect::<Vec<_>>();
                        window.set_home_target_groups(ModelRc::new(VecModel::from(groups)));
                        window.set_home_targets(model(labels));
                        window.set_home_catalog_error(catalog.error.into());
                    }
                    if named_changed || scripts_changed {
                        let mut keys = named_rows.iter()
                            .map(|row| format!("named|{}", row.input))
                            .collect::<Vec<_>>();

                        let mut labels = named_rows.iter()
                            .map(|row| row.note.clone())
                            .collect::<Vec<_>>();

                        for row in script_rf.iter().chain(script_ir.iter()) {
                            if !row.command.trim().is_empty() {
                                keys.push(format!("{uid}|{}", row.input));
                                labels.push(if row.note.is_empty() {
                                    row.input.clone()
                                } else {
                                    row.note.clone()
                                });
                            }
                        }

                        window.set_tray_script_inputs(model(keys));
                        window.set_tray_script_labels(model(labels));
                    }

                    if macro_sources_changed {
                        let groups = |keys: bool| {
                            ModelRc::new(VecModel::from(
                                ["home|direct|", "computer|", "script|"]
                                    .iter()
                                    .map(|prefix| crate::ActionGroup {
                                        labels: model(
                                            macro_sources.iter()
                                                .filter(|(key, _)|
                                                    key.starts_with(*prefix)
                                                )
                                                .map(|(key, label)| {
                                                    if keys {
                                                        key.clone()
                                                    } else {
                                                        label.split_once(" / ")
                                                            .map_or(label.as_str(), |(_, name)| name)
                                                            .to_owned()
                                                    }
                                                })
                                                .collect()
                                        ),
                                    })
                                    .collect::<Vec<_>>()
                            ))
                        };

                        {
                            use slint::Model as _;

                            let keys: ModelRc<crate::ActionGroup> = groups(true);
                            let labels: ModelRc<crate::ActionGroup> = groups(false);
                            let mut categories = Vec::new();

                            for i in 0..keys.row_count() {
                                let kg = keys.row_data(i).unwrap().labels;
                                let lg = labels.row_data(i).unwrap().labels;

                                let mut entries: Vec<(
                                    String, String, Vec<String>, Vec<String>
                                )> = Vec::new();

                                for j in 0..kg.row_count().min(lg.row_count()) {
                                    let key = kg.row_data(j).unwrap().to_string();
                                    let label = lg.row_data(j).unwrap().to_string();

                                    if !key.contains('|') {
                                        continue;
                                    }

                                    let grouped = key.starts_with("home|direct|")
                                        || key.starts_with("home|group|");

                                    let (identity, name, action) = if grouped {
                                        let (identity, _) =
                                            key.rsplit_once('|').unwrap();
                                        let (name, action) =
                                            label.rsplit_once(" / ")
                                                .unwrap_or((&label, "Run"));
                                        (identity.to_owned(),
                                         name.to_owned(),
                                         action.to_owned())
                                    } else {
                                        (key.clone(), label, "Run".to_owned())
                                    };

                                    if let Some(entry) = entries.iter_mut()
                                        .find(|entry| entry.0 == identity)
                                    {
                                        entry.2.push(key);
                                        entry.3.push(action);
                                    } else {
                                        entries.push((
                                            identity, name, vec![key],
                                            vec!["Action".into(), action]
                                        ));
                                    }
                                }

                                let mut names = vec!["Target".to_owned()];
                                let mut targets = Vec::new();

                                for (_, name, keys, actions) in entries {
                                    names.push(name);
                                    targets.push(crate::MacroTargetRow {
                                        keys: model(keys),
                                        actions: model(actions),
                                    });
                                }

                                categories.push(crate::MacroCategoryRow {
                                    labels: model(names),
                                    targets: ModelRc::new(VecModel::from(targets)),
                                });
                            }

                            window.set_macro_catalog_groups(
                                ModelRc::new(VecModel::from(categories))
                            );
                        }
                    }

                    if macro_view_changed {
                        let rows = macro_view.rows.into_iter().map(|row| {
                            let height = 56 + row.steps.iter().map(|step| {
                                40 + if !step.is_empty() {
                                    40 * step.len()
                                } else {
                                    0
                                }
                            }).sum::<usize>();

                            let steps = row.steps.into_iter().map(|actions| {
                                crate::MacroStepRow {
                                    actions: ModelRc::new(VecModel::from(
                                        actions.into_iter().map(|a| {
                                            crate::MacroSavedActionRow {
                                                key: a.key.into(),
                                                category: a.category.into(),
                                                target: a.target.into(),
                                                action: a.action.into(),
                                            }
                                        }).collect::<Vec<_>>()
                                    )),
                                }
                            }).collect::<Vec<_>>();

                            crate::MacroEditorRow {
                                id: row.id.into(),
                                name: row.name.into(),
                                cycle: row.cycle,
                                position: row.position.into(),
                                height_px: height as i32,
                                steps: ModelRc::new(VecModel::from(steps)),
                            }
                        }).collect::<Vec<_>>();

                        window.set_macro_rows(
                            ModelRc::new(VecModel::from(rows))
                        );

                        window.set_macro_status(macro_view.status.into());
                    }

                    if ir_links_changed {
                        let (scripts, macros, script_rows, macro_rows, status) =
                            ir_snapshot;

                        window.set_ir_script_keys(model(
                            scripts.iter().map(|(key, _)| key.clone()).collect()
                        ));
                        window.set_ir_script_labels(model(
                            std::iter::once("Select script".to_owned())
                                .chain(scripts.into_iter().map(|(_, label)| label)).collect()
                        ));

                        window.set_ir_macro_keys(model(
                            macros.iter().map(|(key, _)| key.clone()).collect()
                        ));
                        window.set_ir_macro_labels(model(
                            std::iter::once("Select macro".to_owned())
                                .chain(macros.into_iter().map(|(_, label)| label)).collect()
                        ));

                        let link_model = |rows: Vec<crate::ir_links::LinkRow>| {
                            ModelRc::new(VecModel::from(rows.into_iter().map(|row| {
                                crate::IrLinkedRow {
                                    code: row.code.into(),
                                    alias: row.alias.into(),
                                    target: row.target.into(),
                                    action: row.action.into(),
                                }
                            }).collect::<Vec<_>>()))
                        };
                        window.set_ir_script_links(link_model(script_rows));
                        window.set_ir_macro_links(link_model(macro_rows));
                        window.set_ir_link_status(status.into());
                    }

                    if rf_computer_changed {
                        window.set_rf_computer_keys(model(
                            computer_choices.iter()
                                .map(|(_, key)| key.clone()).collect()
                        ));

                        window.set_rf_computer_labels(model(
                            std::iter::once("Select action".to_owned())
                                .chain(computer_choices.iter()
                                    .map(|(name, _)| name.clone()))
                                .collect()
                        ));
                    }

                    if rf_view_changed {
                        window.set_rf_rows(ModelRc::new(VecModel::from(
                            rf_view.into_iter().map(
                                |(row, category, target, action)| {
                                    crate::RfBindingRow {
                                        input: row.input.into(),
                                        note: row.note.into(),
                                        category,
                                        target_index: target,
                                        action_index: action,
                                    }
                                }
                            ).collect::<Vec<_>>()
                        )));
                    }

                    if named_changed {
                        window.set_named_script_rows(script_model(named_rows));
                    }

                    if scripts_changed {
                        window.set_script_rf1(script_model(script_rf[..4].to_vec()));
                        window.set_script_rf2(script_model(script_rf[4..8].to_vec()));
                        window.set_script_ir(script_model(script_ir));
                    }
                    if home_changed {
                        window.set_home_rf1(home_model(rf_rows[..4].to_vec()));
                        window.set_home_rf2(home_model(rf_rows[4..8].to_vec()));
                        window.set_home_ir_bindings(home_model(home_ir));
                    }
                    window.set_key_mode(key_mode.into());

                    window.set_firmware_update_ready(update_ready);
                    window.set_firmware_update_running(update_running);
                    window.set_firmware_update_progress(update_progress);
                    window.set_firmware_update_status(update_message.into());
                    window.set_firmware_bootloader_state(bootloader_state);
                    window.set_action_uid(uid.into());
                    window.set_action_status(assignment_status.into());

                    window.set_serial_connected(index >= 0);
                    window.set_serial_status(status.into());
                    window.set_monitor_active(monitor_active);
                    window.set_monitor_connected(monitor_connected);
                    window.set_monitor_status(monitor_status_ui.into());

                    window.set_serial_log(text.into());
                })
                .is_err()
            {
                break;
            }
        }
    });
    Ok(())
}

#[cfg(test)]
mod transport_tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn ambiguous_uid_does_not_displace_an_independent_controller() {
        let mut found = Controllers::default();
        for (uid, path) in [("A","p1"),("B","p2"),("A","p3"),("A","p4")] {
            found.add(uid.into(), path.into());
        }
        assert!(found.ambiguous.contains("A"));
        assert_eq!(found.ports.len(),1);
        assert_eq!(found.ports["B"],"p2");
    }

    #[test]
    fn no_uart_feedback_after_tracking_is_lost() {
        let mut log = ConsoleLog::default();
        for text in ["[uid] RX > OK UART TX","[uid] RX > ERR UART TX","[uid] RX > UART RX [Bridge Log] echo"] {
            append(&mut log,text.into());
        }
        assert!(log.pending.is_empty());
    }

    #[tokio::test]
    async fn pseudo_terminal_recovers_and_disconnects() {
        timeout(Duration::from_secs(10), async {
            for id in [1,2] {
                let pair = portable_pty::native_pty_system().openpty(Default::default()).unwrap();
                let path = pair.master.tty_name().unwrap();
                let mut output = pair.master.take_writer().unwrap();
                let (commands, rx) = mpsc::channel(4);
                let (events, mut lines) = mpsc::channel(8);
                let task = tokio::spawn(async move {
                    run_port(path.to_str().unwrap(),"test",id,115200,false,rx,&events).await
                });
                assert!(matches!(lines.recv().await,Some((_,_,Event::Opened))));
                output.write_all(&[b'x';1100]).unwrap();
                output.write_all(b"\n\xff\nclean\r\n").unwrap();
                assert!(matches!(lines.recv().await,Some((_,n,Event::Line(line))) if n==id && line=="RX > clean"));
                commands.send("PING".into()).await.unwrap();
                assert!(matches!(lines.recv().await,Some((_,_,Event::Line(line))) if line=="TX > PING"));
                drop(output);
                drop(pair);
                let result = task.await.unwrap();
                assert!(result=="Disconnected" || result.starts_with("Read error"));
            }
        }).await.unwrap();
    }
}
