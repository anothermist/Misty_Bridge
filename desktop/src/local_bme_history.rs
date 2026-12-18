use std::{collections::HashMap, fmt::Write, path::PathBuf};
use chrono::Utc;
use slint::Model;
use crate::SettingsWindow;

const INTERVAL: i64 = 300;
const RETENTION: i64 = 40 * 86400;

type Sample = (i64, f64, f64);
type RenderKey = (String, i32, i32, i32, i32, i64, i64);

#[derive(Default)]
pub(crate) struct Recorder {
    series: HashMap<String, Vec<Sample>>,
    rendered: Option<RenderKey>,
}

fn timestamp() -> i64 {
    Utc::now().timestamp().div_euclid(INTERVAL) * INTERVAL
}

fn valid_uid(uid: &str) -> bool {
    !uid.is_empty()
        && uid.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

fn path(uid: &str) -> PathBuf {
    crate::general::config_dir()
        .join(format!("bme-history-{uid}.tsv"))
}

fn number(value: &str) -> Option<f64> {
    value.split_whitespace().next()?
        .parse::<f64>().ok()
        .filter(|v| v.is_finite())
}

fn temperature(value: &str) -> Option<f64> {
    let v = number(value)?;
    Some(if value.contains("°F") {
        (v - 32.0) / 1.8
    } else {
        v
    })
}

fn load(uid: &str) -> Vec<Sample> {
    let data = std::fs::read_to_string(path(uid)).unwrap_or_default();
    let mut samples: Vec<Sample> = data.lines().filter_map(|line| {
        let mut p = line.split_whitespace();
        let t = p.next()?.parse::<i64>().ok()?;
        let temp = number(p.next()?)?;
        let humidity = number(p.next()?)?;

        (t >= timestamp() - RETENTION
            && t <= timestamp()
            && (0.0..=100.0).contains(&humidity))
            .then_some((t, temp, humidity))
    }).collect();

    samples.sort_by_key(|s| s.0);
    samples.dedup_by_key(|s| s.0);
    samples
}

impl Recorder {
    pub(crate) fn record(&mut self, w: &SettingsWindow) {
        let now = timestamp();

        for row in w.get_firmware_rows().iter() {
            if !row.connected || row.bme_status.as_str() != "Ready" {
                continue;
            }

            let uid = row.uid.to_string();
            if !valid_uid(&uid) {
                continue;
            }

            let samples = self.series.entry(uid.clone())
                .or_insert_with(|| load(&uid));

            if samples.last().is_some_and(|s| s.0 >= now) {
                continue;
            }

            let Some(temp) = temperature(row.bme_temperature.as_str())
                else { continue; };

            let Some(humidity) = number(row.bme_humidity.as_str())
                .filter(|v| (0.0..=100.0).contains(v))
                else { continue; };

            samples.retain(|s| s.0 >= now - RETENTION);
            samples.push((now, temp, humidity));

            let mut data = String::new();
            for &(t, temp, humidity) in samples.iter() {
                let _ = writeln!(data, "{t}\t{temp:.3}\t{humidity:.3}");
            }

            if let Err(error) = crate::general::atomic_write(
                &path(&uid), data.as_bytes(), 0o600
            ) {
                eprintln!("BME280 history: {error}");
            }
        }
    }

    pub(crate) fn render(&mut self, w: &SettingsWindow) {
        let sensor = w.get_local_bme_sensor();

        if sensor == 0 || w.get_active_page() != 11
            || !w.get_ha_history_entity().is_empty()
        {
            self.rendered = None;
            return;
        }

        let uid = w.get_barograph_uid().to_string();

        if !valid_uid(&uid) {
            w.set_barograph_has_data(false);
            w.set_barograph_summary(Default::default());
            w.set_barograph_status("No controller selected".into());
            return;
        }

        let samples = self.series.entry(uid.clone())
            .or_insert_with(|| load(&uid));

        let now = timestamp();
        let style = w.get_barograph_style();
        let period = w.get_barograph_period();
        let unit = w.get_ha_history_unit();
        let last = samples.last().map_or(0, |s| s.0);

        let key = (uid, sensor, style, period, unit, now, last);
        if self.rendered.as_ref() == Some(&key) {
            return;
        }
        self.rendered = Some(key);

        let hours = match period {
            1 => 72, 2 => 168, 3 => 720, 4 => 960,
            5 => 6, 6 => 12, 7 => 336, 8 => 480,
            9 => 3, 10 => 48, _ => 24,
        };

        let mut start = now - hours * 3600;

        if period == 4 {
            if let Some(first) = samples.first() {
                start = first.0.min(now - 86400);
            }
        }

        let mut points = Vec::new();
        let mut previous = None;

        for &(t, temp, humidity) in samples.iter() {
            if t < start || t > now {
                continue;
            }

            if let Some(prev) = previous {
                if t - prev > INTERVAL {
                    points.push((prev + INTERVAL, None));
                }
            }

            points.push((
                t,
                Some(if sensor == 1 { temp } else { humidity })
            ));
            previous = Some(t);
        }

        let suffix = if sensor == 1 { "°C" } else { "%" };

        let chart = crate::ha_history::local_chart(
            points, start, now, suffix, style, unit
        );

        match chart {
            Some((svg, summary)) => {
                match slint::Image::load_from_svg_data(svg.as_bytes()) {
                    Ok(image) => {
                        w.set_barograph_image(image);
                        w.set_barograph_summary(summary);
                        w.set_barograph_has_data(true);
                    }
                    Err(_) => {
                        w.set_barograph_has_data(false);
                        w.set_barograph_summary(Default::default());
                        w.set_barograph_status("Chart rendering failed".into());
                    }
                }
            }
            None => {
                w.set_barograph_has_data(false);
                w.set_barograph_summary(Default::default());
                w.set_barograph_status("No recorded sensor history".into());
            }
        }
    }
}
