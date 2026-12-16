use crate::{
    SettingsWindow,
    actions::DirectBinding,
    ha_catalog::{self, Catalog},
};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::runtime::Handle;

const UNSELECTED: &str = "Not selected";
type Result<T> = std::result::Result<T, String>;

// Keep credentials and their destination together, in a private local file.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Profile {
    url: String,
    token: String,
    #[serde(rename = "light_one")]
    stage_one: String,
    #[serde(rename = "light_two")]
    stage_two: String,
    #[serde(rename = "rf2_light_one")]
    rf2_stage_one: String,
    #[serde(rename = "rf2_light_two")]
    rf2_stage_two: String,
    enabled: bool,
}

fn canonical_url(value: &str) -> Result<String> {
    let url = Url::parse(value.trim()).map_err(|_| "Enter a valid server URL".to_owned())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err("Use the Home Assistant server origin, without credentials or a path".into());
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

fn valid_entity(id: &str) -> bool {
    let Some((domain, object)) = id.split_once('.') else {
        return false;
    };
    matches!(domain, "switch" | "light")
        && !object.is_empty()
        && object
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn api_error(error: reqwest::Error) -> String {
    if let Some(status) = error.status() {
        format!("Home Assistant returned HTTP {}", status.as_u16())
    } else if error.is_timeout() {
        "Home Assistant request timed out".into()
    } else if error.is_connect() {
        "Cannot connect to Home Assistant".into()
    } else {
        "Invalid Home Assistant response or connection error".into()
    }
}

#[derive(Deserialize)]
struct State {
    entity_id: String,
    state: String,
}

#[derive(Deserialize)]
struct ApiStatus {
    message: String,
}

pub struct Manager {
    client: Client,
    path: PathBuf,
    state: Mutex<(u64, Profile)>,
    catalog: Mutex<Catalog>,
    sensors: Mutex<ha_catalog::SensorCatalog>,
    display_health: Mutex<Option<u64>>,
}

impl Manager {
    pub fn load(config: PathBuf) -> std::result::Result<Self, Box<dyn std::error::Error>> {
        let path = config.join("home-assistant.json");
        let profile = match fs::read(&path) {
            Ok(data) => {
                fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
                match serde_json::from_slice::<Profile>(&data) {
                    Ok(mut p) => {
                        if canonical_url(&p.url).as_deref() != Ok(p.url.as_str())
                            || p.token.is_empty()
                        {
                            p.enabled = false;
                        }
                        if !valid_entity(&p.stage_one) {
                            p.stage_one.clear();
                        }
                        if !valid_entity(&p.stage_two) || p.stage_two == p.stage_one {
                            p.stage_two.clear();
                        }
                        if !valid_entity(&p.rf2_stage_one) {
                            p.rf2_stage_one.clear();
                        }
                        if !valid_entity(&p.rf2_stage_two) || p.rf2_stage_two == p.rf2_stage_one {
                            p.rf2_stage_two.clear();
                        }
                        p
                    }
                    Err(_) => {
                        eprintln!("Home Assistant configuration is invalid; connection disabled");
                        Profile::default()
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Profile::default(),
            Err(_) => {
                eprintln!("Cannot read Home Assistant configuration; connection disabled");
                Profile::default()
            }
        };
        Ok(Self {
            client: Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(5))
                .build()?,
            path,
            state: Mutex::new((0, profile)),
            catalog: Mutex::new(Catalog::default()),
            sensors: Mutex::new(ha_catalog::SensorCatalog::default()),
            display_health: Mutex::new(None),
        })
    }

    fn snapshot(&self) -> (u64, Profile) {
        let current = self.state.lock().unwrap();
        (current.0, current.1.clone())
    }

    fn save(&self, next: Profile) -> Result<()> {
        let mut current = self.state.lock().unwrap();
        let temp = self
            .path
            .with_extension(format!("tmp-{}", std::process::id()));
        let data = serde_json::to_vec_pretty(&next).map_err(|_| "Cannot serialize settings")?;
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)
            .map_err(|e| format!("Cannot save Home Assistant settings: {e}"))?;
        let result = (|| -> std::io::Result<()> {
            f.write_all(&data)?;
            f.sync_all()?;
            fs::rename(&temp, &self.path)
        })();
        if let Err(e) = result {
            let _ = fs::remove_file(&temp);
            return Err(format!("Cannot save Home Assistant settings: {e}"));
        }
        current.0 = current.0.wrapping_add(1);
        current.1 = next;
        Ok(())
    }

    fn make_connection(&self, profile: Profile) -> Connection {
        Connection {
            client: self.client.clone(),
            profile,
        }
    }

    pub fn display_command(&self) -> String {
        let (revision, profile) = self.snapshot();

        if !profile.enabled || *self.display_health.lock().unwrap() != Some(revision) {
            return "HA STATUS 0 - -".into();
        }

        let address = Url::parse(&profile.url).ok().and_then(|url| {
            let ip = url
                .host_str()?
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .ok()?;

            Some(std::net::SocketAddr::new(ip, url.port_or_known_default()?))
        });

        match address {
            Some(addr) if addr.is_ipv4() => format!("HA STATUS 1 {addr} -"),
            Some(addr) => format!("HA STATUS 1 - {addr}"),
            None => "HA STATUS 1 - -".into(),
        }
    }

    pub fn catalog(&self) -> Catalog {
        let (_, profile) = self.snapshot();
        let catalog = self.catalog.lock().unwrap();
        if profile.enabled && catalog.server == profile.url {
            catalog.clone()
        } else {
            Catalog::default()
        }
    }

    pub fn resolve_direct(&self, label: &str, action: &str) -> Result<DirectBinding> {
        let catalog = self.catalog();
        let target = catalog
            .targets
            .iter()
            .find(|t| t.label == label)
            .ok_or_else(|| "Device is not currently discovered".to_owned())?;
        let service = target
            .actions
            .iter()
            .find(|a| a.label == action)
            .ok_or_else(|| "Action is not available for this device".to_owned())?;
        Ok(DirectBinding {
            server: catalog.server.clone(),
            entity: target.entity.clone(),
            service: service.service.clone(),
        })
    }

    pub async fn execute_direct(&self, binding: &DirectBinding) -> Result<()> {
        let (_, profile) = self.snapshot();
        if !profile.enabled || profile.url != binding.server {
            return Err("The assigned Home Assistant server is disconnected or changed".into());
        }
        let catalog = self.catalog();
        if catalog.server != binding.server
            || !catalog.targets.iter().any(|t| {
                t.entity == binding.entity && t.actions.iter().any(|a| a.service == binding.service)
            })
        {
            return Err("The assigned device or action is no longer available".into());
        }
        let (domain, _) = ha_catalog::split_entity(&binding.entity)
            .ok_or_else(|| "Invalid entity ID".to_owned())?;
        let response = self
            .client
            .post(format!(
                "{}/api/services/{}/{}",
                profile.url, domain, binding.service
            ))
            .bearer_auth(&profile.token)
            .json(&serde_json::json!({"entity_id": &binding.entity}))
            .send()
            .await
            .map_err(api_error)?;
        if !response.status().is_success() {
            return Err(format!(
                "Home Assistant returned HTTP {}",
                response.status().as_u16()
            ));
        }
        Ok(())
    }

    async fn fetch_catalog(&self, profile: &Profile) -> Result<(Catalog, ha_catalog::SensorCatalog)> {
        async fn get(
            client: &Client,
            profile: &Profile,
            endpoint: &str,
        ) -> Result<serde_json::Value> {
            let response = client
                .get(format!("{}/api/{}", profile.url, endpoint))
                .bearer_auth(&profile.token)
                .send()
                .await
                .map_err(api_error)?;
            if !response.status().is_success() {
                return Err(format!(
                    "Home Assistant returned HTTP {}",
                    response.status().as_u16()
                ));
            }
            response.json().await.map_err(api_error)
        }
        let (states, services) = tokio::join!(
            get(&self.client, profile, "states"),
            get(&self.client, profile, "services")
        );
        let states = states?;
        let sensors = ha_catalog::discover_sensors(profile.url.clone(), &states)?;
        let catalog = ha_catalog::discover(profile.url.clone(), states, services?)?;
        Ok((catalog, sensors))
    }

    async fn refresh_catalog(self: Arc<Self>) {
        let mut last_revision = u64::MAX;
        let mut last_success = None::<std::time::Instant>;
        loop {
            let (revision, profile) = self.snapshot();
            if !profile.enabled {
                *self.catalog.lock().unwrap() = Catalog::default();
                *self.sensors.lock().unwrap() = ha_catalog::SensorCatalog::default();
                last_success = None;
            } else if last_revision != revision
                || last_success.is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
            {
                let result = self.fetch_catalog(&profile).await;
                if self.snapshot().0 == revision {
                    match result {
                        Ok((catalog, sensors)) => {
                            *self.sensors.lock().unwrap() = sensors;
                            *self.catalog.lock().unwrap() = catalog;
                            last_success = Some(std::time::Instant::now());
                        }
                        Err(error) => {
                            *self.catalog.lock().unwrap() = Catalog {
                                server: profile.url.clone(),
                                targets: Vec::new(),
                                error: error.clone(),
                            };
                            last_success = None;
                            *self.sensors.lock().unwrap() = ha_catalog::SensorCatalog {
                                server: profile.url.clone(),
                                sensors: Vec::new(),
                                error: error.clone(),
                            };
                            eprintln!("Home Assistant discovery failed: {error}");
                        }
                    }
                    last_revision = revision;
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    pub(crate) async fn sensor_history(
        &self, server: &str, entity: &str,
        start: chrono::DateTime<chrono::Utc>, end: chrono::DateTime<chrono::Utc>,
    ) -> Result<crate::ha_history::History> {
        let (revision, profile) = self.snapshot();
        if !profile.enabled || profile.url != server {
            return Err("Home Assistant disconnected or changed".into());
        }
        if !matches!(ha_catalog::split_entity(entity), Some(("sensor" | "binary_sensor", _))) {
            return Err("Invalid sensor entity".into());
        }
        let unit = self.sensors.lock().unwrap().sensors.iter()
            .find(|sensor| sensor.entity == entity)
            .map(|sensor| sensor.unit.clone()).unwrap_or_default();
        let timestamp = start.format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let end_time = end.to_rfc3339();
        let response = self.client.get(format!("{}/api/history/period/{timestamp}", profile.url))
            .query(&[("filter_entity_id", entity), ("end_time", end_time.as_str()),
                ("minimal_response", "true"), ("significant_changes_only", "0")])
            .timeout(Duration::from_secs(30))
            .bearer_auth(&profile.token)
            .send().await.map_err(api_error)?;
        if !response.status().is_success() {
            return Err(format!("History: HTTP {}", response.status().as_u16()));
        }
        let data: serde_json::Value = response.json().await.map_err(api_error)?;
        if self.snapshot().0 != revision { return Err("Home Assistant connection changed".into()); }
        crate::ha_history::decode(&data, entity, &unit, start.timestamp(), end.timestamp())
    }

    pub fn connection(&self, rf2: bool) -> Option<Connection> {
        let (_, mut profile) = self.snapshot();
        if rf2 {
            profile.stage_one = profile.rf2_stage_one.clone();
            profile.stage_two = profile.rf2_stage_two.clone();
        }
        profile.enabled.then(|| self.make_connection(profile))
    }
}

pub struct Connection {
    client: Client,
    profile: Profile,
}

impl Connection {
    fn selected(&self, mask: u8) -> Result<Vec<&str>> {
        let mut ids = Vec::new();
        for (i, id) in [&self.profile.stage_one, &self.profile.stage_two]
            .iter()
            .enumerate()
        {
            if mask & (1 << i) != 0 {
                if !valid_entity(id) {
                    return Err("Assign the requested device in Home settings".into());
                }
                ids.push(id.as_str());
            }
        }
        if ids.is_empty() {
            return Err("No device selected".into());
        }
        Ok(ids)
    }

    async fn health(&self) -> Result<()> {
        let response = self
            .client
            .get(format!("{}/api/", self.profile.url))
            .bearer_auth(&self.profile.token)
            .send()
            .await
            .map_err(api_error)?;
        if !response.status().is_success() {
            return Err(format!(
                "Home Assistant returned HTTP {}",
                response.status().as_u16()
            ));
        }
        let body = response.json::<ApiStatus>().await.map_err(api_error)?;
        if body.message != "API running." {
            return Err("Not a Home Assistant API response".into());
        }
        Ok(())
    }

    async fn entities(&self) -> Result<BTreeMap<String, String>> {
        let response = self
            .client
            .get(format!("{}/api/states", self.profile.url))
            .bearer_auth(&self.profile.token)
            .send()
            .await
            .map_err(api_error)?;
        if !response.status().is_success() {
            return Err(format!(
                "Home Assistant returned HTTP {}",
                response.status().as_u16()
            ));
        }
        let states = response.json::<Vec<State>>().await.map_err(api_error)?;
        Ok(states
            .into_iter()
            .filter(|s| valid_entity(&s.entity_id))
            .map(|s| (s.entity_id, s.state))
            .collect())
    }

    async fn entity_state(&self, id: &str) -> Result<&'static str> {
        let response = self
            .client
            .get(format!("{}/api/states/{id}", self.profile.url))
            .bearer_auth(&self.profile.token)
            .send()
            .await
            .map_err(api_error)?;
        if !response.status().is_success() {
            return Err(format!(
                "Home Assistant returned HTTP {}",
                response.status().as_u16()
            ));
        }
        let state = response.json::<State>().await.map_err(api_error)?;
        Ok(state_label(&state.state))
    }

    pub async fn state(&self, mask: u8) -> Result<&'static str> {
        let mut on = false;
        let mut off = false;
        for entity in self.selected(mask)? {
            match self.entity_state(entity).await? {
                "ON" => on = true,
                "OFF" => off = true,
                _ => return Ok("Unavailable"),
            }
        }
        Ok(match (on, off) {
            (true, true) => "Mixed",
            (true, false) => "ON",
            _ => "OFF",
        })
    }

    pub async fn toggle(&self, mask: u8) -> Result<()> {
        let on = match self.state(mask).await? {
            "ON" | "Mixed" => false,
            "OFF" => true,
            _ => return Err("Device unavailable".into()),
        };
        self.set_power(mask, on).await
    }

    pub async fn step_level(&self, increase: bool) -> Result<()> {
        self.selected(3)?;
        let (one, two) = tokio::join!(self.state(1), self.state(2));
        let level = match (one?, two?) {
            ("OFF", "OFF") => 0u8,
            ("ON", "OFF") => 1,
            ("ON", "ON") | ("OFF", "ON") => 2,
            _ => return Err("Device unavailable".into()),
        };
        let target = if increase {
            (level + 1).min(2)
        } else {
            level.saturating_sub(1)
        };
        if target == level {
            return Ok(());
        }
        match target {
            0 => self.set_power(3, false).await?,
            1 => {
                self.set_power(1, true).await?;
                self.set_power(2, false).await?;
            }
            _ => self.set_power(3, true).await?,
        }
        Ok(())
    }

    pub async fn set_power(&self, mask: u8, on: bool) -> Result<()> {
        let service = if on { "turn_on" } else { "turn_off" };
        // The generic Home Assistant service works with both switch and light entities.
        let response = self
            .client
            .post(format!(
                "{}/api/services/homeassistant/{service}",
                self.profile.url
            ))
            .bearer_auth(&self.profile.token)
            .json(&serde_json::json!({"entity_id": self.selected(mask)?}))
            .send()
            .await
            .map_err(api_error)?;
        if !response.status().is_success() {
            return Err(format!(
                "Home Assistant returned HTTP {}",
                response.status().as_u16()
            ));
        }
        Ok(())
    }
}

fn sensor_panel_visible(entity: &str, label: &str) -> bool {
    let name = format!("{entity} {label}").to_lowercase();

    !name.split(|c: char| !c.is_alphanumeric())
        .any(|word| {
            let base = word.trim_end_matches(|c: char| c.is_ascii_digit());

            matches!(base,
                "relay" | "socket" | "plug" | "outlet" |
                "switch" | "smartplug" | "smartsocket" |
                "ip" | "mac" | "ssid" | "bssid" | "rssi" |
                "build" | "firmware" | "hostname" |
                "uptime" | "version"
            )
        })
}

fn state_label(state: &str) -> &'static str {
    match state {
        "on" => "ON",
        "off" => "OFF",
        _ => "Unavailable",
    }
}

fn set_entities(window: &SettingsWindow, profile: &Profile, mut ids: Vec<String>) {
    for id in [
        &profile.stage_one,
        &profile.stage_two,
        &profile.rf2_stage_one,
        &profile.rf2_stage_two,
    ] {
        if valid_entity(id) && !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    ids.sort();
    ids.dedup();
    ids.insert(0, UNSELECTED.into());
    let index = |id: &str| ids.iter().position(|v| v == id).unwrap_or(0) as i32;
    let one = index(&profile.stage_one);
    let two = index(&profile.stage_two);
    let rf2_one = index(&profile.rf2_stage_one);
    let rf2_two = index(&profile.rf2_stage_two);
    if window
        .get_ha_entities()
        .iter()
        .map(|s| s.to_string())
        .collect::<Vec<_>>()
        != ids
    {
        window.set_ha_entities(ModelRc::new(VecModel::from(
            ids.into_iter().map(SharedString::from).collect::<Vec<_>>(),
        )));
    }
    if window.get_ha_stage_one() != one {
        window.set_ha_stage_one(one);
    }
    if window.get_ha_stage_two() != two {
        window.set_ha_stage_two(two);
    }
    if window.get_ha_rf2_stage_one() != rf2_one {
        window.set_ha_rf2_stage_one(rf2_one);
    }
    if window.get_ha_rf2_stage_two() != rf2_two {
        window.set_ha_rf2_stage_two(rf2_two);
    }
}

fn current_ids(window: &SettingsWindow) -> Vec<String> {
    window
        .get_ha_entities()
        .iter()
        .map(|s| s.to_string())
        .filter(|s| valid_entity(s))
        .collect()
}

pub fn attach(window: &SettingsWindow, runtime: Handle, manager: Arc<Manager>) {
    attach_extra_servers(window, runtime.clone(), manager.clone());
    attach_catalog_ui(window, runtime.clone(), manager.clone());
    runtime.spawn(manager.clone().refresh_catalog());
    let (_, profile) = manager.snapshot();
    window.set_ha_url(profile.url.clone().into());
    window.set_ha_active(profile.enabled);
    window.set_ha_status(
        if profile.enabled {
            "Connecting..."
        } else {
            "Disconnected"
        }
        .into(),
    );
    set_entities(window, &profile, Vec::new());
    if !profile.token.is_empty() {
        window.set_ha_message(
            "Saved token available for this server. Leave the token field empty to reuse it."
                .into(),
        );
    }

    let m = manager.clone();
    let weak = window.as_weak();
    let handle = runtime.clone();
    window.on_ha_connect(move |url, token| {
        let Some(w) = weak.upgrade() else {
            return;
        };
        if w.get_ha_busy() {
            return;
        }
        let url = match canonical_url(url.as_str()) {
            Ok(url) => url,
            Err(e) => {
                w.set_ha_message(e.into());
                return;
            }
        };
        let (_, old) = m.snapshot();
        let same_server = old.url == url;
        let token = if token.trim().is_empty() && same_server {
            old.token.clone()
        } else {
            token.trim().to_owned()
        };
        if token.is_empty() || token.chars().any(|c| c.is_whitespace() || c.is_control()) {
            w.set_ha_message("Enter a valid long-lived access token for this server".into());
            return;
        }
        let next = Profile {
            url,
            token,
            enabled: true,
            stage_one: if same_server {
                old.stage_one
            } else {
                String::new()
            },
            stage_two: if same_server {
                old.stage_two
            } else {
                String::new()
            },
            rf2_stage_one: if same_server {
                old.rf2_stage_one
            } else {
                String::new()
            },
            rf2_stage_two: if same_server {
                old.rf2_stage_two
            } else {
                String::new()
            },
        };
        w.set_ha_busy(true);
        w.set_ha_message("Checking connection...".into());
        let m = m.clone();
        let weak = weak.clone();
        handle.spawn(async move {
            let connection = m.make_connection(next.clone());
            let result = async {
                connection.health().await?;
                connection.entities().await
            }
            .await;
            let _ = weak.upgrade_in_event_loop(move |w| {
                w.set_ha_busy(false);
                match result {
                    Ok(entities) => match m.save(next.clone()) {
                        Ok(()) => {
                            w.set_ha_url(next.url.clone().into());
                            w.set_ha_token("".into());
                            w.set_ha_active(true);
                            w.set_ha_status("Connected".into());
                            w.set_ha_message("".into());
                            set_entities(&w, &next, entities.into_keys().collect());
                        }
                        Err(e) => w.set_ha_message(e.into()),
                    },
                    Err(e) => w.set_ha_message(
                        format!("{e}. Previous connection settings retained.").into(),
                    ),
                }
            });
        });
    });

    let m = manager.clone();
    let weak = window.as_weak();
    window.on_ha_disconnect(move || {
        let Some(w) = weak.upgrade() else {
            return;
        };
        if w.get_ha_busy() {
            return;
        }
        let (_, mut p) = m.snapshot();
        p.enabled = false;
        match m.save(p) {
            Ok(()) => {
                w.set_ha_active(false);
                w.set_ha_status("Disconnected".into());
                w.set_ha_message("".into());
                w.set_ha_token("".into());
            }
            Err(e) => w.set_ha_message(e.into()),
        }
    });

    let m = manager.clone();
    let weak = window.as_weak();
    window.on_ha_select(move |slot, value| {
        let Some(w) = weak.upgrade() else {
            return;
        };
        if w.get_ha_busy() {
            return;
        }
        let (_, mut next) = m.snapshot();
        let ids = current_ids(&w);
        let value = if value.as_str() == UNSELECTED {
            String::new()
        } else {
            value.to_string()
        };
        if !next.enabled
            || (!value.is_empty() && (!valid_entity(&value) || !ids.contains(&value)))
            || !matches!(slot, 1..=4)
        {
            set_entities(&w, &next, ids);
            return;
        }
        let other = match slot {
            1 => &next.stage_two,
            2 => &next.stage_one,
            3 => &next.rf2_stage_two,
            4 => &next.rf2_stage_one,
            _ => return,
        };
        if !value.is_empty() && &value == other {
            w.set_ha_message("Select a different entity for each stage in this group".into());
            set_entities(&w, &next, ids);
            return;
        }
        match slot {
            1 => next.stage_one = value,
            2 => next.stage_two = value,
            3 => next.rf2_stage_one = value,
            4 => next.rf2_stage_two = value,
            _ => return,
        }
        match m.save(next) {
            Ok(()) => w.set_ha_message("".into()),
            Err(e) => {
                w.set_ha_message(e.into());
                set_entities(&w, &m.snapshot().1, ids);
            }
        }
    });

    let weak = window.as_weak();
    runtime.spawn(async move {
        let mut epoch = u64::MAX;
        let mut ids = Vec::<String>::new();
        let mut last_discovery = None::<std::time::Instant>;
        loop {
            let (revision, p) = manager.snapshot();
            if revision != epoch {
                epoch = revision;
                last_discovery = None;
                ids.clear();
            }
            let mut status = "Disconnected".to_owned();
            if p.enabled {
                let c = manager.make_connection(p.clone());
                let discover =
                    last_discovery.is_none_or(|t| t.elapsed() >= Duration::from_secs(60));
                if discover {
                    match c.entities().await {
                        Ok(states) => {
                            ids = states.keys().cloned().collect();
                            last_discovery = Some(std::time::Instant::now());
                            status = "Connected".into();
                        }
                        Err(e) => {
                            status = format!("Offline: {e}");
                        }
                    }
                } else {
                    let health = c.health().await;
                    match health {
                        Ok(()) => {
                            status = "Connected".into();
                        }
                        Err(e) => {
                            status = format!("Offline: {e}");
                            last_discovery = None;
                        }
                    }
                }
            }
            let m = manager.clone();
            *manager.display_health.lock().unwrap() = (status == "Connected").then_some(revision);

            let model_ids = ids.clone();
            if weak
                .upgrade_in_event_loop(move |w| {
                    if m.snapshot().0 != revision {
                        return;
                    }
                    w.set_ha_status(status.into());
                    if p.enabled && !w.get_ha_busy() {
                        set_entities(&w, &p, model_ids);
                    }
                })
                .is_err()
            {
                break;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    });
}



#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ExtraHa {
    url: String,
    token: String,
    #[serde(default = "extra_enabled")]
    enabled: bool,
}

fn extra_enabled() -> bool {
    true
}

fn clear_ha_form(w: &SettingsWindow) {
    w.set_ha_adding(false);
    w.set_ha_edit_target("".into());
    w.set_ha_new_url("".into());
    w.set_ha_new_port("8123".into());
    w.set_ha_new_token("".into());
    w.set_ha_add_message("".into());
}

fn extra_rows(w: &SettingsWindow, entries: &[ExtraHa]) {
    w.set_ha_extra_rows(ModelRc::new(VecModel::from(
        entries.iter().map(|entry| crate::HaServerRow {
            url: entry.url.as_str().into(),
            enabled: entry.enabled,
            status: if entry.enabled {
                "Checking..."
            } else {
                "Disabled"
            }.into(),
        }).collect::<Vec<_>>(),
    )));
}

fn save_primary(
    w: &SettingsWindow,
    manager: &Manager,
    next: Profile,
) -> bool {
    let (_, old) = manager.snapshot();

    let ids = if old.url == next.url {
        current_ids(w)
    } else {
        Vec::new()
    };

    match manager.save(next.clone()) {
        Ok(()) => {
            w.set_ha_url(next.url.clone().into());
            w.set_ha_active(next.enabled);
            w.set_ha_token("".into());
            w.set_ha_message("".into());
            w.set_ha_add_message("".into());

            w.set_ha_status(if next.enabled {
                "Connecting..."
            } else {
                "Disabled"
            }.into());

            set_entities(w, &next, ids);
            true
        }
        Err(e) => {
            w.set_ha_add_message(e.into());
            false
        }
    }
}

fn attach_extra_servers(
    window: &SettingsWindow,
    runtime: Handle,
    manager: Arc<Manager>,
) {
    let path = manager.path.with_file_name(
        "home-assistant-servers.json"
    );

    let entries: Vec<ExtraHa> = match fs::read(&path) {
        Ok(data) => {
            if fs::set_permissions(
                &path, fs::Permissions::from_mode(0o600)
            ).is_err() {
                window.set_ha_add_message(
                    "Cannot secure server configuration".into()
                );
                return;
            }

            match serde_json::from_slice(&data) {
                Ok(entries) => entries,
                Err(_) => {
                    window.set_ha_add_message(
                        "Invalid server configuration".into()
                    );
                    return;
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(_) => {
            window.set_ha_add_message(
                "Cannot read server configuration".into()
            );
            return;
        }
    };

    let entries = Arc::new(Mutex::new(entries));
    let notify = Arc::new(tokio::sync::Notify::new());

    extra_rows(window, &entries.lock().unwrap());

    let state = entries.clone();
    let changed = notify.clone();
    let weak = window.as_weak();

    let save = std::rc::Rc::new(move |next: Vec<ExtraHa>| -> bool {
        let Some(w) = weak.upgrade() else { return false; };

        let result = (|| -> std::result::Result<
            (), Box<dyn std::error::Error>
        > {
            crate::general::atomic_write(
                &path,
                &serde_json::to_vec_pretty(&next)?,
                0o600,
            )?;
            Ok(())
        })();

        match result {
            Ok(()) => {
                *state.lock().unwrap() = next.clone();
                extra_rows(&w, &next);
                w.set_ha_add_message("".into());
                changed.notify_one();
                true
            }
            Err(_) => {
                w.set_ha_add_message(
                    "Cannot save server configuration".into()
                );
                false
            }
        }
    });

    // Add or edit a server.
    let weak = window.as_weak();
    let state = entries.clone();
    let persist = save.clone();
    let m = manager.clone();

    window.on_ha_server_add(move |url, token| {
        let Some(w) = weak.upgrade() else { return; };
        if w.get_ha_busy() { return; }

        let port = match w.get_ha_new_port().trim().parse::<u16>() {
            Ok(port) if port != 0 => port,
            _ => {
                w.set_ha_add_message("Invalid port".into());
                return;
            }
        };

        let mut endpoint = match Url::parse(url.trim()) {
            Ok(endpoint) => endpoint,
            Err(_) => {
                w.set_ha_add_message("Invalid server URL".into());
                return;
            }
        };

        if endpoint.port().is_some_and(|p| p != port)
            || endpoint.set_port(Some(port)).is_err()
        {
            w.set_ha_add_message("Invalid or conflicting port".into());
            return;
        }

        let url = match canonical_url(endpoint.as_str()) {
            Ok(url) => url,
            Err(e) => {
                w.set_ha_add_message(e.into());
                return;
            }
        };

        let target = w.get_ha_edit_target().to_string();
        let (_, primary) = m.snapshot();
        let mut next = state.lock().unwrap().clone();

        let primary_edit =
            !target.is_empty() && target == primary.url;

        let index = next.iter()
            .position(|e| e.url == target);

        if !target.is_empty() && !primary_edit && index.is_none() {
            w.set_ha_add_message("Server no longer exists".into());
            return;
        }

        if (!primary_edit && primary.url == url)
            || next.iter().enumerate().any(|(i, e)| {
                Some(i) != index && e.url == url
            })
        {
            w.set_ha_add_message("Server already exists".into());
            return;
        }

        let mut token = token.trim().to_owned();

        if token.is_empty() && target == url {
            if primary_edit {
                token = primary.token.clone();
            } else if let Some(i) = index {
                token = next[i].token.clone();
            }
        }

        if token.is_empty()
            || token.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            w.set_ha_add_message(
                "Enter a valid access token".into()
            );
            return;
        }

        if primary_edit || (target.is_empty() && primary.url.is_empty()) {
            let profile = if primary_edit && primary.url == url {
                Profile { token, ..primary }
            } else {
                Profile {
                    url,
                    token,
                    enabled: if primary_edit {
                        primary.enabled
                    } else {
                        true
                    },
                    ..Profile::default()
                }
            };

            if save_primary(&w, &m, profile) {
                clear_ha_form(&w);
            }
            return;
        }

        if let Some(i) = index {
            let enabled = next[i].enabled;
            next[i] = ExtraHa { url, token, enabled };
        } else {
            next.push(ExtraHa {
                url, token, enabled: true
            });
        }

        if persist(next) {
            clear_ha_form(&w);
        }
    });

    // Edit.
    let weak = window.as_weak();
    let state = entries.clone();
    let m = manager.clone();

    window.on_ha_server_edit(move |url| {
        let Some(w) = weak.upgrade() else { return; };

        let (_, primary) = m.snapshot();

        if primary.url != url.as_str()
            && !state.lock().unwrap().iter().any(
                |e| e.url == url.as_str()
            )
        {
            return;
        }

        w.set_ha_edit_target(url.clone());
        if let Ok(mut endpoint) = Url::parse(url.as_str()) {
            let port = endpoint.port_or_known_default().unwrap_or(8123);
            let _ = endpoint.set_port(None);

            w.set_ha_new_port(port.to_string().into());
            w.set_ha_new_url(
                endpoint.as_str().trim_end_matches('/').into()
            );
        }
        w.set_ha_new_token("".into());
        w.set_ha_add_message("".into());
    });

    // Enable or disable.
    let weak = window.as_weak();
    let state = entries.clone();
    let persist = save.clone();
    let m = manager.clone();

    window.on_ha_server_toggle(move |url, enabled| {
        let Some(w) = weak.upgrade() else { return; };
        let (_, mut primary) = m.snapshot();

        if primary.url == url.as_str() {
            primary.enabled = enabled;
            save_primary(&w, &m, primary);
            return;
        }

        let mut next = state.lock().unwrap().clone();

        if let Some(entry) = next.iter_mut()
            .find(|e| e.url == url.as_str())
        {
            entry.enabled = enabled;
            persist(next);
        }
    });

    // Remove.
    let weak = window.as_weak();
    let state = entries.clone();
    let m = manager.clone();

    window.on_ha_server_remove(move |url| {
        let Some(w) = weak.upgrade() else { return; };
        let (_, primary) = m.snapshot();

        let removed = if primary.url == url.as_str() {
            save_primary(&w, &m, Profile::default())
        } else {
            let mut next = state.lock().unwrap().clone();
            next.retain(|entry| entry.url != url.as_str());
            save(next)
        };

        if removed && w.get_ha_edit_target() == url {
            clear_ha_form(&w);
        }
    });

    // Automatic connection monitoring.
    let weak = window.as_weak();

    runtime.spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(10));

        tick.set_missed_tick_behavior(
            tokio::time::MissedTickBehavior::Skip
        );

        loop {
            tokio::select! {
                _ = tick.tick() => {},
                _ = notify.notified() => {},
            }

            let snapshot = entries.lock().unwrap().clone();

            let results = futures_util::future::join_all(
                snapshot.iter().map(|entry| {
                    let profile = Profile {
                        url: entry.url.clone(),
                        token: entry.token.clone(),
                        enabled: entry.enabled,
                        ..Profile::default()
                    };

                    let connection = manager.make_connection(profile);

                    async move {
                        let status = if !entry.enabled {
                            "Disabled"
                        } else if canonical_url(&entry.url).as_deref()
                            != Ok(entry.url.as_str())
                            || entry.token.is_empty()
                        {
                            "Invalid configuration"
                        } else if connection.health().await.is_ok() {
                            "Connected"
                        } else {
                            "Disconnected"
                        };

                        crate::HaServerRow {
                            url: entry.url.clone().into(),
                            enabled: entry.enabled,
                            status: status.into(),
                        }
                    }
                })
            ).await;

            let state = entries.clone();

            if weak.upgrade_in_event_loop(move |w| {
                if *state.lock().unwrap() != snapshot {
                    return;
                }

                w.set_ha_extra_rows(
                    ModelRc::new(VecModel::from(results))
                );
            }).is_err() {
                break;
            }
        }
    });
}



fn move_favorite<T: Clone + PartialEq + Serialize>(
    store: &mut Result<BTreeMap<String, Vec<T>>>,
    path: &std::path::Path,
    server: &str,
    key: &T,
    direction: i32,
) -> Result<()> {
    if !matches!(direction, -1 | 1) {
        return Err("Invalid direction".into());
    }

    let mut next = store.as_ref().map_err(|e| e.clone())?.clone();
    let entries = next.get_mut(server).ok_or("Unknown server")?;
    let index = entries.iter().position(|v| v == key)
        .ok_or("Favorite not found")?;

    let Some(target) = index.checked_add_signed(direction as isize) else {
        return Ok(());
    };

    if target >= entries.len() {
        return Ok(());
    }

    entries.swap(index, target);

    let data = serde_json::to_vec_pretty(&next)
        .map_err(|e| e.to_string())?;

    crate::general::atomic_write(path, &data, 0o600)
        .map_err(|e| e.to_string())?;

    *store = Ok(next);
    Ok(())
}

fn attach_catalog_ui(
    window: &SettingsWindow,
    runtime: Handle,
    manager: Arc<Manager>,
) {
    type Saved = BTreeMap<String, Vec<String>>;

    let path = manager.path.with_file_name("ha-sensors.json");

    let loaded: Result<Saved> = match fs::read(&path) {
        Ok(data) => serde_json::from_slice(&data)
            .map_err(|e| format!("Invalid sensor settings: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound =>
            Ok(Saved::new()),
        Err(e) => Err(format!("Cannot read sensor settings: {e}")),
    };

    if let Err(e) = &loaded {
        window.set_ha_sensor_message(e.clone().into());
    }

    let saved = Arc::new(Mutex::new(loaded));

    type SavedActions = BTreeMap<String, Vec<(String, String)>>;

    let action_path = manager.path.with_file_name("ha-actions.json");

    let loaded_actions: Result<SavedActions> = match fs::read(&action_path) {
        Ok(data) => serde_json::from_slice(&data)
            .map_err(|e| format!("Invalid action settings: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound =>
            Ok(SavedActions::new()),
        Err(e) => Err(format!("Cannot read action settings: {e}")),
    };

    if let Err(e) = &loaded_actions {
        window.set_ha_action_message(e.clone().into());
    }

    let saved_actions = Arc::new(Mutex::new(loaded_actions));

    type FavoriteNames = BTreeMap<String, BTreeMap<String, String>>;

    let names_path = manager.path.with_file_name("ha-favorite-names.json");

    let loaded_names: Result<FavoriteNames> = match fs::read(&names_path) {
        Ok(data) => serde_json::from_slice(&data)
            .map_err(|e| format!("Invalid favorite names: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound =>
            Ok(FavoriteNames::new()),
        Err(e) => Err(e.to_string()),
    };

    let saved_names = Arc::new(Mutex::new(loaded_names));

    let names = saved_names.clone();
    let sensor_store = saved.clone();
    let action_store = saved_actions.clone();
    let m = manager.clone();
    let weak = window.as_weak();

    window.on_ha_rename_favorite(move |server, entity, service, name| {
        let Some(w) = weak.upgrade() else { return; };

        if m.snapshot().1.url != server.as_str() {
            return;
        }

        let is_sensor = service.as_str().is_empty();

        let exists = if is_sensor {
            sensor_store.lock().unwrap().as_ref().ok()
                .and_then(|v| v.get(server.as_str()))
                .is_some_and(|v| v.contains(&entity.to_string()))
        } else {
            action_store.lock().unwrap().as_ref().ok()
                .and_then(|v| v.get(server.as_str()))
                .is_some_and(|v| v.contains(
                    &(entity.to_string(), service.to_string())
                ))
        };

        if !exists {
            return;
        }

        let result = (|| -> Result<()> {
            let name = name.trim();

            if name.chars().count() > 120 || name.chars().any(char::is_control) {
                return Err("Invalid name".into());
            }

            let key = if is_sensor {
                entity.to_string()
            } else {
                format!("{entity}/{service}")
            };

            let mut guard = names.lock().unwrap();
            let mut next = guard.as_ref().map_err(|e| e.clone())?.clone();
            let entries = next.entry(server.to_string()).or_default();

            if name.is_empty() {
                entries.remove(&key);
            } else {
                entries.insert(key, name.to_owned());
            }

            let data = serde_json::to_vec_pretty(&next)
                .map_err(|e| e.to_string())?;

            crate::general::atomic_write(&names_path, &data, 0o600)
                .map_err(|e| e.to_string())?;

            *guard = Ok(next);
            Ok(())
        })();

        let message = match result {
            Ok(()) => {
                w.set_ha_rename_open(false);
                "Saved".to_owned()
            }
            Err(e) => format!("Rename failed: {e}"),
        };

        if is_sensor {
            w.set_ha_sensor_message(message.into());
        } else {
            w.set_ha_action_message(message.into());
        }
    });


    let m = manager.clone();
    let store = saved_actions.clone();
    let file = action_path.clone();
    let weak = window.as_weak();

    window.on_ha_move_action(move |server, entity, service, direction| {
        let Some(w) = weak.upgrade() else { return; };
        if m.snapshot().1.url != server.as_str() {
            return;
        }

        let result = move_favorite(
            &mut *store.lock().unwrap(),
            &file,
            server.as_str(),
            &(entity.to_string(), service.to_string()),
            direction,
        );

        if let Err(e) = result {
            w.set_ha_action_message(e.into());
        }
    });

    let m = manager.clone();
    let store = saved.clone();
    let file = path.clone();
    let weak = window.as_weak();

    window.on_ha_move_sensor(move |server, entity, direction| {
        let Some(w) = weak.upgrade() else { return; };
        if m.snapshot().1.url != server.as_str() {
            return;
        }

        let result = move_favorite(
            &mut *store.lock().unwrap(),
            &file,
            server.as_str(),
            &entity.to_string(),
            direction,
        );

        if let Err(e) = result {
            w.set_ha_sensor_message(e.into());
        }
    });


    let m = manager.clone();
    let store = saved_actions.clone();
    let weak = window.as_weak();

    window.on_ha_select_action(move |server, entity, service, selected| {
        let Some(w) = weak.upgrade() else { return; };

        let (_, profile) = m.snapshot();

        if profile.url != server.as_str() {
            return;
        }

        if selected {
            let catalog = m.catalog();

            if catalog.server != server.as_str()
                || !catalog.targets.iter().any(|target| {
                    target.entity == entity.as_str()
                        && target.actions.iter().any(|action| {
                            action.service == service.as_str()
                        })
                })
            {
                return;
            }
        }

        let mut guard = store.lock().unwrap();
        let Ok(current) = guard.as_ref() else { return; };
        let mut next = current.clone();

        let key = (entity.to_string(), service.to_string());
        let entries = next.entry(server.to_string()).or_default();

        entries.retain(|entry| entry != &key);

        if selected {
            entries.push(key);
        }

        let result = serde_json::to_vec_pretty(&next)
            .map_err(|e| e.to_string())
            .and_then(|data| {
                crate::general::atomic_write(&action_path, &data, 0o600)
                    .map_err(|e| e.to_string())
            });

        match result {
            Ok(()) => {
                *guard = Ok(next);
                w.set_ha_action_message("Saved".into());
            }
            Err(e) => w.set_ha_action_message(
                format!("Save failed: {e}").into()
            ),
        }
    });


    let m = manager.clone();
    let weak = window.as_weak();
    let handle = runtime.clone();

    window.on_ha_run_action(move |server, entity, service| {
        let Some(w) = weak.upgrade() else { return; };
        if w.get_ha_action_busy() {
            return;
        }

        let binding = DirectBinding {
            server: server.to_string(),
            entity: entity.to_string(),
            service: service.to_string(),
        };

        w.set_ha_action_busy(true);
        w.set_ha_action_message("Running...".into());

        let m = m.clone();
        let weak = weak.clone();

        handle.spawn(async move {
            let result = m.execute_direct(&binding).await;

            let _ = weak.upgrade_in_event_loop(move |w| {
                w.set_ha_action_busy(false);
                w.set_ha_action_message(match result {
                    Ok(()) => "Action accepted".into(),
                    Err(e) => e.into(),
                });
            });
        });
    });

    let m = manager.clone();
    let store = saved.clone();
    let weak = window.as_weak();

    window.on_ha_select_sensor(move |server, entity, selected| {
        let Some(w) = weak.upgrade() else { return; };

        let (_, profile) = m.snapshot();
        if profile.url != server.as_str() {
            return;
        }

        if selected {
            let catalog = m.sensors.lock().unwrap();
            if !profile.enabled || catalog.server != server.as_str()
                || !catalog.sensors.iter().any(|s| s.entity == entity.as_str())
            {
                return;
            }
        }

        let mut guard = store.lock().unwrap();
        let Ok(current) = guard.as_ref() else { return; };
        let mut next = current.clone();

        let entries = next.entry(server.to_string()).or_default();

        entries.retain(|v| v != entity.as_str());
        if selected {
            entries.push(entity.to_string());
        }

        let result = serde_json::to_vec_pretty(&next)
            .map_err(|e| e.to_string())
            .and_then(|data| {
                crate::general::atomic_write(&path, &data, 0o600)
                    .map_err(|e| e.to_string())
            });

        match result {
            Ok(()) => {
                *guard = Ok(next);
                w.set_ha_sensor_message("Saved".into());
            }
            Err(e) => w.set_ha_sensor_message(
                format!("Save failed: {e}").into()
            ),
        }
    });

    let weak = window.as_weak();

    runtime.spawn(async move {
        let mut previous = None;

        loop {
            let (_, profile) = manager.snapshot();
            let catalog = manager.catalog();

            let sensors = {
                let current = manager.sensors.lock().unwrap();
                if profile.enabled && current.server == profile.url {
                    current.clone()
                } else {
                    ha_catalog::SensorCatalog::default()
                }
            };

            let selected = saved.lock().unwrap()
                .as_ref().ok()
                .and_then(|v| v.get(&profile.url))
                .cloned().unwrap_or_default();

            let favorite_actions = saved_actions.lock().unwrap()
                .as_ref().ok()
                .and_then(|v| v.get(&profile.url))
                .cloned().unwrap_or_default();

            let names = saved_names.lock().unwrap()
                .as_ref().ok()
                .and_then(|v| v.get(&profile.url))
                .cloned().unwrap_or_default();

            let snapshot = (
                profile.url.clone(),
                catalog.clone(),
                sensors.clone(),
                selected.clone(),
                favorite_actions.clone(),
                names.clone(),
            );

            if previous.as_ref() != Some(&snapshot) {
                previous = Some(snapshot);

                let mut actions = Vec::new();

                for target in &catalog.targets {
                    for action in &target.actions {
                        actions.push(crate::HaActionRow {
                            server: catalog.server.clone().into(),
                            entity: target.entity.clone().into(),
                            service: action.service.clone().into(),
                            label: target.label.clone().into(),
                            action: action.label.clone().into(),
                            selected: favorite_actions.contains(
                                &(target.entity.clone(), action.service.clone())
                            ),
                            available: true,
                        });
                    }
                }

                for (entity, service) in &favorite_actions {
                    if !actions.iter().any(|row| {
                        row.entity.as_str() == entity.as_str()
                            && row.service.as_str() == service.as_str()
                    }) {
                        actions.push(crate::HaActionRow {
                            server: profile.url.clone().into(),
                            entity: entity.clone().into(),
                            service: service.clone().into(),
                            label: entity.clone().into(),
                            action: service.clone().into(),
                            selected: true,
                            available: false,
                        });
                    }
                }

                let mut rows = Vec::new();

                for sensor in &sensors.sensors {
                    rows.push(crate::HaSensorRow {
                        server: profile.url.clone().into(),
                        entity: sensor.entity.clone().into(),
                        label: sensor.label.clone().into(),
                        value: format!(
                            "{} {}", sensor.state, sensor.unit
                        ).trim().into(),
                        selected: selected.contains(&sensor.entity),
                        available: !matches!(
                            sensor.state.as_str(),
                            "unavailable" | "unknown" | ""
                        ),
                    });
                }

                for entity in &selected {
                    if !sensors.sensors.iter().any(|s| &s.entity == entity) {
                        rows.push(crate::HaSensorRow {
                            server: profile.url.clone().into(),
                            entity: entity.clone().into(),
                            label: entity.clone().into(),
                            value: "Unavailable".into(),
                            selected: true,
                            available: false,
                        });
                    }
                }

                rows.sort_by(|a, b| {
                    b.selected.cmp(&a.selected)
                        .then(a.label.as_str().cmp(b.label.as_str()))
                });

                if weak.upgrade_in_event_loop(move |w| {
                    let mut favorite_action_rows = actions.iter()
                        .filter(|row| row.selected)
                        .cloned()
                        .collect::<Vec<_>>();

                    let available_action_rows = actions.into_iter()
                        .filter(|row| row.available)
                        .collect::<Vec<_>>();

                    favorite_action_rows.sort_by_key(|row| {
                        favorite_actions.iter().position(|(entity, service)| {
                            entity.as_str() == row.entity.as_str()
                                && service.as_str() == row.service.as_str()
                        }).unwrap_or(usize::MAX)
                    });

                    for row in &mut favorite_action_rows {
                        let key = format!("{}/{}", row.entity, row.service);

                        if let Some(name) = names.get(&key) {
                            row.label = name.clone().into();
                        }
                    }

                    w.set_ha_favorite_action_rows(
                        ModelRc::new(VecModel::from(favorite_action_rows))
                    );

                    w.set_ha_action_rows(
                        ModelRc::new(VecModel::from(available_action_rows))
                    );
                    let mut favorites = rows.iter()
                        .filter(|row| row.selected)
                        .cloned()
                        .collect::<Vec<_>>();

                    favorites.sort_by_key(|row| {
                        selected.iter().position(|entity| {
                            entity.as_str() == row.entity.as_str()
                        }).unwrap_or(usize::MAX)
                    });

                    for row in &mut favorites {
                        if let Some(name) = names.get(row.entity.as_str()) {
                            row.label = name.clone().into();
                        }
                    }

                    let panel_rows = rows.iter()
                        .filter(|row| sensor_panel_visible(
                            row.entity.as_str(), row.label.as_str()
                        ))
                        .cloned()
                        .collect::<Vec<_>>();

                    let panel_favorites = favorites.iter()
                        .filter(|row| panel_rows.iter().any(|r|
                            r.entity == row.entity && r.server == row.server
                        ))
                        .cloned()
                        .collect::<Vec<_>>();

                    let panel_available = panel_rows.iter()
                        .filter(|row| row.available
                            && !row.entity.as_str().starts_with("sensor.backup_"))
                        .cloned()
                        .collect::<Vec<_>>();

                    w.set_sensors_panel_favorites(
                        ModelRc::new(VecModel::from(panel_favorites))
                    );
                    w.set_sensors_panel_available(
                        ModelRc::new(VecModel::from(panel_available))
                    );
                    w.set_sensors_panel_all(
                        ModelRc::new(VecModel::from(panel_rows))
                    );

                    w.set_ha_favorite_rows(ModelRc::new(VecModel::from(favorites)));
                    let system = |row: &crate::HaSensorRow| {
                        row.entity.as_str().starts_with("sensor.backup_")
                    };

                    let default_rows = rows.iter()
                        .filter(|row| row.available && !system(row))
                        .cloned().collect::<Vec<_>>();

                    let available_rows = rows.iter()
                        .filter(|row| row.available)
                        .cloned().collect::<Vec<_>>();

                    let nonsystem_rows = rows.iter()
                        .filter(|row| !system(row))
                        .cloned().collect::<Vec<_>>();

                    w.set_ha_sensor_default_rows(
                        ModelRc::new(VecModel::from(default_rows))
                    );
                    w.set_ha_sensor_available_rows(
                        ModelRc::new(VecModel::from(available_rows))
                    );
                    w.set_ha_sensor_nonsystem_rows(
                        ModelRc::new(VecModel::from(nonsystem_rows))
                    );
                    w.set_ha_sensor_rows(ModelRc::new(VecModel::from(rows)));
                }).is_err() {
                    break;
                }
            }

            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
}
