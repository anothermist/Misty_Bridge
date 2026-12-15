use crate::{actions::Bindings, general, scripts::NamedScripts, tray_actions::TrayAction};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::PathBuf};

pub type Sources = Vec<(String, String)>;

pub struct MacroEdit<'a> {
    pub op: i32,
    pub step: i32,
    pub index: i32,
    pub value: &'a str,
    pub key: &'a str,
}

#[derive(Clone, PartialEq, Eq)]
pub struct MacroActionView {
    pub key: String,
    pub category: String,
    pub target: String,
    pub action: String,
}

fn action_view(key: &str, sources: &Sources) -> MacroActionView {
    let label = sources.iter()
        .find(|(k, _)| k == key)
        .map(|(_, label)| label.as_str());

    let body = label.and_then(|s| {
        s.split_once(" / ").map(|(_, body)| body)
    });

    let kind = key.split('|').next().unwrap_or("");

    let category = match kind {
        "home" => "Home Assistant",
        "computer" => "Computer",
        "script" => "Scripts",
        _ => "Unknown",
    };

    let (target, action) = if kind == "home" {
        body.and_then(|s| s.rsplit_once(" / "))
            .unwrap_or_else(|| {
                if let Some(body) = body {
                    (body, "Run")
                } else {
                    let mut parts = key.rsplit('|');
                    let action = parts.next().unwrap_or("");
                    let target = parts.next().unwrap_or(key);
                    (target, action)
                }
            })
    } else {
        (body.unwrap_or(key), "Run")
    };

    MacroActionView {
        key: key.to_owned(),
        category: category.into(),
        target: target.into(),
        action: if label.is_some() {
            action.into()
        } else {
            format!("{action} - Unavailable")
        },
    }
}

