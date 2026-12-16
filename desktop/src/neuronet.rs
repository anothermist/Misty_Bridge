use crate::{NeuronetRow, SettingsWindow, general};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::{cell::RefCell, fs, net::SocketAddr, rc::Rc};

const BAUD_RATES: [u32; 30] = [
    50, 75, 110, 134, 150, 200, 300, 600, 1200, 1800, 2400, 4800, 9600, 19200, 38400, 57600,
    115200, 230400, 460800, 500000, 576000, 921600, 1000000, 1152000, 1500000, 2000000, 2500000,
    3000000, 3500000, 4000000,
];

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Transport {
    Api { address: String, path: String },
    Serial { port: String, baud: u32 },
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    #[serde(default = "enabled_default")]
    enabled: bool,
    name: String,
    #[serde(flatten)]
    transport: Transport,
}

fn enabled_default() -> bool { true }

impl Entry {
    fn endpoint(&self) -> String {
        match &self.transport {
            Transport::Api { address, path } => format!("http://{address}{path}"),
            Transport::Serial { port, baud } => format!("{port} @ {baud}"),
        }
    }

    fn validate(&self) -> Result<(), String> {
        match &self.transport {
            Transport::Api { address, path } => {
                let addr = address
                    .parse::<SocketAddr>()
                    .map_err(|_| "Invalid API address")?;

                if addr.port() == 0
                    || !path.starts_with('/')
                    || path.chars().any(char::is_whitespace)
                {
                    return Err("Invalid API settings".into());
                }
            }

            Transport::Serial { port, baud } => {
                if port.is_empty() || *baud == 0 {
                    return Err("Invalid serial settings".into());
                }
            }
        }

        Ok(())
    }
}

fn refresh(w: &SettingsWindow, entries: &[Entry]) {
    w.set_neuronet_rows(ModelRc::new(VecModel::from(
        entries
            .iter()
            .map(|e| NeuronetRow {
                enabled: e.enabled,
                status: if e.enabled { "Checking..." } else { "Disabled" }.into(),
                kind: match &e.transport {
                    Transport::Api { .. } => "API".into(),
                    Transport::Serial { .. } => "Serial".into(),
                },
                name: e.name.as_str().into(),
                endpoint: e.endpoint().into(),
                api_host: match &e.transport {
                    Transport::Api { address, .. } =>
                        address.rsplit_once(':')
                            .map_or(address.as_str(), |(host, _)| host).into(),
                    _ => "".into(),
                },
                api_port: match &e.transport {
                    Transport::Api { address, .. } =>
                        address.rsplit_once(':')
                            .map_or("", |(_, port)| port).into(),
                    _ => "".into(),
                },
                api_path: match &e.transport {
                    Transport::Api { path, .. } => path.as_str().into(),
                    _ => "".into(),
                },
            })
            .collect::<Vec<_>>(),
    )));
    crate::neuronet_chat::refresh(w);
}

fn selected(w: &SettingsWindow, api: bool) -> Result<Entry, String> {
    let entry = if api {
        Entry {
            enabled: true,
            name: w.get_api_name().trim().to_owned(),
            transport: Transport::Api {
                address: format!("{}:{}", w.get_api_host().trim(), w.get_api_port().trim()),
                path: w.get_api_path().trim().to_owned(),
            },
        }
    } else {
        let port = w
            .get_serial_ports()
            .row_data(w.get_neuronet_port_index() as usize)
            .ok_or("Select a serial port")?;

        let baud = *BAUD_RATES
            .get(w.get_neuronet_baud_index() as usize)
            .ok_or("Select a baud rate")?;

        Entry {
            enabled: true,
            name: w.get_serial_name().trim().to_owned(),
            transport: Transport::Serial {
                port: port.to_string(),
                baud,
            },
        }
    };

    entry.validate()?;
    Ok(entry)
}

fn load(path: &std::path::Path) -> Result<Vec<Entry>, Box<dyn std::error::Error>> {
    let data = match fs::read(path) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };

    let value: serde_json::Value = serde_json::from_slice(&data)?;

    if value.is_array() {
        return Ok(serde_json::from_value(value)?);
    }

    // Preserve legacy configuration.
    let mut entries = Vec::new();

    if let Some(address) = value["http_bind"].as_str() {
        entries.push(Entry {
            enabled: true,
            name: "API".into(),
            transport: Transport::Api {
                address: address.into(),
                path: "/command".into(),
            },
        });
    }

    if let Some(port) = value["serial_port"].as_str().filter(|p| !p.is_empty()) {
        entries.push(Entry {
            enabled: true,
            name: "Serial".into(),
            transport: Transport::Serial {
                port: port.into(),
                baud: value["baud_rate"].as_u64().unwrap_or(115200) as u32,
            },
        });
    }

    Ok(entries)
}


