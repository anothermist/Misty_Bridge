use std::{collections::BTreeMap, sync::{Arc, Mutex, OnceLock, mpsc, atomic::{AtomicU32, Ordering}}, time::Duration};
use tokio::sync::mpsc::Sender;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Slot {
    pub state: u8, pub repeat: u8, pub hour: u8, pub minute: u8,
    pub date: u32, pub duration: u16, pub count: u8, pub output: u8,
}
pub(crate) type Snapshot = Vec<Slot>;
struct Link {
    id: u64, sender: Sender<String>,
    snapshot: Option<Snapshot>, polling: bool,
    poll_at: Option<std::time::Instant>,
    gate: Arc<Mutex<()>>,
    eeprom_info: Option<(String, usize, usize, u8, Option<[usize; 7]>)>,
    probe_at: Option<std::time::Instant>,
    auto_checked: bool,
}
struct Waiting { uid: String, id: u64, reply: mpsc::SyncSender<String> }
#[derive(Default)]
struct Registry { links: BTreeMap<String, Link>, waiting: BTreeMap<u32, Waiting> }
fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Registry::default()))
}
pub(crate) fn opened(uid: &str, id: u64, sender: Sender<String>) {
    registry().lock().unwrap().links.insert(uid.into(), Link { id, sender, snapshot: None, polling: false, poll_at: None, gate: Arc::new(Mutex::new(())), eeprom_info: None, probe_at: None, auto_checked: false });
}
pub(crate) fn closed(uid: &str, id: u64) {
    let mut r = registry().lock().unwrap();
    if r.links.get(uid).is_some_and(|l| l.id == id) { r.links.remove(uid); }
    r.waiting.retain(|_, w| w.uid != uid || w.id != id);
}
// Freeze the application link before handing it to DFU. Never block on the
// per-link mutex while holding the registry mutex.
pub(crate) fn request_bootloader(uid: &str, id: u64) -> Result<(), String> {
    let mut r = registry().lock().unwrap();
    let link = r.links.get(uid).filter(|l| l.id == id).ok_or("Controller changed")?;
    let gate = link.gate.clone();
    let _guard = gate.try_lock().map_err(|_| "EEPROM busy. Retry after the transfer.")?;
    link.sender.try_send("BOOTLOADER".into()).map_err(|e| e.to_string())?;
    r.links.remove(uid);
    r.waiting.retain(|_, w| w.uid != uid || w.id != id);
    Ok(())
}

