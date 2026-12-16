//! Interactive user-only shell, based on Misty Console's PTY backend.
//! No connection to the neuronet command dispatcher.
use crate::SettingsWindow;
use portable_pty::{Child, CommandBuilder, PtySize, native_pty_system};
use slint::{ComponentHandle, Timer, TimerMode};
use slint_term::{Action, Shortcut, TerminalBinding,
    core::{Terminal, TerminalEvent, TerminalSize}, install_window_input};
use std::{cell::RefCell, io::{Read, Write}, rc::Rc,
    sync::{Arc, Mutex, mpsc}, thread, time::Duration};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Session {
    timer: Timer,
    child: Rc<RefCell<Box<dyn Child + Send + Sync>>>,
    binding: Rc<RefCell<TerminalBinding>>,
    input: mpsc::Sender<Vec<u8>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.timer.stop();
        let mut child = self.child.borrow_mut();
        if child.try_wait().ok().flatten().is_none() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub struct Console {
    session: Rc<RefCell<Option<Session>>>,
}

impl Drop for Console {
    fn drop(&mut self) { self.session.borrow_mut().take(); }
}

fn visible(ui: &SettingsWindow) -> bool {
    ui.get_active_page() == 8 && ui.get_console_transport() == 3
}

fn start(ui: &SettingsWindow) -> Result<Session> {
    let size = TerminalSize::new(120, 40);
    let pair = native_pty_system().openpty(PtySize {
        cols: size.cols(), rows: size.rows(), pixel_width: 0, pixel_height: 0,
    })?;
    let mut cmd = CommandBuilder::new("/bin/bash");
    cmd.arg("-i");
    cmd.env("TERM", "xterm-256color");
    cmd.cwd(std::env::var("HOME")?);
    let child = Rc::new(RefCell::new(pair.slave.spawn_command(cmd)?));
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader()?;
    let mut writer = pair.master.take_writer()?;
    let (input_tx, input_rx) = mpsc::channel::<Vec<u8>>();
    let (output_tx, output_rx) = mpsc::sync_channel::<Vec<u8>>(64);
    thread::spawn(move || {
        while let Ok(bytes) = input_rx.recv() {
            if writer.write_all(&bytes).is_err() { break; }
        }
    });
    thread::spawn(move || {
        let mut buffer = [0u8; 8192];
        while let Ok(n) = reader.read(&mut buffer) {
            if n == 0 || output_tx.send(buffer[..n].to_vec()).is_err() { break; }
        }
    });
    let term = Arc::new(Mutex::new(Terminal::new(size)));
    let master = pair.master;
    let tx = input_tx.clone();
    let binding = Rc::new(RefCell::new(TerminalBinding::attach(
        term.clone(), move |action| match action {
            Action::Write(bytes) => { let _ = tx.send(bytes); }
            Action::Resize(size) => {
                let _ = master.resize(PtySize {
                    cols: size.cols(), rows: size.rows(), pixel_width: 0, pixel_height: 0,
                });
            }
            Action::Error(e) => eprintln!("{e}"),
            _ => {}
        },
    )));
    let mut theme = slint_term::Theme::default();
    theme.background = 0x000000;
    theme.background_alpha = 255;
    binding.borrow_mut().set_theme(theme);
    binding.borrow_mut().set_font("JetBrains Mono", 18.0);
    binding.borrow_mut().focus(true);
    ui.set_bash_bands(binding.borrow().model());
    ui.set_bash_ready(true);
    ui.set_bash_error("".into());
    let timer = Timer::default();
    let weak = ui.as_weak();
    let process = child.clone();
    let view = binding.clone();
    let tx = input_tx.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(16), move || {
        let Some(ui) = weak.upgrade() else { return; };
        {
            let mut term = term.lock().unwrap();
            for _ in 0..64 {
                let Ok(bytes) = output_rx.try_recv() else { break; };
                term.feed(&bytes);
            }
            for event in term.drain_events() {
                if let TerminalEvent::Write(bytes) = event { let _ = tx.send(bytes); }
            }
        }
        if ui.get_bash_ready() && process.borrow_mut().try_wait().ok().flatten().is_some() {
            ui.set_bash_ready(false);
            ui.set_bash_error("Shell exited. Press Start to open a new shell.".into());
        }
        let mut view = view.borrow_mut();
        let focused = visible(&ui) && ui.get_bash_ready();
        if view.is_focused() != focused { view.focus(focused); }
        if !visible(&ui) { return; }
        view.fit(ui.get_bash_view_width(), ui.get_bash_view_height(), ui.window().scale_factor());
        view.refresh();
        let (w,h) = view.cell_size();
        ui.set_bash_cell_w(w);
        ui.set_bash_cell_h(h);
    });
    Ok(Session { timer, child, binding, input: input_tx })
}

pub fn attach(ui: &SettingsWindow) -> Console {
    let session: Rc<RefCell<Option<Session>>> = Rc::new(RefCell::new(None));
    // Attach the window input handler lazily, after the settings window is shown.
    let installed = Rc::new(std::cell::Cell::new(false));
    let state = session.clone();
    let weak = ui.as_weak();
    ui.on_bash_start(move || {
        let Some(ui) = weak.upgrade() else { return; };
        if ui.get_bash_ready() || !visible(&ui) { return; }
        state.borrow_mut().take();
        match start(&ui) {
            Ok(shell) => {
                *state.borrow_mut() = Some(shell);
                if !installed.get() {
                    let weak = ui.as_weak();
                    let active = state.clone();
                    install_window_input(ui.window(), move || {
                        let ui = weak.upgrade()?;
                        if visible(&ui) && ui.get_bash_ready() {
                            active.borrow().as_ref().map(|shell| shell.binding.clone())
                        } else { None }
                    });
                    installed.set(true);
                }
            }
            Err(e) => {
                ui.set_bash_ready(false);
                ui.set_bash_error(format!("Terminal error: {e}").into());
            }
        }
    });
    let state = session.clone();
    ui.on_bash_action(move |action| {
        let state = state.borrow();
        let Some(shell) = state.as_ref() else { return; };
        let mut view = shell.binding.borrow_mut();
        view.focus(true);
        let bytes = match action.as_str() {
            "paste" => { view.action(Shortcut::Paste); return; }
            "copy" => { view.action(Shortcut::Copy); return; }
            "clear" => vec![12],
            "interrupt" => vec![3],
            "eof" => vec![4],
            "escape" => vec![27],
            "tab" => vec![9],
            _ => return,
        };
        let _ = shell.input.send(bytes);
    });
    Console { session }
}