fn clear_form(w: &SettingsWindow) {
    w.set_neuronet_adding(false);
    w.set_neuronet_edit_target("".into());
    w.set_api_name("".into());
    w.set_api_host("127.0.0.1".into());
    w.set_api_port("8080".into());
    w.set_api_path("/v1/models".into());
}

pub fn attach(
    w: &SettingsWindow,
    changed: std::sync::Arc<tokio::sync::Notify>,
) -> Result<(), Box<dyn std::error::Error>> {
    let path = general::config_dir().join("neuronet.json");
    let entries = Rc::new(RefCell::new(load(&path)?));

    w.set_neuronet_baud_options(ModelRc::new(VecModel::from(
        BAUD_RATES.iter()
            .map(|n| SharedString::from(n.to_string()))
            .collect::<Vec<_>>(),
    )));

    refresh(w, &entries.borrow());
    clear_form(w);

    let state = entries.clone();
    let weak = w.as_weak();

    let save = Rc::new(move |next: Vec<Entry>| -> bool {
        let Some(w) = weak.upgrade() else { return false; };

        let result = (|| -> Result<(), Box<dyn std::error::Error>> {
            general::atomic_write(
                &path, &serde_json::to_vec_pretty(&next)?, 0o600
            )?;
            Ok(())
        })();

        match result {
            Ok(()) => {
                *state.borrow_mut() = next.clone();
                refresh(&w, &next);
                w.set_neuronet_status("".into());
                changed.notify_one();
                true
            }
            Err(e) => {
                w.set_neuronet_status(format!("Save failed: {e}").into());
                false
            }
        }
    });

    let weak = w.as_weak();
    let state = entries.clone();
    let persist = save.clone();

    w.on_neuronet_submit(move |api, add| {
        let Some(w) = weak.upgrade() else { return; };
        if !add || !api { return; }

        let mut entry = match selected(&w, true) {
            Ok(entry) => entry,
            Err(e) => {
                w.set_neuronet_status(e.into());
                return;
            }
        };

        if entry.name.is_empty() {
            w.set_neuronet_status("Enter a name".into());
            return;
        }

        let mut next = state.borrow().clone();
        let target = w.get_neuronet_edit_target();

        let index = next.iter()
            .position(|e| e.endpoint() == target.as_str());

        if !target.is_empty() && index.is_none() {
            w.set_neuronet_status("Connection no longer exists".into());
            return;
        }

        if next.iter().enumerate().any(|(i, e)| {
            Some(i) != index &&
            (e.name == entry.name || e.endpoint() == entry.endpoint())
        }) {
            w.set_neuronet_status("Connection already exists".into());
            return;
        }

        if let Some(i) = index {
            entry.enabled = next[i].enabled;
            next[i] = entry;
        } else {
            next.push(entry);
        }

        if persist(next) {
            clear_form(&w);
        }
    });

    let weak = w.as_weak();
    let state = entries.clone();

    w.on_neuronet_edit(move |index| {
        let Some(w) = weak.upgrade() else { return; };
        let entries = state.borrow();
        let Some(entry) = entries.get(index as usize) else { return; };

        let Transport::Api { address, path } = &entry.transport else {
            return;
        };

        let Ok(addr) = address.parse::<SocketAddr>() else { return; };

        w.set_neuronet_edit_target(entry.endpoint().into());
        w.set_api_name(entry.name.clone().into());
        w.set_api_host(match addr {
            SocketAddr::V4(a) => a.ip().to_string(),
            SocketAddr::V6(a) => format!("[{}]", a.ip()),
        }.into());
        w.set_api_port(addr.port().to_string().into());
        w.set_api_path(path.clone().into());
        w.set_neuronet_status("".into());
    });

    let state = entries.clone();
    let persist = save.clone();

    w.on_neuronet_toggle(move |index, enabled| {
        let mut next = state.borrow().clone();
        if let Some(entry) = next.get_mut(index as usize) {
            entry.enabled = enabled;
            persist(next);
        }
    });

    let weak = w.as_weak();

    w.on_neuronet_row(move |index, remove| {
        if !remove { return; }

        let mut next = entries.borrow().clone();

        if index < 0 || index as usize >= next.len() {
            return;
        }

        let endpoint = next.remove(index as usize).endpoint();

        if save(next)
            && let Some(w) = weak.upgrade()
                && w.get_neuronet_edit_target().as_str() == endpoint.as_str() {
                    clear_form(&w);
                }
    });

    Ok(())
}

