use std::{fs, path::Path};

pub const IMAGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/misty-bridge-stm32f103.bin"));

const PRODUCT: &str = "Misty Bridge STM32F103 Bootloader";
const INTERFACE_V1: &str = "Misty Bridge STM32F103 DFU v1";
const INTERFACE_V2: &str = "Misty Bridge STM32F103 DFU v2";

pub fn compatible(uid: &str, version: u8) -> bool {
    let capacity = match version {
        1 => 57344,
        2 if uid == "51FF74064970515631122487" => 122880,
        _ => return false,
    };

    (8..=capacity).contains(&IMAGE.len())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub version: u8,
    pub port: String,
    pub serial: String,
    pub uid: String,
}

fn read(path: &Path, name: &str) -> Option<String> {
    Some(fs::read_to_string(path.join(name)).ok()?.trim().into())
}

fn normalize_uid(serial: &str) -> Option<String> {
    if serial.len() != 24
        || !serial.bytes().all(|b| b.is_ascii_hexdigit())
        || serial.bytes().all(|b| b == b'0')
    {
        return None;
    }

    Some(format!("{}{}{}", &serial[16..24], &serial[8..16], &serial[0..8]).to_ascii_uppercase())
}

fn identify(path: &Path) -> Option<Device> {
    if read(path, "idVendor")?.as_str() != "1209"
        || read(path, "idProduct")?.as_str() != "db42"
        || read(path, "product")?.as_str() != PRODUCT
    {
        return None;
    }

    let port = path.file_name()?.to_str()?.to_owned();
    let interface = path.join(format!("{port}:1.0"));

    let version = match read(&interface, "interface")?.as_str() {
        INTERFACE_V1 => 1,
        INTERFACE_V2 => 2,
        _ => return None,
    };

    let serial = read(path, "serial")?;
    let uid = normalize_uid(&serial)?;

    Some(Device {
        port,
        serial,
        uid,
        version,
    })
}

pub fn scan() -> Vec<Device> {
    let Ok(entries) = fs::read_dir("/sys/bus/usb/devices") else {
        return Vec::new();
    };

    let mut devices: Vec<_> = entries
        .flatten()
        .filter_map(|entry| identify(&entry.path()))
        .collect();

    devices.sort_by(|a, b| a.port.cmp(&b.port));
    devices
}

fn transfer_completed(success: bool, output: &str) -> bool {
    if success {
        return true;
    }

    output.contains("Download done.")
        && output.contains("DFU state(7) = dfuMANIFEST, status(0)")
        && output.contains("unable to read DFU status after completion (LIBUSB_ERROR_NO_DEVICE)")
}

pub fn transfer(device: &Device) -> Result<(), String> {
    use std::{
        os::unix::fs::DirBuilderExt,
        process::Command,
        sync::atomic::{AtomicU64, Ordering},
    };

    static SEQUENCE: AtomicU64 = AtomicU64::new(0);

    let devices = scan();

    if !devices.contains(device) || devices.iter().filter(|d| d.uid == device.uid).count() != 1 {
        return Err("DFU identity verification failed".into());
    }

    if !compatible(&device.uid, device.version) {
        return Err("Firmware exceeds verified controller capacity".into());
    }

    let dir = std::env::temp_dir().join(format!(
        "misty-bridge-dfu-{}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));

    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|e| e.to_string())?;

    let result = (|| {
        let image = dir.join("firmware.bin");

        fs::write(&image, IMAGE).map_err(|e| e.to_string())?;

        if !scan().contains(device) {
            return Err("DFU device changed or disconnected".into());
        }

        let output = Command::new("timeout")
            .args(["120s", "dfu-util", "-d", "1209:db42", "-p"])
            .arg(&device.port)
            .arg("-S")
            .arg(&device.serial)
            .args(["-a", "0", "-D"])
            .arg(&image)
            .output()
            .map_err(|e| e.to_string())?;

        let report = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );

        if transfer_completed(output.status.success(), &report) {
            Ok(())
        } else {
            Err(report)
        }
    })();

    let _ = fs::remove_dir_all(&dir);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifestation_disconnect() {
        assert!(transfer_completed(true, ""));

        assert!(transfer_completed(
            false,
            concat!(
                "Download done.\\n",
                "DFU state(7) = dfuMANIFEST, status(0)\\n",
                "unable to read DFU status after completion (LIBUSB_ERROR_NO_DEVICE)"
            )
        ));

        assert!(!transfer_completed(false, "LIBUSB_ERROR_NO_DEVICE"));
        assert!(!transfer_completed(false, "Download done."));
    }

    #[test]
    fn reject_unknown_device() {
        let device = Device {
            version: 0,
            port: "invalid".into(),
            serial: "invalid".into(),
            uid: "invalid".into(),
        };

        assert!(transfer(&device).is_err());
    }

    #[test]
    fn embedded_firmware() {
        assert!((8..=122880).contains(&IMAGE.len()));
    }

    #[test]
    fn uid_conversion() {
        assert_eq!(
            normalize_uid("311224874970515651FF7406"),
            Some("51FF74064970515631122487".into())
        );

        assert!(normalize_uid("UNKNOWN").is_none());
        assert!(normalize_uid("000000000000000000000000").is_none());
    }
}

