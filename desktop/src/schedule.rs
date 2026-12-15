use super::{tray_choices, display_parts, TrayAction, model};
use crate::{SettingsWindow, MacroSelection, MacroCategoryRow, MacroTargetRow, ScheduleRow, ScheduleDateParts, general, home_assistant::Manager};
use chrono::{Datelike, Local, NaiveDate, NaiveTime, Timelike};
use crate::serial::alarm_link::{self, Slot, Snapshot};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::{cell::RefCell, fs, rc::Rc, sync::Arc, time::Duration};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Action {
    Tray(TrayAction),
    Macro { id: String, op: i32, step: i32 },
    ComputerSound, // Legacy sound-only jobs remain compatible.
    AlarmSound { pattern: u8, #[serde(default)] output: u8 },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Choice {
    action: Action,
    category: String,
    target: String,
    verb: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Job {
    name: String,
    time: String,
    date: String,
    repeat: i32,
    enabled: bool,
    choice: Choice,
    #[serde(default)]
    last_run: String,
    #[serde(skip)]
    hardware: Option<(String, usize, Slot)>,
}

type Jobs = Rc<RefCell<Vec<Job>>>;
type Groups = Vec<Vec<(String, Vec<Choice>)>>;

fn choices(w: &SettingsWindow, ha: &Manager) -> Groups {
    let mut groups: Groups = tray_choices(w, ha).into_iter().enumerate()
        .filter(|(index, _)| *index != 1)
        .map(|(_, group)| {
        group.into_iter().map(|(label, items)| (label, items.into_iter().map(|item| {
            let (category, target, verb) = display_parts(&item);
            Choice { action: Action::Tray(item.action), category: category.into(), target, verb }
        }).collect())).collect()
    }).collect();
    let mut macros = Vec::new();
    let rows = w.get_macro_rows();
    for i in 0..rows.row_count() {
        let Some(row) = rows.row_data(i) else { continue; };
        let id = row.id.to_string();
        let name = row.name.to_string();
        let count = row.steps.row_count();
        if count == 0 { continue; }
        let mut actions = Vec::new();
        let mut add = |verb: String, op, step| actions.push(Choice {
            action: Action::Macro { id: id.clone(), op, step },
            category: "Macros".into(), target: name.clone(), verb,
        });
        if count == 1 { add("Run".into(), 9, 0); }
        else if count == 2 && row.cycle { add("Toggle".into(), 9, 0); }
        else {
            add("Increase".into(), 9, 0);
            add("Decrease".into(), 10, 0);
        }
        if count > 1 {
            for i in 0..count { add(format!("Step {}", i + 1), 8, i as i32); }
        }
        macros.push((name, actions));
    }
    groups.push(macros);
    groups.push(ALARM_OUTPUTS.iter().enumerate().map(|(output, &label)| {
        (label.into(), ALARM_PATTERNS.iter().enumerate().map(|(index, &(pattern, _, _))| Choice {
            action: Action::AlarmSound { pattern: index as u8, output: output as u8 },
            category: "Alarm".into(), target: label.into(), verb: pattern.into(),
        }).collect())
    }).collect());
    groups.rotate_right(1);
    groups.swap(1, 2);
    groups.swap(3, 4);
    groups
}

fn prepare(w: &SettingsWindow, ha: &Manager, selected: Option<&Action>) -> MacroSelection {
    let mut selection = MacroSelection { category_index: 0, target_index: 0, action_index: 0 };
    let mut categories = Vec::new();
    for (ci, group) in choices(w, ha).into_iter().enumerate() {
        let mut labels = vec![SharedString::from("Target")];
        let mut targets = Vec::new();
        for (ti, (name, entries)) in group.into_iter().enumerate() {
            labels.push(name.into());
            let mut keys = Vec::new();
            let mut actions = vec![SharedString::from("Action")];
            for (ai, entry) in entries.into_iter().enumerate() {
                if selected == Some(&entry.action)
                    || (selected == Some(&Action::ComputerSound)
                        && entry.action == (Action::AlarmSound { pattern: 0, output: 0 })) {
                    selection = MacroSelection { category_index: ci as i32 + 1, target_index: ti as i32 + 1, action_index: ai as i32 + 1 };
                }
                keys.push(serde_json::to_string(&entry.action).unwrap_or_default().into());
                actions.push(entry.verb.into());
            }
            targets.push(MacroTargetRow { keys: model(keys), actions: model(actions) });
        }
        categories.push(MacroCategoryRow { labels: model(labels), targets: ModelRc::new(VecModel::from(targets)) });
    }
    w.set_schedule_catalog(ModelRc::new(VecModel::from(categories)));
    selection
}

fn persist(items: &[Job]) -> Result<(), String> {
    // Only computer-dependent jobs and untransferred legacy jobs live in JSON.
    let local: Vec<_> = items.iter().filter(|j| j.hardware.is_none()).collect();
    let bytes = serde_json::to_vec_pretty(&local).map_err(|e| e.to_string())?;
    general::atomic_write(&general::config_dir().join("schedule.json"), &bytes, 0o600)
        .map_err(|e| format!("Save failed: {e}"))
}

fn refresh(w: &SettingsWindow, items: &[Job]) {
    w.set_schedule_rows(ModelRc::new(VecModel::from(items.iter().map(|job| ScheduleRow {
        name: job.name.as_str().into(), time: job.time.as_str().into(), date: job.date.as_str().into(),
        time_hour: NaiveTime::parse_from_str(&job.time, "%H:%M").map_or(7, |t| chrono::Timelike::hour(&t) as i32),
        time_minute: NaiveTime::parse_from_str(&job.time, "%H:%M").map_or(0, |t| chrono::Timelike::minute(&t) as i32),
        date_day: NaiveDate::parse_from_str(&job.date, "%Y-%m-%d").map_or(0, |d| d.day() as i32),
        date_month: NaiveDate::parse_from_str(&job.date, "%Y-%m-%d").map_or(0, |d| d.month() as i32),
        date_year: NaiveDate::parse_from_str(&job.date, "%Y-%m-%d").map_or(0, |d| if (2000..=2099).contains(&d.year()) { d.year() - 1999 } else { 0 }),
        repeat_index: job.repeat, enabled: job.enabled, category: (if job.choice.category == "Sound" { "Alarm" } else { job.choice.category.as_str() }).into(),
        target: (if job.hardware.is_none() && is_alarm(&job.choice.action) { format!("{} (not in EEPROM)",job.choice.target) } else { job.choice.target.clone() }).into(), action: job.choice.verb.as_str().into(),
    }).collect::<Vec<_>>())));
}

fn save(w: &SettingsWindow, state: &Jobs, next: Vec<Job>) -> Result<(), String> {
    persist(&next)?;
    refresh(w, &next);
    *state.borrow_mut() = next;
    Ok(())
}

const ALARM_OUTPUTS: [&str; 3] = ["Play Both", "Play PC", "Play MC"];
const ALARM_PATTERNS: [(&str, u16, u8); 4] = [
    ("Default", 750, 60),
    ("Fast Pulse", 250, 120),
    ("Slow Pulse", 1500, 34),
    ("Long Alarm", 5000, 12),
];

fn execute_alarm(w: &SettingsWindow, pattern: u8, output: u8, preview: bool) {
    let Some(&(_, duration, count)) = ALARM_PATTERNS.get(pattern as usize) else { return; };
    if !preview { return; } // Only the controller triggers scheduled alarms.
    let count = if duration > 2000 { 1 } else { count.min(2) };
    let uid = w.get_action_uid();
    if uid.is_empty() {
        w.set_schedule_status("Connect the controller to test the alarm".into());
        return;
    }
    w.invoke_send_command(uid, format!("BUZZER PLAY {duration} {count} {output}").into());
}

fn is_alarm(action: &Action) -> bool {
    matches!(action, Action::AlarmSound { .. } | Action::ComputerSound)
}

// Names are optional local display labels, never an execution source.
type Names = std::collections::BTreeMap<String, String>;
fn name_key(uid: &str, index: usize, slot: Slot) -> String {
    format!("{uid}:{index}:{}:{}:{}:{}:{}:{}", slot.hour, slot.minute, slot.repeat, slot.date, slot.duration, slot.count)
}
fn names() -> Names {
    fs::read(general::config_dir().join("alarm-names.json")).ok()
        .and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}
fn save_name(uid: &str, index: usize, before: Option<Slot>, after: Option<(Slot, &str)>) -> Result<(), String> {
    let mut labels = names();
    if let Some(slot) = before { labels.remove(&name_key(uid,index,slot)); }
    if let Some((slot, name)) = after {
        let key = name_key(uid,index,slot);
        if name.is_empty() { labels.remove(&key); } else { labels.insert(key, name.into()); }
    }
    let data = serde_json::to_vec_pretty(&labels).map_err(|e| e.to_string())?;
    general::atomic_write(&general::config_dir().join("alarm-names.json"), &data, 0o600)
        .map_err(|e| format!("EEPROM saved; local name could not be saved: {e}"))
}
fn merge_snapshot(items: &mut Vec<Job>, uid: &str, snapshot: Option<Snapshot>) {
    items.retain(|j| j.hardware.is_none());
    let Some(snapshot) = snapshot else { return; };
    let labels = names();
    for (index, slot) in snapshot.into_iter().enumerate() {
        if !matches!(slot.state, 1 | 2) { continue; }
        let pattern = ALARM_PATTERNS.iter().position(|&(_, duration, count)| (duration,count) == (slot.duration,slot.count));
        let target = ALARM_OUTPUTS.get(slot.output as usize).unwrap_or(&"Play Both").to_string();
        let (action,verb) = match pattern {
            Some(p) => (Action::AlarmSound { pattern:p as u8, output:slot.output }, ALARM_PATTERNS[p].0.to_owned()),
            // Old custom alarms stay visible and intact. Test uses their actual parameters.
            None => (Action::AlarmSound { pattern:255, output:slot.output }, format!("{} ms × {}",slot.duration,slot.count)),
        };
        let date = if slot.date == 0 { String::new() } else {
            format!("{:04}-{:02}-{:02}",slot.date/10000,slot.date/100%100,slot.date%100)
        };
        items.push(Job {
            name: labels.get(&name_key(uid,index,slot)).cloned().unwrap_or_default(),
            time: format!("{:02}:{:02}",slot.hour,slot.minute), date, repeat: i32::from(slot.repeat),
            enabled: slot.state == 2, choice: Choice { action,category:"Alarm".into(),target,verb },
            last_run: String::new(), hardware: Some((uid.to_owned(),index,slot)),
        });
    }
}
fn test_job(w: &SettingsWindow, job: &Job, dispatch: &impl Fn(TrayAction)) {
    if let Some((uid,_,slot)) = &job.hardware {
        if w.get_action_uid().as_str() != uid.as_str() { w.set_schedule_status("Select the alarm controller".into()); return; }
        let count = if slot.duration > 2000 { 1 } else { slot.count.min(2) };
        w.invoke_send_command(uid.as_str().into(),format!("BUZZER PLAY {} {count} {}",slot.duration,slot.output).into());
    } else { execute(w,&job.choice.action,dispatch,true); }
}

fn execute(w: &SettingsWindow, action: &Action, dispatch: &impl Fn(TrayAction), preview: bool) {
    match action {
        Action::Tray(action) => dispatch(action.clone()),
        Action::Macro { id, op, step } => w.invoke_macro_command(id.as_str().into(), *op, *step, 0, "".into(), "".into()),
        Action::ComputerSound => execute_alarm(w, 0, 0, preview),
        Action::AlarmSound { pattern, output } => execute_alarm(w, *pattern, *output, preview),
    }
}

fn calendar_parts(date: NaiveDate) -> ScheduleDateParts {
    ScheduleDateParts {
        day: date.day() as i32,
        month: date.month() as i32,
        year: date.year() - 1999,
    }
}

fn update_calendar(w: &SettingsWindow) {
    let today = Local::now().date_naive();
    w.set_schedule_today(today.format("%Y-%m-%d").to_string().into());
    w.set_schedule_min_date(calendar_parts(today));
    let mut years = vec![SharedString::from("YY")];
    years.extend((today.year().max(2000)..=2099).map(|year| SharedString::from(format!("{:02}", year % 100))));
    w.set_schedule_year_options(model(years));
}

fn adjust_calendar(today: NaiveDate, day: i32, month: i32, year: i32, delta: i32) -> NaiveDate {
    let limit = NaiveDate::from_ymd_opt(2099, 12, 31).unwrap();
    if day == 0 && month == 0 && year == 0 {
        return today.min(limit);
    }
    let y = if year == 0 { today.year() } else { (year + 1999).clamp(2000, 2099) };
    let m = if month == 0 { today.month() } else { month.clamp(1, 12) as u32 };
    let mut d = if day == 0 { today.day() } else { day.clamp(1, 31) as u32 };
    let date = loop {
        if let Some(date) = NaiveDate::from_ymd_opt(y, m, d) { break date; }
        d -= 1;
    };
    (date + chrono::Duration::days(delta.clamp(-1, 1) as i64)).max(today).min(limit)
}

fn due(job: &Job, day: &str, minute: &str, weekday: i32) -> bool {
    !is_alarm(&job.choice.action) && job.enabled && job.time == minute && job.last_run != day
        && (job.date.is_empty() || job.date.as_str() <= day) && match job.repeat {
        0 => job.date == day,
        1 => true,
        2 => weekday < 5,
        3 => weekday >= 5,
        4..=10 => job.repeat - 4 == weekday,
        _ => false,
    }
}

pub(super) fn attach<D: Fn(TrayAction) + 'static>(w: &SettingsWindow, ha: Arc<Manager>, dispatch: Rc<D>) -> Result<(), String> {
    let path = general::config_dir().join("schedule.json");
    let mut initial: Vec<Job> = match fs::read(&path) {
        Ok(data) => serde_json::from_slice(&data).map_err(|e| e.to_string())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.to_string()),
    };
    for job in &mut initial {
        if let Action::AlarmSound { pattern, output } = &job.choice.action
            && let (Some(&(label, _, _)), Some(&target)) = (ALARM_PATTERNS.get(*pattern as usize), ALARM_OUTPUTS.get(*output as usize)) {
                job.choice.category = "Alarm".into();
                job.choice.target = target.into();
                job.choice.verb = label.into();
            }
    }
    let state: Jobs = Rc::new(RefCell::new(initial));
    if state.borrow().iter().any(|j| is_alarm(&j.choice.action)) {
        w.set_schedule_status("Existing computer alarms: Edit and Save each one to transfer to EEPROM".into());
    }
    refresh(w, &state.borrow());
    update_calendar(w);
    w.on_schedule_adjust_date(move |day, month, year, delta| {
        calendar_parts(adjust_calendar(Local::now().date_naive(), day, month, year, delta))
    });

    let weak = w.as_weak();
    let jobs = state.clone();
    let manager = ha.clone();
    let runner = dispatch.clone();
    w.on_schedule_commit(move |index, name, time, repeat, date, key, test| {
        let Some(w) = weak.upgrade() else { return false; };
        w.set_schedule_status("".into());
        let result = (|| -> Result<(), String> {
            let mut next = jobs.borrow().clone();
            if index < -1 || (index >= 0 && index as usize >= next.len()) { return Err("Schedule not found".into()); }
            let choice = if key.is_empty() && index >= 0 {
                next[index as usize].choice.clone()
            } else {
                let requested: Action = serde_json::from_str(key.as_str()).map_err(|_| "Select an action")?;
                choices(&w, &manager).into_iter().flatten().flat_map(|(_, items)| items)
                    .find(|c| c.action == requested).ok_or("Action unavailable")?
            };
            if test {
                if is_alarm(&choice.action) && w.get_action_uid().is_empty() { return Err("Connect the controller to test the alarm".into()); }
                if key.is_empty() && index >= 0 { test_job(&w,&next[index as usize],&*runner); }
                else { execute(&w, &choice.action, &*runner, true); }
                return Ok(());
            }
            if index == -1 && next.len() >= 100 {
                return Err("Schedule limit reached (100 maximum)".into());
            }
            let name = name.trim();
            if name.chars().any(char::is_control) { return Err("Enter a valid name".into()); }
            let time = NaiveTime::parse_from_str(time.as_str(), "%H:%M").map_err(|_| "Use HH:MM (24-hour time)")?.format("%H:%M").to_string();
            if !(0..=10).contains(&repeat) { return Err("Invalid repeat mode".into()); }
            let now = Local::now();
            let today = now.date_naive();
            let minute_now = now.format("%H:%M").to_string();
            let start = if date.is_empty() {
                if repeat == 0 {
                    Some(if time < minute_now {
                        today.succ_opt().ok_or("Date out of range")?
                    } else { today })
                } else { None }
            } else {
                let day = NaiveDate::parse_from_str(date.as_str(), "%Y-%m-%d")
                    .map_err(|_| "Select a valid day, month and year, or clear the date")?;
                if !(2000..=2099).contains(&day.year()) {
                    return Err("Year must be between 2000 and 2099".into());
                }
                Some(day)
            };
            // A historical start date on an existing recurring job may be retained,
            // but no new or changed date may be in the past.
            if start.is_some_and(|day| day < today) {
                let unchanged = repeat != 0 && index >= 0 && next.get(index as usize)
                    .is_some_and(|job| job.repeat != 0 && job.date.as_str() == date.as_str());
                if !unchanged { return Err("Start date cannot be in the past".into()); }
            }
            if repeat == 0 && start.is_some_and(|day| day < today || (day == today && time < minute_now)) {
                return Err("One-time schedule is in the past".into());
            }
            let date = start.map(|day| day.format("%Y-%m-%d").to_string()).unwrap_or_default();
            let old = if index >= 0 { next.get(index as usize) } else { None };
            let last_run = old.filter(|j| j.time == time && j.repeat == repeat && j.date == date).map(|j| j.last_run.clone()).unwrap_or_default();
            let enabled = old.map(|j| j.enabled).unwrap_or(true);
            let hardware = old.and_then(|j| j.hardware.clone());
            if is_alarm(&choice.action) {
                let uid = w.get_action_uid().to_string();
                if uid.is_empty() { return Err("Connect the controller to save the alarm in EEPROM".into()); }
                if hardware.as_ref().is_some_and(|(owner,_,_)| owner != &uid) { return Err("Select the original alarm controller".into()); }
                // Converting an ordinary computer action to Alarm would span two stores.
                if old.is_some_and(|j| !is_alarm(&j.choice.action)) { return Err("Add an Alarm and remove the old computer action separately".into()); }
                let (duration,count,output) = match &choice.action {
                    Action::AlarmSound { pattern, output } => ALARM_PATTERNS.get(*pattern as usize).map(|&(_,d,c)|(d,c,*output))
                        .or_else(|| hardware.as_ref().map(|(_,_,s)|(s.duration,s.count,*output))).ok_or("Select an alarm sound")?,
                    Action::ComputerSound => (ALARM_PATTERNS[0].1,ALARM_PATTERNS[0].2,0),
                    _ => unreachable!(),
                };
                let t = NaiveTime::parse_from_str(&time,"%H:%M").map_err(|_| "Invalid time")?;
                let encoded_date = if date.is_empty() { 0 } else { date.replace('-', "").parse::<u32>().map_err(|_| "Invalid date")? };
                let expected = hardware.as_ref().map(|(_,i,s)|(*i,*s));
                let op = if expected.is_some() { "PUT" } else { "CREATE" };
                let (slot, snapshot) = alarm_link::change(&uid,expected,|n| format!("{op} {n} {} {} {} {repeat} {encoded_date} {duration} {count} {output}",u8::from(enabled),t.hour(),t.minute()))?;
                // Once the controller confirms, never dispatch this job from Desktop.
                if index >= 0 { next.remove(index as usize); }
                let label_result = save_name(&uid,slot,expected.map(|(_,s)|s),Some((snapshot[slot],name)));
                merge_snapshot(&mut next,&uid,Some(snapshot));
                let result = save(&w,&jobs,next.clone());
                if result.is_err() { *jobs.borrow_mut() = next.clone(); refresh(&w,&next); }
                let warning = result.err().or_else(|| label_result.err());
                w.set_schedule_status(warning.unwrap_or_else(|| "EEPROM saved and verified".into()).into());
                return Ok(());
            }
            if hardware.is_some() { return Err("Remove the controller alarm before creating a computer action".into()); }
            let job = Job { name: name.into(), time, date, repeat, enabled, choice, last_run, hardware: None };
            if index == -1 { next.push(job); } else { next[index as usize] = job; }
            save(&w, &jobs, next)
        })();
        match result { Ok(()) => true, Err(e) => { w.set_schedule_status(e.into()); false } }
    });

    let weak = w.as_weak(); let jobs = state.clone();
    w.on_schedule_toggle(move |index, enabled| {
        let Some(w) = weak.upgrade() else { return; };
        let mut next = jobs.borrow().clone();
        if let Some(job) = next.get_mut(index as usize) {
            if let Some((uid,slot,expected)) = job.hardware.clone() {
                let result = if w.get_action_uid().as_str() != uid.as_str() { Err("Select the original alarm controller".into()) }
                    else { alarm_link::change(&uid,Some((slot,expected)),|n| format!("ENABLE {n} {}",u8::from(enabled))) };
                match result {
                    Ok((_, snapshot)) => { merge_snapshot(&mut next,&uid,Some(snapshot)); *jobs.borrow_mut() = next.clone(); refresh(&w,&next); w.set_schedule_status("EEPROM saved".into()); }
                    Err(e) => { w.set_schedule_status(e.into()); refresh(&w,&jobs.borrow()); }
                }
            } else {
                job.enabled = enabled;
                if let Err(e) = save(&w, &jobs, next) { w.set_schedule_status(e.into()); refresh(&w, &jobs.borrow()); }
            }
        }
    });
    let weak = w.as_weak(); let jobs = state.clone();
    w.on_schedule_remove(move |index| {
        let Some(w) = weak.upgrade() else { return; };
        let mut next = jobs.borrow().clone();
        if index >= 0 && (index as usize) < next.len() {
            if let Some((uid,slot,expected)) = next[index as usize].hardware.clone() {
                let result = if w.get_action_uid().as_str() != uid.as_str() { Err("Select the original alarm controller".into()) }
                    else { alarm_link::change(&uid,Some((slot,expected)),|n| format!("REMOVE {n}")) };
                match result {
                    Ok((_, snapshot)) => {
                        let label_result = save_name(&uid,slot,Some(expected),None);
                        merge_snapshot(&mut next,&uid,Some(snapshot)); *jobs.borrow_mut() = next.clone(); refresh(&w,&next);
                        w.set_schedule_status(label_result.err().unwrap_or_else(|| "EEPROM saved".into()).into());
                    }
                    Err(e) => w.set_schedule_status(e.into()),
                }
            } else {
                next.remove(index as usize);
                if let Err(e) = save(&w, &jobs, next) { w.set_schedule_status(e.into()); }
            }
        }
    });
    let weak = w.as_weak(); let jobs = state.clone(); let runner = dispatch.clone();
    w.on_schedule_test(move |index| {
        let Some(w) = weak.upgrade() else { return; };
        if let Some(job) = jobs.borrow().get(index as usize).cloned() { test_job(&w, &job, &*runner); }
    });

    let timer = Timer::default();
    let weak = w.as_weak(); let jobs = state.clone(); let runner = dispatch;
    timer.start(TimerMode::Repeated, Duration::from_secs(1), move || {
        let Some(w) = weak.upgrade() else { return; };
        let uid = w.get_action_uid().to_string();
        if !uid.is_empty() { alarm_link::poll(&uid); }
        // Never reorder the table while an inline editor is open.
        if w.get_schedule_edit_index() == -2 {
            let current = jobs.borrow().clone();
            let mut merged = current.clone();
            merge_snapshot(&mut merged,&uid,alarm_link::snapshot(&uid));
            if current != merged { *jobs.borrow_mut() = merged.clone(); refresh(&w,&merged); }
        }
        let now = Local::now();
        let day = now.format("%Y-%m-%d").to_string();
        if w.get_schedule_today().as_str() != day.as_str() { update_calendar(&w); }
        let minute = now.format("%H:%M").to_string();
        let weekday = now.weekday().num_days_from_monday() as i32;
        let mut next = jobs.borrow().clone();
        let mut pending = Vec::new();
        let mut disabled = Vec::new();
        for (index, job) in next.iter_mut().enumerate() {
            if due(job, &day, &minute, weekday) {
                job.last_run = day.clone();
                if job.repeat == 0 { job.enabled = false; disabled.push(index); }
                pending.push((if job.name.is_empty() { job.choice.target.clone() } else { job.name.clone() }, job.choice.action.clone()));
            }
        }
        if pending.is_empty() { return; }
        // Persist the execution marker before dispatching to prevent double runs after restart.
        if let Err(e) = persist(&next) { w.set_schedule_status(e.into()); return; }
        *jobs.borrow_mut() = next;
        let rows = w.get_schedule_rows();
        for index in disabled {
            if let Some(mut row) = rows.row_data(index) {
                row.enabled = false;
                rows.set_row_data(index, row);
            }
        }
        for (name, action) in pending {
            execute(&w, &action, &*runner, false);
            w.set_schedule_status(format!("Dispatched: {name} at {minute}").into());
        }
    });
    let weak = w.as_weak(); let jobs = state; let manager = ha;
    // The callback owns the timer for the lifetime of the settings component.
    w.on_schedule_prepare(move |index| {
        let _keep_alive = &timer;
        let Some(w) = weak.upgrade() else { return MacroSelection { category_index: 0, target_index: 0, action_index: 0 }; };
        update_calendar(&w);
        let selected = jobs.borrow().get(index as usize).map(|j| j.choice.action.clone());
        if index == -1 {
            prepare(&w, &manager, Some(&Action::AlarmSound { pattern: 0, output: 0 }))
        } else {
            prepare(&w, &manager, selected.as_ref())
        }
    });
    Ok(())
}
