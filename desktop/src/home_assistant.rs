use crate::{BridgeTray, SettingsWindow, actions::DirectBinding, ha_catalog::{self, Catalog}};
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
    light_one: String,
    light_two: String,
    rf2_light_one: String,
    rf2_light_two: String,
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
                        if !valid_entity(&p.light_one) {
                            p.light_one.clear();
                        }
                        if !valid_entity(&p.light_two) || p.light_two == p.light_one {
                            p.light_two.clear();
                        }
                        if !valid_entity(&p.rf2_light_one) {
                            p.rf2_light_one.clear();
                        }
                        if !valid_entity(&p.rf2_light_two) || p.rf2_light_two == p.rf2_light_one {
                            p.rf2_light_two.clear();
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
        let target = catalog.targets.iter().find(|t| t.label == label)
            .ok_or_else(|| "Device is not currently discovered".to_owned())?;
        let service = target.actions.iter().find(|a| a.label == action)
            .ok_or_else(|| "Action is not available for this device".to_owned())?;
        Ok(DirectBinding { server: catalog.server.clone(), entity: target.entity.clone(), service: service.service.clone() })
    }

    pub async fn execute_direct(&self, binding: &DirectBinding) -> Result<()> {
        let (_, profile) = self.snapshot();
        if !profile.enabled || profile.url != binding.server {
            return Err("The assigned Home Assistant server is disconnected or changed".into());
        }
        let catalog = self.catalog();
        if catalog.server != binding.server || !catalog.targets.iter().any(|t| {
            t.entity == binding.entity && t.actions.iter().any(|a| a.service == binding.service)
        }) {
            return Err("The assigned device or action is no longer available".into());
        }
        let (domain, _) = ha_catalog::split_entity(&binding.entity)
            .ok_or_else(|| "Invalid entity ID".to_owned())?;
        let response = self.client.post(format!("{}/api/services/{}/{}", profile.url, domain, binding.service))
            .bearer_auth(&profile.token)
            .json(&serde_json::json!({"entity_id": &binding.entity}))
            .send().await.map_err(api_error)?;
        if !response.status().is_success() {
            return Err(format!("Home Assistant returned HTTP {}", response.status().as_u16()));
        }
        Ok(())
    }

    async fn fetch_catalog(&self, profile: &Profile) -> Result<Catalog> {
        async fn get(client: &Client, profile: &Profile, endpoint: &str) -> Result<serde_json::Value> {
            let response = client.get(format!("{}/api/{}", profile.url, endpoint))
                .bearer_auth(&profile.token).send().await.map_err(api_error)?;
            if !response.status().is_success() {
                return Err(format!("Home Assistant returned HTTP {}", response.status().as_u16()));
            }
            response.json().await.map_err(api_error)
        }
        let (states, services) = tokio::join!(get(&self.client, profile, "states"), get(&self.client, profile, "services"));
        ha_catalog::discover(profile.url.clone(), states?, services?)
    }

    async fn refresh_catalog(self: Arc<Self>) {
        let mut last_revision = u64::MAX;
        let mut last_success = None::<std::time::Instant>;
        loop {
            let (revision, profile) = self.snapshot();
            if !profile.enabled {
                *self.catalog.lock().unwrap() = Catalog::default();
                last_success = None;
            } else if last_revision != revision || last_success.is_none_or(|t| t.elapsed() >= Duration::from_secs(30)) {
                let result = self.fetch_catalog(&profile).await;
                if self.snapshot().0 == revision {
                    match result {
                        Ok(catalog) => {
                            *self.catalog.lock().unwrap() = catalog;
                            last_success = Some(std::time::Instant::now());
                        }
                        Err(error) => {
                            *self.catalog.lock().unwrap() = Catalog {
                                server: profile.url.clone(), targets: Vec::new(), error: error.clone(),
                            };
                            last_success = None;
                            eprintln!("Home Assistant discovery failed: {error}");
                        }
                    }
                    last_revision = revision;
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    pub fn connection(&self, rf2: bool) -> Option<Connection> {
        let (_, mut profile) = self.snapshot();
        if rf2 {
            profile.light_one = profile.rf2_light_one.clone();
            profile.light_two = profile.rf2_light_two.clone();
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
        for (i, id) in [&self.profile.light_one, &self.profile.light_two]
            .iter()
            .enumerate()
        {
            if mask & (1 << i) != 0 {
                if !valid_entity(id) {
                    return Err("Assign the requested light in Home settings".into());
                }
                ids.push(id.as_str());
            }
        }
        if ids.is_empty() {
            return Err("No light selected".into());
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
            _ => return Err("Light unavailable".into()),
        };
        self.set_power(mask, on).await
    }

    pub async fn step_light(&self, brighter: bool) -> Result<()> {
        self.selected(3)?;
        let (one, two) = tokio::join!(self.state(1), self.state(2));
        let level = match (one?, two?) {
            ("OFF", "OFF") => 0u8,
            ("ON", "OFF") => 1,
            ("ON", "ON") | ("OFF", "ON") => 2,
            _ => return Err("Light unavailable".into()),
        };
        let target = if brighter {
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

fn state_label(state: &str) -> &'static str {
    match state {
        "on" => "ON",
        "off" => "OFF",
        _ => "Unavailable",
    }
}

fn set_entities(window: &SettingsWindow, profile: &Profile, mut ids: Vec<String>) {
    for id in [&profile.light_one, &profile.light_two, &profile.rf2_light_one, &profile.rf2_light_two] {
        if valid_entity(id) && !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    ids.sort();
    ids.dedup();
    ids.insert(0, UNSELECTED.into());
    let index = |id: &str| ids.iter().position(|v| v == id).unwrap_or(0) as i32;
    let one = index(&profile.light_one);
    let two = index(&profile.light_two);
    let rf2_one = index(&profile.rf2_light_one);
    let rf2_two = index(&profile.rf2_light_two);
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
    if window.get_ha_light_one() != one {
        window.set_ha_light_one(one);
    }
    if window.get_ha_light_two() != two {
        window.set_ha_light_two(two);
    }
    if window.get_ha_rf2_light_one() != rf2_one {
        window.set_ha_rf2_light_one(rf2_one);
    }
    if window.get_ha_rf2_light_two() != rf2_two {
        window.set_ha_rf2_light_two(rf2_two);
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

pub fn attach(window: &SettingsWindow, tray: &BridgeTray, runtime: Handle, manager: Arc<Manager>) {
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
            light_one: if same_server {
                old.light_one
            } else {
                String::new()
            },
            light_two: if same_server {
                old.light_two
            } else {
                String::new()
            },
            rf2_light_one: if same_server { old.rf2_light_one } else { String::new() },
            rf2_light_two: if same_server { old.rf2_light_two } else { String::new() },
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
            1 => &next.light_two,
            2 => &next.light_one,
            3 => &next.rf2_light_two,
            4 => &next.rf2_light_one,
            _ => return,
        };
        if !value.is_empty() && &value == other {
            w.set_ha_message("Select a different entity for each light in this receiver".into());
            set_entities(&w, &next, ids);
            return;
        }
        match slot {
            1 => next.light_one = value,
            2 => next.light_two = value,
            3 => next.rf2_light_one = value,
            4 => next.rf2_light_two = value,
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
    let tray_weak = tray.as_weak();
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
            let mut one = "Offline";
            let mut two = "Offline";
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
                            one = if p.light_one.is_empty() {
                                "No selection"
                            } else {
                                states
                                    .get(&p.light_one)
                                    .map(|s| state_label(s))
                                    .unwrap_or("Unavailable")
                            };
                            two = if p.light_two.is_empty() {
                                "No selection"
                            } else {
                                states
                                    .get(&p.light_two)
                                    .map(|s| state_label(s))
                                    .unwrap_or("Unavailable")
                            };
                        }
                        Err(e) => {
                            status = format!("Offline: {e}");
                        }
                    }
                } else {
                    let (health, a, b) = tokio::join!(c.health(), c.state(1), c.state(2));
                    match health {
                        Ok(()) => {
                            status = "Connected".into();
                            one = if p.light_one.is_empty() {
                                "No selection"
                            } else {
                                a.unwrap_or("Unavailable")
                            };
                            two = if p.light_two.is_empty() {
                                "No selection"
                            } else {
                                b.unwrap_or("Unavailable")
                            };
                        }
                        Err(e) => {
                            status = format!("Offline: {e}");
                            last_discovery = None;
                        }
                    }
                }
            }
            let m = manager.clone();
            let tray = tray_weak.clone();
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
                    if let Some(tray) = tray.upgrade() {
                        tray.set_light_one_name(if p.light_one.is_empty() { "Group light 1".into() } else { p.light_one.clone().into() });
                        tray.set_light_two_name(if p.light_two.is_empty() { "Group light 2".into() } else { p.light_two.clone().into() });
                        tray.set_light_one(one.into());
                        tray.set_light_two(two.into());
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
