use crate::{BridgeTray, SettingsWindow};
use serde::{Deserialize, Serialize};
use slint::{CloseRequestResponse, ComponentHandle, Timer, TimerMode};
use std::{
    env, fs,
    fs::{File, OpenOptions, TryLockError},
    io::{self, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const APP_ID: &str = "net.mistyhome.Bridge";
const ICON_STYLES: [&str; 16] = [
    "mono-light",
    "mono-dark",
    "purple",
    "blue",
    "indigo",
    "cyan",
    "teal",
    "green",
    "lime",
    "yellow",
    "orange",
    "red",
    "pink",
    "brown",
    "slate",
    "custom",
];
const ICON_SVGS: [&[u8]; 15] = [
    include_bytes!("../ui/assets/icons/mono-light.svg"),
    include_bytes!("../ui/assets/icons/mono-dark.svg"),
    include_bytes!("../ui/assets/icons/purple.svg"),
    include_bytes!("../ui/assets/icons/blue.svg"),
    include_bytes!("../ui/assets/icons/indigo.svg"),
    include_bytes!("../ui/assets/icons/cyan.svg"),
    include_bytes!("../ui/assets/icons/teal.svg"),
    include_bytes!("../ui/assets/icons/green.svg"),
    include_bytes!("../ui/assets/icons/lime.svg"),
    include_bytes!("../ui/assets/icons/yellow.svg"),
    include_bytes!("../ui/assets/icons/orange.svg"),
    include_bytes!("../ui/assets/icons/red.svg"),
    include_bytes!("../ui/assets/icons/pink.svg"),
    include_bytes!("../ui/assets/icons/brown.svg"),
    include_bytes!("../ui/assets/icons/slate.svg"),
];
const SOUNDS: [&str; 3] = ["Default", "Click", "Chime"];
const AUDIO: [&[u8]; 3] = [
    include_bytes!("../assets/sounds/default.wav"),
    include_bytes!("../assets/sounds/click.wav"),
    include_bytes!("../assets/sounds/chime.wav"),
];
const AUDIO_FILES: [&str; 3] = ["default.wav", "click.wav", "chime.wav"];

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    autostart: bool,
    connect_enabled: bool,
    start_minimized: bool,
    minimize_to_tray: bool,
    close_to_tray: bool,
    startup_delay: u32,
    enable_sounds: bool,
    action_sound: String,
    enable_alarm_sounds: bool,
    alarm_sound: String,
    enable_key_sounds: bool,
    key_sound: String,
    app_icon: String,
    custom_icon: String,
    theme: i32,
    last_tab: i32,
    hidden_tabs: Vec<i32>,
    tray_tabs: Vec<i32>,
    last_ir_view: i32,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            autostart: true,
            connect_enabled: true,
            start_minimized: true,
            minimize_to_tray: true,
            close_to_tray: true,
            startup_delay: 30,
            enable_sounds: true,
            action_sound: "Default".into(),
            enable_alarm_sounds: true,
            alarm_sound: "Default".into(),
            enable_key_sounds: true,
            key_sound: "Click".into(),
            app_icon: "purple".into(),
            custom_icon: String::new(),
            theme: 1,
            last_tab: 0,
            hidden_tabs: Vec::new(),
            tray_tabs: Vec::new(),
            last_ir_view: -1,
        }
    }
}

#[derive(Clone)]
pub struct General {
    path: PathBuf,
    config: Arc<Mutex<Preferences>>,
    audio: mpsc::SyncSender<SoundRequest>,
    alarm_audio: mpsc::Sender<Option<usize>>,
    tray_ready: Arc<AtomicBool>,
}

struct SoundRequest {
    index: usize,
    feedback: Option<slint::Weak<SettingsWindow>>,
}

pub fn config_dir() -> PathBuf {
    dirs::config_dir()
        .expect("Config directory not found")
        .join("Misty/Bridge")
}