pub(crate) fn response(uid: &str, id: u64, line: &str) -> bool {
    let Some(rest) = line.strip_prefix("AR ") else { return false; };
    let Some((token, text)) = rest.split_once(' ') else { return false; };
    let Ok(token) = token.parse::<u32>() else { return false; };
    let mut r = registry().lock().unwrap();
    if r.waiting.get(&token).is_some_and(|w| w.uid == uid && w.id == id)
        && let Some(w) = r.waiting.remove(&token) { let _ = w.reply.try_send(text.into()); }
    true
}
fn request(uid: &str, id: u64, command: &str) -> Result<String, String> {
    static TOKEN: AtomicU32 = AtomicU32::new(1);
    let token = TOKEN.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = mpsc::sync_channel(1);
    {
        let mut r = registry().lock().unwrap();
        let sender = r.links.get(uid).filter(|l| l.id == id && !l.sender.is_closed())
            .ok_or("Controller not connected")?.sender.clone();
        r.waiting.insert(token, Waiting { uid: uid.into(), id, reply: tx });
        if let Err(e) = sender.try_send(format!("ALARM RPC {token} {command}")) {
            r.waiting.remove(&token);
            return Err(format!("Controller queue: {e}"));
        }
    }
    let result = rx.recv_timeout(Duration::from_millis(match command {
        "EINFO" => 15000,
        "EEND" | "ELOCK" => 5000,
        _ => 3000,
    }));
    registry().lock().unwrap().waiting.remove(&token);
    match result {
        Ok(reply) if reply == "ERR" => Err("Controller rejected EEPROM operation".into()),
        Ok(reply) => Ok(reply),
        Err(_) => Err("No controller confirmation; reload EEPROM before retrying".into()),
    }
}
fn read(uid: &str, id: u64) -> Result<Snapshot, String> {
    let count = request(uid,id,"CAPACITY")?.parse::<usize>().map_err(|_| "Invalid alarm capacity")?;
    if !matches!(count,4|8|16|32|100) { return Err("Unsupported alarm capacity".into()); }
    let mut rows = vec![Slot { state: 255, repeat: 0, hour: 0, minute: 0, date: 0, duration: 0, count: 0, output: 0 }; count];
    for half in 0..count/4 {
        let reply = request(uid, id, &format!("LIST {half}"))?;
        if reply.len() != 64 || !reply.is_ascii() { return Err("Invalid alarm snapshot".into()); }
        for (i, row) in rows[half*4..half*4+4].iter_mut().enumerate() {
            let raw = &reply[i*16..i*16+16];
            let mut b = [0u8; 8];
            for j in 0..8 { b[j] = u8::from_str_radix(&raw[j*2..j*2+2],16).map_err(|_| "Invalid alarm snapshot")?; }
            let packed = u16::from_le_bytes([b[3], b[4]]) as u32;
            *row = Slot { state: if b[0] == 255 { 255 } else { (b[0] >> 4) & 3 }, repeat: b[0] & 15, hour: b[1], minute: b[2],
                date: if packed == 0 { 0 } else { (2000 + (packed >> 9))*10000 + ((packed >> 5)&15)*100 + (packed&31) },
                duration: u16::from_le_bytes([b[5],b[6]]), count: b[7], output: if b[0] == 255 { 0 } else { b[0] >> 6 } };
            if row.output > 2 || !matches!(row.state, 0..=2 | 255) { return Err("Invalid alarm slot state".into()); }
        }
    }
    Ok(rows)
}
pub(crate) fn stop_all() {
    let r = registry().lock().unwrap();
    for link in r.links.values() {
        let _ = link.sender.try_send("BUZZER STOP".into());
    }
}
pub(crate) fn snapshot(uid: &str) -> Option<Snapshot> {
    registry().lock().unwrap().links.get(uid).filter(|l| !l.sender.is_closed()).and_then(|l| l.snapshot.clone())
}
pub(crate) fn poll(uid: &str) {
    let (id, gate) = {
        let mut r = registry().lock().unwrap();
        let Some(l) = r.links.get_mut(uid) else { return; };
        if l.polling || l.sender.is_closed()
            || l.poll_at.is_some_and(|t| t.elapsed() < Duration::from_secs(60))
        { return; }
        l.poll_at = Some(std::time::Instant::now());
        l.polling = true;
        (l.id, l.gate.clone())
    };
    let uid = uid.to_owned();
    std::thread::spawn(move || {
        let Ok(_guard) = gate.try_lock() else {
            if let Some(l) = registry().lock().unwrap().links.get_mut(&uid).filter(|l| l.id == id) {
                l.polling = false;
            }
            return;
        };
        let result = read(&uid, id);
        let mut r = registry().lock().unwrap();
        if let Some(l) = r.links.get_mut(&uid).filter(|l| l.id == id) {
            match result {
                Ok(snapshot) => l.snapshot = Some(snapshot),
                Err(error) => eprintln!("Alarm snapshot {uid}: {error}"),
            }
            l.polling = false;
        }
    });
}
// Check the selected slot against a fresh read before writing. Never replace an unrelated record.
pub(crate) fn change(uid: &str, slot: Option<(usize, Slot)>, operation: impl FnOnce(usize) -> String) -> Result<(usize, Snapshot), String> {
    let (id, gate) = {
        let r = registry().lock().unwrap();
        let l = r.links.get(uid).ok_or("Connect the controller first")?;
        if l.snapshot.is_none() { return Err("Wait for the controller EEPROM to load; check firmware".into()); }
        (l.id, l.gate.clone())
    };
    let _guard = gate.try_lock().map_err(|_| "EEPROM is being read; retry in a moment")?;
    let before = read(uid, id)?;
    let index = match slot {
        Some((index, expected)) if before.get(index) == Some(&expected) => index,
        Some(_) => return Err("Alarm changed on the controller; reload before editing".into()),
        None => before.iter().position(|s| s.state == 0).ok_or_else(|| format!("No free EEPROM alarm slots ({} maximum)",before.len()))?,
    };
    let reply = request(uid, id, &operation(index + 1));
    if reply.as_deref() != Ok("OK") {
        if let Some(l) = registry().lock().unwrap().links.get_mut(uid).filter(|l| l.id == id) { l.snapshot = None; }
        return Err(reply.err().unwrap_or_else(|| "Invalid controller confirmation".into()));
    }
    let after = read(uid, id);
    if let Some(l) = registry().lock().unwrap().links.get_mut(uid).filter(|l| l.id == id) { l.snapshot = after.as_ref().ok().cloned(); l.probe_at = None; }
    Ok((index, after.map_err(|e| format!("EEPROM write confirmed, but readback failed: {e}"))?))
}


