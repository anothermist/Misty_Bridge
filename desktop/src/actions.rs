use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Disabled,
    #[serde(rename = "toggle_light1")]
    ToggleStage1,
    #[serde(rename = "toggle_light2")]
    ToggleStage2,
    AllOn,
    AllOff,
    #[serde(rename = "brighter")]
    Increase,
    #[serde(rename = "darker")]
    Decrease,
    ToggleAll,
    Pc(crate::pc::PcAction),
    Direct,
}

impl Action {
    pub fn from_label(label: &str) -> Option<Self> {
        match label {
            "Disabled" => Some(Self::Disabled),
            "Toggle stage 1" => Some(Self::ToggleStage1),
            "Toggle stage 2" => Some(Self::ToggleStage2),
            "Turn all devices on" => Some(Self::AllOn),
            "Turn all devices off" => Some(Self::AllOff),
            "Increase" => Some(Self::Increase),
            "Decrease" => Some(Self::Decrease),
            "Toggle all devices" => Some(Self::ToggleAll),
            _ => crate::pc::PcAction::from_label(label).map(Self::Pc),
        }
    }

    pub fn index(self) -> i32 {
        match self {
            Self::Disabled => 0,
            Self::ToggleStage1 => 1,
            Self::ToggleStage2 => 2,
            Self::AllOn => 3,
            Self::AllOff => 4,
            Self::Increase => 5,
            Self::Decrease => 6,
            Self::ToggleAll => 7,
            Self::Pc(action) => action.index(),
            Self::Direct => -1,
        }
    }
}

pub const INPUTS: [&str; 16] = [
    "RF1 D0", "RF1 D1", "RF1 D2", "RF1 D3", "RF2 D0", "RF2 D1", "RF2 D2", "RF2 D3", "RF3 D0",
    "RF3 D1", "RF3 D2", "RF3 D3", "RF4 D0", "RF4 D1", "RF4 D2", "RF4 D3",
];

pub fn ir_key(code: &str) -> Option<String> {
    let code = code.trim().to_ascii_uppercase();
    let code = code.strip_prefix("0X").unwrap_or(&code);

    if code.len() != 8 || !code.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }

    Some(format!("IR1 NEC {code}"))
}

