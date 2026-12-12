use semver::Version;
use serde_json::Value;
use std::time::{Duration, Instant};

pub struct Check {
    pub installed: Option<Version>,
    pub latest: Option<Result<Version, String>>,
    started: Instant,
    last_probe: Option<Instant>,
    attempts: u8,
}

impl Check {
    pub fn new() -> Self {
        Self {
            installed: None,
            latest: None,
            started: Instant::now(),
            last_probe: None,
            attempts: 0,
        }
    }

    pub fn should_probe(&self) -> bool {
        self.installed.is_none()
            && self.attempts < 3
            && self.last_probe.is_none_or(|t| {
                t.elapsed() >= Duration::from_secs(2)
            })
    }

    pub fn probed(&mut self) {
        self.last_probe = Some(Instant::now());
        self.attempts += 1;
    }

    pub fn display(&self) -> (String, String, String, i32) {
        let installed = self.installed.as_ref()
            .map(ToString::to_string)
            .unwrap_or_else(|| "Unknown".into());

        let latest = match &self.latest {
            Some(Ok(v)) => v.to_string(),
            Some(Err(_)) => "Unknown".into(),
            None => "Checking...".into(),
        };

        let (status, level) = match (&self.installed, &self.latest) {
            (_, Some(Err(_))) => ("Check failed", 0),

            (Some(current), Some(Ok(remote))) => {
                match current.cmp_precedence(remote) {
                    std::cmp::Ordering::Less => ("Outdated", 2),
                    std::cmp::Ordering::Equal => ("Up to date", 1),
                    std::cmp::Ordering::Greater => ("Newer", 1),
                }
            }

            (None, _) if self.started.elapsed() > Duration::from_secs(8) =>
                ("No version response", 0),

            _ => ("Checking...", 0),
        };

        (installed, latest, status.into(), level)
    }
}

pub fn parse_info(line: &str) -> Option<Version> {
    let version = line.trim()
        .strip_prefix("RX > Misty Bridge STM32F103 v")?;


    if let Some(base) = version.strip_suffix("_pre_alpha") {
        return Version::parse(&format!("{base}-0.pre.alpha")).ok();
    }

    Version::parse(version).ok()
}

fn package_version(manifest: &str) -> Result<Version, String> {
    let mut package = false;

    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            package = line == "[package]";
        }

        if package {
            if let Some((key, value)) = line.split_once('=') {
                if key.trim() == "version" {
                    return Version::parse(value.trim().trim_matches('"'))
                        .map_err(|e| e.to_string());
                }
            }
        }
    }

    Err("Firmware version not found".into())
}

pub async fn latest() -> Result<Version, String> {
    let client = reqwest::Client::builder()
        .user_agent("Misty-Bridge")
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|e| e.to_string())?;

    let base = "https://api.github.com/repos/anothermist/Misty_Bridge";

    let releases: Vec<Value> = client
        .get(format!("{base}/releases"))
        .query(&[("per_page", "100")])
        .send().await.map_err(|e| e.to_string())?
        .error_for_status().map_err(|e| e.to_string())?
        .json().await.map_err(|e| e.to_string())?;

    let release = releases.iter()
        .filter(|r| r["draft"].as_bool() == Some(false))
        .filter(|r| r["assets"].as_array().is_some_and(|assets| {
            assets.iter().any(|a| {
                a["name"].as_str() == Some("misty-bridge-stm32f103.elf")
            })
        }))
        .max_by_key(|r| r["published_at"].as_str().unwrap_or(""))
        .ok_or("Firmware release not found")?;

    let tag = release["tag_name"].as_str()
        .ok_or("Release tag not found")?;

    let manifest = client
        .get(format!(
            "{base}/contents/firmware/stm32f103/Cargo.toml"
        ))
        .query(&[("ref", tag)])
        .header("Accept", "application/vnd.github.raw+json")
        .send().await.map_err(|e| e.to_string())?
        .error_for_status().map_err(|e| e.to_string())?
        .text().await.map_err(|e| e.to_string())?;

    package_version(&manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firmware_info() {
        assert_eq!(
            parse_info("RX > Misty Bridge STM32F103 v0.0.1-alpha"),
            Some(Version::parse("0.0.1-alpha").unwrap())
        );
        assert!(parse_info("RX > PONG").is_none());
    }

    #[test]
    fn firmware_manifest() {
        assert_eq!(
            package_version("[package]\nversion = \"0.0.1-alpha\"\n").unwrap(),
            Version::parse("0.0.1-alpha").unwrap()
        );
    }
}
