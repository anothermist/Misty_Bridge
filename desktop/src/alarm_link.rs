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
    eeprom_info: Option<(String, usize, usize)>,
    probe_at: Option<std::time::Instant>,
}
struct Waiting { uid: String, id: u64, reply: mpsc::SyncSender<String> }
#[derive(Default)]
struct Registry { links: BTreeMap<String, Link>, waiting: BTreeMap<u32, Waiting> }
fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Registry::default()))
}
pub(crate) fn opened(uid: &str, id: u64, sender: Sender<String>) {
    registry().lock().unwrap().links.insert(uid.into(), Link { id, sender, snapshot: None, polling: false, poll_at: None, gate: Arc::new(Mutex::new(())), eeprom_info: None, probe_at: None });
}
pub(crate) fn closed(uid: &str, id: u64) {
    let mut r = registry().lock().unwrap();
    if r.links.get(uid).is_some_and(|l| l.id == id) { r.links.remove(uid); }
    r.waiting.retain(|_, w| w.uid != uid || w.id != id);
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


pub(crate) fn eeprom_info(uid: &str) -> Option<(String, usize, usize)> {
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
            if !(0x50..=0x57).contains(&chip) || !matches!(size,1024|2048|4096|8192|16384|32768|65536) || used > size || fields.next().is_some() { return None; }
            Some((address.to_owned(), used, size))
        })();
        if let Some(info) = info
            && let Some(l) = registry().lock().unwrap().links.get_mut(&uid).filter(|l| l.id == id) { l.eeprom_info = Some(info); }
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
pub(crate) fn eeprom_transfer(uid: &str, path: &std::path::Path, upload: bool, report: impl Fn(String)) -> Result<String,String> {
    let (_,_,size) = eeprom_info(uid).ok_or("EEPROM not detected")?;
    let input = if upload {
        let data = std::fs::read(path).map_err(|e| e.to_string())?;
        if data.len() != size { return Err(format!("EEPROM image must contain exactly {size} bytes")); }
        // Accept only the versioned format for the selected geometry. The migration tool converts old images.
        if data.get(..4) != Some(b"MB02".as_slice()) || data.get(4..8) != Some((size as u32).to_le_bytes().as_slice()) {
            return Err("EEPROM format mismatch; migrate the image with tools/eeprom.py first".into());
        }
        let (profiles, alarms, remotes) = match size {
            1024 => (1u16,4u16,24u16), 2048 => (2,8,48), 4096 => (5,16,200),
            8192 => (5,32,200), 16384 => (5,100,304), _ => (8,100,1024),
        };
        let pressure_base = 128u32 + u32::from(profiles)*64 + u32::from(alarms)*64 + u32::from(remotes)*8;
        if data[8..10] != profiles.to_le_bytes() || data[10..12] != alarms.to_le_bytes()
            || data[12..14] != remotes.to_le_bytes() || data[14..16] != [0;2]
            || data[16..20] != pressure_base.to_le_bytes() || data[20..28] != [0;8] {
            return Err("EEPROM layout fields do not match capacity".into());
        }
        let mut crc = !0u32;
        for &byte in &data[..28] {
            crc ^= u32::from(byte);
            for _ in 0..8 { crc = (crc >> 1) ^ (0xEDB88320 & 0u32.wrapping_sub(crc & 1)); }
        }
        if data[28..32] != (!crc).to_le_bytes() { return Err("Invalid EEPROM layout checksum".into()); }
        Some(data)
    } else { None };
    let (id, gate) = {
        let r = registry().lock().unwrap();
        let l = r.links.get(uid).ok_or("Controller not connected")?;
        (l.id,l.gate.clone())
    };
    let _guard = gate.lock().map_err(|_| "EEPROM lock error")?;
    eeprom_ok(uid,id,"ELOCK")?;
    let result = (|| {
        let before = eeprom_read(uid,id,size,&report)?;
        if let Some(data) = input {
            let backup = crate::general::config_dir().join(format!("eeprom-{uid}.bak.bin"));
            // Do not write to the controller unless the complete backup is on disk.
            crate::general::atomic_write(&backup,&before,0o600).map_err(|e| format!("Backup failed: {e}"))?;
            let write_result = (|| {
                if data == before { return Ok::<(),String>(()); }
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
            write_result.map_err(|e| format!("Restore incomplete: {e}. Backup: {}",backup.display()))?;
            Ok(format!("Uploaded and verified {size} bytes. Backup: {}",backup.display()))
        } else {
            crate::general::atomic_write(path,&before,0o600).map_err(|e| format!("Save failed: {e}"))?;
            Ok(format!("Downloaded {size} bytes: {}",path.display()))
        }
    })();
    let end = eeprom_ok(uid,id,"EEND");
    if upload
        && let Some(l) = registry().lock().unwrap().links.get_mut(uid).filter(|l| l.id == id) {
            l.snapshot = None; l.probe_at = None; l.poll_at = None;
        }
    match (result,end) {
        (Ok(message),Ok(())) => Ok(message),
        (Ok(message),Err(e)) => Err(format!("{message}; controller reload not confirmed: {e}")),
        (Err(e),_) => Err(e),
    }
}
