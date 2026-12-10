use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::time::Duration;

const URL: &str = "http://192.168.0.10:8123";

pub const RELAYS: [&str; 2] = ["switch.hiper_sm02_02_1", "switch.hiper_sm02_02_2"];

pub fn selected(mask: u8) -> Vec<&'static str> {
    RELAYS
        .iter()
        .enumerate()
        .filter_map(|(i, &id)| (mask & (1 << i) != 0).then_some(id))
        .collect()
}

#[derive(Deserialize)]
struct State {
    state: String,
}

#[derive(Serialize)]
struct Target {
    entity_id: Vec<&'static str>,
}

pub struct HomeAssistant {
    client: Client,
    token: String,
}

impl HomeAssistant {
    pub fn new(token: String) -> Result<Self, reqwest::Error> {
        Ok(Self {
            client: Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(5))
                .build()?,
            token,
        })
    }

    pub async fn state(&self, mask: u8) -> Result<&'static str, reqwest::Error> {
        if mask == 0 {
            return Ok("No selection");
        }

        let mut on = false;
        let mut off = false;

        for entity in selected(mask) {
            let response = self
                .client
                .get(format!("{URL}/api/states/{entity}"))
                .bearer_auth(&self.token)
                .send()
                .await?
                .error_for_status()?
                .json::<State>()
                .await?;

            match response.state.as_str() {
                "on" => on = true,
                "off" => off = true,
                _ => return Ok("Unavailable"),
            }
        }

        Ok(match (on, off) {
            (true, true) => "Mixed",
            (true, false) => "ON",
            _ => "OFF",
        })
    }

    pub async fn toggle(&self, mask: u8) -> Result<(), reqwest::Error> {
        let on = match self.state(mask).await? {
            "ON" | "Mixed" => false,
            "OFF" => true,
            _ => return Ok(()),
        };

        self.set_power(mask, on).await
    }

    pub async fn step_light(&self, brighter: bool) -> Result<(), reqwest::Error> {
        let one = self.state(1).await?;
        let two = self.state(2).await?;

        let level = match (one, two) {
            ("OFF", "OFF") => 0u8,
            ("ON", "OFF") => 1,
            ("ON", "ON") | ("OFF", "ON") => 2,
            _ => return Ok(()),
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

    pub async fn set_power(&self, mask: u8, on: bool) -> Result<(), reqwest::Error> {
        let service = if on { "turn_on" } else { "turn_off" };

        self.client
            .post(format!("{URL}/api/services/switch/{service}"))
            .bearer_auth(&self.token)
            .json(&Target {
                entity_id: selected(mask),
            })
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }
}
