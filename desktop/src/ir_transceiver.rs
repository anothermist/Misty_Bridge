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
    let rows = entries.iter().map(|e| IrTxRow {
        name: e.name.clone().into(),
        code: e.code.clone().into(),
    }).collect::<Vec<_>>();

    w.set_ir_tx_rows(ModelRc::new(VecModel::from(rows)));
}

fn change(
    w: &SettingsWindow,
    store: &RefCell<Store>,
    edit: impl FnOnce(&mut Vec<Entry>),
) {
    let result = (|| -> Result<(), String> {
        let mut state = store.borrow_mut();
        let mut next = state.as_ref().map_err(|e| e.clone())?.clone();

        edit(&mut next);

        let path = general::config_dir().join("ir-transceiver.json");
        let data = serde_json::to_vec_pretty(&next)
            .map_err(|e| e.to_string())?;

        general::atomic_write(&path, &data, 0o600)
            .map_err(|e| e.to_string())?;

        refresh(w, &next);
        *state = Ok(next);
        Ok(())
    })();

    w.set_ir_tx_status(match result {
        Ok(()) => "Saved".into(),
        Err(e) => e.into(),
    });
}

pub fn attach(w: &SettingsWindow) {
    let store = Rc::new(RefCell::new(load()));

    match &*store.borrow() {
        Ok(entries) => refresh(w, entries),
        Err(e) => w.set_ir_tx_status(e.clone().into()),
    }

    let weak = w.as_weak();
    w.on_ir_random(move || {
        let Some(w) = weak.upgrade() else { return; };
        let mut b = [0u8; 2];

        match fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut b))
        {
            Ok(()) => {
                let code = u32::from_be_bytes([b[0], !b[0], b[1], !b[1]]);
                w.set_ir_tx_code(format!("{code:08X}").into());
                w.set_ir_tx_name("".into());
                w.set_ir_tx_status("NEC code generated".into());
            }
            Err(e) => w.set_ir_tx_status(e.to_string().into()),
        }
    });

    let weak = w.as_weak();
    let saved = store.clone();

    w.on_ir_tx_save(move |name, code| {
        let Some(w) = weak.upgrade() else { return; };
        let name = name.trim().to_owned();

        if name.is_empty() {
            w.set_ir_tx_status("Enter a name".into());
            return;
        }

        let Some(code) = normalize(code.as_str()) else {
            w.set_ir_tx_status("Invalid NEC code".into());
            return;
        };

        w.set_ir_tx_code(code.clone().into());

        change(&w, &saved, move |entries| {
            if let Some(entry) = entries.iter_mut().find(|e| e.code == code) {
                entry.name = name;
            } else {
                entries.push(Entry { name, code });
            }
        });
    });

    let weak = w.as_weak();

    w.on_ir_tx_delete(move |code| {
        let Some(w) = weak.upgrade() else { return; };

        change(&w, &store, |entries| {
            entries.retain(|e| e.code.as_str() != code.as_str());
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nec_codes() {
        assert_eq!(normalize("10ef34cb").as_deref(), Some("10EF34CB"));
        assert_eq!(normalize("123456A9").as_deref(), Some("123456A9"));
        assert!(normalize("10EF3400").is_none());
        assert!(normalize("ABCD").is_none());
    }
}
