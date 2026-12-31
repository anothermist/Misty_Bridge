use std::{cell::RefCell, fmt::Write, rc::Rc, sync::mpsc, time::{Duration, Instant}};
use chrono::{Local, NaiveDate, NaiveDateTime};
use slint::{ComponentHandle, Model, Timer, TimerMode};
use crate::SettingsWindow;

type Point = (i64, u16);
const ACCENT: &str = "#e59aef";

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 { crc = (crc >> 1) ^ (0xEDB88320 & 0u32.wrapping_sub(crc & 1)); }
    }
    !crc
}

fn decode(raw: &[u8]) -> Vec<Point> {
    if raw.len() != 1024 { return Vec::new(); }
    let mut points = Vec::new();
    for (index, page) in raw.chunks_exact(32).enumerate() {
        let block = u16::from_le_bytes([page[0], page[1]]);
        let base = i64::from(block) * 28;
        let tag = crc32(&[b'B', b'P', b'0', b'2', page[0], page[1]]) as u16;
        if base >= 876600 || usize::from(block) % 32 != index
            || u16::from_le_bytes([page[2], page[3]]) != tag { continue; }
        for (i, &v) in page[4..].iter().enumerate() {
            let hour = base + i as i64;
            if (1..=254).contains(&v) && hour < 876600 {
                points.push((hour, u16::from(v) + 849));
            }
        }
    }
    points.sort_unstable_by_key(|p| p.0);
    points
}

fn epoch() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2000,1,1).unwrap().and_hms_opt(0,0,0).unwrap()
}
fn current_hour() -> i64 {
    Local::now().naive_local().signed_duration_since(epoch()).num_hours()
}
fn label(hour: i64, format: &str) -> String {
    (epoch() + chrono::Duration::hours(hour)).format(format).to_string()
}
fn unit_value(p: f64, unit: i32) -> f64 {
    if unit == 1 { p * 0.750061683 } else { p }
}

pub(crate) fn chart_palette(
    svg: &mut String,
    style: i32,
    bounds: (f64, f64, f64, f64),
    low: f64,
    high: f64,
    pressure_scale: Option<f64>,
    reverse_thermal: bool,
) {
    let (left, right, top, bottom) = bounds;
    let y = |v: f64| bottom - (v-low)/(high-low)*(bottom-top);

    if style == 4 || style == 5 {
        let (thermal_top, thermal_bottom) = if reverse_thermal {
            (bottom, top)
        } else {
            (top, bottom)
        };
        let start = pressure_scale.map_or(high, |s| 1020.0*s);
        let end = pressure_scale.map_or(low, |s| 980.0*s);

        let _ = write!(svg, r##"
<defs>
<linearGradient id="spectrum" gradientUnits="userSpaceOnUse"
 x1="0" x2="0" y1="{}" y2="{}">
 <stop offset="0%" stop-color="#52df94"/>
 <stop offset="37.5%" stop-color="#23bdde"/>
 <stop offset="62.5%" stop-color="#666cff"/>
 <stop offset="100%" stop-color="#b846e8"/>
</linearGradient>
<linearGradient id="thermal" gradientUnits="userSpaceOnUse"
 x1="0" x2="0" y1="{thermal_top}" y2="{thermal_bottom}">
 <stop offset="0%" stop-color="#ff5148"/>
 <stop offset="28%" stop-color="#ffad42"/>
 <stop offset="55%" stop-color="#f45baf"/>
 <stop offset="78%" stop-color="#8956fa"/>
 <stop offset="100%" stop-color="#4267ff"/>
</linearGradient>
<linearGradient id="fade" gradientUnits="userSpaceOnUse"
 x1="0" x2="0" y1="{top}" y2="{bottom}">
 <stop offset="0%" stop-color="#ffffff"/>
 <stop offset="100%" stop-color="#000000"/>
</linearGradient>
<mask id="area-fade" maskUnits="userSpaceOnUse"
 x="{left}" y="{top}" width="{}" height="{}">
 <rect x="{left}" y="{top}" width="{}" height="{}"
 fill="url(#fade)"/>
</mask>
</defs>
"##, y(start), y(end), right-left, bottom-top,
     right-left, bottom-top);
    }

    if style == 6 {
        let thresholds = match pressure_scale {
            Some(s) => [990.0*s, 1000.0*s, 1010.0*s, 1020.0*s],
            None => [
                low+(high-low)*0.2,
                low+(high-low)*0.4,
                low+(high-low)*0.6,
                low+(high-low)*0.8,
            ],
        };

        let limits = [
            low,
            thresholds[0].clamp(low, high),
            thresholds[1].clamp(low, high),
            thresholds[2].clamp(low, high),
            thresholds[3].clamp(low, high),
            high,
        ];

        let colors = [
            "#612b67",
            "#343c80",
            "#205d80",
            "#19695f",
            "#286c45",
        ];

        for i in 0..5 {
            let yy = y(limits[i+1]);
            let height = y(limits[i])-yy;
            if height > 0.0 {
                let _ = write!(svg,
                    r#"<rect x="{left}" y="{yy}" width="{}" height="{height}" fill="{}" fill-opacity="0.35"/>"#,
                    right-left, colors[i]);
            }
        }
    }
}

