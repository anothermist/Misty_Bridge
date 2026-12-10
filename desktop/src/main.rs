mod actions;
mod home_assistant;
mod pc;
mod serial;

use actions::Action;
use home_assistant::HomeAssistant;
use slint::ComponentHandle;
use std::{fs, sync::Arc, time::Duration};
use tokio::{sync::mpsc, time::sleep};

slint::include_modules!();

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = dirs::config_dir()
        .ok_or("Config directory not found")?
        .join("misty-bridge");

    let token = fs::read_to_string(config.join("token"))?.trim().to_owned();

    let ha = Arc::new(HomeAssistant::new(token)?);

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;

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
    );

    let sender = tx.clone();
    tray.on_toggle_one(move || {
        let _ = sender.try_send(Action::ToggleLight1);
    });

    tray.on_toggle_two(move || {
        let _ = tx.try_send(Action::ToggleLight2);
    });

    let weak = settings.as_weak();

    tray.on_open_settings(move || {
        if let Some(window) = weak.upgrade() {
            let _ = window.show();
        }
    });

    tray.on_quit(|| {
        let _ = slint::quit_event_loop();
    });

    let action_ha = ha.clone();

    runtime.spawn(async move {
        while let Some(action) = rx.recv().await {
            let result = match action {
                Action::Disabled => continue,
                Action::ToggleLight1 => action_ha.toggle(1).await,
                Action::ToggleLight2 => action_ha.toggle(2).await,
                Action::AllOn => action_ha.set_power(3, true).await,
                Action::AllOff => action_ha.set_power(3, false).await,
                Action::Brighter => action_ha.step_light(true).await,
                Action::Darker => action_ha.step_light(false).await,
                Action::ToggleAll => action_ha.toggle(3).await,
                Action::Pc(_) => continue,
            };

            match result {
                Ok(()) => eprintln!("Action completed: {action:?}"),
                Err(e) => eprintln!("Action failed: {action:?}: {e}"),
            }
        }
    });

    let weak = tray.as_weak();

    runtime.spawn(async move {
        loop {
            let one = ha.state(1).await.unwrap_or("Offline");
            let two = ha.state(2).await.unwrap_or("Offline");

            if weak
                .upgrade_in_event_loop(move |tray| {
                    tray.set_light_one(one.into());
                    tray.set_light_two(two.into());
                })
                .is_err()
            {
                break;
            }

            sleep(Duration::from_secs(3)).await;
        }
    });

    tray.show()?;
    slint::run_event_loop()?;

    Ok(())
}