pub fn controller_port(path: &str, uid: &str) -> Option<String> {
    let tty = fs::canonicalize(path).ok()?;
    let name = tty.file_name()?;

    let device = fs::canonicalize(Path::new("/sys/class/tty").join(name).join("device")).ok()?;

    for parent in device.ancestors() {
        if read(parent, "idVendor").as_deref() == Some("c0de")
            && read(parent, "idProduct").as_deref() == Some("cafe")
            && read(parent, "serial").is_some_and(|s| s.eq_ignore_ascii_case(uid))
        {
            return Some(parent.file_name()?.to_str()?.to_owned());
        }
    }

    None
}

enum Phase {
    WaitingDfu(std::time::Instant),
    Transfer(tokio::task::JoinHandle<Result<(), String>>),
    Reconnect(std::time::Instant),
}

pub struct Job {
    pub uid: String,
    pub port: String,
    phase: Phase,
}

impl Job {
    pub fn waiting(uid: String, port: String) -> Self {
        Self {
            uid,
            port,
            phase: Phase::WaitingDfu(std::time::Instant::now()),
        }
    }

    pub fn from_dfu(device: Device) -> Self {
        Self {
            uid: device.uid.clone(),
            port: device.port.clone(),
            phase: Phase::Transfer(tokio::task::spawn_blocking(move || transfer(&device))),
        }
    }

    pub fn status(&self) -> (&'static str, f32) {
        match &self.phase {
            Phase::WaitingDfu(_) => ("Entering DFU mode...", 0.1),
            Phase::Transfer(_) => ("Flashing firmware...", 0.5),
            Phase::Reconnect(_) => ("Verifying controller...", 0.9),
        }
    }

    pub async fn advance(
        &mut self,
        devices: &[Device],
        app_ready: bool,
    ) -> Option<Result<(), String>> {
        match &mut self.phase {
            Phase::WaitingDfu(started) => {
                let mut matching = devices.iter().filter(|d| d.uid == self.uid);

                if let Some(device) = matching.next() {
                    if matching.next().is_some() || device.port != self.port {
                        return Some(Err("DFU identity mismatch".into()));
                    }

                    let device = device.clone();

                    self.phase =
                        Phase::Transfer(tokio::task::spawn_blocking(move || transfer(&device)));
                } else if started.elapsed().as_secs() >= 15 {
                    return Some(Err("DFU connection timeout".into()));
                }
            }

            Phase::Transfer(task) => {
                if task.is_finished() {
                    match task.await {
                        Ok(Ok(())) => {
                            self.phase = Phase::Reconnect(std::time::Instant::now());
                        }
                        Ok(Err(e)) => return Some(Err(e)),
                        Err(e) => return Some(Err(e.to_string())),
                    }
                }
            }

            Phase::Reconnect(started) => {
                if app_ready {
                    return Some(Ok(()));
                }

                if started.elapsed().as_secs() >= 30 {
                    return Some(Err("Firmware verification timeout".into()));
                }
            }
        }

        None
    }
}