pub(crate) fn atomic_write(path: &Path, data: &[u8], mode: u32) -> io::Result<()> {
    let tmp = path.with_extension("misty-tmp");
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&tmp)?;
    let result = (|| {
        f.write_all(data)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn migrate(path: &Path) -> Result<()> {
    let marker = path.join(".migration-v1");
    if marker.exists() {
        return Ok(());
    }
    let old = dirs::config_dir()
        .ok_or("Config directory not found")?
        .join("misty-bridge");
    for name in [
        "actions.json",
        "key-modes.json",
        "serial-port",
        "token",
        "settings.json",
    ] {
        let source = old.join(name);
        let dest = path.join(name);
        if source.is_file() && !dest.exists() {
            atomic_write(&dest, &fs::read(&source)?, 0o600)?;
        }
    }
    atomic_write(&marker, b"1\n", 0o600)?;
    Ok(())
}

fn icon_index(style: &str) -> usize {
    ICON_STYLES.iter().position(|v| *v == style).unwrap_or(2)
}

fn tray_index(p: &Preferences) -> usize {
    icon_index(&p.app_icon)
}

fn icon_name(p: &Preferences) -> String {
    format!("{APP_ID}-{}", ICON_STYLES[icon_index(&p.app_icon)])
}

fn launcher_icon_path(p: &Preferences) -> Result<PathBuf> {
    if p.app_icon == "custom" {
        return Ok(PathBuf::from(&p.custom_icon));
    }

    Ok(dirs::data_dir()
        .ok_or("Data directory not found")?
        .join("icons/hicolor/scalable/apps")
        .join(format!("{}.svg", icon_name(p))))
}

fn custom_image(p: &Preferences) -> slint::Image {
    slint::Image::load_from_path(Path::new(&p.custom_icon)).unwrap_or_default()
}

fn apply_tray_icon(tray: &BridgeTray, p: &Preferences) {
    if p.app_icon == "custom" {
        tray.set_custom_icon(custom_image(p));
    }

    tray.set_icon_style(tray_index(p) as i32);
}

fn import_custom_icon(source: &Path) -> Result<PathBuf> {
    use std::hash::{Hash, Hasher};

    let ext = source
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if ext != "png" && ext != "svg" {
        return Err("Select a PNG or SVG image".into());
    }

    if fs::metadata(source)?.len() > 8 * 1024 * 1024 {
        return Err("Icon exceeds 8 MiB".into());
    }

    slint::Image::load_from_path(source).map_err(|_| "Invalid image")?;

    let bytes = fs::read(source)?;
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hash);

    let dir = config_dir().join("custom-icons");
    fs::create_dir_all(&dir)?;

    let dest = dir.join(format!("{:016x}.{ext}", hash.finish()));

    atomic_write(&dest, &bytes, 0o644)?;
    Ok(dest)
}

fn sync_launcher(p: &Preferences) -> Result<()> {
    let data = dirs::data_dir().ok_or("Data directory not found")?;
    let dest = launcher_icon_path(p)?;

    if p.app_icon != "custom" {
        fs::create_dir_all(dest.parent().ok_or("Invalid icon path")?)?;

        let svg = ICON_SVGS[icon_index(&p.app_icon)];

        if fs::read(&dest).ok().as_deref() != Some(svg) {
            atomic_write(&dest, svg, 0o644)?;
        }
    }

    let icon = dest.display();
    let applications = data.join("applications");
    fs::create_dir_all(&applications)?;
    let path = applications.join(format!("{APP_ID}.desktop"));
    let quoted = quoted_executable()?;
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=Misty Bridge\nComment=Hardware and home automation bridge\nExec=\"{quoted}\" --show\nIcon={icon}\nTerminal=false\nStartupNotify=false\nStartupWMClass={APP_ID}\nCategories=Utility;\n"
    );
    if fs::read_to_string(&path).ok().as_deref() != Some(entry.as_str()) {
        atomic_write(&path, entry.as_bytes(), 0o644)?;
    }
    Ok(())
}

fn desktop_path() -> Result<PathBuf> {
    Ok(dirs::config_dir()
        .ok_or("Config directory not found")?
        .join("autostart/misty-bridge.desktop"))
}

fn quoted_executable() -> Result<String> {
    let executable = env::current_exe()?;
    let raw = executable.to_str().ok_or("Executable path is not UTF-8")?;
    if raw.contains(['\n', '\r']) {
        return Err("Unsupported executable path".into());
    }
    // Exec quoting, field-code escaping, then Desktop Entry string escaping.
    let mut quoted = String::new();
    for c in raw.chars() {
        match c {
            '%' => quoted.push_str("%%"),
            '\\' | '"' | '$' | '`' => {
                quoted.push('\\');
                quoted.push(c);
            }
            _ => quoted.push(c),
        }
    }
    let quoted = quoted.replace('\\', "\\\\");
    Ok(quoted)
}

