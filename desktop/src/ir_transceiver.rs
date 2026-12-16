use crate::{general, IrTxRow, SettingsWindow};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::{
    cell::RefCell,
    fs,
    io::Read,
    rc::Rc,
};

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    name: String,
    code: String,
    #[serde(default)]
    sets: Vec<i32>,
}

type Store = Result<Vec<Entry>, String>;

pub fn normalize(code: &str) -> Option<String> {
    let code = code.trim();
    let code = code.strip_prefix("0x")
        .or_else(|| code.strip_prefix("0X"))
        .unwrap_or(code);

    if code.len() != 8 || !code.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }

    let value = u32::from_str_radix(code, 16).ok()?;
    let b = value.to_be_bytes();

    // Standard and extended NEC.
    if b[2] ^ b[3] != 0xff {
        return None;
    }

    Some(format!("{value:08X}"))
}

fn load() -> Store {
    let path = general::config_dir().join("ir-transceiver.json");

    match fs::read(path) {
        Ok(data) => serde_json::from_slice(&data)
            .map_err(|e| format!("Invalid saved codes: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.to_string()),
    }
}

fn refresh(w: &SettingsWindow, entries: &[Entry]) {
    let index = w.get_ir_tx_set_index();

    let rows = entries.iter().map(|e| IrTxRow {
        name: e.name.clone().into(),
        code: e.code.clone().into(),
        selected: e.sets.contains(&index),
    }).collect::<Vec<_>>();

    let selected = rows.iter()
        .filter(|row| row.selected)
        .cloned()
        .collect::<Vec<_>>();

    w.set_ir_tx_rows(ModelRc::new(VecModel::from(rows)));
    w.set_ir_tx_selected_rows(ModelRc::new(VecModel::from(selected)));
    if let Ok(names) = load_collections() {
        refresh_memory(w, entries, &names);
    }
}

type Collections = Result<Vec<String>, String>;

fn default_collections() -> Vec<String> {
    (1..=10).map(|n| format!("Set {n}")).collect()
}

fn load_collections() -> Collections {
    let path = general::config_dir().join("ir-collections.json");
    match fs::read(path) {
        Ok(data) => {
            let names: Vec<String> = serde_json::from_slice(&data)
                .map_err(|e| format!("Invalid collections: {e}"))?;
            if names.is_empty() || names.len() > i32::MAX as usize {
                return Err("Invalid collection count".into());
            }
            Ok(names)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(default_collections()),
        Err(e) => Err(e.to_string()),
    }
}

// Projected IR image, within the MB03 4 KiB or MB02 other-size remote region.
// Header: 16 bytes (magic, length, counts, reserved, CRC32).
// Each collection: u16 name length, UTF-8 name, u16 member count.
// Each distinct selected code: 3 NEC bytes, u16 name length, UTF-8 name.
// Each collection membership: u16 index into the distinct code table.
// This is an export budget, not a measurement of current EEPROM contents.
fn remote_capacity(size: usize) -> usize {
    match size {
        1024 => 24 * 8,
        2048 => 48 * 8,
        4096 => 1024,
        8192 => 200 * 8,
        16384 => 304 * 8,
        32768 | 65536 => 1024 * 8,
        _ => 0,
    }
}

fn target_capacity(w: &SettingsWindow) -> usize {
    let size = crate::serial::alarm_link::eeprom_info(w.get_action_uid().as_str())
        .map(|(_, _, size, _, _)| size)
        .unwrap_or(4096); // Current firmware geometry, also used offline.
    remote_capacity(size)
}

fn collection_bytes(names: &[String]) -> usize {
    names.iter().fold(16usize, |total, name| {
        total.saturating_add(4).saturating_add(name.len())
    })
}

fn selected_bytes(entries: &[Entry]) -> usize {
    entries.iter().filter(|e| !e.sets.is_empty()).fold(0usize, |total, e| {
        total.saturating_add(5).saturating_add(e.name.len())
            .saturating_add(e.sets.len().saturating_mul(2))
    })
}

fn check_budget(before: usize, after: usize, capacity: usize) -> Result<(), String> {
    // Never block a removal or a size-neutral edit of existing data.
    if after > capacity && after > before {
        return Err(format!("Memory is Full\nRequired: {after} bytes\nCapacity: {capacity} bytes"));
    }
    Ok(())
}

fn refresh_memory(w: &SettingsWindow, entries: &[Entry], names: &[String]) {
    let used = collection_bytes(names).saturating_add(selected_bytes(entries));
    let capacity = target_capacity(w);
    w.set_ir_tx_memory_usage(format!("IR: {used} / {capacity} B").into());
}

fn report_error(w: &SettingsWindow, message: String) {
    w.set_ir_tx_status(message.clone().into());
    let _ = rfd::MessageDialog::new()
        .set_title("IR Remote")
        .set_level(rfd::MessageLevel::Error)
        .set_description(message.as_str())
        .show();
}

fn refresh_collections(w: &SettingsWindow, names: &[String], index: i32) {
    if !(0..names.len() as i32).contains(&index) { return; }
    let page = index / 10;
    let start = page * 10;
    let end = start.saturating_add(10).min(names.len() as i32);
    let tabs: Vec<slint::SharedString> = (start..end)
        .map(|i| {
            let name = &names[i as usize];
            if name.chars().count() > 8 {
                let mut short: String = name.chars().take(7).collect();
                short.push('…');
                short.into()
            } else {
                name.clone().into()
            }
        })
        .collect();
    w.set_ir_tx_set_index(index);
    w.set_ir_tx_set_page(page);
    w.set_ir_tx_set_page_count(((names.len() - 1) / 10 + 1) as i32);
    w.set_ir_tx_set_tabs(ModelRc::new(VecModel::from(tabs)));
    w.set_ir_tx_set_name(names[index as usize].clone().into());
    w.set_ir_tx_set_renaming(false);
    if let Ok(entries) = load() {
        refresh_memory(w, &entries, names);
    }
}

fn change_collections(
    w: &SettingsWindow,
    store: &RefCell<Collections>,
    edit: impl FnOnce(&mut Vec<String>) -> Result<i32, String>,
) -> bool {
    let result = (|| -> Result<(), String> {
        let mut state = store.borrow_mut();
        let mut next = state.as_ref().map_err(|e| e.clone())?.clone();
        let before = collection_bytes(&next);
        let index = edit(&mut next)?;
        let after = collection_bytes(&next);
        if after > before {
            let extra = selected_bytes(&load()?);
            check_budget(before.saturating_add(extra), after.saturating_add(extra), target_capacity(w))?;
        }
        let data = serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?;
        general::atomic_write(&general::config_dir().join("ir-collections.json"), &data, 0o600)
            .map_err(|e| e.to_string())?;
        refresh_collections(w, &next, index);
        *state = Ok(next);
        Ok(())
    })();
    match result {
        Ok(()) => true,
        Err(e) => { report_error(w, e); false }
    }
}

fn change(
    w: &SettingsWindow,
    store: &RefCell<Store>,
    edit: impl FnOnce(&mut Vec<Entry>) -> Result<(), String>,
) -> bool {
    let result = (|| -> Result<(), String> {
        let mut state = store.borrow_mut();
        let mut next = state.as_ref().map_err(|e| e.clone())?.clone();
        let before = selected_bytes(&next);
        edit(&mut next)?;
        let after = selected_bytes(&next);
        if after > before {
            let extra = collection_bytes(&load_collections()?);
            check_budget(before.saturating_add(extra), after.saturating_add(extra), target_capacity(w))?;
        }
        let data = serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?;
        general::atomic_write(&general::config_dir().join("ir-transceiver.json"), &data, 0o600)
            .map_err(|e| e.to_string())?;
        refresh(w, &next);
        *state = Ok(next);
        Ok(())
    })();
    match result {
        Ok(()) => { w.set_ir_tx_status("Saved".into()); true }
        Err(e) => { report_error(w, e); false }
    }
}

fn clear_editor(w: &SettingsWindow) {
    w.set_ir_tx_edit_original("".into());
    w.set_ir_tx_edit_code("".into());
    w.set_ir_tx_edit_name("".into());
}

pub fn attach(w: &SettingsWindow) {
    let store = Rc::new(RefCell::new(load()));
    let collections = Rc::new(RefCell::new(load_collections()));

    match &*collections.borrow() {
        Ok(names) => refresh_collections(w, names, 0),
        Err(e) => report_error(w, e.clone()),
    }
    match &*store.borrow() {
        Ok(entries) => refresh(w, entries),
        Err(e) => report_error(w, e.clone()),
    }

    let weak = w.as_weak();
    w.on_ir_random(move || {
        let Some(w) = weak.upgrade() else { return; };
        let mut b = [0u8; 2];
        match fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)) {
            Ok(()) => {
                let code = u32::from_be_bytes([b[0], !b[0], b[1], !b[1]]);
                w.set_ir_tx_code(format!("{code:08X}").into());
                w.set_ir_tx_name("".into());
                w.set_ir_tx_status("NEC code generated".into());
            }
            Err(e) => report_error(&w, e.to_string()),
        }
    });

    let weak = w.as_weak();
    let saved = store.clone();
    w.on_ir_tx_edit(move |code| {
        let Some(w) = weak.upgrade() else { return; };
        let state = saved.borrow();
        if let Ok(entries) = &*state {
            if let Some(entry) = entries.iter().find(|e| e.code.as_str() == code.as_str()) {
                w.set_ir_tx_edit_original(entry.code.clone().into());
                w.set_ir_tx_edit_code(entry.code.clone().into());
                w.set_ir_tx_edit_name(entry.name.clone().into());
            }
        }
    });

    let weak = w.as_weak();
    w.on_ir_tx_edit_cancel(move || {
        if let Some(w) = weak.upgrade() { clear_editor(&w); }
    });

    let weak = w.as_weak();
    let saved = store.clone();
    w.on_ir_tx_save(move |name, code| {
        let Some(w) = weak.upgrade() else { return; };
        let name = name.trim().to_owned();
        if name.is_empty() { report_error(&w, "Enter a name".into()); return; }
        let Some(code) = normalize(code.as_str()) else {
            report_error(&w, "Invalid NEC code".into()); return;
        };
        let original = w.get_ir_tx_edit_original().to_string();
        let new_code = code.clone();
        let editing = !original.is_empty();
        let ok = change(&w, &saved, move |entries| {
            if entries.iter().any(|e| e.code == code && e.code != original) {
                return Err("Code already exists. Use Edit to change it.".into());
            }
            if original.is_empty() {
                entries.push(Entry { name, code, sets: Vec::new() });
            } else {
                let entry = entries.iter_mut().find(|e| e.code == original)
                    .ok_or_else(|| "Original code not found".to_owned())?;
                entry.name = name;
                entry.code = code;
            }
            Ok(())
        });
        if ok {
            if editing {
                clear_editor(&w);
            } else {
                w.set_ir_tx_code(new_code.into());
            }
        }
    });

    let weak = w.as_weak();
    let saved = store.clone();
    let names = collections.clone();
    w.on_ir_tx_select_set(move |index| {
        let Some(w) = weak.upgrade() else { return; };
        let state = names.borrow();
        let Ok(names) = &*state else { return; };
        if !(0..names.len() as i32).contains(&index) { return; }
        refresh_collections(&w, names, index);
        if let Ok(entries) = &*saved.borrow() { refresh(&w, entries); }
    });

    let weak = w.as_weak();
    let names = collections.clone();
    w.on_ir_tx_cancel_rename(move || {
        let Some(w) = weak.upgrade() else { return; };
        if let Ok(names) = &*names.borrow() {
            refresh_collections(&w, names, w.get_ir_tx_set_index());
        }
    });

    let weak = w.as_weak();
    let names = collections.clone();
    w.on_ir_tx_rename_set(move |name| {
        let Some(w) = weak.upgrade() else { return; };
        let name = name.trim().to_owned();
        let index = w.get_ir_tx_set_index();
        change_collections(&w, &names, |next| {
            if name.is_empty() { return Err("Enter a collection name".into()); }
            let slot = next.get_mut(index as usize)
                .ok_or_else(|| "Collection not found".to_owned())?;
            *slot = name;
            Ok(index)
        });
    });

    let weak = w.as_weak();
    let saved = store.clone();
    let names = collections.clone();
    w.on_ir_tx_add_set(move || {
        let Some(w) = weak.upgrade() else { return; };
        if change_collections(&w, &names, |next| {
            let index = next.len() as i32;
            if index == i32::MAX { return Err("Collection limit reached".into()); }
            next.push(format!("Set {}", index + 1));
            Ok(index)
        }) {
            if let Ok(entries) = &*saved.borrow() { refresh(&w, entries); }
        }
    });

    let weak = w.as_weak();
    let saved = store.clone();
    let names = collections.clone();
    w.on_ir_tx_membership(move |code, selected| {
        let Some(w) = weak.upgrade() else { return; };
        let index = w.get_ir_tx_set_index();
        let valid = names.borrow().as_ref().is_ok_and(|v| (0..v.len() as i32).contains(&index));
        if !valid { return; }
        change(&w, &saved, |entries| {
            let entry = entries.iter_mut().find(|e| e.code.as_str() == code.as_str())
                .ok_or_else(|| "Code not found".to_owned())?;
            entry.sets.retain(|&set| set != index);
            if selected { entry.sets.push(index); }
            Ok(())
        });
    });

    let weak = w.as_weak();
    w.on_ir_tx_delete(move |code| {
        let Some(w) = weak.upgrade() else { return; };
        if change(&w, &store, |entries| {
            entries.retain(|e| e.code.as_str() != code.as_str());
            Ok(())
        }) && w.get_ir_tx_edit_original().as_str() == code.as_str() {
            clear_editor(&w);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ir_memory_budget() {
        assert_eq!(remote_capacity(4096), 1024);
        assert_eq!(remote_capacity(65536), 8192);
        assert_eq!(collection_bytes(&default_collections()), 107);
        let mut entries = vec![Entry {
            name: "Pause".into(), code: "00FF47B8".into(), sets: vec![],
        }];
        assert_eq!(selected_bytes(&entries), 0);
        entries[0].sets.push(0);
        assert_eq!(selected_bytes(&entries), 12);
        entries[0].sets.push(1);
        assert_eq!(selected_bytes(&entries), 14);
        assert!(check_budget(1599, 1600, 1600).is_ok());
        assert!(check_budget(1600, 1601, 1600).is_err());
        assert!(check_budget(1700, 1699, 1600).is_ok());
        assert!(check_budget(1700, 1700, 1600).is_ok());
        assert!(check_budget(1700, 1701, 1600).is_err());
    }

    #[test]
    fn nec_codes() {
        assert_eq!(normalize("10ef34cb").as_deref(), Some("10EF34CB"));
        assert_eq!(normalize("123456A9").as_deref(), Some("123456A9"));
        assert!(normalize("10EF3400").is_none());
        assert!(normalize("ABCD").is_none());
    }
}
