use crate::{
    actions::{self, Bindings},
    general, macros,
    scripts::{NamedScripts, Row},
    tray_actions::TrayAction,
};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Target {
    Script(String),
    Computer(String),
    Macro { id: String, increase: bool },
}

impl Target {
    pub fn is_macro(&self) -> bool {
        matches!(self, Self::Macro { .. })
    }

    pub fn resolve(
        &self,
        bindings: &Bindings,
        scripts: &NamedScripts,
        store: &mut macros::Store,
    ) -> Result<Vec<TrayAction>, String> {
        match self {
            Self::Computer(key) => {
                if !bindings
                    .tray_sources()
                    .1
                    .iter()
                    .any(|(_, source)| source == key)
                {
                    return Err("Computer action unavailable".into());
                }

                let (uid, input) = key.split_once('|').ok_or("Invalid computer action")?;

                Ok(vec![TrayAction::Binding {
                    uid: uid.into(),
                    input: input.into(),
                    computer: true,
                }])
            }
            Self::Script(id) => {
                scripts.get(id).ok_or("Script not found")?;
                Ok(vec![TrayAction::NamedScript { id: id.clone() }])
            }
            Self::Macro { id, .. } => {
                let sources = macros::sources(bindings, scripts);
                store.edit_row(id, 9, 0, 0, "", "", &sources)
            }
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Link {
    uid: String,
    input: String,
    target: Target,
}

pub struct Links {
    path: PathBuf,
    items: Vec<Link>,
}

impl Links {
    pub fn load() -> Result<Self, Box<dyn std::error::Error>> {
        let path = general::config_dir().join("ir-links.json");
        let items = match fs::read(&path) {
            Ok(data) => serde_json::from_slice(&data)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self { path, items })
    }

    pub fn targets(&self, uid: &str, code: &str) -> Vec<Target> {
        let Some(input) = actions::ir_key(code) else {
            return Vec::new();
        };
        self.items
            .iter()
            .filter(|item| item.uid == uid && item.input == input)
            .map(|item| item.target.clone())
            .collect()
    }

    pub fn set(
        &mut self,
        uid: &str,
        code: &str,
        is_macro: bool,
        target: Option<Target>,
    ) -> Result<(), String> {
        if !actions::valid_uid(uid) {
            return Err("Invalid controller".into());
        }

        let input = actions::ir_key(code).ok_or("Invalid IR code")?;
        let mut next = self.items.clone();

        next.retain(|item| {
            !(item.uid == uid && item.input == input && item.target.is_macro() == is_macro)
        });

        if let Some(target) = target {
            next.push(Link {
                uid: uid.into(),
                input,
                target,
            });
        }

        let data = serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?;

        general::atomic_write(&self.path, &data, 0o600).map_err(|e| format!("Save failed: {e}"))?;

        self.items = next;
        Ok(())
    }

    pub fn rows(
        &self,
        uid: &str,
        scripts: &NamedScripts,
        store: &macros::Store,
        is_macro: bool,
    ) -> Vec<Row> {
        let names = store.choices();

        self.items
            .iter()
            .filter(|item| item.uid == uid && item.target.is_macro() == is_macro)
            .map(|item| {
                let (name, direction) = match &item.target {
                    Target::Computer(key) => (key.clone(), String::new()),
                    Target::Script(id) => (
                        scripts
                            .get(id)
                            .map(|entry| entry.note.clone())
                            .unwrap_or_else(|| "Unavailable script".into()),
                        String::new(),
                    ),
                    Target::Macro { id, increase } => (
                        names
                            .iter()
                            .find(|(key, _)| key == id)
                            .map(|(_, name)| name.clone())
                            .unwrap_or_else(|| "Unavailable macro".into()),
                        if *increase { "Increase" } else { "Decrease" }.into(),
                    ),
                };

                Row {
                    input: item.input.clone(),
                    code: item.input.trim_start_matches("IR1 HASH ").into(),
                    note: name,
                    command: direction,
                }
            })
            .collect()
    }
}