fn sync_autostart(p: &Preferences) -> Result<()> {
    let path = desktop_path()?;
    if !p.autostart {
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        return Ok(());
    }
    let quoted = quoted_executable()?;
    let icon_path = launcher_icon_path(p)?;
    let icon = icon_path.display();
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=Misty Bridge\nExec=\"{quoted}\" --autostart\nIcon={icon}\nTerminal=false\nStartupNotify=false\nX-GNOME-Autostart-enabled=true\n"
    );
    fs::create_dir_all(path.parent().ok_or("Invalid autostart path")?)?;
    if fs::read_to_string(&path).ok().as_deref() != Some(entry.as_str()) {
        atomic_write(&path, entry.as_bytes(), 0o600)?;
    }
    Ok(())
}

fn watcher_owner() -> Option<String> {
    let output = Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--timeout",
            "2",
            "--dest",
            "org.freedesktop.DBus",
            "--object-path",
            "/org/freedesktop/DBus",
            "--method",
            "org.freedesktop.DBus.GetNameOwner",
            "org.kde.StatusNotifierWatcher",
        ])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn play(path: &Path) -> bool {
    // Reuse the desktop audio stack. No additional Rust dependencies.
    for program in ["paplay", "pw-play", "aplay"] {
        if Command::new(program)
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            return true;
        }
    }
    false
}

impl General {
    pub fn init() -> Result<Option<(File, Self)>> {
        let path = config_dir();
        fs::create_dir_all(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path.join(".instance.lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                if env::args().any(|arg| arg == "--show") {
                    fs::write(path.join(".show-request"), b"1")?;
                }
                eprintln!("Misty Bridge is already running");
                return Ok(None);
            }
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
        migrate(&path)?;
        let mut config: Preferences = match fs::read(path.join("settings.json")) {
            Ok(data) => serde_json::from_slice(&data)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Preferences::default(),
            Err(e) => return Err(e.into()),
        };
        config.startup_delay = config.startup_delay.min(300);
        if !SOUNDS.contains(&config.action_sound.as_str()) {
            config.action_sound = "Default".into();
        }
        if !SOUNDS.contains(&config.alarm_sound.as_str()) {
            config.alarm_sound = "Default".into();
        }
        if !SOUNDS.contains(&config.key_sound.as_str()) {
            config.key_sound = "Click".into();
        }
        if !ICON_STYLES.contains(&config.app_icon.as_str())
            || (config.app_icon == "custom" && !Path::new(&config.custom_icon).is_file())
        {
            config.app_icon = "purple".into();
        }

        atomic_write(
            &path.join("settings.json"),
            &serde_json::to_vec_pretty(&config)?,
            0o600,
        )?;
        sync_launcher(&config)?;
        sync_autostart(&config)?;
        if env::args().any(|arg| arg == "--autostart") {
            if !config.autostart {
                return Ok(None);
            }
            thread::sleep(Duration::from_secs(config.startup_delay.into()));
        }

        let audio_path = path.join("sounds");
        fs::create_dir_all(&audio_path)?;
        for (index, data) in AUDIO.iter().enumerate() {
            let dest = audio_path.join(AUDIO_FILES[index]);
            if fs::read(&dest).ok().as_deref() != Some(*data) {
                atomic_write(&dest, data, 0o600)?;
            }
        }
        // Each physical buzzer pulse starts the selected WAV; do not queue old pulses.
        let (alarm_audio, alarm_requests) = mpsc::channel::<Option<usize>>();
        let alarm_path = audio_path.clone();
        thread::spawn(move || {
            let mut child: Option<std::process::Child> = None;
            loop {
                match alarm_requests.recv_timeout(Duration::from_millis(100)) {
                    Ok(index) => {
                        if let Some(mut old) = child.take() { let _ = old.kill(); let _ = old.wait(); }
                        let Some(index) = index else { continue; };
                        let path = alarm_path.join(AUDIO_FILES[index]);
                        child = ["paplay", "pw-play", "aplay"].into_iter().find_map(|program| {
                            Command::new(program).arg(&path).stdin(Stdio::null())
                                .stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()
                        });
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if child.as_mut().is_some_and(|p| p.try_wait().ok().flatten().is_some()) { child = None; }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        if let Some(mut old) = child.take() { let _ = old.kill(); let _ = old.wait(); }
                        break;
                    }
                }
            }
        });
        let (audio, requests) = mpsc::sync_channel::<SoundRequest>(8);
        thread::spawn(move || {
            while let Ok(request) = requests.recv() {
                let ok = play(&audio_path.join(AUDIO_FILES[request.index]));
                if !ok {
                    eprintln!("Sound playback failed: paplay, pw-play or aplay required");
                }
                if let Some(weak) = request.feedback {
                    let _ = weak.upgrade_in_event_loop(move |window| {
                        window.set_general_status(
                            if ok {
                                ""
                            } else {
                                "Sound playback failed: check paplay, pw-play or aplay"
                            }
                            .into(),
                        );
                    });
                }
            }
        });
        Ok(Some((
            lock,
            Self {
                path,
                config: Arc::new(Mutex::new(config)),
                audio,
                alarm_audio,
                tray_ready: Arc::new(AtomicBool::new(false)),
            },
        )))
    }

