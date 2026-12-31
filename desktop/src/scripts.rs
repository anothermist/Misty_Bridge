use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub note: String,
    pub command: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub input: String,
    pub code: String,
    pub note: String,
    pub command: String,
}
type Entries = BTreeMap<String, BTreeMap<String, Entry>>;
pub struct Scripts {
    path: PathBuf,
    entries: Entries,
}
static RUNNING: AtomicUsize = AtomicUsize::new(0);
impl Scripts {
    pub fn load() -> Result<Self, Box<dyn std::error::Error>> {
        let path = crate::general::config_dir().join("scripts.json");
        let entries = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self { path, entries })
    }
    pub fn get(&self, uid: &str, input: &str) -> Option<&Entry> {
        self.entries.get(uid)?.get(input)
    }
    pub fn edit(
        &mut self,
        uid: &str,
        input: &str,
        note: &str,
        command: &str,
        test: bool,
    ) -> Result<Option<Entry>, String> {
        let valid_ir = input
            .strip_prefix("IR1 NEC ")
            .and_then(crate::actions::ir_key)
            .as_deref()
            == Some(input);
        if !crate::actions::valid_uid(uid) || !(crate::actions::INPUTS.contains(&input) || valid_ir)
        {
            return Err("Invalid script input".into());
        }
        if command.len() > 16384 || command.contains('\0') {
            return Err("Invalid command".into());
        }
        let draft = (!command.trim().is_empty()).then(|| Entry {
            note: note.trim().into(),
            command: command.into(),
        });
        if test {
            return draft.map(Some).ok_or_else(|| "No command assigned".into());
        }
        let mut next = self.entries.clone();
        if let Some(entry) = draft {
            next.entry(uid.into())
                .or_default()
                .insert(input.into(), entry);
        } else if let Some(items) = next.get_mut(uid) {
            items.remove(input);
        }
        if next == self.entries {
            return Ok(None);
        }
        let data = serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?;
        crate::general::atomic_write(&self.path, &data, 0o600)
            .map_err(|e| format!("Save failed: {e}"))?;
        self.entries = next;
        Ok(None)
    }
    pub fn rows(&self, uid: &str) -> (Vec<Row>, Vec<Row>) {
        let row = |input: &str, code: &str| {
            let entry = self.get(uid, input).cloned().unwrap_or_default();
            Row {
                input: input.into(),
                code: code.into(),
                note: entry.note,
                command: entry.command,
            }
        };
        let rf = crate::actions::INPUTS
            .iter()
            .map(|input| row(input, input))
            .collect();
        let ir = self
            .entries
            .get(uid)
            .into_iter()
            .flat_map(|m| m.keys())
            .filter_map(|input| {
                let code = input.strip_prefix("IR1 NEC ")?;
                Some(row(input, code))
            })
            .collect();
        (rf, ir)
    }
}

pub fn execute(entry: &Entry, report: impl FnOnce(String) + Send + 'static) -> Result<(), String> {
    if entry.command.trim().is_empty() {
        return Err("No command assigned".into());
    }
    if RUNNING
        .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            (n < 8).then_some(n + 1)
        })
        .is_err()
    {
        return Err("Too many running scripts".into());
    }
    let command = entry.command.clone();
    let result = std::thread::Builder::new()
        .name("misty-script".into())
        .spawn(move || {
            struct Guard;
            impl Drop for Guard {
                fn drop(&mut self) {
                    RUNNING.fetch_sub(1, Ordering::AcqRel);
                }
            }
            let _guard = Guard;
            let mut process = Command::new("/bin/sh");
            process
                .arg("-c")
                .arg(command)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            if let Some(home) = dirs::home_dir() {
                process.current_dir(home);
            }
            report(match process.status() {
                Ok(status) if status.success() => format!("Script completed: {status}"),
                Ok(status) => format!("Script failed: {status}"),
                Err(e) => format!("Script failed: {e}"),
            });
        });
    if let Err(e) = result {
        RUNNING.fetch_sub(1, Ordering::AcqRel);
        return Err(e.to_string());
    }
    Ok(())
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct NamedData {
    next_id: u64,
    entries: BTreeMap<String, Entry>,
}

pub struct NamedScripts {
    path: PathBuf,
    data: NamedData,
}

impl NamedScripts {
    pub fn load() -> Result<Self, Box<dyn std::error::Error>> {
        let path = crate::general::config_dir().join("named-scripts.json");
        let data = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => NamedData::default(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self { path, data })
    }

    pub fn entry(name: &str, command: &str) -> Result<Entry, String> {
        if name.trim().is_empty() {
            return Err("Enter a name".into());
        }
        if command.trim().is_empty() {
            return Err("Enter a shell command".into());
        }
        if command.len() > 16384 || command.contains('\0') {
            return Err("Invalid command".into());
        }
        Ok(Entry {
            note: name.trim().into(),
            command: command.into(),
        })
    }

    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.data.entries.get(id)
    }

    pub fn rows(&self) -> Vec<Row> {
        self.data
            .entries
            .iter()
            .map(|(id, entry)| Row {
                input: id.clone(),
                code: String::new(),
                note: entry.note.clone(),
                command: entry.command.clone(),
            })
            .collect()
    }

    fn save(&mut self, next: NamedData) -> Result<(), String> {
        let data = serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?;
        crate::general::atomic_write(&self.path, &data, 0o600)
            .map_err(|e| format!("Save failed: {e}"))?;
        self.data = next;
        Ok(())
    }

    pub fn put(&mut self, id: &str, entry: Entry) -> Result<(), String> {
        if self
            .data
            .entries
            .iter()
            .any(|(key, item)| key != id && item.note == entry.note)
        {
            return Err("Script name already exists".into());
        }

        let mut next = self.data.clone();

        let key = if id.is_empty() {
            next.next_id = next
                .next_id
                .checked_add(1)
                .ok_or("Script ID limit reached")?;
            next.next_id.to_string()
        } else {
            if !next.entries.contains_key(id) {
                return Err("Script not found".into());
            }
            id.to_owned()
        };

        next.entries.insert(key, entry);
        self.save(next)
    }

    pub fn remove(&mut self, id: &str) -> Result<(), String> {
        let mut next = self.data.clone();
        next.entries.remove(id).ok_or("Script not found")?;
        self.save(next)
    }
}

#[test]
fn script_preview_preserves_saved_command_even_on_error() {
    let root = std::env::temp_dir().join(format!("misty-scripts-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let mut scripts = Scripts {
        path: root.join("scripts.json"),
        entries: Entries::new(),
    };
    let uid = "000000000000000000000001";
    for input in ["RF1 D2", "RF2 D2", "IR1 NEC 12345678"] {
        assert!(
            scripts
                .edit(uid, input, "saved", "echo saved", false)
                .unwrap()
                .is_none()
        );
        let disk = fs::read(&scripts.path).unwrap();
        let draft = scripts
            .edit(uid, input, " test ", "echo draft", true)
            .unwrap()
            .unwrap();
        assert_eq!(draft.note, "test");
        assert_eq!(draft.command, "echo draft");
        assert!(scripts.edit(uid, input, "", "", true).is_err());
        assert!(scripts.edit(uid, input, "", "bad\0", true).is_err());
        assert_eq!(scripts.get(uid, input).unwrap().command, "echo saved");
        assert_eq!(fs::read(&scripts.path).unwrap(), disk);
        scripts.edit(uid, input, "", "", false).unwrap();
        assert!(scripts.get(uid, input).is_none());
    }
    fs::remove_dir_all(root).unwrap();
}
