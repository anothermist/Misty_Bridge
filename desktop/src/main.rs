mod actions;
mod general;
mod home_assistant;
mod pc;
mod serial;

use actions::Action;
use home_assistant::Manager;
use slint::ComponentHandle;
use std::sync::Arc;
use tokio::sync::mpsc;

slint::include_modules!();

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let Some((_instance_lock, general)) = general::General::init()? else {
        return Ok(());
    };
    let ha = Arc::new(Manager::load(general::config_dir())?);

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;

    slint::BackendSelector::new().select()?;
    slint::set_xdg_app_id("net.mistyhome.Bridge")?;
    let tray = BridgeTray::new()?;
    let settings = SettingsWindow::new()?;
    settings.set_app_version(
        env!("CARGO_PKG_VERSION")
            .replace("-pre-alpha", " Pre-Alpha")
            .into(),
    );
    settings.set_app_license(
        if env!("CARGO_PKG_LICENSE").is_empty() {
            "Not specified"
        } else {
            env!("CARGO_PKG_LICENSE")
        }
        .into(),
    );

    let (tx, mut rx) = mpsc::channel::<Action>(64);

    serial::setup(
        &settings,
        runtime.handle().clone(),
        tx.clone(),
        actions::Bindings::load()?,
        general.clone(),
    );

    let sender = tx.clone();
    tray.on_toggle_one(move || {
        let _ = sender.try_send(Action::ToggleLight1);
    });

    tray.on_toggle_two(move || {
        let _ = tx.try_send(Action::ToggleLight2);
    });

    let weak = settings.as_weak();

    let restore_general = general.clone();
    tray.on_open_settings(move || {
        if let Some(window) = weak.upgrade() {
            restore_general.restore(&window);
        }
    });

    tray.on_quit(|| {
        let _ = slint::quit_event_loop();
    });

    let action_ha = ha.clone();
    let action_general = general.clone();

    runtime.spawn(async move {
        while let Some(action) = rx.recv().await {
            let Some(connection) = action_ha.connection() else {
                eprintln!("Home Assistant is disconnected");
                continue;
            };
            let result = match action {
                Action::Disabled => continue,
                Action::ToggleLight1 => connection.toggle(1).await,
                Action::ToggleLight2 => connection.toggle(2).await,
                Action::AllOn => connection.set_power(3, true).await,
                Action::AllOff => connection.set_power(3, false).await,
                Action::Brighter => connection.step_light(true).await,
                Action::Darker => connection.step_light(false).await,
                Action::ToggleAll => connection.toggle(3).await,
                Action::Pc(_) => continue,
            };

            match result {
                Ok(()) => {
                    action_general.play_action();
                    eprintln!("Action completed: {action:?}");
                }
                Err(e) => eprintln!("Action failed: {action:?}: {e}"),
            }
        }
    });

    home_assistant::attach(&settings, &tray, runtime.handle().clone(), ha);

    let _minimize_timer = general.attach(&settings, &tray)?;
    slint::run_event_loop()?;

    Ok(())
}
