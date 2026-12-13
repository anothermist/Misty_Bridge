use crate::{
    BridgeTray, SettingsWindow,
    actions::{Action, DirectBinding, valid_uid},
    general::{self, General},
    home_assistant::Manager,
};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::{cell::RefCell, fs, rc::Rc, sync::Arc};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrayAction {
    Group {
        action: Action,
        rf2: bool,
    },

    Direct(DirectBinding),
    Binding {
        uid: String,
        input: String,
        computer: bool,
    },
    Computer {
        uid: String,
        action: Action,
    },
    Script {
        uid: String,
        input: String,
    },
    NamedScript {
        id: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Item {
    label: String,
    #[serde(default)]
    alias: String,
    action: TrayAction,
}

impl Item {
    fn menu_label(&self) -> &str {
        if self.alias.trim().is_empty() {
            &self.label
        } else {
            &self.alias
        }
    }
}

type Items = Rc<RefCell<Vec<Item>>>;

fn model(values: Vec<SharedString>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(values))
}

fn update_tray(tray: &BridgeTray, items: &[Item]) {
    tray.set_action_labels(model(
        items.iter().map(|item| item.menu_label().into()).collect(),
    ));
}

fn refresh(window: &SettingsWindow, tray: &BridgeTray, items: &[Item]) {
    window.set_tray_aliases(model(
        items
            .iter()
            .map(|item| item.alias.as_str().into())
            .collect(),
    ));

    window.set_tray_items(model(
        items
            .iter()
            .map(|item| item.label.as_str().into())
            .collect(),
    ));

    update_tray(tray, items);
}

fn persist(items: &[Item]) -> Result<(), Box<dyn std::error::Error>> {
    general::atomic_write(
        &general::config_dir().join("tray-menu.json"),
        &serde_json::to_vec_pretty(items)?,
        0o600,
    )?;

    Ok(())
}

fn save(window: &SettingsWindow, tray: &BridgeTray, items: &Items, next: Vec<Item>) {
    match persist(&next) {
        Ok(()) => {
            *items.borrow_mut() = next.clone();
            refresh(window, tray, &next);
            window.set_tray_status("".into());
        }
        Err(e) => window.set_tray_status(format!("Save failed: {e}").into()),
    }
}

fn home_item(ha: &Manager, target: &str, action: &str) -> Result<Item, String> {
    Ok(Item {
        label: format!("{target} / {action}"),
        alias: String::new(),
        action: TrayAction::Direct(ha.resolve_direct(target, action)?),
    })
}

fn script_item(window: &SettingsWindow, index: i32) -> Result<Item, String> {
    if index < 0 {
        return Err("Select a script".into());
    }

    let key = window
        .get_tray_script_inputs()
        .row_data(index as usize)
        .ok_or("Script not found")?;

    let label = window
        .get_tray_script_labels()
        .row_data(index as usize)
        .ok_or("Script not found")?;

    let action = if let Some(id) = key.strip_prefix("named|") {
        TrayAction::NamedScript { id: id.into() }
    } else {
        let (uid, input) = key.split_once('|').ok_or("Invalid script source")?;
        if !valid_uid(uid) {
            return Err("Invalid controller".into());
        }
        TrayAction::Script {
            uid: uid.into(),
            input: input.into(),
        }
    };

    Ok(Item {
        label: label.to_string(),
        alias: String::new(),
        action,
    })
}

fn binding_item(window: &SettingsWindow, computer: bool, index: i32) -> Result<Item, String> {
    if index < 0 {
        return Err("Select an action".into());
    }

    let (labels, keys) = if computer {
        (
            window.get_tray_import_computer_labels(),
            window.get_tray_import_computer_keys(),
        )
    } else {
        (
            window.get_tray_import_home_labels(),
            window.get_tray_import_home_keys(),
        )
    };

    let label = labels.row_data(index as usize).ok_or("Action not found")?;

    let key = keys.row_data(index as usize).ok_or("Action not found")?;

    let (uid, input) = key
        .as_str()
        .split_once('|')
        .ok_or("Invalid action reference")?;

    if !valid_uid(uid) {
        return Err("Invalid controller UID".into());
    }

    Ok(Item {
        label: label.to_string(),
        alias: String::new(),
        action: TrayAction::Binding {
            uid: uid.to_owned(),
            input: input.to_owned(),
            computer,
        },
    })
}

pub fn attach(
    window: &SettingsWindow,
    tray: &BridgeTray,
    ha: Arc<Manager>,
    general: General,
    dispatch: impl Fn(TrayAction) + 'static,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut initial: Vec<Item> = match fs::read(general::config_dir().join("tray-menu.json")) {
        Ok(data) => serde_json::from_slice(&data)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.into()),
    };

    let previous_count = initial.len();

    initial.retain(|item| {
        matches!(
            &item.action,
            TrayAction::Direct(_)
                | TrayAction::Script { .. }
                | TrayAction::NamedScript { .. }
                | TrayAction::Binding { .. }
        )
    });

    let mut migrated = initial.len() != previous_count;

    for item in &mut initial {
        if item.alias.is_empty() {
            if let TrayAction::Direct(binding) = &item.action {
                if !item.label.contains(&binding.entity) {
                    item.alias = item.label.clone();
                    item.label = format!("{} / {}", binding.entity, binding.service);
                    migrated = true;
                }
            }
        }
    }

    if migrated {
        persist(&initial)?;
    }

    let items = Rc::new(RefCell::new(initial));
    refresh(window, tray, &items.borrow());

    let state = items.clone();
    let w = window.as_weak();
    let t = tray.as_weak();

    let add = Rc::new(move |result: Result<Item, String>| {
        let (Some(w), Some(t)) = (w.upgrade(), t.upgrade()) else {
            return;
        };

        match result {
            Ok(item) => {
                let mut next = state.borrow().clone();

                if next.iter().any(|old| old.action == item.action) {
                    w.set_tray_status("Action already added".into());
                    return;
                }

                next.push(item);
                save(&w, &t, &state, next);
            }
            Err(e) => w.set_tray_status(e.into()),
        }
    });

    let run = Rc::new(move |action: TrayAction| {
        general.play_key();
        dispatch(action);
    });

    let insert = add.clone();
    let manager = ha.clone();

    window.on_tray_add_home(move |target, action| {
        insert(home_item(&manager, target.as_str(), action.as_str()));
    });

    let insert = add.clone();
    let weak = window.as_weak();

    window.on_tray_add_binding(move |computer, index| {
        if let Some(w) = weak.upgrade() {
            insert(binding_item(&w, computer, index));
        }
    });

    let execute = run.clone();
    let weak = window.as_weak();

    window.on_tray_test_binding(move |computer, index| {
        if let Some(w) = weak.upgrade() {
            match binding_item(&w, computer, index) {
                Ok(item) => {
                    w.set_tray_status("".into());
                    execute(item.action);
                }
                Err(e) => w.set_tray_status(e.into()),
            }
        }
    });

    let insert = add;
    let weak = window.as_weak();

    window.on_tray_add_script(move |index| {
        if let Some(w) = weak.upgrade() {
            insert(script_item(&w, index));
        }
    });

    let execute = run.clone();
    let weak = window.as_weak();

    window.on_tray_test_home(move |target, action| {
        if let Some(w) = weak.upgrade() {
            match home_item(&ha, target.as_str(), action.as_str()) {
                Ok(item) => {
                    w.set_tray_status("".into());
                    execute(item.action);
                }
                Err(e) => w.set_tray_status(e.into()),
            }
        }
    });

    let execute = run.clone();
    let weak = window.as_weak();

    window.on_tray_test_script(move |index| {
        if let Some(w) = weak.upgrade() {
            match script_item(&w, index) {
                Ok(item) => {
                    w.set_tray_status("".into());
                    execute(item.action);
                }
                Err(e) => w.set_tray_status(e.into()),
            }
        }
    });

    let state = items.clone();
    let w = window.as_weak();
    let t = tray.as_weak();

    window.on_tray_edit(move |index, delta| {
        let (Some(w), Some(t)) = (w.upgrade(), t.upgrade()) else {
            return;
        };

        let mut next = state.borrow().clone();

        if index < 0 || index as usize >= next.len() {
            return;
        }

        if delta == 0 {
            next.remove(index as usize);
        } else {
            let target = index + delta;

            if target < 0 || target as usize >= next.len() {
                return;
            }

            next.swap(index as usize, target as usize);
        }

        save(&w, &t, &state, next);
    });

    let state = items.clone();
    let w = window.as_weak();
    let t = tray.as_weak();

    window.on_tray_set_alias(move |index, alias| {
        let (Some(w), Some(t)) = (w.upgrade(), t.upgrade()) else {
            return;
        };

        let mut next = state.borrow().clone();

        if index < 0 || index as usize >= next.len() {
            return;
        }

        let alias = alias.trim();

        if alias.chars().any(char::is_control) {
            w.set_tray_status("Invalid menu name".into());
            return;
        }

        if next[index as usize].alias == alias {
            return;
        }

        next[index as usize].alias = alias.to_owned();

        match persist(&next) {
            Ok(()) => {
                *state.borrow_mut() = next.clone();

                w.get_tray_aliases()
                    .set_row_data(index as usize, alias.into());

                update_tray(&t, &next);
                w.set_tray_status("".into());
            }
            Err(e) => w.set_tray_status(format!("Save failed: {e}").into()),
        }
    });

    let activate = Rc::new(move |index: i32| {
        if index < 0 {
            return;
        }

        let action = items
            .borrow()
            .get(index as usize)
            .map(|item| item.action.clone());

        if let Some(action) = action {
            run(action);
        }
    });

    let test = activate.clone();

    window.on_tray_test(move |index| test(index));
    tray.on_activate_action(move |index| activate(index));

    Ok(())
}