    pub fn connect_enabled(&self) -> bool {
        self.get().connect_enabled
    }

    pub fn set_connect_enabled(&self, enabled: bool) -> Result<()> {
        let mut p = self.get();
        p.connect_enabled = enabled;
        self.save(p)
    }

    fn render_tabs(&self, w: &SettingsWindow, tray: &BridgeTray) {
        let p = self.get();
        let names = ["General", "IR Remote", "RF 315/433", "Scripts", "Macros", "Schedule", "Home Assistant", "Neuronets", "Console", "Sensors", "Cameras", "Peripherals", "Information"];
        let mut shown = Vec::new();
        let mut visible = Vec::new();
        let mut shortcuts = Vec::new();
        let mut indices = Vec::new();
        let mut titles = Vec::<slint::SharedString>::new();
        for (i, name) in names.iter().enumerate() {
            let index = i as i32;
            let page = w.invoke_tab_page(index);
            let show = i == 0 || !p.hidden_tabs.contains(&page);
            let shortcut = i == 0 || p.tray_tabs.contains(&page);
            visible.push(show);
            shortcuts.push(shortcut);
            if show { shown.push(index); }
            if shortcut && i != 0 {
                indices.push(index);
                titles.push((*name).into());
            }
        }
        w.set_tab_visible(slint::ModelRc::new(slint::VecModel::from(visible)));
        w.set_tab_shortcut(slint::ModelRc::new(slint::VecModel::from(shortcuts)));
        w.set_visible_tabs(slint::ModelRc::new(slint::VecModel::from(shown)));
        tray.set_tab_indices(slint::ModelRc::new(slint::VecModel::from(indices)));
        tray.set_tab_labels(slint::ModelRc::new(slint::VecModel::from(titles)));
    }

    fn get(&self) -> Preferences {
        self.config.lock().unwrap().clone()
    }

    fn save(&self, next: Preferences) -> Result<()> {
        let mut current = self.config.lock().unwrap();
        let previous = current.clone();
        atomic_write(
            &self.path.join("settings.json"),
            &serde_json::to_vec_pretty(&next)?,
            0o600,
        )?;
        if (next.autostart != previous.autostart
            || next.app_icon != previous.app_icon
            || next.custom_icon != previous.custom_icon)
            && let Err(e) = sync_launcher(&next).and_then(|_| sync_autostart(&next)) {
                let _ = sync_launcher(&previous);
                let _ = sync_autostart(&previous);
                atomic_write(
                    &self.path.join("settings.json"),
                    &serde_json::to_vec_pretty(&previous)?,
                    0o600,
                )?;
                return Err(e);
            }
        *current = next;
        Ok(())
    }

    fn populate(&self, window: &SettingsWindow) {
        let p = self.get();
        window.set_general_theme(1);
        window.set_general_autostart(p.autostart);
        window.set_general_start_minimized(p.start_minimized);
        window.set_general_minimize_to_tray(p.minimize_to_tray);
        window.set_general_close_to_tray(p.close_to_tray);
        window.set_general_delay(p.startup_delay as i32);
        window.set_general_delay_text(p.startup_delay.to_string().into());
        if p.app_icon == "custom" {
            window.set_general_custom_icon(custom_image(&p));
        }
        window.set_general_app_icon(icon_index(&p.app_icon) as i32);
        window.set_general_alarm_sounds(p.enable_alarm_sounds);
        window.set_general_alarm_sound(
            SOUNDS.iter().position(|v| *v == p.alarm_sound.as_str()).unwrap_or(0) as i32,
        );
        window.set_general_key_sounds(p.enable_key_sounds);
        window.set_general_key_sound(
            SOUNDS
                .iter()
                .position(|v| *v == p.key_sound.as_str())
                .unwrap_or(1) as i32,
        );
        window.set_general_sounds(p.enable_sounds);
        window.set_general_sound(
            SOUNDS
                .iter()
                .position(|v| *v == p.action_sound.as_str())
                .unwrap_or(0) as i32,
        );
    }

