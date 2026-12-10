mod home_assistant;
mod serial;

use home_assistant::HomeAssistant;
use slint::ComponentHandle;
use std::{fs, time::Duration};
use tokio::{sync::mpsc, time::timeout};

slint::include_modules!();

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = dirs::config_dir()
        .ok_or("Config directory not found")?
        .join("home-assistant-bridge");

    let token = fs::read_to_string(config.join("token"))?.trim().to_owned();

    let ha = HomeAssistant::new(token)?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;

    let tray = BridgeTray::new()?;
    let settings = SettingsWindow::new()?;
    serial::setup(&settings, runtime.handle().clone());

    let (tx, mut rx) = mpsc::channel::<u8>(1);

    let sender = tx.clone();
    tray.on_toggle_one(move || {
        let _ = sender.try_send(1);
    });

    tray.on_toggle_two(move || {
        let _ = tx.try_send(2);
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

            match timeout(Duration::from_secs(3), rx.recv()).await {
                Ok(Some(mask)) => {
                    if let Err(e) = ha.toggle(mask).await {
                        eprintln!("Toggle failed: {e}");
                    }
                }
                Ok(None) => break,
                Err(_) => {}
            }
        }
    });

    tray.show()?;
    slint::run_event_loop()?;

    Ok(())
}