pub(crate) fn chart_ink(style: i32) -> &'static str {
    match style {
        4 => "url(#spectrum)",
        5 => "url(#thermal)",
        6 => "#eeeeff",
        _ => ACCENT,
    }
}

pub(crate) fn chart_area(
    svg: &mut String,
    style: i32,
    path: &str,
    first: f64,
    last: f64,
    bottom: f64,
) {
    match style {
        1 => {
            let _ = write!(svg,
                r#"<path d="{path} L{last} {bottom} L{first} {bottom} Z" fill="url(#area)"/>"#);
        }
        4 | 5 => {
            let ink = chart_ink(style);
            let _ = write!(svg,
                r#"<path d="{path} L{last} {bottom} L{first} {bottom} Z" fill="{ink}" fill-opacity="0.65" mask="url(#area-fade)"/>"#);
        }
        _ => {}
    }
}

fn chart(points: &[Point], style: i32, period: i32, unit: i32, now: i64) -> Option<(String, crate::SensorChartStats)> {
    let span = match period { 1 => 72, 2 => 168, 3 => 720, 4 => 896, 5 => 6, 6 => 12, 7 => 336, 8 => 480, 9 => 3, 10 => 48, _ => 24 };
    let mut start = now - span + 1;
    if period == 4 {
        if let Some(first) = points.iter().find(|p| p.0 >= start && p.0 <= now) {
            start = first.0.min(now - 23);
        }
    }
    let points: Vec<Point> = points.iter().copied().filter(|p| p.0 >= start && p.0 <= now).collect();
    let min = f64::from(points.iter().map(|p| p.1).min()?);
    let max = f64::from(points.iter().map(|p| p.1).max()?);
    let desired = ((max - min + 2.0) / 5.0).max(1.0);
    let step = [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0]
        .into_iter().find(|v| *v >= desired).unwrap_or(100.0);
    let low = ((min - step) / step).floor() * step;
    let high = (((max + step) / step).ceil() * step).max(low + 4.0 * step);
    let (left, right, top, bottom) = (80.0, 1575.0, 35.0, 1033.0);
    let x = |h: i64| left + (h - start) as f64 / (now - start).max(1) as f64 * (right-left);
    let y = |p: u16| bottom - (f64::from(p)-low)/(high-low)*(bottom-top);
    let mut svg = String::from(r##"<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="1088" viewBox="0 0 1600 1088"><defs><linearGradient id="area" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="#e59aef" stop-opacity=".40"/><stop offset="100%" stop-color="#e59aef" stop-opacity=".02"/></linearGradient></defs><g font-family="sans-serif" font-size="18" fill="#aaaaaa">"##);
    chart_palette(&mut svg, style,
        (left, right, top, bottom), low, high, Some(1.0), false);
    let ink = chart_ink(style);
    let suffix = if unit == 1 { "mmHg" } else { "hPa" };
    let _ = write!(svg, r#"<text x="12" y="20">{suffix}</text>"#);
    let ticks = ((high-low)/step).round() as usize;
    if style == 2 {
        for i in 0..ticks*5 {
            let yy = bottom - (bottom-top)*i as f64/(ticks*5) as f64;
            let _ = write!(svg, r##"<path d="M{left} {yy} H{right}" stroke="#262626" stroke-width="1"/>"##);
        }
        for i in 0..=48 {
            let xx = left+(right-left)*i as f64/48.0;
            let _ = write!(svg, r##"<path d="M{xx} {top} V{bottom}" stroke="#262626" stroke-width="1"/>"##);
        }
    }
    for i in 0..=ticks {
        let p = low + i as f64*step;
        let yy = bottom-(bottom-top)*i as f64/ticks as f64;
        let _ = write!(svg, r##"<path d="M{left} {yy} H{right}" stroke="#454545" stroke-width="1"/><text x="70" y="{}" text-anchor="end">{:.1}</text>"##, yy+5.0, unit_value(p,unit));
    }
    let time_format = if span <= 72 { "%d %b %H:%M" } else { "%d %b" };
    for i in 0..=6 {
        let hour = start+(now-start)*i/6;
        let xx = x(hour);
        let anchor = if i==0 { "start" } else if i==6 { "end" } else { "middle" };
        let _ = write!(svg, r##"<path d="M{xx} {top} V{bottom}" stroke="#343434" stroke-width="1"/><text x="{xx}" y="1063" text-anchor="{anchor}">{}</text>"##, label(hour,time_format));
    }
    // Never bridge missing hourly samples.
    for run in points.chunk_by(|a,b| b.0 == a.0 + 1) {
        let mut path = String::new();
        for (i, &(h,p)) in run.iter().enumerate() {
            let _ = write!(path, "{} {:.2} {:.2} ", if i==0 { 'M' } else { 'L' }, x(h), y(p));
        }
        if run.len() > 1 {
            chart_area(&mut svg, style, &path,
                x(run[0].0), x(run.last().unwrap().0), bottom);
        }
        if style == 3 {
            for pair in run.windows(2) {
                let a = pair[0]; let b = pair[1];
                let color = match b.1.cmp(&a.1) {
                    std::cmp::Ordering::Greater => "#55c990",
                    std::cmp::Ordering::Less => "#e37575",
                    std::cmp::Ordering::Equal => ACCENT,
                };
                let _ = write!(svg, r#"<path d="M{} {} L{} {}" fill="none" stroke="{color}" stroke-width="2.5" stroke-linecap="round"/>"#, x(a.0), y(a.1), x(b.0), y(b.1));
            }
        } else {
            let _ = write!(svg, r#"<path d="{path}" fill="none" stroke="{ink}" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"/>"#);
        }
        if style == 2 || run.len() == 1 {
            for &(h,p) in run {
                let _ = write!(svg, r#"<circle cx="{}" cy="{}" r="3" fill="{ink}"/>"#, x(h), y(p));
            }
        }
    }
    svg.push_str("</g></svg>");
    let summary = crate::SensorChartStats {
        samples: points.len().to_string().into(),
        minimum: format!("{:.1} {suffix}", unit_value(min,unit)).into(),
        maximum: format!("{:.1} {suffix}", unit_value(max,unit)).into(),
    };
    Some((svg, summary))
}

#[derive(Default)]
struct State {
    uid: String,
    points: Vec<Point>,
    pending: Option<mpsc::Receiver<Result<Vec<Point>, String>>>,
    attempted: Option<Instant>,
    loaded_hour: Option<i64>,
    render_key: Option<(i32,i32,i32,i64)>,
    force: bool,
}

fn tick(w: &SettingsWindow, s: &mut State) {
    if w.get_active_page() != 11 { return; }
    let rows = w.get_firmware_rows();
    let mut uid = w.get_barograph_uid().to_string();
    if uid.is_empty() {
        if let Some(row) = rows.iter().find(|r| r.connected && r.bme_status.as_str() == "Ready")
            .or_else(|| rows.iter().find(|r| r.connected)) {
            uid = row.uid.to_string();
            w.set_barograph_uid(uid.clone().into());
        }
    }
    if let Some(row) = rows.iter().find(|r|
        r.connected && r.uid.as_str() == uid.as_str()
        && r.bme_status.as_str() == "Ready"
    ) {
        w.set_local_bme_model("BME280".into());
        w.set_local_bme_temperature(row.bme_temperature);
        w.set_local_bme_humidity(row.bme_humidity);
        w.set_local_bme_pressure(row.bme_pressure);
    } else {
        w.set_local_bme_model("—".into());
        w.set_local_bme_temperature("—".into());
        w.set_local_bme_humidity("—".into());
        w.set_local_bme_pressure("—".into());
    }

    if w.get_local_bme_sensor() != 0 {
        s.render_key = None;
        return;
    }

    if uid != s.uid {
        *s = State { uid: uid.clone(), ..State::default() };
        w.set_barograph_has_data(false);
        w.set_barograph_summary(Default::default());
    }
    if uid.is_empty() || !rows.iter().any(|r| r.connected && r.uid.as_str() == uid.as_str()) {
        *s = State { uid, ..State::default() };
        w.set_barograph_has_data(false);
        w.set_barograph_summary(Default::default());
        w.set_barograph_status("Controller not connected".into());
        return;
    }
    let now = current_hour();
    let refresh_hour = (Local::now().naive_local() - chrono::Duration::minutes(2))
        .signed_duration_since(epoch()).num_hours();
    let completed = s.pending.as_ref().and_then(|rx| match rx.try_recv() {
        Ok(result) => Some(result),
        Err(mpsc::TryRecvError::Disconnected) => Some(Err("History read interrupted".into())),
        Err(mpsc::TryRecvError::Empty) => None,
    });
    if let Some(result) = completed {
        s.pending = None;
        match result {
            Ok(points) => {
                s.points = points;
                s.loaded_hour = Some(refresh_hour);
                s.render_key = None;
                w.set_barograph_status(if s.points.is_empty() { "No recorded pressure" } else { "EEPROM history" }.into());
            }
            Err(error) => { w.set_barograph_status(error.into()); }
        }
    }
    let due = s.force || (s.loaded_hour != Some(refresh_hour)
        && s.attempted.is_none_or(|t| t.elapsed() >= Duration::from_secs(30)));
    if s.pending.is_none() && due {
        s.force = false;
        s.attempted = Some(Instant::now());
        w.set_barograph_status("Reading EEPROM...".into());
        let (tx, rx) = mpsc::channel();
        s.pending = Some(rx);
        std::thread::spawn(move || {
            let result = crate::serial::alarm_link::pressure_image(&uid).map(|raw| decode(&raw));
            let _ = tx.send(result);
        });
    }
    let key = (w.get_barograph_style(),w.get_barograph_period(),w.get_barograph_unit(),now);
    if s.render_key != Some(key) {
        s.render_key = Some(key);
        match chart(&s.points,key.0,key.1,key.2,key.3) {
            Some((svg,summary)) => match slint::Image::load_from_svg_data(svg.as_bytes()) {
                Ok(image) => {
                    w.set_barograph_image(image);
                    w.set_barograph_has_data(true);
                    w.set_barograph_summary(summary);
                }
                Err(_) => {
                    w.set_barograph_has_data(false);
                    w.set_barograph_status("Chart rendering failed".into());
                }
            },
            None => {
                w.set_barograph_has_data(false);
                w.set_barograph_summary(Default::default());
            }
        }
    }
}

fn display_sensor_value(
    value: &str,
    temperature_unit: i32,
    pressure_unit: i32,
) -> String {
    let mut parts = value.split_whitespace();

    let Some(number) = parts.next()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite())
    else {
        return value.to_owned();
    };

    let Some(unit) = parts.next() else {
        return value.to_owned();
    };

    if parts.next().is_some() {
        return value.to_owned();
    }

    match unit {
        "°C" if temperature_unit == 1 =>
            format!("{:.1} °F", number * 1.8 + 32.0),
        "°F" if temperature_unit == 0 =>
            format!("{:.1} °C", (number - 32.0) / 1.8),
        "°C" => format!("{number:.1} °C"),
        "°F" => format!("{number:.1} °F"),
        "hPa" | "mbar" | "mmHg" | "Pa" | "kPa" => {
            let hpa = match unit {
                "mmHg" => number / 0.750061683,
                "Pa" => number / 100.0,
                "kPa" => number * 10.0,
                _ => number,
            };

            if pressure_unit == 1 {
                format!("{:.2} mmHg", hpa * 0.750061683)
            } else {
                format!("{:.2} hPa", hpa)
            }
        }
        _ => value.to_owned(),
    }
}

pub(crate) fn setup(window: &SettingsWindow) {
    window.on_sensor_display_value(|value, temperature, pressure| {
        display_sensor_value(value.as_str(), temperature, pressure).into()
    });

    let units_path = crate::general::config_dir().join("sensor-units");

    if let Ok(data) = std::fs::read_to_string(&units_path) {
        let units: Vec<i32> = data.split_whitespace()
            .filter_map(|v| v.parse::<i32>().ok())
            .collect();

        if units.len() == 2 {
            window.set_ha_history_unit(units[0].clamp(0, 1));
            window.set_barograph_unit(units[1].clamp(0, 1));
        }
    }

    let saved_units = std::cell::Cell::new((
        window.get_ha_history_unit(),
        window.get_barograph_unit(),
    ));

    let state = Rc::new(RefCell::new(State::default()));
    let style_path = crate::general::config_dir().join("barograph-style");
    if let Some(style) = std::fs::read_to_string(&style_path).ok()
        .and_then(|v| v.trim().parse::<i32>().ok()).filter(|v| (0..=6).contains(v)) {
        window.set_barograph_style(style);
    }
    let default_style = window.get_barograph_style();
    let styles_path = crate::general::config_dir().join("sensor-chart-styles");
    let mut styles = std::collections::BTreeMap::<String, i32>::new();

    if let Ok(data) = std::fs::read_to_string(&styles_path) {
        for line in data.lines() {
            if let Some((key, value)) = line.rsplit_once('\t') {
                if let Ok(style) = value.parse::<i32>() {
                    if (0..=6).contains(&style) {
                        styles.insert(key.to_owned(), style);
                    }
                }
            }
        }
    }

    let mut active_sensor = String::new();
    let mut saved_style = default_style;
    let weak = window.as_weak();
    let timer = Timer::default();
    let state_tick = state.clone();
    let mut local_history = crate::local_bme_history::Recorder::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(350), move || {
        if let Some(w) = weak.upgrade() {
            let entity = w.get_ha_history_entity();
            let sensor = if entity.is_empty() {
                format!("bme280:{}", w.get_local_bme_sensor())
            } else {
                format!("ha:{:?}:{}", w.get_ha_history_server(), entity)
            };

            let style = w.get_barograph_style();

            if !active_sensor.is_empty() && style != saved_style {
                styles.insert(active_sensor.clone(), style);

                let data = styles.iter()
                    .map(|(key, value)| format!("{key}\t{value}\n"))
                    .collect::<String>();

                match crate::general::atomic_write(
                    &styles_path, data.as_bytes(), 0o600
                ) {
                    Ok(()) => saved_style = style,
                    Err(error) => eprintln!("Sensor chart styles: {error}"),
                }
            }

            if sensor != active_sensor {
                active_sensor = sensor;
                saved_style = styles.get(&active_sensor)
                    .copied().unwrap_or(default_style);
                w.set_barograph_style(saved_style);
            }

            let units = (
                w.get_ha_history_unit(),
                w.get_barograph_unit(),
            );

            if units != saved_units.get() {
                let data = format!("{} {}\\n", units.0, units.1);

                match crate::general::atomic_write(
                    &units_path, data.as_bytes(), 0o600
                ) {
                    Ok(()) => saved_units.set(units),
                    Err(error) => eprintln!("Sensor units: {error}"),
                }
            }

            local_history.record(&w);
            tick(&w, &mut state_tick.borrow_mut());
            local_history.render(&w);
        }
    });
    // The callback owns the timer for the window lifetime; the timer holds only a weak window.
    window.on_barograph_refresh(move || {
        let _keep_alive = &timer;
        state.borrow_mut().force = true;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decode_valid_page_and_reject_bad_crc() {
        let mut raw = vec![0u8;1024];
        let block = 8420u16;
        let offset = usize::from(block)%32*32;
        let [lo,hi] = block.to_le_bytes();
        let crc = (crc32(&[b'B',b'P',b'0',b'2',lo,hi]) as u16).to_le_bytes();
        raw[offset..offset+4].copy_from_slice(&[lo,hi,crc[0],crc[1]]);
        raw[offset+4] = 166;
        raw[offset+6] = 167;
        raw[offset+7] = 255;
        let hour = i64::from(block)*28;
        assert_eq!(decode(&raw),vec![(hour,1015),(hour+2,1016)]);
        let (svg,_) = chart(&decode(&raw),1,0,0,hour+2).unwrap();
        assert_eq!(svg.matches("<circle ").count(),2);
        raw[offset+2] ^= 1;
        assert!(decode(&raw).is_empty());
    }
}