    fn save_ui(&self, window: &SettingsWindow, update_delay_text: bool) {
        let p = Preferences {
            autostart: window.get_general_autostart(),
            connect_enabled: self.get().connect_enabled,
            start_minimized: window.get_general_start_minimized(),
            minimize_to_tray: window.get_general_minimize_to_tray(),
            close_to_tray: window.get_general_close_to_tray(),
            startup_delay: window.get_general_delay().clamp(0, 300) as u32,
            custom_icon: self.get().custom_icon,
            theme: 1,
            last_tab: window.get_active_page(),
            hidden_tabs: self.get().hidden_tabs,
            tray_tabs: self.get().tray_tabs,
            last_ir_view: window.get_ir_view(),
            app_icon: ICON_STYLES
                .get(window.get_general_app_icon() as usize)
                .unwrap_or(&ICON_STYLES[2])
                .to_string(),
            enable_alarm_sounds: window.get_general_alarm_sounds(),
            alarm_sound: SOUNDS
                .get(window.get_general_alarm_sound() as usize)
                .unwrap_or(&SOUNDS[0])
                .to_string(),
            enable_key_sounds: window.get_general_key_sounds(),
            key_sound: SOUNDS
                .get(window.get_general_key_sound() as usize)
                .unwrap_or(&SOUNDS[1])
                .to_string(),
            enable_sounds: window.get_general_sounds(),
            action_sound: SOUNDS
                .get(window.get_general_sound() as usize)
                .unwrap_or(&SOUNDS[0])
                .to_string(),
        };
        match self.save(p) {
            Ok(()) => {
                if update_delay_text {
                    window.set_general_delay_text(self.get().startup_delay.to_string().into());
                }
                window.set_general_status("".into());
            }
            Err(e) => {
                self.populate(window);
                window.set_general_status(format!("Save failed: {e}").into());
            }
        }
    }

    pub fn play_key(&self) {
        self.stop_alarm_audio();
        crate::serial::alarm_link::stop_all();
        let p = self.get();
        if p.enable_key_sounds {
            let index = SOUNDS
                .iter()
                .position(|v| *v == p.key_sound.as_str())
                .unwrap_or(1);
            let _ = self.audio.try_send(SoundRequest {
                index,
                feedback: None,
            });
        }
    }

    pub fn play_alarm_pulse(&self) {
        let p = self.get();
        if p.enable_alarm_sounds {
            let index = SOUNDS.iter().position(|v| *v == p.alarm_sound.as_str()).unwrap_or(0);
            let _ = self.alarm_audio.send(Some(index));
        }
    }

    pub fn stop_alarm_audio(&self) {
        let _ = self.alarm_audio.send(None);
    }

    pub fn play_action(&self) {
        let p = self.get();
        if p.enable_sounds {
            let index = SOUNDS
                .iter()
                .position(|v| *v == p.action_sound.as_str())
                .unwrap_or(0);
            let _ = self.audio.try_send(SoundRequest {
                index,
                feedback: None,
            });
        }
    }

    pub fn restore(&self, window: &SettingsWindow) {
        let _ = window.show();
        window.window().set_minimized(false);
    }

    fn minimize(&self, window: &SettingsWindow) {
        if self.get().minimize_to_tray && self.tray_ready.load(Ordering::Acquire) {
            let _ = window.hide();
        } else {
            window.window().set_minimized(true);
        }
    }

