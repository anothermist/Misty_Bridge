use semver::Version;
use std::time::{Duration, Instant};

pub const REQUIRED: &str = env!("MISTY_FIRMWARE_REQUIRED");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Stm32f103,
    Esp32,
    Esp32s3,
}

impl Platform {
    pub fn name(self) -> &'static str {
        match self {
            Self::Stm32f103 => "STM32F103",
            Self::Esp32 => "ESP32",
            Self::Esp32s3 => "ESP32-S3",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControllerInfo {
    pub platform: Platform,
    pub version: Version,
}

pub struct Check {
    pub identity: Option<ControllerInfo>,
    pub dfu_version: u8,
    pub installed: Option<Version>,
    pub marked: Option<bool>,
    bootloader_probe: Option<Instant>,
    bootloader_attempts: u8,
    started: Instant,
    last_probe: Option<Instant>,
    attempts: u8,
}

impl Check {
    pub fn new() -> Self {
        Self {
            identity: None,
            installed: None,
            marked: None,
            dfu_version: 0,
            bootloader_probe: None,
            bootloader_attempts: 0,
            started: Instant::now(),
            last_probe: None,
            attempts: 0,
        }
    }

    fn due(last: Option<Instant>, attempts: u8) -> bool {
        let delay = Duration::from_secs(if attempts < 3 { 2 } else { 30 });
        last.is_none_or(|t| t.elapsed() >= delay)
    }

    pub fn should_probe(&self) -> bool {
        self.identity.is_none()
        && self.installed.is_none()
            && Self::due(self.last_probe, self.attempts)
    }

    pub fn probed(&mut self) {
        self.last_probe = Some(Instant::now());
        self.attempts = self.attempts.saturating_add(1);
    }

    pub fn should_probe_bootloader(&self) -> bool {
        self.installed.is_some()
            && self.marked.is_none()
            && Self::due(self.bootloader_probe, self.bootloader_attempts)
    }

    pub fn bootloader_probed(&mut self) {
        self.bootloader_probe = Some(Instant::now());
        self.bootloader_attempts = self.bootloader_attempts.saturating_add(1);
    }

    pub fn bootloader_state(&self) -> i32 {
        match self.marked {
            Some(true) if self.dfu_version == 2 => 5,
            Some(true) => 1,
            Some(false) => 2,
            None if self.bootloader_attempts >= 3 => 2,
            None => 0,
        }
    }

    pub fn identify(&mut self, info: ControllerInfo) {
        self.installed = if info.platform == Platform::Stm32f103 {
            Some(info.version.clone())
        } else {
            None
        };

        self.identity = Some(info);
    }

    pub fn supports_image(&self, uid: &str) -> bool {
        if !self.identity.as_ref().is_some_and(
            |info| info.platform == Platform::Stm32f103
        ) {
            return false;
        }

        self.marked == Some(true) && crate::firmware_update::compatible(uid, self.dfu_version)
    }

    pub fn display(&self) -> (String, String, String, i32) {
        if let Some(info) = &self.identity
            && info.platform != Platform::Stm32f103 {
                return (
                    info.version.to_string(),
                    "N/A".into(),
                    format!("{}: firmware unavailable", info.platform.name()),
                    0,
                );
            }

        let installed = self
            .installed
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_else(|| "Unknown".into());

        let required = Version::parse(REQUIRED).expect("Invalid embedded firmware version");

        let (status, level) = match &self.installed {
            Some(current) => match current.cmp_precedence(&required) {
                std::cmp::Ordering::Less => ("Update required", 2),
                std::cmp::Ordering::Equal => ("Up to date", 1),
                std::cmp::Ordering::Greater => ("Newer firmware", 3),
            },

            None if self.started.elapsed() > Duration::from_secs(8) => ("No version response", 0),

            None => ("Checking...", 0),
        };

        (installed, required.to_string(), status.into(), level)
    }
}

pub fn parse_info(line: &str) -> Option<ControllerInfo> {
    let text = line.trim().strip_prefix("RX > Misty Bridge ")?;
    let (model, version) = text.split_once(" v")?;

    let platform = match model {
        "STM32F103" => Platform::Stm32f103,
        "ESP32" => Platform::Esp32,
        "ESP32-S3" => Platform::Esp32s3,
        _ => return None,
    };

    let version = if let Some(base) = version.strip_suffix("_pre_alpha") {
        Version::parse(&format!("{base}-0.pre.alpha")).ok()?
    } else {
        Version::parse(version).ok()?
    };

    Some(ControllerInfo { platform, version })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firmware_info() {
        assert_eq!(
            parse_info("RX > Misty Bridge STM32F103 v0.0.1-alpha"),
            Some(ControllerInfo {
                platform: Platform::Stm32f103,
                version: Version::parse("0.0.1-alpha").unwrap(),
            })
        );
        assert!(parse_info("RX > PONG").is_none());
    }

    #[test]
    fn esp32_identification() {
        for platform in [Platform::Esp32, Platform::Esp32s3] {
            let line = format!("RX > Misty Bridge {} v0.0.3", platform.name());

            let mut check = Check::new();
            check.identify(parse_info(&line).unwrap());

            assert_eq!(check.identity.as_ref().unwrap().platform, platform);
            assert!(check.installed.is_none());
            assert!(!check.should_probe());
            assert!(!check.should_probe_bootloader());
            assert!(!check.supports_image("test"));
        }

        assert!(parse_info("RX > Misty Bridge Unknown v0.0.3").is_none());
    }

    #[test]
    fn required_firmware() {
        let mut check = Check::new();

        check.installed = Some(Version::parse(REQUIRED).unwrap());
        assert_eq!(check.display().2, "Up to date");

        check.installed = Some(Version::new(0, 0, 0));
        assert_eq!(check.display().2, "Update required");
    }
}

#[cfg(test)]
mod recovery {
    use super::*;
    #[test]
    fn missing_info_retries_with_backoff() {
        let mut check = Check::new();
        for _ in 0..300 { check.probed(); }
        assert!(!check.should_probe());
        check.last_probe = Some(Instant::now() - Duration::from_secs(31));
        assert!(check.should_probe());
    }
}
