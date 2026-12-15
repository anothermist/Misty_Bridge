//! Discover entity-scoped actions, without relying on a particular installation.
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

pub const GROUP_LABELS: [&str; 2] = ["RF1 control group", "RF2 control group"];
pub const GROUP_ACTIONS: [&str; 8] = [
    "Disabled",
    "Toggle stage 1",
    "Toggle stage 2",
    "Turn all devices on",
    "Turn all devices off",
    "Increase",
    "Decrease",
    "Toggle all devices",
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Catalog {
    pub server: String,
    pub targets: Vec<Target>,
    pub error: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub entity: String,
    pub label: String,
    pub actions: Vec<ServiceAction>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceAction {
    pub service: String,
    pub label: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SensorCatalog {
    pub server: String,
    pub sensors: Vec<Sensor>,
    pub error: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sensor {
    pub entity: String,
    pub label: String,
    pub state: String,
    pub unit: String,
    pub device_class: String,
}

pub fn discover_sensors(server: String, states: &Value) -> Result<SensorCatalog, String> {
    let states = states.as_array().ok_or("Invalid sensor catalog")?;
    let mut sensors = Vec::new();

    for value in states {
        let Some(entity) = value.get("entity_id").and_then(Value::as_str) else {
            continue;
        };

        if !matches!(
            split_entity(entity),
            Some(("sensor" | "binary_sensor", _))
        ) {
            continue;
        }

        let attribute = |key: &str| {
            value.get("attributes")
                .and_then(|a| a.get(key))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        };

        let name = attribute("friendly_name");

        sensors.push(Sensor {
            entity: entity.to_owned(),
            label: if name.is_empty() { entity.to_owned() } else { name },
            state: value.get("state")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            unit: attribute("unit_of_measurement"),
            device_class: attribute("device_class"),
        });
    }

    sensors.sort_by(|a, b| {
        a.label.to_lowercase().cmp(&b.label.to_lowercase())
            .then(a.entity.cmp(&b.entity))
    });

    Ok(SensorCatalog {
        server,
        sensors,
        error: String::new(),
    })
}

#[derive(Deserialize)]
struct Entity {
    entity_id: String,
    #[serde(default)]
    attributes: Value,
}

#[derive(Deserialize)]
struct ServiceDomain {
    domain: String,
    services: BTreeMap<String, Value>,
}

fn valid_part(part: &str) -> bool {
    !part.is_empty()
        && part
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

pub fn split_entity(entity: &str) -> Option<(&str, &str)> {
    let (domain, name) = entity.split_once('.')?;
    (valid_part(domain) && valid_part(name)).then_some((domain, name))
}

// Only actions that can be invoked with a single entity_id and no additional inputs.
// A domain-level service is not proof of support on every individual entity.
const COMMANDS: &[(&str, &str)] = &[
    ("toggle", "Toggle"),
    ("turn_on", "Turn on"),
    ("turn_off", "Turn off"),
    ("press", "Press"),
    ("open_cover", "Open"),
    ("close_cover", "Close"),
    ("stop_cover", "Stop"),
    ("open_cover_tilt", "Open tilt"),
    ("close_cover_tilt", "Close tilt"),
    ("stop_cover_tilt", "Stop tilt"),
    ("open_valve", "Open"),
    ("close_valve", "Close"),
    ("stop_valve", "Stop"),
    ("media_play_pause", "Play / pause"),
    ("media_play", "Play"),
    ("media_pause", "Pause"),
    ("media_stop", "Stop"),
    ("media_next_track", "Next track"),
    ("media_previous_track", "Previous track"),
    ("volume_up", "Volume up"),
    ("volume_down", "Volume down"),
    ("start", "Start"),
    ("pause", "Pause"),
    ("stop", "Stop"),
    ("return_to_base", "Return to base"),
    ("lock", "Lock"),
    ("unlock", "Unlock"),
    ("trigger", "Trigger"),
];

fn supported(domain: &str, service: &str, features: u64) -> bool {
    let has = |mask| features & mask == mask;
    match (domain, service) {
        ("cover", "open_cover") => has(1),
        ("cover", "close_cover") => has(2),
        ("cover", "stop_cover") => has(8),
        ("cover", "toggle") => has(1 | 2),
        ("cover", "open_cover_tilt") => has(16),
        ("cover", "close_cover_tilt") => has(32),
        ("cover", "stop_cover_tilt") => has(64),
        ("media_player", "turn_on") => has(128),
        ("media_player", "turn_off") => has(256),
        ("media_player", "toggle") => has(128 | 256),
        ("media_player", "media_play") => has(16384),
        ("media_player", "media_pause") => has(1),
        ("media_player", "media_play_pause") => has(16384 | 1),
        ("media_player", "media_stop") => has(4096),
        ("media_player", "media_next_track") => has(32),
        ("media_player", "media_previous_track") => has(16),
        ("media_player", "volume_up" | "volume_down") => has(1024),
        ("fan", "turn_on") => has(16),
        ("fan", "turn_off") => has(32),
        ("fan", "toggle") => has(16 | 32),
        ("climate", "turn_on") => has(256),
        ("climate", "turn_off") => has(128),
        ("climate", "toggle") => has(128 | 256),
        ("vacuum", "start") => has(8192),
        ("vacuum", "pause") => has(4),
        ("vacuum", "stop") => has(8),
        ("vacuum", "return_to_base") => has(16),
        ("valve", "open_valve") => has(1),
        ("valve", "close_valve") => has(2),
        ("valve", "stop_valve") => has(8),
        ("valve", "toggle") => has(1 | 2),
        // Never expose arbitrary global service calls or non-entity services.
        ("homeassistant" | "system_log" | "persistent_notification" | "notify", _) => false,
        (_, "turn_on" | "turn_off" | "toggle") => true,
        ("button" | "input_button", "press") => true,
        ("lock", "lock" | "unlock") => true,
        ("automation", "trigger") => true,
        _ => false,
    }
}

fn no_required_inputs(description: &Value) -> bool {
    description
        .get("fields")
        .and_then(Value::as_object)
        .is_none_or(|fields| {
            fields.iter().all(|(key, value)| {
                key == "entity_id" || value.get("required").and_then(Value::as_bool) != Some(true)
            })
        })
}

pub fn discover(server: String, states: Value, services: Value) -> Result<Catalog, String> {
    let states: Vec<Entity> =
        serde_json::from_value(states).map_err(|_| "Invalid entity catalog".to_owned())?;
    let services: Vec<ServiceDomain> =
        serde_json::from_value(services).map_err(|_| "Invalid service catalog".to_owned())?;
    let domains: BTreeMap<_, _> = services
        .into_iter()
        .map(|s| (s.domain, s.services))
        .collect();
    let mut targets = Vec::new();
    for state in states {
        let Some((domain, _)) = split_entity(&state.entity_id) else {
            continue;
        };
        let Some(registered) = domains.get(domain) else {
            continue;
        };
        let features = state
            .attributes
            .get("supported_features")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let actions = COMMANDS
            .iter()
            .filter_map(|&(service, label)| {
                let description = registered.get(service)?;
                (no_required_inputs(description) && supported(domain, service, features)).then(
                    || ServiceAction {
                        service: service.to_owned(),
                        label: label.to_owned(),
                    },
                )
            })
            .collect::<Vec<_>>();
        if actions.is_empty() {
            continue;
        }
        let name = state
            .attributes
            .get("friendly_name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let label = if name.is_empty() || name == state.entity_id {
            state.entity_id.clone()
        } else {
            name.replace(['\n', '\r', '\t'], " ")
        };
        targets.push(Target {
            entity: state.entity_id,
            label,
            actions,
        });
    }
    let mut counts = BTreeMap::<String, usize>::new();
    let ids = targets.iter()
        .map(|t| t.entity.clone())
        .collect::<std::collections::BTreeSet<_>>();

    for target in &targets {
        *counts.entry(target.label.clone()).or_default() += 1;
    }

    for target in &mut targets {
        if counts.get(&target.label).copied().unwrap_or(0) > 1
            || (target.label != target.entity && ids.contains(&target.label))
            || GROUP_LABELS.contains(&target.label.as_str())
            || target.label == "Unassigned"
        {
            target.label = target.entity.clone();
        }
    }

    targets.sort_by(|a, b| {
        a.label
            .to_lowercase()
            .cmp(&b.label.to_lowercase())
            .then(a.entity.cmp(&b.entity))
    });
    targets.dedup_by(|a, b| a.entity == b.entity);
    Ok(Catalog {
        server,
        targets,
        error: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn detects_sensors() {
        let states = json!([
            {"entity_id":"sensor.temperature","state":"23.5",
             "attributes":{"unit_of_measurement":"°C"}},
            {"entity_id":"binary_sensor.window","state":"on"},
            {"entity_id":"sensor.pressure","state":"unavailable"},
            {"entity_id":"switch.light","state":"off"}
        ]);

        let catalog = discover_sensors("http://ha.local:8123".into(), &states).unwrap();
        assert_eq!(catalog.sensors.len(), 3);

        let temperature = catalog.sensors.iter()
            .find(|s| s.entity == "sensor.temperature").unwrap();

        assert_eq!(temperature.state, "23.5");
        assert_eq!(temperature.unit, "°C");
    }

    #[test]
    fn detects_unrelated_installations_and_filters_actions() {
        let states = json!([
            {"entity_id":"switch.garage","attributes":{"friendly_name":"Garage"}},
            {"entity_id":"light.kitchen","attributes":{"friendly_name":"Kitchen"}},
            {"entity_id":"cover.blind","attributes":{"supported_features":1}},
            {"entity_id":"button.reset","attributes":{}},
            {"entity_id":"sensor.temperature","attributes":{}},
            {"entity_id":"media_player.speaker","attributes":{"supported_features":16385}}
        ]);
        let services = json!([
            {"domain":"switch","services":{"toggle":{},"turn_on":{},"turn_off":{}}},
            {"domain":"light","services":{"turn_on":{"fields":{"brightness":{"required":true}}},"turn_off":{}}},
            {"domain":"cover","services":{"open_cover":{},"close_cover":{},"toggle":{}}},
            {"domain":"button","services":{"press":{}}},
            {"domain":"media_player","services":{"media_play":{},"media_pause":{},"media_play_pause":{},"turn_on":{}}}
        ]);
        let catalog = discover("http://ha.local:8123".into(), states, services).unwrap();
        assert_eq!(catalog.targets.len(), 5);
        let actions = |entity: &str| {
            catalog
                .targets
                .iter()
                .find(|t| t.entity == entity)
                .unwrap()
                .actions
                .iter()
                .map(|a| a.service.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            actions("switch.garage"),
            vec!["toggle", "turn_on", "turn_off"]
        );
        assert_eq!(actions("light.kitchen"), vec!["turn_off"]);
        assert_eq!(actions("cover.blind"), vec!["open_cover"]);
        assert_eq!(actions("button.reset"), vec!["press"]);
        assert_eq!(
            actions("media_player.speaker"),
            vec!["media_play_pause", "media_play", "media_pause"]
        );
    }
}