    pub fn attach(&self, window: &SettingsWindow, tray: &BridgeTray) -> Result<Timer> {
        let sound_general = self.clone();
        window.on_play_key_sound(move || sound_general.play_key());
        self.populate(window);
        let saved_view = self.get();
        self.render_tabs(window, tray);
        let last = saved_view.last_tab;
        window.set_active_page(if (0..13).any(|i| window.invoke_tab_page(i) == last)
            && !saved_view.hidden_tabs.contains(&last) { last } else { 0 });
        let owner = self.clone();
        let ui = window.as_weak();
        let menu = tray.as_weak();
        window.on_configure_tab(move |index, shortcut, enabled| {
            let (Some(w), Some(t)) = (ui.upgrade(), menu.upgrade()) else { return };
            if !(1..13).contains(&index) { return; }
            let page = w.invoke_tab_page(index);
            let mut p = owner.get();
            let list = if shortcut { &mut p.tray_tabs } else { &mut p.hidden_tabs };
            list.retain(|id| *id != page);
            if enabled == shortcut { list.push(page); }
            if let Err(e) = owner.save(p) { w.set_general_status(e.to_string().into()); }
            owner.render_tabs(&w, &t);
        });
        window.set_ir_view(saved_view.last_ir_view.clamp(-1, 3));
        apply_tray_icon(tray, &self.get());
        window.set_general_status("".into());

        let g = self.clone();
        let weak = window.as_weak();
        let icon_tray = tray.as_weak();

        window.on_choose_custom_icon(move || {
            let Some(w) = weak.upgrade() else {
                return;
            };

            let selected = rfd::FileDialog::new()
                .set_title("Select custom icon")
                .add_filter("Images", &["png", "svg"])
                .pick_file();

            let Some(source) = selected else {
                g.populate(&w);
                return;
            };

            let result = (|| -> Result<()> {
                let dest = import_custom_icon(&source)?;
                let mut next = g.get();

                next.app_icon = "custom".into();
                next.custom_icon = dest.to_string_lossy().into_owned();

                g.save(next)
            })();

            g.populate(&w);

            match result {
                Ok(()) => {
                    if let Some(t) = icon_tray.upgrade() {
                        apply_tray_icon(&t, &g.get());
                    }
                    w.set_general_status("".into());
                }
                Err(e) => {
                    w.set_general_status(format!("Icon error: {e}").into());
                }
            }
        });

        let g = self.clone();
        let weak = window.as_weak();
        let icon_tray = tray.as_weak();
        window.on_save_general(move || {
            if let Some(w) = weak.upgrade() {
                g.save_ui(&w, false);
                if let Some(t) = icon_tray.upgrade() {
                    apply_tray_icon(&t, &g.get());
                }
            }
        });
        let g = self.clone();
        let weak = window.as_weak();
        window.on_edit_delay(move |text, finish| {
            if let Some(w) = weak.upgrade() {
                match text.trim().parse::<i32>() {
                    Ok(value) if (0..=300).contains(&value) => {
                        w.set_general_delay(value);
                        g.save_ui(&w, finish);
                    }
                    _ => {
                        if finish {
                            w.set_general_delay_text(g.get().startup_delay.to_string().into());
                        }
                        w.set_general_status("Enter a delay from 0 to 300 seconds".into());
                    }
                }
            }
        });
        let g = self.clone();
        let weak = window.as_weak();
        window.on_adjust_delay(move |delta| {
            if let Some(w) = weak.upgrade() {
                w.set_general_delay((g.get().startup_delay as i32 + delta).clamp(0, 300));
                g.save_ui(&w, true);
            }
        });
        let g = self.clone();
        let weak = window.as_weak();
        window.on_test_alarm_sound(move || {
            if let Some(w) = weak.upgrade() {
                g.stop_alarm_audio();
                crate::serial::alarm_link::stop_all();
                let index = (w.get_general_alarm_sound() as usize).min(SOUNDS.len() - 1);
                match g.audio.try_send(SoundRequest {
                    index,
                    feedback: Some(w.as_weak()),
                }) {
                    Ok(()) => w.set_general_status("".into()),
                    Err(e) => w.set_general_status(format!("Sound test failed: {e}").into()),
                }
            }
        });
        let g = self.clone();
        let weak = window.as_weak();
        window.on_test_sound(move |key_sound| {
            if let Some(w) = weak.upgrade() {
                let selected = if key_sound {
                    w.get_general_key_sound()
                } else {
                    w.get_general_sound()
                };
                let index = (selected as usize).min(SOUNDS.len() - 1);
                match g.audio.try_send(SoundRequest {
                    index,
                    feedback: Some(w.as_weak()),
                }) {
                    Ok(()) => w.set_general_status("".into()),
                    Err(e) => w.set_general_status(format!("Sound test failed: {e}").into()),
                }
            }
        });
        let g = self.clone();
        let weak = window.as_weak();
        window.on_minimize_general(move || {
            if let Some(w) = weak.upgrade() {
                g.minimize(&w);
            }
        });
        let g = self.clone();
        window.window().on_close_requested(move || {
            if !(g.get().close_to_tray && g.tray_ready.load(Ordering::Acquire)) {
                let _ = slint::quit_event_loop();
            }
            CloseRequestResponse::HideWindow
        });

        // The watcher may not be running yet after graphical login.
        let mut owner = watcher_owner();
        let ready = if owner.is_some() {
            match tray.show() {
                Ok(()) => true,
                Err(e) => {
                    eprintln!("Tray registration failed: {e}");
                    owner = None;
                    false
                }
            }
        } else {
            false
        };
        self.tray_ready.store(ready, Ordering::Release);
        let p = self.get();
        let show_requested = env::args().any(|arg| arg == "--show");
        if show_requested || !ready || !p.start_minimized || !p.minimize_to_tray {
            window.show()?;
            if !show_requested && ready && p.start_minimized && !p.minimize_to_tray {
                window.window().set_minimized(true);
            }
        }
        if !ready {
            window.set_general_status("System tray not ready; retrying".into());
        }

        let g = self.clone();
        let weak = window.as_weak();
        let tray_weak = tray.as_weak();
        thread::spawn(move || {
            loop {
                thread::sleep(Duration::from_secs(2));
                let current = watcher_owner();
                if current == owner && (current.is_none() || g.tray_ready.load(Ordering::Acquire)) {
                    continue;
                }
                owner = current.clone();
                let g = g.clone();
                let weak = weak.clone();
                let tray_weak = tray_weak.clone();
                if slint::invoke_from_event_loop(move || {
                    if let (Some(w), Some(t)) = (weak.upgrade(), tray_weak.upgrade()) {
                        if current.is_some() {
                            let _ = t.hide();
                            let ready = t.show().is_ok();
                            g.tray_ready.store(ready, Ordering::Release);
                            if !ready {
                                let _ = w.show();
                            }
                            w.set_general_status(
                                if ready {
                                    "System tray ready"
                                } else {
                                    "Tray registration failed; retrying"
                                }
                                .into(),
                            );
                        } else {
                            g.tray_ready.store(false, Ordering::Release);
                            let _ = w.show();
                            let _ = t.hide();
                            w.set_general_status("System tray not ready; retrying".into());
                        }
                    }
                })
                .is_err()
                {
                    break;
                }
            }
        });

        // Native minimize detection works where the compositor exposes it.
        // On Wayland, the explicit Minimize button and close-to-tray work instead.
        let timer = Timer::default();
        let g = self.clone();
        let weak = window.as_weak();
        timer.start(TimerMode::Repeated, Duration::from_millis(250), move || {
            if let Some(w) = weak.upgrade() {
                let mut p = g.get();
                let tab = w.get_active_page();
                let ir = w.get_ir_view();
                if p.last_tab != tab || p.last_ir_view != ir {
                    p.last_tab = tab;
                    p.last_ir_view = ir;
                    if let Err(e) = g.save(p) { eprintln!("Navigation save failed: {e}"); }
                }
                if fs::remove_file(g.path.join(".show-request")).is_ok() {
                    g.restore(&w);
                    return;
                }
                if g.get().minimize_to_tray
                    && g.tray_ready.load(Ordering::Acquire)
                    && w.window().is_minimized()
                {
                    let _ = w.hide();
                    w.window().set_minimized(false);
                }
            }
        });
        Ok(timer)
    }
}

#[cfg(test)]
mod sound_preferences_tests {
    use super::*;

    #[test]
    fn legacy_sound_settings_keep_action_choice() {
        let p: Preferences =
            serde_json::from_str(r#"{"enable_sounds":false,"action_sound":"Chime"}"#).unwrap();
        assert!(!p.enable_sounds);
        assert_eq!(p.action_sound, "Chime");
        assert!(p.enable_key_sounds);
        assert_eq!(p.key_sound, "Click");
    }

    #[test]
    fn independent_sound_settings_round_trip() {
        for action in [false, true] {
            for key in [false, true] {
                let p = Preferences {
                    enable_sounds: action,
                    enable_key_sounds: key,
                    action_sound: "Chime".into(),
                    key_sound: "Default".into(),
                    ..Preferences::default()
                };
                let restored: Preferences =
                    serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
                assert_eq!(restored.enable_sounds, action);
                assert_eq!(restored.enable_key_sounds, key);
                assert_eq!(restored.action_sound, "Chime");
                assert_eq!(restored.key_sound, "Default");
            }
        }
    }
}
