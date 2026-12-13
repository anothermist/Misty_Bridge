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
    name: String,
    #[serde(flatten)]
    transport: Transport,
}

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
                kind: match &e.transport {
                    Transport::Api { .. } => "API".into(),
                    Transport::Serial { .. } => "Serial".into(),
                },
                name: e.name.as_str().into(),
                endpoint: e.endpoint().into(),
            })
            .collect::<Vec<_>>(),
    )));
}

fn selected(w: &SettingsWindow, api: bool) -> Result<Entry, String> {
    let entry = if api {
        Entry {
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
            name: "API".into(),
            transport: Transport::Api {
                address: address.into(),
                path: "/command".into(),
            },
        });
    }

    if let Some(port) = value["serial_port"].as_str().filter(|p| !p.is_empty()) {
        entries.push(Entry {
            name: "Serial".into(),
            transport: Transport::Serial {
                port: port.into(),
                baud: value["baud_rate"].as_u64().unwrap_or(115200) as u32,
            },
        });
    }

    Ok(entries)
}

pub fn attach(w: &SettingsWindow) -> Result<(), Box<dyn std::error::Error>> {
    let path = general::config_dir().join("neuronet.json");
    let entries = Rc::new(RefCell::new(load(&path)?));

    w.set_neuronet_baud_options(ModelRc::new(VecModel::from(
        BAUD_RATES
            .iter()
            .map(|n| SharedString::from(n.to_string()))
            .collect::<Vec<_>>(),
    )));

    refresh(w, &entries.borrow());

    let state = entries.clone();
    let weak = w.as_weak();

    let save = Rc::new(move |next: Vec<Entry>| {
        let Some(w) = weak.upgrade() else {
            return;
        };

        let result = (|| -> Result<(), Box<dyn std::error::Error>> {
            general::atomic_write(&path, &serde_json::to_vec_pretty(&next)?, 0o600)?;
            Ok(())
        })();

        match result {
            Ok(()) => {
                *state.borrow_mut() = next.clone();
                refresh(&w, &next);
                w.set_neuronet_status("".into());
            }
            Err(e) => w.set_neuronet_status(format!("Save failed: {e}").into()),
        }
    });

    let weak = w.as_weak();
    let state = entries.clone();
    let persist = save.clone();

    w.on_neuronet_submit(move |api, add| {
        let Some(w) = weak.upgrade() else {
            return;
        };

        match selected(&w, api) {
            Ok(entry) if add => {
                if entry.name.is_empty() {
                    w.set_neuronet_status("Enter a name".into());
                    return;
                }

                let mut next = state.borrow().clone();

                if next
                    .iter()
                    .any(|e| e.name == entry.name || e.endpoint() == entry.endpoint())
                {
                    w.set_neuronet_status("Connection already exists".into());
                    return;
                }

                next.push(entry);
                persist(next);
            }

            Ok(_) => w.set_neuronet_status("Configuration valid; connection not tested".into()),

            Err(e) => w.set_neuronet_status(e.into()),
        }
    });

    let weak = w.as_weak();

    w.on_neuronet_row(move |index, remove| {
        let Some(w) = weak.upgrade() else {
            return;
        };

        let mut next = entries.borrow().clone();
        let Some(entry) = next.get(index as usize) else {
            return;
        };

        if remove {
            next.remove(index as usize);
            save(next);
        } else {
            w.set_neuronet_status(match entry.validate() {
                Ok(()) => "Configuration valid; connection not tested".into(),
                Err(e) => e.into(),
            });
        }
    });

    Ok(())
}