fn default_steps() -> Vec<Vec<String>> {
    vec![Vec::new()]
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Macro {
    id: u64,
    name: String,
    #[serde(default)]
    cycle: bool,
    #[serde(default = "default_steps")]
    steps: Vec<Vec<String>>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct MacroRow {
    pub id: String,
    pub name: String,
    pub cycle: bool,
    pub position: String,
    pub steps: Vec<Vec<MacroActionView>>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct View {
    pub rows: Vec<MacroRow>,
    pub status: String,
}

pub struct Store {
    path: PathBuf,
    items: Vec<Macro>,
    selected: Option<usize>,
    step: usize,
    cursors: BTreeMap<u64, usize>,
}

pub fn sources(bindings: &Bindings, scripts: &NamedScripts) -> Sources {
    let (home, computer) = bindings.tray_sources();
    let mut result = Vec::new();

    for (group, name) in crate::ha_catalog::GROUP_LABELS.iter().enumerate() {
        for &label in crate::ha_catalog::GROUP_ACTIONS.iter().skip(1) {
            result.push((
                format!("home|group|{group}|{label}"),
                format!("Home Assistant / {name} / {label}"),
            ));
        }
    }

    for (name, key) in home {
        result.push((format!("home|{key}"), format!("Home Assistant / {name}")));
    }

    for (name, key) in computer {
        result.push((format!("computer|{key}"), format!("Computer / {name}")));
    }

    for row in scripts.rows() {
        result.push((
            format!("script|{}", row.input),
            format!("Script / {}", row.note),
        ));
    }

    result
}

pub fn sources_with_catalog(
    bindings: &Bindings,
    scripts: &NamedScripts,
    catalog: &crate::ha_catalog::Catalog,
) -> Sources {
    let mut result = sources(bindings, scripts);

    for target in &catalog.targets {
        for action in &target.actions {
            result.push((
                format!(
                    "home|direct|{}|{}|{}",
                    catalog.server, target.entity, action.service
                ),
                format!(
                    "Home Assistant / {} / {}",
                    target.label.strip_suffix(
                        &format!(" ({})", target.entity)
                    ).unwrap_or(target.label.as_str()),
                    action.label
                ),
            ));
        }
    }

    result
}

fn resolve(key: &str) -> Result<TrayAction, String> {
    let (kind, value) = key.split_once('|').ok_or("Invalid macro action")?;

    if kind == "home" {
        if let Some(value) = value.strip_prefix("direct|") {
            let mut parts = value.split('|');
            let server = parts.next().ok_or("Missing server")?;
            let entity = parts.next().ok_or("Missing entity")?;
            let service = parts.next().ok_or("Missing service")?;

            if server.is_empty()
                || entity.is_empty()
                || service.is_empty()
                || parts.next().is_some()
            {
                return Err("Invalid direct action".into());
            }

            return Ok(TrayAction::Direct(crate::actions::DirectBinding {
                server: server.into(),
                entity: entity.into(),
                service: service.into(),
            }));
        }

        if let Some(value) = value.strip_prefix("group|") {
            let (group, label) = value.split_once('|')
                .ok_or("Invalid group action")?;

            let rf2 = match group {
                "0" => false,
                "1" => true,
                _ => return Err("Invalid control group".into()),
            };

            let action = crate::actions::Action::from_label(label)
                .ok_or("Invalid group action")?;

            return Ok(TrayAction::Group { action, rf2 });
        }
    }

    if kind == "script" {
        return Ok(TrayAction::NamedScript { id: value.into() });
    }

    let (uid, input) = value.split_once('|').ok_or("Invalid receiver action")?;

    match kind {
        "home" | "computer" => Ok(TrayAction::Binding {
            uid: uid.into(),
            input: input.into(),
            computer: kind == "computer",
        }),
        _ => Err("Invalid action type".into()),
    }
}

fn next_step(
    current: Option<usize>,
    count: usize,
    increase: bool,
    cycle: bool,
) -> Result<usize, String> {
    if count == 0 {
        return Err("No steps".into());
    }

    if count == 1 {
        return Ok(0);
    }

    match (current, increase) {
        (None, true) => Ok(0),
        (None, false) => Ok(count - 1),
        (Some(i), true) if i + 1 < count => Ok(i + 1),
        (Some(i), false) if i > 0 => Ok(i - 1),
        (_, true) if cycle => Ok(0),
        (_, false) if cycle => Ok(count - 1),
        (_, true) => Err("Last step reached".into()),
        (_, false) => Err("First step reached".into()),
    }
}

impl Store {
    pub fn load() -> Result<Self, Box<dyn std::error::Error>> {
        let path = general::config_dir().join("macros.json");

        let items: Vec<Macro> = match fs::read(&path) {
            Ok(data) => serde_json::from_slice(&data)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.into()),
        };

        let selected = (!items.is_empty()).then_some(0);

        Ok(Self {
            path,
            items,
            selected,
            step: 0,
            cursors: BTreeMap::new(),
        })
    }

    fn save(&mut self, next: Vec<Macro>) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?;

        general::atomic_write(&self.path, &bytes, 0o600)
            .map_err(|e| format!("Save failed: {e}"))?;

        self.items = next;
        Ok(())
    }

    pub fn action_mode(&self, id: &str) -> &'static str {
        let Some(item) = self.items.iter().find(|item| item.id.to_string() == id) else {
            return "Unavailable";
        };
        match (item.steps.len(), item.cycle) {
            (0, _) => "Unavailable",
            (1, _) => "Run",
            (2, true) => "Toggle",
            _ => "Directional",
        }
    }

    pub fn choices(&self) -> Vec<(String, String)> {
        self.items
            .iter()
            .map(|item| (item.id.to_string(), item.name.clone()))
            .collect()
    }

    pub fn view(&self, sources: &Sources, status: &str) -> View {
        View {
            rows: self
                .items
                .iter()
                .map(|item| MacroRow {
                    id: item.id.to_string(),
                    name: item.name.clone(),
                    cycle: item.cycle,
                    position: self
                        .cursors
                        .get(&item.id)
                        .map(|i| format!("Step {}", i + 1))
                        .unwrap_or_default(),
                    steps: item
                        .steps
                        .iter()
                        .map(|step| {
                            step.iter()
                                .map(|key| action_view(key, sources))
                                .collect()
                        })
                        .collect(),
                })
                .collect(),
            status: status.to_owned(),
        }
    }

    pub fn edit_row(
        &mut self,
        id: &str,
        edit: MacroEdit<'_>,
        sources: &Sources,
    ) -> Result<Vec<TrayAction>, String> {
        let MacroEdit { op, step, index, value, key } = edit;
        if op == 14 {
            if !sources.iter().any(|(k, _)| k == key) {
                return Err("Select an action".into());
            }
            return Ok(vec![resolve(key)?]);
        }

        if op == 0 {
            return self.edit(0, 0, value, key, sources);
        }

        let id = id.parse::<u64>().map_err(|_| "Invalid macro ID")?;

        self.selected = Some(
            self.items
                .iter()
                .position(|item| item.id == id)
                .ok_or("Macro not found")?,
        );

        self.step = step.max(0) as usize;

        self.edit(op, index, if matches!(op, 5 | 16) { key } else { value }, "", sources)
    }

    fn edit(
        &mut self,
        op: i32,
        index: i32,
        value: &str,
        first_key: &str,
        sources: &Sources,
    ) -> Result<Vec<TrayAction>, String> {
        let mut next = self.items.clone();

        if op == 0 {
            let name = value.trim();

            if name.is_empty() || name.chars().any(char::is_control) {
                return Err("Invalid name".into());
            }

            if next.iter().any(|m| m.name == name) {
                return Err("Name already exists".into());
            }

            let counter = self.path.with_file_name("macro-id");

            let previous = match fs::read_to_string(&counter) {
                Ok(value) => value.trim().parse::<u64>().map_err(|e| e.to_string())?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
                Err(e) => return Err(e.to_string()),
            };

            let id = next
                .iter()
                .map(|m| m.id)
                .max()
                .unwrap_or(0)
                .max(previous)
                .checked_add(1)
                .ok_or("Macro ID limit reached")?;

            general::atomic_write(&counter, id.to_string().as_bytes(), 0o600)
                .map_err(|e| e.to_string())?;

            if !first_key.is_empty() {
                if !sources.iter().any(|(key, _)| key == first_key) {
                    return Err("Select an action".into());
                }
                resolve(first_key)?;
            }

            next.push(Macro {
                id,
                name: name.into(),
                cycle: false,
                steps: if first_key.is_empty() {
                    vec![Vec::new()]
                } else {
                    vec![vec![first_key.to_owned()]]
                },
            });

            self.save(next)?;
            self.selected = Some(self.items.len() - 1);
            self.step = 0;
            return Ok(Vec::new());
        }

        let selected = self.selected.ok_or("Select a macro")?;
        if op == 15 {
            let name = value.trim();

            if name.is_empty() || name.chars().any(char::is_control) {
                return Err("Invalid name".into());
            }

            if next.iter().enumerate().any(|(i, m)| {
                i != selected && m.name == name
            }) {
                return Err("Name already exists".into());
            }

            next.get_mut(selected)
                .ok_or("Macro not found")?
                .name = name.to_owned();

            self.save(next)?;
            return Ok(Vec::new());
        }

        if op == 15 {
            let name = value.trim();

            if name.is_empty() || name.chars().any(char::is_control) {
                return Err("Invalid name".into());
            }

            if next.iter().enumerate().any(|(i, m)| {
                i != selected && m.name == name
            }) {
                return Err("Name already exists".into());
            }

            next.get_mut(selected)
                .ok_or("Macro not found")?
                .name = name.to_owned();

            self.save(next)?;
            return Ok(Vec::new());
        }

        let item = next.get_mut(selected).ok_or("Macro not found")?;
        let id = item.id;

        if matches!(op, 8..=10) {
            let target = if op == 8 {
                self.step
            } else {
                next_step(
                    self.cursors.get(&id).copied(),
                    item.steps.len(),
                    op == 9,
                    item.cycle,
                )?
            };

            let step = item.steps.get(target).ok_or("Select a step")?;

            if step.is_empty() {
                return Err("Step has no actions".into());
            }

            let actions = step
                .iter()
                .map(|key| {
                    if !sources.iter().any(|(k, _)| k == key)
                        && !key.starts_with("home|direct|")
                    {
                        return Err("Action unavailable".into());
                    }
                    resolve(key)
                })
                .collect::<Result<Vec<_>, String>>()?;

            if op != 8 {
                self.cursors.insert(id, target);
            }

            return Ok(actions);
        }

        if op == 11 {
            next.remove(selected);
            self.save(next)?;
            self.cursors.remove(&id);
            self.selected = (!self.items.is_empty()).then(|| selected.min(self.items.len() - 1));
            self.step = 0;
            return Ok(Vec::new());
        }

        let mut step_index = self.step;

        match op {
            3 => {
                item.steps.push(Vec::new());
                step_index = item.steps.len() - 1;
            }
            4 => {
                if self.step >= item.steps.len() {
                    return Err("Select a step".into());
                }
                item.steps.remove(self.step);
                step_index = self.step.min(item.steps.len().saturating_sub(1));
            }
            5 => {
                if !sources.iter().any(|(key, _)| key == value) {
                    return Err("Select an action".into());
                }
                resolve(value)?;
                item.steps
                    .get_mut(self.step)
                    .ok_or("Select a step")?
                    .push(value.into());
            }
            16 => {
                if !sources.iter().any(|(key, _)| key == value) {
                    return Err("Select an action".into());
                }

                resolve(value)?;

                let action = item.steps
                    .get_mut(self.step)
                    .ok_or("Select a step")?
                    .get_mut(index as usize)
                    .ok_or("Action not found")?;

                *action = value.into();
            }
            6 | 12 | 13 => {
                let step = item.steps.get_mut(self.step).ok_or("Select a step")?;
                let i = index as usize;

                if i >= step.len() {
                    return Err("Action not found".into());
                }

                match op {
                    6 => {
                        step.remove(i);
                    }
                    12 if i > 0 => step.swap(i, i - 1),
                    13 if i + 1 < step.len() => step.swap(i, i + 1),
                    _ => return Ok(Vec::new()),
                }
            }
            7 => item.cycle = index != 0,
            _ => return Err("Invalid macro operation".into()),
        }

        self.save(next)?;
        self.step = step_index;

        if op != 7 {
            self.cursors.remove(&id);
        }

        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_macro_migration() {
        let item: Macro = serde_json::from_str(r#"{"id":1,"name":"HDR Toggle"}"#).unwrap();

        assert_eq!(item.steps.len(), 1);
        assert!(!item.cycle);
    }

    #[test]
    fn cycle_steps() {
        assert_eq!(next_step(Some(0), 1, true, false).unwrap(), 0);
        assert_eq!(next_step(Some(0), 1, false, false).unwrap(), 0);
        assert_eq!(next_step(None, 2, true, true).unwrap(), 0);
        assert_eq!(next_step(Some(0), 2, true, true).unwrap(), 1);
        assert_eq!(next_step(Some(1), 2, true, true).unwrap(), 0);
        assert_eq!(next_step(Some(0), 2, false, true).unwrap(), 1);
        assert!(next_step(Some(1), 2, true, false).is_err());
    }
}