pub(crate) fn eeprom_info(uid: &str) -> Option<(String, usize, usize, u8, Option<[usize; 7]>)> {
    registry().lock().unwrap().links.get(uid).filter(|l| !l.sender.is_closed()).and_then(|l| l.eeprom_info.clone())
}
pub(crate) fn probe_eeprom(uid: &str) {
    let (id, gate) = {
        let mut r = registry().lock().unwrap();
        let Some(l) = r.links.get_mut(uid) else { return; };
        let interval = if l.eeprom_info.is_some() { 60 } else { 10 };
        if l.sender.is_closed() || l.probe_at.is_some_and(|t| t.elapsed() < Duration::from_secs(interval)) { return; }
        l.probe_at = Some(std::time::Instant::now());
        (l.id, l.gate.clone())
    };
    let uid = uid.to_owned();
    std::thread::spawn(move || {
        let Ok(_guard) = gate.try_lock() else { return; };
        let reply = match request(&uid,id,"EINFO") {
            Ok(reply) => reply,
            Err(error) => {
                eprintln!("EEPROM probe {uid}: {error}");
                if error == "Controller rejected EEPROM operation"
                    && let Some(l) = registry().lock().unwrap().links.get_mut(&uid).filter(|l| l.id == id) {
                        l.eeprom_info = None;
                    }
                return;
            }
        };
        let info = (|| {
            let mut fields = reply.split_whitespace();
            let address = fields.next()?;
            let chip = u8::from_str_radix(address.strip_prefix("0x")?,16).ok()?;
            let used = fields.next()?.parse::<usize>().ok()?;
            let size = fields.next()?.parse::<usize>().ok()?;
            let map = match fields.next() {
                None | Some("0") => 0u8,
                Some("2") => 2,
                Some("3") => 3,
                _ => return None,
            };
            if !(0x50..=0x57).contains(&chip) || !matches!(size,1024|2048|4096|8192|16384|32768|65536) || used > size { return None; }
            let extra: Vec<_> = fields.collect();
                let regions = if extra.is_empty() {
                    None
                } else {
                    if size != 4096 || map != 3 || extra.len() != 7 { return None; }
                    let caps = [128usize, 64, 320, 512, 1024, 1024, 1024];
                    let mut values = [0usize; 7];
                    for (i, value) in extra.iter().enumerate() {
                        values[i] = value.parse().ok()?;
                        if values[i] > caps[i] || values[i] % 32 != 0 { return None; }
                    }
                    if values.iter().sum::<usize>() != used { return None; }
                    Some(values)
                };
                Some((address.to_owned(), used, size, map, regions))
        })();
        let initialize = if let Some(info) = info {
            let unknown = info.3 == 0 && reply.split_whitespace().nth(3) == Some("0");
            let mut r = registry().lock().unwrap();
            if let Some(l) = r.links.get_mut(&uid).filter(|l| l.id == id) {
                if info.3 != 0 { l.auto_checked = false; }
                l.eeprom_info = Some(info);
                unknown && !l.auto_checked
            } else { false }
        } else { false };
        drop(_guard);
        if initialize {
            let Some(selected) = selection(&uid).filter(|s| s.id == id) else { return; };
            match eeprom_transfer_inner(&uid, EepromOperation::Initialize, selected, |_| {}) {
                Ok(message) => {
                    eprintln!("EEPROM {uid}: {message}");
                    if let Some(l) = registry().lock().unwrap().links.get_mut(&uid).filter(|l| l.id == id) {
                        l.auto_checked = true;
                    }
                }
                Err(error) => eprintln!("EEPROM {uid}: {error}"),
            }
        }
    });
}

