use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Disabled,
    ToggleLight1,
    ToggleLight2,
    AllOn,
    AllOff,
    Brighter,
    Darker,
    ToggleAll,
    Pc(crate::pc::PcAction),
}

impl Action {
    pub fn from_label(label: &str) -> Option<Self> {
        match label {
            "Disabled" => Some(Self::Disabled),
            "Toggle light 1" => Some(Self::ToggleLight1),
            "Toggle light 2" => Some(Self::ToggleLight2),
            "Turn all lights on" => Some(Self::AllOn),
            "Turn all lights off" => Some(Self::AllOff),
            "Increase light level" => Some(Self::Brighter),
            "Decrease light level" => Some(Self::Darker),
            "Toggle all lights" => Some(Self::ToggleAll),
            _ => crate::pc::PcAction::from_label(label).map(Self::Pc),
        }
    }

    pub fn index(self) -> i32 {
        match self {
            Self::Disabled => 0,
            Self::ToggleLight1 => 1,
            Self::ToggleLight2 => 2,
            Self::AllOn => 3,
            Self::AllOff => 4,
            Self::Brighter => 5,
            Self::Darker => 6,
            Self::ToggleAll => 7,
            Self::Pc(action) => action.index(),
        }
    }
}

pub const INPUTS: [&str; 4] = ["RF1 D0", "RF1 D1", "RF1 D2", "RF1 D3"];

pub fn ir_key(code: &str) -> Option<String> {
    let code = code.trim().to_ascii_uppercase();
    let code = code.strip_prefix("0X").unwrap_or(&code);

    if code.len() != 8 || !code.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }

    Some(format!("IR1 HASH {code}"))
}

pub fn valid_uid(uid: &str) -> bool {
    uid.len() == 24 && uid.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum Assignment {
    Legacy(Action),
    Named { action: Action, note: String },
}

impl Assignment {
    fn action(&self) -> Action {
        match self {
            Self::Legacy(action) => *action,
            Self::Named { action, .. } => *action,
        }
    }

    fn note(&self) -> &str {
        match self {
            Self::Legacy(_) => "",
            Self::Named { note, .. } => note,
        }
    }
}

type Assignments = BTreeMap<String, BTreeMap<String, Assignment>>;

pub struct Bindings {
    path: PathBuf,
    assignments: Assignments,
}

impl Bindings {
    pub fn load() -> Result<Self, Box<dyn std::error::Error>> {
        let path = dirs::config_dir()
            .ok_or("Config directory not found")?
            .join("misty-bridge/actions.json");

        if path.exists() {
            let assignments = serde_json::from_slice(&fs::read(&path)?)?;

            return Ok(Self { path, assignments });
        }

        let assignments = BTreeMap::from([(
            "51FF74064970515631122487".to_owned(),
            BTreeMap::from([
                ("RF1 D0".to_owned(), Assignment::Legacy(Action::AllOn)),
                (
                    "RF1 D1".to_owned(),
                    Assignment::Legacy(Action::ToggleLight1),
                ),
                (
                    "RF1 D2".to_owned(),
                    Assignment::Legacy(Action::ToggleLight2),
                ),
                ("RF1 D3".to_owned(), Assignment::Legacy(Action::AllOff)),
            ]),
        )]);

        let bindings = Self { path, assignments };
        bindings.save(&bindings.assignments)?;

        Ok(bindings)
    }

    fn save(&self, assignments: &Assignments) -> Result<(), Box<dyn std::error::Error>> {
        let temporary = self.path.with_extension("tmp");

        fs::write(&temporary, serde_json::to_vec_pretty(assignments)?)?;

        fs::rename(temporary, &self.path)?;
        Ok(())
    }

    pub fn get(&self, uid: &str, input: &str) -> Action {
        self.assignments
            .get(uid)
            .and_then(|inputs| inputs.get(input))
            .map(Assignment::action)
            .unwrap_or(Action::Disabled)
    }

    pub fn ir_rows(&self, uid: &str) -> Vec<(String, String, Action)> {
        self.assignments
            .get(uid)
            .into_iter()
            .flat_map(|items| items.iter())
            .filter_map(|(key, item)| {
                let code = key.strip_prefix("IR1 HASH ")?;
                Some((code.to_owned(), item.note().to_owned(), item.action()))
            })
            .collect()
    }

    pub fn indices(&self, uid: &str) -> [i32; 4] {
        INPUTS.map(|input| self.get(uid, input).index())
    }

    pub fn set(
        &mut self,
        uid: &str,
        input: &str,
        action: Action,
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.store(uid, input, action, "")
    }

    pub fn set_ir(
        &mut self,
        uid: &str,
        input: &str,
        action: Action,
        note: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.store(uid, input, action, note)
    }

    fn store(
        &mut self,
        uid: &str,
        input: &str,
        action: Action,
        note: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let valid_ir = input.strip_prefix("IR1 HASH ").and_then(ir_key).as_deref() == Some(input);

        if !valid_uid(uid) || !(INPUTS.contains(&input) || valid_ir) {
            return Err("Invalid controller or input".into());
        }

        let mut next = self.assignments.clone();
        let items = next.entry(uid.to_owned()).or_default();

        if valid_ir && action == Action::Disabled {
            items.remove(input);
        } else if valid_ir {
            items.insert(
                input.to_owned(),
                Assignment::Named {
                    action,
                    note: note.trim().to_owned(),
                },
            );
        } else {
            items.insert(input.to_owned(), Assignment::Legacy(action));
        }

        self.save(&next)?;
        self.assignments = next;

        Ok(())
    }
}
