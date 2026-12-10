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
}

impl Action {
    pub fn from_label(label: &str) -> Option<Self> {
        match label {
            "Disabled" => Some(Self::Disabled),
            "Toggle light 1" => Some(Self::ToggleLight1),
            "Toggle light 2" => Some(Self::ToggleLight2),
            "Turn all lights on" => Some(Self::AllOn),
            "Turn all lights off" => Some(Self::AllOff),
            _ => None,
        }
    }

    pub fn index(self) -> i32 {
        match self {
            Self::Disabled => 0,
            Self::ToggleLight1 => 1,
            Self::ToggleLight2 => 2,
            Self::AllOn => 3,
            Self::AllOff => 4,
        }
    }
}

pub const INPUTS: [&str; 4] = ["RF1 D0", "RF1 D1", "RF1 D2", "RF1 D3"];

pub fn valid_uid(uid: &str) -> bool {
    uid.len() == 24 && uid.bytes().all(|b| b.is_ascii_hexdigit())
}

type Assignments = BTreeMap<String, BTreeMap<String, Action>>;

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
                ("RF1 D0".to_owned(), Action::AllOn),
                ("RF1 D1".to_owned(), Action::ToggleLight1),
                ("RF1 D2".to_owned(), Action::ToggleLight2),
                ("RF1 D3".to_owned(), Action::AllOff),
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
            .copied()
            .unwrap_or(Action::Disabled)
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
        if !valid_uid(uid) || !INPUTS.contains(&input) {
            return Err("Invalid controller or input".into());
        }

        let mut next = self.assignments.clone();

        next.entry(uid.to_owned())
            .or_default()
            .insert(input.to_owned(), action);

        self.save(&next)?;
        self.assignments = next;

        Ok(())
    }
}