fn eeprom_ok(uid: &str, id: u64, command: &str) -> Result<(),String> {
    if request(uid,id,command)? == "OK" { Ok(()) } else { Err("Invalid EEPROM confirmation".into()) }
}
fn eeprom_read(uid: &str, id: u64, size: usize, report: &impl Fn(String)) -> Result<Vec<u8>,String> {
    let mut image = Vec::with_capacity(size);
    for address in (0..size).step_by(32) {
        let reply = request(uid,id,&format!("EREAD {address:04X}"))?;
        if reply.len() != 64 || !reply.is_ascii() { return Err("Invalid EEPROM page".into()); }
        for i in (0..64).step_by(2) { image.push(u8::from_str_radix(&reply[i..i+2],16).map_err(|_| "Invalid EEPROM hex")?); }
        if image.len() % 256 == 0 { report(format!("Reading: {} / {size} bytes",image.len())); }
    }
    Ok(image)
}
fn expected_eeprom_header(size: usize) -> Result<[u8;32],String> {
    let (profiles, alarms, remotes) = match size {
        1024 => (1u16,4u16,24u16), 2048 => (2,8,48), 4096 => (1,16,128),
        8192 => (5,32,200), 16384 => (5,100,304), 32768 | 65536 => (8,100,1024),
        _ => return Err("Unsupported EEPROM size".into()),
    };
    let alarm_base = if size == 4096 { 0x0400u32 } else { 128 + u32::from(profiles)*64 };
    let pressure_base = alarm_base + u32::from(alarms)*64 + u32::from(remotes)*8;
    let mut raw = [0u8;32];
    raw[..4].copy_from_slice(if size == 4096 { b"MB03" } else { b"MB02" });
    raw[4..8].copy_from_slice(&(size as u32).to_le_bytes());
    raw[8..10].copy_from_slice(&profiles.to_le_bytes());
    raw[10..12].copy_from_slice(&alarms.to_le_bytes());
    raw[12..14].copy_from_slice(&remotes.to_le_bytes());
    raw[16..20].copy_from_slice(&pressure_base.to_le_bytes());
    let mut crc = !0u32;
    for &byte in &raw[..28] {
        crc ^= u32::from(byte);
        for _ in 0..8 { crc = (crc >> 1) ^ (0xEDB88320 & 0u32.wrapping_sub(crc & 1)); }
    }
    raw[28..32].copy_from_slice(&(!crc).to_le_bytes());
    Ok(raw)
}

