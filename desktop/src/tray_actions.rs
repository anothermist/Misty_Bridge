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

fn display_parts(item: &Item) -> (&'static str, String, String) {
    match &item.action {
        TrayAction::Direct(binding) => {
            let (target, action) = item.label.rsplit_once(" / ")
                .unwrap_or((&binding.entity, &binding.service));
            let suffix = format!(" ({})", binding.entity);
            let target = target.strip_suffix(suffix.as_str()).unwrap_or(target);
            let action = match binding.service.as_str() {
                "toggle" => "Toggle",
                "turn_on" => "Turn on",
                "turn_off" => "Turn off",
                _ => action,
            };
            ("Home Assistant", target.to_owned(), action.to_owned())
        }
        TrayAction::Binding { computer: true, .. } | TrayAction::Computer { .. } =>
            ("Computer", item.label.clone(), "Run".into()),
        TrayAction::Binding { .. } | TrayAction::Group { .. } =>
            ("HA bindings", item.label.clone(), "Run".into()),
        TrayAction::Script { .. } | TrayAction::NamedScript { .. } =>
            ("Scripts", item.label.clone(), "Run".into()),
    }
}

fn refresh(window: &SettingsWindow, tray: &BridgeTray, items: &[Item]) {
    window.set_tray_aliases(model(
        items
            .iter()
            .map(|item| item.alias.as_str().into())
            .collect(),
    ));

    window.set_tray_items(ModelRc::new(VecModel::from(
        items.iter().map(|item| {
            let (category, target, action) = display_parts(item);
            let name = if item.alias.trim().is_empty() {
                if action == "Run" { target.clone() }
                else { format!("{target} / {action}") }
            } else { item.alias.clone() };
            crate::TraySavedRow {
                name: name.into(),
                alias: item.alias.as_str().into(),
                category: category.into(),
                target: target.into(),
                action: action.into(),
            }
        }).collect::<Vec<_>>()
    )));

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

type ChoiceGroups = Vec<Vec<(String, Vec<Item>)>>;

fn tray_choices(window: &SettingsWindow, ha: &Manager) -> ChoiceGroups {
    let catalog = ha.catalog();
    let mut groups: ChoiceGroups = vec![Vec::new(), Vec::new(), Vec::new(), Vec::new()];

    for target in &catalog.targets {
        let actions = target.actions.iter().map(|action| Item {
            label: format!("{} / {}", target.label, action.label),
            alias: String::new(),
            action: TrayAction::Direct(DirectBinding {
                server: catalog.server.clone(),
                entity: target.entity.clone(),
                service: action.service.clone(),
            }),
        }).collect::<Vec<_>>();
        if !actions.is_empty() {
            groups[0].push((target.label.clone(), actions));
        }
    }

    for (group, computer) in [(1usize, false), (2usize, true)] {
        let count = if computer { window.get_tray_import_computer_keys().row_count() }
            else { window.get_tray_import_home_keys().row_count() };
        for index in 0..count {
            if let Ok(item) = binding_item(window, computer, index as i32) {
                groups[group].push((item.label.clone(), vec![item]));
            }
        }
    }
    for index in 0..window.get_tray_script_inputs().row_count() {
        if let Ok(item) = script_item(window, index as i32) {
            groups[3].push((item.label.clone(), vec![item]));
        }
    }
    groups
}

fn prepare_picker(window: &SettingsWindow, ha: &Manager, selected: Option<&TrayAction>) -> crate::MacroSelection {
    let mut selection = crate::MacroSelection {
        category_index: 0, target_index: 0, action_index: 0,
    };
    let mut categories = Vec::new();
    for (ci, group) in tray_choices(window, ha).into_iter().enumerate() {
        let mut labels = vec![SharedString::from("Target")];
        let mut targets = Vec::new();
        for (ti, (name, items)) in group.into_iter().enumerate() {
            labels.push(name.into());
            let mut keys = Vec::new();
            let mut actions = vec![SharedString::from("Action")];
            for (ai, item) in items.into_iter().enumerate() {
                if selected == Some(&item.action) {
                    selection = crate::MacroSelection {
                        category_index: ci as i32 + 1,
                        target_index: ti as i32 + 1,
                        action_index: ai as i32 + 1,
                    };
                }
                keys.push(serde_json::to_string(&item.action).unwrap_or_default().into());
                actions.push(display_parts(&item).2.into());
            }
            targets.push(crate::MacroTargetRow { keys: model(keys), actions: model(actions) });
        }
        categories.push(crate::MacroCategoryRow {
            labels: model(labels),
            targets: ModelRc::new(VecModel::from(targets)),
        });
    }
    window.set_tray_catalog_groups(ModelRc::new(VecModel::from(categories)));
    selection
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
        if item.alias.is_empty()
            && let TrayAction::Direct(binding) = &item.action
                && !item.label.contains(&binding.entity) && !item.label.contains(" / ") {
                    item.alias = item.label.clone();
                    item.label = format!("{} / {}", binding.entity, binding.service);
                    migrated = true;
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

    let dispatch = Rc::new(dispatch);
    if let Err(e) = schedule::attach(window, ha.clone(), dispatch.clone()) {
        window.set_schedule_status(format!("Schedule unavailable: {e}").into());
    }

    let run = Rc::new(move |action: TrayAction| {
        general.play_key();
        dispatch(action);
    });

    let state = items.clone();
    let weak = window.as_weak();
    let manager = ha.clone();
    window.on_tray_prepare(move |index| {
        let Some(w) = weak.upgrade() else {
            return crate::MacroSelection { category_index: 0, target_index: 0, action_index: 0 };
        };
        let selected = if index >= 0 {
            state.borrow().get(index as usize).map(|item| item.action.clone())
        } else { None };
        prepare_picker(&w, &manager, selected.as_ref())
    });

    let state = items.clone();
    let w = window.as_weak();
    let t = tray.as_weak();
    let manager = ha.clone();
    let execute = run.clone();
    window.on_tray_commit(move |index, key, alias, test| {
        let (Some(w), Some(t)) = (w.upgrade(), t.upgrade()) else { return false; };
        let result = (|| -> Result<(), String> {
            let mut next = state.borrow().clone();
            if index < -1 || (index >= 0 && index as usize >= next.len()) {
                return Err("Menu item not found".into());
            }
            let mut item = if key.is_empty() && index >= 0 && !test {
                // An unavailable saved action can still have its alias changed.
                next[index as usize].clone()
            } else {
                let requested: TrayAction = serde_json::from_str(key.as_str())
                    .map_err(|_| "Select an action".to_owned())?;
                tray_choices(&w, &manager).into_iter().flatten()
                    .flat_map(|(_, items)| items)
                    .find(|item| item.action == requested)
                    .ok_or("Action unavailable")?
            };
            if test {
                execute(item.action);
                return Ok(());
            }
            let alias = alias.trim();
            if alias.chars().any(char::is_control) {
                return Err("Invalid menu name".into());
            }
            if next.iter().enumerate().any(|(i, old)| i as i32 != index && old.action == item.action) {
                return Err("Action already added".into());
            }
            item.alias = alias.to_owned();
            if index == -1 { next.push(item); }
            else { next[index as usize] = item; }
            persist(&next).map_err(|e| format!("Save failed: {e}"))?;
            *state.borrow_mut() = next.clone();
            refresh(&w, &t, &next);
            Ok(())
        })();
        match result {
            Ok(()) => { w.set_tray_status("".into()); true }
            Err(e) => { w.set_tray_status(e.into()); false }
        }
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

#[path = "schedule.rs"]
mod schedule;
