use crate::{
    actions::{self, Bindings},
    general, macros,
    scripts::NamedScripts,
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
            Self::Macro { id, increase } => {
                let sources = macros::sources(bindings, scripts);
                let op = if *increase || matches!(store.action_mode(id), "Run" | "Toggle") {
                    9
                } else {
                    10
                };
                store.edit_row(id, macros::MacroEdit {
                    op, step: 0, index: 0, value: "", key: "",
                }, &sources)
            }
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Link {
    uid: String,
    input: String,
    target: Target,
    #[serde(default)]
    alias: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkRow {
    pub code: String,
    pub alias: String,
    pub target: String,
    pub action: String,
}

pub struct RenameEdit<'a> {
    pub new_code: &'a str,
    pub alias: &'a str,
    pub increase: bool,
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

        let alias = next.iter()
            .find(|item| item.uid == uid && item.input == input
                && item.target.is_macro() == is_macro)
            .map(|item| item.alias.clone())
            .unwrap_or_default();

        next.retain(|item| {
            !(item.uid == uid && item.input == input && item.target.is_macro() == is_macro)
        });

        if let Some(target) = target {
            next.push(Link {
                uid: uid.into(),
                input,
                target,
                alias,
            });
        }

        let data = serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?;

        general::atomic_write(&self.path, &data, 0o600).map_err(|e| format!("Save failed: {e}"))?;

        self.items = next;
        Ok(())
    }

    pub fn set_direction(
        &mut self,
        uid: &str,
        code: &str,
        increase: bool,
    ) -> Result<(), String> {
        let input = actions::ir_key(code)
            .ok_or("Invalid IR code")?;

        let mut next = self.items.clone();

        let link = next.iter_mut()
            .find(|item| item.uid == uid
                && item.input == input
                && item.target.is_macro())
            .ok_or("Macro binding not found")?;

        if let Target::Macro {
            increase: saved, ..
        } = &mut link.target {
            if *saved == increase {
                return Ok(());
            }
            *saved = increase;
        }

        let data = serde_json::to_vec_pretty(&next)
            .map_err(|e| e.to_string())?;

        general::atomic_write(&self.path, &data, 0o600)
            .map_err(|e| format!("Save failed: {e}"))?;

        self.items = next;
        Ok(())
    }

    pub fn rename(
        &mut self, uid: &str, code: &str, is_macro: bool,
        edit: RenameEdit<'_>, store: &macros::Store,
    ) -> Result<(), String> {
        let RenameEdit { new_code, alias, increase } = edit;
        let alias = alias.trim();
        if alias.chars().any(char::is_control) {
            return Err("Invalid button name".into());
        }
        let input = actions::ir_key(code).ok_or("Invalid IR code")?;
        let mut next = self.items.clone();
        let new_input = actions::ir_key(new_code)
            .ok_or("Invalid IR code")?;

        if new_input != input && next.iter().any(|item|
            item.uid == uid && item.input == new_input
                && item.target.is_macro() == is_macro)
        {
            return Err("IR code already assigned".into());
        }

        let link = next.iter_mut()
            .find(|item| item.uid == uid && item.input == input
                && item.target.is_macro() == is_macro)
            .ok_or("Assignment not found")?;
        link.input = new_input;
        link.alias = alias.to_owned();
        if let Target::Macro { id, increase: saved } = &mut link.target
            && store.action_mode(id) == "Directional" {
                *saved = increase;
            }
        let data = serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?;
        general::atomic_write(&self.path, &data, 0o600)
            .map_err(|e| format!("Save failed: {e}"))?;
        self.items = next;
        Ok(())
    }

    pub fn rows(
        &self,
        uid: &str,
        scripts: &NamedScripts,
        store: &macros::Store,
        is_macro: bool,
    ) -> Vec<LinkRow> {
        let names = store.choices();

        self.items
            .iter()
            .filter(|item| item.uid == uid
                && item.input.starts_with("IR1 NEC ")
                && item.target.is_macro() == is_macro)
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
                        match store.action_mode(id) {
                            "Directional" if *increase => "Increase".into(),
                            "Directional" => "Decrease".into(),
                            mode => mode.into(),
                        },
                    ),
                };

                LinkRow {
                    code: item.input.trim_start_matches("IR1 NEC ").into(),
                    alias: if item.alias.is_empty() { name.clone() } else { item.alias.clone() },
                    target: name,
                    action: if direction.is_empty() { "Run".into() } else { direction },
                }
            })
            .collect()
    }
}