fn blank_eeprom(data: &[u8]) -> bool {
    !data.is_empty() && (data.iter().all(|&b| b == 0xff) || data.iter().all(|&b| b == 0))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Selection {
    id: u64,
    address: String,
    pub size: usize,
}

pub(crate) fn selection(uid: &str) -> Option<Selection> {
    let r = registry().lock().unwrap();
    let link = r.links.get(uid).filter(|l| !l.sender.is_closed())?;
    let (address, _, size, _, _) = link.eeprom_info.as_ref()?;
    Some(Selection { id: link.id, address: address.clone(), size: *size })
}

fn save_backup(path: &std::path::Path, before: &[u8]) -> std::io::Result<()> {
    // Page zero is invalidated before a restore and committed last.
    // A retry must not rotate out the last complete image.
    if before.starts_with(&[0; 32]) {
        match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() && meta.len() == before.len() as u64 => return Ok(()),
            Ok(_) => return Err(std::io::Error::other("Existing backup has unexpected size or type")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    crate::general::atomic_write(path, before, 0o600)
}

#[derive(Clone, Copy)]
enum EepromOperation<'a> {
    Download(&'a std::path::Path),
    Upload(&'a std::path::Path),
    Format,
    Initialize,
}

pub(crate) fn eeprom_transfer(uid: &str, selected: Selection, path: &std::path::Path, upload: bool, report: impl Fn(String)) -> Result<String,String> {
    eeprom_transfer_inner(uid, if upload { EepromOperation::Upload(path) } else { EepromOperation::Download(path) }, selected, report)
}

pub(crate) fn eeprom_format(uid: &str, selected: Selection, report: impl Fn(String)) -> Result<String,String> {
    eeprom_transfer_inner(uid, EepromOperation::Format, selected, report)
}

fn eeprom_transfer_inner(uid: &str, operation: EepromOperation<'_>, selected: Selection, report: impl Fn(String)) -> Result<String,String> {
    use std::io::Read;
    let size = selected.size;
    let header = expected_eeprom_header(size)?;
    let input = match operation {
        EepromOperation::Upload(path) => {
            let mut data = Vec::with_capacity(size + 1);
            std::fs::File::open(path).map_err(|e| e.to_string())?
                .take(size as u64 + 1).read_to_end(&mut data).map_err(|e| e.to_string())?;
            if data.len() != size { return Err(format!("EEPROM image must contain exactly {size} bytes")); }
            if data[..32] != header { return Err("EEPROM format mismatch; migrate the image with tools/eeprom.py first".into()); }
            Some(data)
        }
        EepromOperation::Format | EepromOperation::Initialize => {
            let mut data = vec![0u8;size];
            data[..32].copy_from_slice(&header);
            Some(data)
        }
        EepromOperation::Download(_) => None,
    };
    let (id, gate) = {
        let r = registry().lock().unwrap();
        let l = r.links.get(uid).ok_or("Controller not connected")?;
        (l.id,l.gate.clone())
    };
    let _guard = gate.lock().map_err(|_| "EEPROM lock error")?;
    if id != selected.id || selection(uid).as_ref() != Some(&selected) {
        return Err("Controller or EEPROM changed. Confirm the operation again.".into());
    }
    if !matches!(operation, EepromOperation::Download(_)) {
        // Old firmware cannot validate the new geometry. Never write MB03 through it.
        let info = request(uid,id,"EINFO")?;
        let fields: Vec<_> = info.split_whitespace().collect();
        if !matches!(fields.len(), 4 | 11) || fields[0] != selected.address || fields[2].parse::<usize>().ok() != Some(size)
            || !matches!(fields[3], "0" | "2" | "3") {
            return Err("Update controller firmware before writing EEPROM".into());
        }
        if matches!(operation, EepromOperation::Initialize) && fields[3] != "0" {
            return Ok("EEPROM already initialized".into());
        }
    }
    eeprom_ok(uid,id,"ELOCK")?;
    let result = (|| {
        let before = eeprom_read(uid,id,size,&report)?;
        if matches!(operation, EepromOperation::Initialize) && !blank_eeprom(&before) {
            return Ok("EEPROM contains existing data; automatic format skipped".into());
        }
        if let Some(data) = input {
            let backup = crate::general::config_dir().join(format!("eeprom-{uid}.bak.bin"));
            if data == before {
                return Ok("EEPROM already matches the requested image".into());
            }
            if !matches!(operation, EepromOperation::Initialize) {
                save_backup(&backup, &before).map_err(|e| format!("Backup failed: {e}"))?;
            }
            let write_result = (|| {
                // A partially restored image must never be treated as initialized.
                eeprom_ok(uid,id,&format!("EWRITE 0000 {}","00".repeat(32)))?;
                for (i,page) in data.chunks_exact(32).enumerate().skip(1) {
                    if page != &before[i*32..i*32+32] {
                        let hex: String = page.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join("");
                        eeprom_ok(uid,id,&format!("EWRITE {:04X} {hex}",i*32))?;
                    } else {
                        // Renew the lease on unchanged pages as well.
                        if i % 16 == 0 { let _ = request(uid,id,&format!("EREAD {:04X}",i*32))?; }
                    }
                    if i % 8 == 7 { report(format!("Writing: {} / {size} bytes",(i+1)*32)); }
                }
                let verified = eeprom_read(uid,id,size,&report)?;
                if verified[32..] != data[32..] { return Err("EEPROM verification failed before commit".into()); }
                let hex: String = data[..32].iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join("");
                eeprom_ok(uid,id,&format!("EWRITE 0000 {hex}"))?;
                let final_header = request(uid,id,"EREAD 0000")?;
                if final_header != hex { return Err("EEPROM header verification failed".into()); }
                Ok::<(),String>(())
            })();
            write_result.map_err(|e| if matches!(operation, EepromOperation::Initialize) {
                format!("Automatic initialization incomplete: {e}")
            } else { format!("EEPROM write incomplete: {e}. Backup: {}",backup.display()) })?;
            match operation {
                EepromOperation::Initialize => Ok(format!("Initialized and verified {size} bytes")),
                EepromOperation::Format => Ok(format!("Formatted and verified {size} bytes. Backup: {}",backup.display())),
                _ => Ok(format!("Uploaded and verified {size} bytes. Backup: {}",backup.display())),
            }
        } else {
            let EepromOperation::Download(path) = operation else { return Err("Invalid EEPROM operation".into()); };
            crate::general::atomic_write(path,&before,0o600).map_err(|e| format!("Save failed: {e}"))?;
            Ok(format!("Downloaded {size} bytes: {}",path.display()))
        }
    })();
    let end = eeprom_ok(uid,id,"EEND");
    if let Some(l) = registry().lock().unwrap().links.get_mut(uid)
        .filter(|l| l.id == id) {
        l.probe_at = None;
    }
    if !matches!(operation, EepromOperation::Download(_))
        && let Some(l) = registry().lock().unwrap().links.get_mut(uid).filter(|l| l.id == id) {
            l.snapshot = None; l.probe_at = None; l.poll_at = None;
        }
    match (result,end) {
        (Ok(message),Ok(())) => Ok(message),
        (Ok(message),Err(e)) => Err(format!("{message}; controller reload not confirmed: {e}")),
        (Err(e),_) => Err(e),
    }
}

#[cfg(test)]
mod eeprom_format_tests {
    use super::*;
    #[test]
    fn interrupted_retry_preserves_the_last_complete_backup() {
        let root = std::env::temp_dir().join(format!("misty-eeprom-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("backup.bin");
        let mut original = vec![42;4096];
        original[..32].copy_from_slice(&expected_eeprom_header(4096).unwrap());
        save_backup(&path, &original).unwrap();
        let mut partial = vec![1;4096];
        partial[..32].fill(0);
        save_backup(&path, &partial).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(),original);
        assert!(save_backup(&path, &partial[..1024]).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dfu_and_eeprom_are_mutually_exclusive() {
        let uid = "DFU-GATE-TEST";
        let (tx,mut rx) = tokio::sync::mpsc::channel(2);
        opened(uid,101,tx);
        let gate = registry().lock().unwrap().links[uid].gate.clone();
        let guard = gate.lock().unwrap();
        assert!(request_bootloader(uid,101).is_err());
        assert!(rx.try_recv().is_err());
        drop(guard);
        assert!(request_bootloader(uid,100).is_err());
        request_bootloader(uid,101).unwrap();
        assert_eq!(rx.try_recv().unwrap(),"BOOTLOADER");
        assert!(request(uid,101,"ELOCK").is_err());
        closed(uid,101);
    }

    #[test]
    fn stale_dialog_never_sends_a_write() {
        let uid = "EEPROM-DIALOG-TEST";
        let (tx,mut rx) = tokio::sync::mpsc::channel(2);
        opened(uid,202,tx);
        registry().lock().unwrap().links.get_mut(uid).unwrap().eeprom_info =
            Some(("0x50".into(),0,4096,3,None));
        let mut stale = selection(uid).unwrap();
        stale.id = 201;
        assert!(eeprom_format(uid,stale,|_| {}).unwrap_err().contains("changed"));
        assert!(rx.try_recv().is_err());
        closed(uid,202);
    }

    #[test]
    fn eeprom_blank_and_map() {
        assert!(blank_eeprom(&[0xff;4096]));
        assert!(blank_eeprom(&[0;4096]));
        assert!(!blank_eeprom(&[]));
        assert!(!blank_eeprom(&[0,255]));
        let mut data = [0xff;4096];
        data[4095] = 0x42;
        assert!(!blank_eeprom(&data));
        let h = expected_eeprom_header(4096).unwrap();
        assert_eq!(&h[..4], b"MB03");
        assert_eq!(&h[8..14], &[1,0,16,0,128,0]);
        assert_eq!(&h[16..20], &3072u32.to_le_bytes());
        assert_eq!(&expected_eeprom_header(8192).unwrap()[..4], b"MB02");
        assert!(expected_eeprom_header(1234).is_err());
    }
}


// Read the MB03 pressure ring under the same gate as all EEPROM operations.
pub(crate) fn pressure_image(uid: &str) -> Result<Vec<u8>, String> {
    let (id, gate) = {
        let r = registry().lock().unwrap();
        let l = r.links.get(uid).filter(|l| !l.sender.is_closed())
            .ok_or("Controller not connected")?;
        let info = l.eeprom_info.as_ref().ok_or("Waiting for EEPROM detection")?;
        if info.2 != 4096 || info.3 != 3 {
            return Err("Barograph requires MB03 EEPROM".into());
        }
        (l.id, l.gate.clone())
    };
    let _guard = gate.try_lock().map_err(|_| "EEPROM busy")?;
    eeprom_ok(uid, id, "ELOCK")?;
    let result = (|| {
        let read_page = |address: usize| -> Result<Vec<u8>, String> {
            let reply = request(uid, id, &format!("EREAD {address:04X}"))?;
            if reply.len() != 64 || !reply.is_ascii() {
                return Err("Invalid EEPROM page".into());
            }
            (0..64).step_by(2).map(|i| {
                u8::from_str_radix(&reply[i..i+2],16)
                    .map_err(|_| "Invalid EEPROM hex".into())
            }).collect()
        };
        if read_page(0)?.as_slice() != expected_eeprom_header(4096)?.as_slice() {
            return Err("EEPROM layout changed".into());
        }
        let mut data = Vec::with_capacity(1024);
        for address in (0x0C00..0x1000).step_by(32) {
            data.extend(read_page(address)?);
        }
        Ok(data)
    })();
    let end = eeprom_ok(uid, id, "EEND");
    match (result, end) {
        (Ok(data), Ok(())) => Ok(data),
        (Err(error), _) => Err(error),
        (_, Err(error)) => Err(error),
    }
}