fn display_name(id: &str) -> String {
    if id.starts_with("palette-rp-4b") {
        return "Palette RP 4B".into();
    }

    id.chars()
        .filter(|c| c.is_ascii() && !c.is_ascii_control())
        .take(32)
        .collect()
}

async fn probe(
    client: &reqwest::Client,
    entry: &Entry,
) -> Option<String> {
    if !entry.enabled {
        return None;
    }

    let Transport::Api { address, path } = &entry.transport else {
        return None;
    };

    let addr = address.parse::<SocketAddr>().ok()?;

    match path.trim_end_matches('/') {
        "/v1/models" | "/v1/chat/completions" => {}
        _ => return None,
    }

    let response: serde_json::Value = client
        .get(format!("http://{addr}/v1/models"))
        .send().await.ok()?
        .error_for_status().ok()?
        .json().await.ok()?;

    let id = response["data"].as_array()?
        .iter()
        .find_map(|model| model["id"].as_str())?;

    let name = display_name(id);

    if name.trim().is_empty() {
        return None;
    }

    Some(
        format!("{} {}", addr, name)
            .chars()
            .take(34)
            .collect()
    )
}

pub fn start_monitor(
    runtime: &tokio::runtime::Handle,
    window: slint::Weak<SettingsWindow>,
    changed: std::sync::Arc<tokio::sync::Notify>,
) -> Result<tokio::sync::watch::Receiver<String>, reqwest::Error> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(3))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;

    let path = general::config_dir().join("neuronet.json");
    let (tx, rx) = tokio::sync::watch::channel(
        String::from("AI STATUS 0 -")
    );

    runtime.spawn(async move {
        let mut last_ready = std::collections::HashMap::<String, String>::new();
        let mut tick = tokio::time::interval(
            std::time::Duration::from_secs(10)
        );

        tick.set_missed_tick_behavior(
            tokio::time::MissedTickBehavior::Skip
        );

        loop {
            tokio::select! {
                _ = tick.tick() => {},
                _ = changed.notified() => {},
            }

            let entries = load(&path).unwrap_or_default();

            let before = crate::neuronet_chat::active_endpoint();

            let mut results = futures_util::future::join_all(
                entries.iter().map(|entry| {
                    let busy = before.as_deref() == Some(entry.endpoint().as_str());
                    let client = &client;
                    async move {
                        if busy { None } else { probe(client, entry).await }
                    }
                })
            ).await;

            let after = crate::neuronet_chat::active_endpoint();

            for (entry, result) in entries.iter().zip(results.iter_mut()) {
                let endpoint = entry.endpoint();
                let busy = entry.enabled &&
                    (before.as_deref() == Some(endpoint.as_str()) ||
                     after.as_deref() == Some(endpoint.as_str()));

                if let Some(name) = result.as_ref() {
                    last_ready.insert(endpoint, name.clone());
                } else if busy {
                    *result = last_ready.get(&endpoint).cloned();
                } else {
                    last_ready.remove(&endpoint);
                }
            }

            let states: Vec<(String, &'static str)> = entries.iter()
                .zip(results.iter())
                .map(|(entry, result)| {
                    let status = if !entry.enabled {
                        "Disabled"
                    } else if entry.validate().is_err() {
                        "Invalid configuration"
                    } else if matches!(&entry.transport, Transport::Serial { .. }) {
                        "Unsupported"
                    } else if before.as_deref() == Some(entry.endpoint().as_str())
                        || after.as_deref() == Some(entry.endpoint().as_str()) {
                        if result.is_some() { "Connected" } else { "Checking..." }
                    } else if result.is_some() {
                        "Connected"
                    } else {
                        "Disconnected"
                    };

                    (entry.endpoint(), status)
                })
                .collect();

            let weak = window.clone();

            let _ = slint::invoke_from_event_loop(move || {
                let Some(w) = weak.upgrade() else {
                    return;
                };

                let model = w.get_neuronet_rows();
                let mut rows = model.iter().collect::<Vec<_>>();
                let mut updated = false;

                for row in &mut rows {
                    if let Some((_, status)) = states.iter()
                        .find(|(endpoint, _)| endpoint == row.endpoint.as_str())
                        && row.status.as_str() != *status {
                            row.status = (*status).into();
                            updated = true;
                        }
                }

                if updated {
                    w.set_neuronet_rows(
                        ModelRc::new(VecModel::from(rows))
                    );
                }
            });

            let command = results.into_iter()
                .flatten()
                .next()
                .map(|name| format!("AI STATUS 1 {name}"))
                .unwrap_or_else(|| "AI STATUS 0 -".into());

            tx.send_replace(command);
        }
    });

    Ok(rx)
}
