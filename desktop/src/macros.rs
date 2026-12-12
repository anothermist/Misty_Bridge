use crate::{SettingsWindow, general};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::{cell::RefCell, fs};

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Macro {
    id: u64,
    name: String,
}

fn refresh(window: &SettingsWindow, macros: &[Macro]) {
    let names = macros.iter()
        .map(|item| SharedString::from(item.name.as_str()))
        .collect::<Vec<_>>();

    window.set_macro_names(
        ModelRc::new(VecModel::from(names))
    );
}

pub fn attach(
    window: &SettingsWindow,
) -> Result<(), Box<dyn std::error::Error>> {
    let path = general::config_dir().join("macros.json");

    let initial: Vec<Macro> = match fs::read(&path) {
        Ok(data) => serde_json::from_slice(&data)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.into()),
    };

    refresh(window, &initial);

    let macros = RefCell::new(initial);
    let weak = window.as_weak();

    window.on_macro_add(move |name| {
        let Some(w) = weak.upgrade() else {
            return;
        };

        let name = name.trim();

        if name.is_empty() || name.chars().any(char::is_control) {
            w.set_macro_status("Invalid name".into());
            return;
        }

        let mut next = macros.borrow().clone();

        if next.iter().any(|item| item.name == name) {
            w.set_macro_status("Name already exists".into());
            return;
        }

        let Some(id) = next.iter()
            .map(|item| item.id)
            .max()
            .unwrap_or(0)
            .checked_add(1)
        else {
            w.set_macro_status("Macro ID limit reached".into());
            return;
        };

        next.push(Macro {
            id,
            name: name.to_owned(),
        });

        let result = (|| -> Result<(), Box<dyn std::error::Error>> {
            general::atomic_write(
                &path,
                &serde_json::to_vec_pretty(&next)?,
                0o600,
            )?;
            Ok(())
        })();

        match result {
            Ok(()) => {
                refresh(&w, &next);
                *macros.borrow_mut() = next;
                w.set_macro_name("".into());
                w.set_macro_status("".into());
            }
            Err(e) => {
                w.set_macro_status(format!("Save failed: {e}").into());
            }
        }
    });

    Ok(())
}