pub fn valid_uid(uid: &str) -> bool {
    uid.len() == 24 && uid.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectBinding {
    pub server: String,
    pub entity: String,
    pub service: String,
}

#[derive(Debug)]
pub enum HomeRequest {
    Group(Action, bool),
    Direct(DirectBinding),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
enum Assignment {
    Legacy(Action),
    Group {
        action: Action,
        note: String,
        rf2: bool,
    },
    Named {
        action: Action,
        note: String,
    },
    Direct {
        target: DirectBinding,
        note: String,
    },
    RfLink {
        rf_target: crate::ir_links::Target,
        note: String,
    },
}

impl Assignment {
    fn action(&self) -> Action {
        match self {
            Self::Legacy(action) => *action,
            Self::Named { action, .. } | Self::Group { action, .. } => *action,
            Self::Direct { .. } => Action::Direct,
            Self::RfLink { .. } => Action::Disabled,
        }
    }

    fn note(&self) -> &str {
        if let Action::Pc(pc) = self.action()
            && (matches!(self, Self::Legacy(_))
                || matches!(self, Self::Named { note, .. }
                    if note.trim().is_empty()))
            {
                return crate::pc::GROUPS.iter()
                    .flat_map(|(_, items)| items.iter())
                    .find_map(|(action, label)| (*action == pc).then_some(*label))
                    .unwrap_or("");
            }

        match self {
            Self::Legacy(_) => "",
            Self::Named { note, .. }
            | Self::Group { note, .. }
            | Self::Direct { note, .. }
            | Self::RfLink { note, .. } => note,
        }
    }
}

type Assignments = BTreeMap<String, BTreeMap<String, Assignment>>;

pub type TraySources = Vec<(String, String)>;

pub struct Bindings {
    path: PathBuf,
    assignments: Assignments,
}

impl Bindings {
    pub fn load() -> Result<Self, Box<dyn std::error::Error>> {
        let path = crate::general::config_dir().join("actions.json");

        if path.exists() {
            let mut assignments: Assignments = serde_json::from_slice(&fs::read(&path)?)?;
            for items in assignments.values_mut() {
                let legacy_pc = items
                    .iter()
                    .filter(|(key, item)| {
                        !key.starts_with("PC:") && matches!(item.action(), Action::Pc(_))
                    })
                    .map(|(key, _)| key.clone())
                    .collect::<Vec<_>>();
                for key in legacy_pc {
                    if let Some(item) = items.remove(&key) {
                        items.entry(format!("PC:{key}")).or_insert(item);
                    }
                }
            }

            return Ok(Self { path, assignments });
        }

        let assignments = BTreeMap::new();

        let bindings = Self { path, assignments };
        bindings.save(&bindings.assignments)?;

        Ok(bindings)
    }

    fn save(&self, assignments: &Assignments) -> Result<(), Box<dyn std::error::Error>> {
        let data = serde_json::to_vec_pretty(assignments)?;
        crate::general::atomic_write(&self.path, &data, 0o600)?;
        Ok(())
    }

    pub fn get(&self, uid: &str, input: &str) -> Action {
        self.assignments
            .get(uid)
            .and_then(|inputs| inputs.get(input))
            .map(Assignment::action)
            .unwrap_or(Action::Disabled)
    }

    pub fn note(&self, uid: &str, input: &str) -> &str {
        self.assignments
            .get(uid)
            .and_then(|items| items.get(input))
            .map(Assignment::note)
            .unwrap_or("")
    }

    pub fn get_pc(&self, uid: &str, input: &str) -> Action {
        self.get(uid, &format!("PC:{input}"))
    }

    pub fn set_pc_ir(
        &mut self,
        uid: &str,
        input: &str,
        action: Action,
        note: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        if !valid_uid(uid)
            || input.strip_prefix("IR1 NEC ").and_then(ir_key).as_deref() != Some(input)
            || !(matches!(action, Action::Pc(_)) || action == Action::Disabled)
        {
            return Err("Invalid computer assignment".into());
        }
        let mut next = self.assignments.clone();
        let items = next.entry(uid.to_owned()).or_default();
        let key = format!("PC:{input}");
        if action == Action::Disabled {
            items.remove(&key);
        } else {
            items.insert(
                key,
                Assignment::Named {
                    action,
                    note: note.trim().to_owned(),
                },
            );
        }
        self.save(&next)?;
        self.assignments = next;
        Ok(())
    }

    pub fn group_rf2(&self, uid: &str, input: &str) -> bool {
        match self.assignments.get(uid).and_then(|items| items.get(input)) {
            Some(Assignment::Group { rf2, .. }) => *rf2,
            // Legacy RF2 bindings retain their second group. Legacy IR uses RF1.
            _ => input.starts_with("RF2 "),
        }
    }

    pub fn edit_home(
        &mut self,
        uid: &str,
        input: &str,
        note: &str,
        request: HomeRequest,
        test: bool,
    ) -> Result<Option<HomeRequest>, String> {
        if test {
            if matches!(request, HomeRequest::Group(Action::Disabled, _)) {
                return Err("No action assigned".into());
            }
            return Ok(Some(request));
        }
        match request {
            HomeRequest::Group(action, rf2) => self.set_group(uid, input, action, note, rf2),
            HomeRequest::Direct(binding) => self.set_direct(uid, input, binding, note),
        }
        .map_err(|e| e.to_string())?;
        Ok(None)
    }

    pub fn set_group(
        &mut self,
        uid: &str,
        input: &str,
        action: Action,
        note: &str,
        rf2: bool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let valid_ir = input.strip_prefix("IR1 NEC ").and_then(ir_key).as_deref() == Some(input);
        if !valid_uid(uid)
            || !(INPUTS.contains(&input) || valid_ir)
            || matches!(action, Action::Pc(_) | Action::Direct)
        {
            return Err("Invalid control group assignment".into());
        }
        let mut next = self.assignments.clone();
        let items = next.entry(uid.to_owned()).or_default();
        if valid_ir && action == Action::Disabled {
            items.remove(input);
        } else {
            items.insert(
                input.to_owned(),
                Assignment::Group {
                    action,
                    note: note.trim().to_owned(),
                    rf2,
                },
            );
        }
        self.save(&next)?;
        self.assignments = next;
        Ok(())
    }

    pub fn direct(&self, uid: &str, input: &str) -> Option<DirectBinding> {
        match self.assignments.get(uid)?.get(input)? {
            Assignment::Direct { target, .. } => Some(target.clone()),
            _ => None,
        }
    }

    pub fn set_direct(
        &mut self,
        uid: &str,
        input: &str,
        target: DirectBinding,
        note: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let valid_ir = input.strip_prefix("IR1 NEC ").and_then(ir_key).as_deref() == Some(input);
        if !valid_uid(uid) || !(INPUTS.contains(&input) || valid_ir) {
            return Err("Invalid controller or input".into());
        }
        let mut next = self.assignments.clone();
        next.entry(uid.to_owned()).or_default().insert(
            input.to_owned(),
            Assignment::Direct {
                target,
                note: note.trim().to_owned(),
            },
        );
        self.save(&next)?;
        self.assignments = next;
        Ok(())
    }

    pub fn rf_link(&self, uid: &str, input: &str) -> Option<&crate::ir_links::Target> {
        match self.assignments.get(uid)?.get(input)? {
            Assignment::RfLink { rf_target, .. } => Some(rf_target),
            _ => None,
        }
    }

    pub fn set_rf_link(
        &mut self,
        uid: &str,
        input: &str,
        target: crate::ir_links::Target,
        note: &str,
    ) -> Result<(), String> {
        if !valid_uid(uid) || !INPUTS.contains(&input) {
            return Err("Invalid RF input".into());
        }

        let mut next = self.assignments.clone();

        next.entry(uid.to_owned()).or_default().insert(
            input.to_owned(),
            Assignment::RfLink {
                rf_target: target,
                note: note.trim().to_owned(),
            },
        );

        self.save(&next).map_err(|e| e.to_string())?;
        self.assignments = next;
        Ok(())
    }

    pub fn tray_sources(&self) -> (TraySources, TraySources) {
        let mut home = Vec::new();
        let mut computer_actions = Vec::new();

        for (uid, entries) in &self.assignments {
            if !valid_uid(uid) {
                continue;
            }

            for (key, item) in entries {
                let computer = key.starts_with("PC:");
                let input = key.strip_prefix("PC:").unwrap_or(key.as_str());
                let action = item.action();

                if action == Action::Disabled || matches!(action, Action::Pc(_)) != computer {
                    continue;
                }

                let label = item.note().trim();

                if label.is_empty() {
                    continue;
                }

                let source = (label.to_owned(), format!("{uid}|{input}"));

                if computer {
                    computer_actions.push(source);
                } else {
                    home.push(source);
                }
            }
        }

        (home, computer_actions)
    }

    pub fn ir_rows(&self, uid: &str) -> Vec<(String, String, Action)> {
        self.assignments
            .get(uid)
            .into_iter()
            .flat_map(|items| items.iter())
            .filter_map(|(key, item)| {
                let code = key
                    .strip_prefix("PC:")
                    .unwrap_or(key)
                    .strip_prefix("IR1 NEC ")?;
                Some((code.to_owned(), item.note().to_owned(), item.action()))
            })
            .collect()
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
        let valid_ir = input.strip_prefix("IR1 NEC ").and_then(ir_key).as_deref() == Some(input);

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rf_previews_do_not_change_either_group() {
        let dir = std::env::temp_dir().join(format!("misty-rf-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let mut b = Bindings {
            path: dir.join("actions.json"),
            assignments: BTreeMap::new(),
        };
        let uid = "000000000000000000000001";
        let channels = [("RF1 D0", false), ("RF2 D0", true)];
        for (input, rf2) in channels {
            let save = HomeRequest::Group(Action::AllOn, rf2);
            assert!(
                b.edit_home(uid, input, "saved", save, false)
                    .unwrap()
                    .is_none()
            );
        }
        let disk = fs::read(&b.path).unwrap();
        for (input, rf2) in channels {
            let draft = HomeRequest::Group(Action::AllOff, !rf2);
            assert!(matches!(b.edit_home(uid,input,"draft",draft,true).unwrap(),
                Some(HomeRequest::Group(Action::AllOff,group)) if group != rf2));
            let direct = DirectBinding {
                server: "http://ha.local:8123".into(),
                entity: "switch.kitchen".into(),
                service: "toggle".into(),
            };
            let draft = HomeRequest::Direct(direct.clone());
            assert!(matches!(b.edit_home(uid,input,"",draft,true).unwrap(),
                Some(HomeRequest::Direct(value)) if value == direct));
            let off = HomeRequest::Group(Action::Disabled, rf2);
            assert!(b.edit_home(uid, input, "", off, true).is_err());
            assert_eq!(b.group_rf2(uid, input), rf2);
            assert_eq!(b.get(uid, input), Action::AllOn);
            assert_eq!(b.note(uid, input), "saved");
            assert_eq!(fs::read(&b.path).unwrap(), disk);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn home_and_computer_bindings_are_independent() {
        let dir = std::env::temp_dir().join(format!("misty-bindings-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut b = Bindings {
            path: dir.join("actions.json"),
            assignments: BTreeMap::new(),
        };
        let uid = "000000000000000000000001";
        let input = "IR1 NEC 12345678";
        let pc = Action::Pc(crate::pc::PcAction::ToggleMode);
        b.set_pc_ir(uid, input, pc, "PC").unwrap();
        b.set_ir(uid, input, Action::ToggleStage1, "Home").unwrap();
        assert_eq!(b.get_pc(uid, input), pc);
        assert_eq!(b.get(uid, input), Action::ToggleStage1);
        assert_eq!(b.ir_rows(uid).len(), 2);
        b.set_ir(uid, input, Action::Disabled, "").unwrap();
        assert_eq!(b.get_pc(uid, input), pc);
        assert_eq!(b.get(uid, input), Action::Disabled);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn explicit_control_groups_survive_serialization() {
        let uid = "000000000000000000000001";
        let input = "IR1 NEC 12345678";
        let group = Assignment::Group {
            action: Action::Increase,
            note: "Up".into(),
            rf2: true,
        };
        let restored: Assignment =
            serde_json::from_str(&serde_json::to_string(&group).unwrap()).unwrap();
        assert_eq!(group, restored);
        let b = Bindings {
            path: PathBuf::new(),
            assignments: BTreeMap::from([(
                uid.to_owned(),
                BTreeMap::from([(input.to_owned(), restored)]),
            )]),
        };
        assert!(b.group_rf2(uid, input));
        assert!(b.group_rf2(uid, "RF2 D0"));
        assert!(!b.group_rf2(uid, "RF1 D0"));
        assert!(!b.group_rf2(uid, "IR1 NEC 87654321"));
    }

    #[test]
    fn legacy_and_direct_bindings_round_trip() {
        let legacy: Assignment = serde_json::from_str("\"toggle_light1\"").unwrap();
        assert_eq!(legacy.action(), Action::ToggleStage1);
        let old_ir: Assignment =
            serde_json::from_str(r#"{"action":"brighter","note":"Up"}"#).unwrap();
        assert_eq!(old_ir.action(), Action::Increase);
        let direct = Assignment::Direct {
            target: DirectBinding {
                server: "http://ha.local:8123".into(),
                entity: "switch.kitchen".into(),
                service: "toggle".into(),
            },
            note: "Kitchen".into(),
        };
        let restored: Assignment =
            serde_json::from_str(&serde_json::to_string(&direct).unwrap()).unwrap();
        assert_eq!(direct, restored);
        assert_eq!(restored.action(), Action::Direct);
    }
}
