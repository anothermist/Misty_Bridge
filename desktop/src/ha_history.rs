use crate::{home_assistant::Manager, SettingsWindow};
use chrono::{DateTime, Local, Utc};
use serde_json::Value;
use slint::{ComponentHandle, Model, Timer, TimerMode};
use std::{cell::RefCell, fmt::Write, rc::Rc, sync::Arc, time::{Duration, Instant}};
use tokio::{runtime::Handle, sync::oneshot, task::JoinHandle};

const ACCENT: &str = "#e59aef";
#[derive(Debug)]
pub(crate) struct History {
    start: i64,
    end: i64,
    points: Vec<(i64, Option<f64>)>,
    unit: String,
    binary: bool,
    humidity: bool,
}

pub(crate) fn decode(data: &Value, entity: &str, fallback_unit: &str, start: i64, end: i64) -> Result<History,String> {
    let groups = data.as_array().ok_or("Invalid history response")?;
    let mut unit = fallback_unit.to_owned();
    let binary = entity.starts_with("binary_sensor.");
    let mut humidity = entity.to_ascii_lowercase().contains("humidity");
    let mut points = Vec::new();
    for group in groups {
        let rows = group.as_array().ok_or("Invalid history records")?;
        for row in rows {
            if row.get("entity_id").and_then(Value::as_str).is_some_and(|id| id != entity) { continue; }
            let Some(stamp) = row.get("last_changed").or_else(|| row.get("last_updated")).and_then(Value::as_str) else { continue; };
            let Ok(time) = DateTime::parse_from_rfc3339(stamp) else { continue; };
            let t = time.timestamp();
            if t > end { continue; }
            if let Some(u) = row.get("attributes").and_then(|a| a.get("unit_of_measurement")).and_then(Value::as_str) {
                if !u.is_empty() { unit = u.to_owned(); }
            }
            if row.get("attributes")
                .and_then(|a| a.get("device_class"))
                .and_then(Value::as_str) == Some("humidity")
            {
                humidity = true;
            }

            let value = row.get("state").and_then(Value::as_str).and_then(|s| {
                if binary { match s { "on" => Some(1.0), "off" => Some(0.0), _ => None } }
                else { s.parse::<f64>().ok().filter(|v| v.is_finite() && v.abs() < 1e15) }
            });
            points.push((t, value));
        }
    }
    points.sort_by_key(|p| p.0);
    // Preserve only the last state before the visible range, if HA returned one.
    let before = points.iter().rposition(|p| p.0 < start).map(|i| points[i]);
    points.retain(|p| p.0 >= start);
    if let Some((_, value)) = before {
        if points.first().is_none_or(|p| p.0 > start) { points.insert(0, (start, value)); }
    }
    if binary { unit.clear(); }
    Ok(History { start, end, points, unit, binary, humidity })
}

fn unit_kind(unit: &str) -> i32 {
    match unit {
        "°C" | "°F" => 1,
        "hPa" | "mbar" | "mmHg" | "Pa" | "kPa" => 2,
        _ => 0,
    }
}

fn chart_in_unit(h: &History, style: i32, unit: i32)
    -> Option<(String, crate::SensorChartStats)>
{
    let (target, scale, offset) = match h.unit.as_str() {
        "°C" if unit == 1 => ("°F", 1.8, 32.0),
        "°F" if unit == 0 => ("°C", 1.0 / 1.8, -32.0 / 1.8),
        "°C" | "°F" => return chart(h, style),
        "hPa" | "mbar" | "mmHg" | "Pa" | "kPa" => {
            let to_hpa = match h.unit.as_str() {
                "mmHg" => 1.0 / 0.750061683,
                "Pa" => 0.01,
                "kPa" => 10.0,
                _ => 1.0,
            };

            if unit == 1 {
                ("mmHg", to_hpa * 0.750061683, 0.0)
            } else {
                ("hPa", to_hpa, 0.0)
            }
        }
        _ => return chart(h, style),
    };

    let converted = History {
        start: h.start,
        end: h.end,
        points: h.points.iter()
            .map(|&(t, v)| (t, v.map(|v| v * scale + offset)))
            .collect(),
        unit: target.to_owned(),
        binary: h.binary,
        humidity: h.humidity,
    };

    chart(&converted, style)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

fn chart(h: &History, style: i32) -> Option<(String, crate::SensorChartStats)> {
    let values: Vec<f64> = h.points.iter().filter_map(|p| p.1).collect();
    if values.is_empty() { return None; }
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let delta = if max > min { max - min } else { (max.abs() * 0.02).max(0.1) };
    let desired = delta / 5.0;
    let power = 10f64.powf(desired.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0].into_iter().map(|n| n * power)
        .find(|n| *n >= desired).unwrap_or(10.0 * power);
    let step = if unit_kind(&h.unit) == 1 {
        step.max(0.1)
    } else {
        step
    };
    let (low, high, ticks) = if h.binary { (-0.12, 1.12, 1usize) } else {
        let low = ((min - step * 0.2) / step).floor() * step;
        let high = (((max + step * 0.2) / step).ceil() * step).max(low + 2.0 * step);
        (low, high, ((high-low)/step).round().clamp(2.0, 16.0) as usize)
    };
    let digits = (-step.log10().floor()).clamp(0.0, 8.0) as usize;
    let (left,right,top,bottom) = (100.0,1575.0,35.0,1033.0);
    let x = |t:i64| left+(t-h.start) as f64/(h.end-h.start).max(1) as f64*(right-left);
    let y = |v:f64| bottom-(v-low)/(high-low)*(bottom-top);
    let mut svg = String::from(r##"<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="1088" viewBox="0 0 1600 1088"><defs><linearGradient id="area" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="#e59aef" stop-opacity=".40"/><stop offset="100%" stop-color="#e59aef" stop-opacity=".02"/></linearGradient></defs><g font-family="sans-serif" font-size="18" fill="#aaaaaa">"##);
    let pressure_scale = match h.unit.as_str() {
        "hPa" | "mbar" => Some(1.0),
        "mmHg" => Some(0.750061683),
        "Pa" => Some(100.0),
        "kPa" => Some(0.1),
        _ => None,
    };
    crate::barograph::chart_palette(
        &mut svg, style, (left,right,top,bottom),
        low, high, pressure_scale, h.humidity);
    let ink = crate::barograph::chart_ink(style);
    let _ = write!(svg, r#"<text x="12" y="20">{}</text>"#, escape(&h.unit));
    if style == 2 {
        for i in 0..=48 {
            let xx = left+(right-left)*i as f64/48.0;
            let _ = write!(svg, r##"<path d="M{xx} {top} V{bottom}" stroke="#262626"/>"##);
        }
        for i in 0..=ticks*5 {
            let yy = top+(bottom-top)*i as f64/(ticks*5) as f64;
            let _ = write!(svg, r##"<path d="M{left} {yy} H{right}" stroke="#262626"/>"##);
        }
    }
    for i in 0..=ticks {
        let v = if h.binary { i as f64 } else { low+(high-low)*i as f64/ticks as f64 };
        let yy = y(v);
        let label = if h.binary { if i == 0 { "Off".into() } else { "On".into() } } else { format!("{v:.digits$}") };
        let _ = write!(svg, r##"<path d="M{left} {yy} H{right}" stroke="#454545"/><text x="90" y="{}" text-anchor="end">{label}</text>"##, yy+5.0);
    }
    for i in 0..=6 {
        let t = h.start+(h.end-h.start)*i/6;
        let xx = x(t);
        let format = if h.end-h.start <= 3*86400 { "%d %b %H:%M" } else { "%d %b" };
        let label = DateTime::<Utc>::from_timestamp(t,0)?.with_timezone(&Local).format(format).to_string();
        let anchor = if i==0 { "start" } else if i==6 { "end" } else { "middle" };
        let _ = write!(svg, r##"<path d="M{xx} {top} V{bottom}" stroke="#343434"/><text x="{xx}" y="1063" text-anchor="{anchor}">{}</text>"##, escape(&label));
    }
    // Unknown/unavailable events are explicit gaps, not zeros.
    for run in h.points.split(|p| p.1.is_none()).filter(|r| !r.is_empty()) {
        let mut reduced = Vec::new();

        let run = if !h.binary && run.len() > 2400 {
            for chunk in run.chunks(run.len().div_ceil(1000)) {
                let min = chunk.iter().enumerate()
                    .min_by(|a,b| a.1.1.unwrap().total_cmp(&b.1.1.unwrap()))
                    .unwrap().0;
                let max = chunk.iter().enumerate()
                    .max_by(|a,b| a.1.1.unwrap().total_cmp(&b.1.1.unwrap()))
                    .unwrap().0;
                let mut indices = [0,min,max,chunk.len()-1];
                indices.sort_unstable();

                for (i,&index) in indices.iter().enumerate() {
                    if i == 0 || index != indices[i-1] {
                        reduced.push(chunk[index]);
                    }
                }
            }
            reduced.as_slice()
        } else {
            run
        };

        let mut path = String::new();
        for (i,&(t,v)) in run.iter().enumerate() {
            let yy = y(v.unwrap());
            let xx = x(t);
            if i==0 { let _ = write!(path,"M{xx:.2} {yy:.2} "); }
            else if h.binary { let _ = write!(path,"H{xx:.2} V{yy:.2} "); }
            else { let _ = write!(path,"L{xx:.2} {yy:.2} "); }
        }
        let last = run.last().unwrap();
        let last_t = if h.binary {
            h.points.iter().find(|p| p.0 > last.0 && p.1.is_none()).map_or(h.end, |p| p.0)
        } else { last.0 };
        if h.binary { let _ = write!(path,"H{:.2} ",x(last_t)); }
        if run.len()>1 || h.binary {
            crate::barograph::chart_area(
                &mut svg, style, &path,
                x(run[0].0), x(last_t), bottom);
        }
        if style == 3 {
            for pair in run.windows(2) {
                let a=pair[0]; let b=pair[1]; let av=a.1.unwrap(); let bv=b.1.unwrap();
                let color = if bv>av { "#55c990" } else if bv<av { "#e37575" } else { ACCENT };
                if h.binary {
                    let _=write!(svg,r#"<path d="M{} {} H{}" fill="none" stroke="{ink}" stroke-width="2"/><path d="M{} {} V{}" fill="none" stroke="{color}" stroke-width="2"/>"#,x(a.0),y(av),x(b.0),x(b.0),y(av),y(bv));
                } else {
                    let _=write!(svg,r#"<path d="M{} {} L{} {}" fill="none" stroke="{color}" stroke-width="2.5" stroke-linecap="round"/>"#,x(a.0),y(av),x(b.0),y(bv));
                }
            }
            if h.binary { let _=write!(svg,r#"<path d="M{} {} H{}" stroke="{ink}" stroke-width="2"/>"#,x(last.0),y(last.1.unwrap()),x(last_t)); }
        } else { let _=write!(svg,r#"<path d="{path}" fill="none" stroke="{ink}" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"/>"#); }
        if style == 2 || run.len()==1 {
            for &(t,v) in run { let _=write!(svg,r#"<circle cx="{}" cy="{}" r="3" fill="{ink}"/>"#,x(t),y(v.unwrap())); }
        }
    }
    svg.push_str("</g></svg>");
    let digits = if unit_kind(&h.unit) == 1 { 1 } else { 3 };

    let format_value = |value: f64| -> slint::SharedString {
        if h.binary {
            return if value == 0.0 { "Off" } else { "On" }.into();
        }

        format!("{value:.digits$} {}", h.unit).trim().into()
    };

    let summary = crate::SensorChartStats {
        samples: values.len().to_string().into(),
        minimum: format_value(min),
        maximum: format_value(max),
    };
    Some((svg,summary))
}

type Key = (String,String,i32);
#[derive(Default)]
struct State {
    key: Option<Key>,
    history: Option<History>,
    pending: Option<(JoinHandle<()>, oneshot::Receiver<Result<History,String>>)>,
    attempted: Option<Instant>,
    style: Option<(i32,i32)>,
    force: bool,
}
impl State {
    fn cancel(&mut self) { if let Some((task,_))=self.pending.take() { task.abort(); } }
}
impl Drop for State { fn drop(&mut self) { self.cancel(); } }

fn tick(w:&SettingsWindow,s:&mut State, runtime:&Handle, manager:&Arc<Manager>) {
    let entity=w.get_ha_history_entity().to_string();
    let server=w.get_ha_history_server().to_string();
    if w.get_active_page()!=11 || entity.is_empty() {
        s.cancel(); s.key=None; s.history=None; s.attempted=None; s.style=None; s.force=false;
        return;
    }
    // If a favorite was removed elsewhere, return to the local barograph.
    if !w.get_sensors_panel_favorites().iter().any(|r| r.entity.as_str()==entity && r.server.as_str()==server) {
        w.set_ha_history_entity("".into());
        return;
    }
    if let Some(row) = w.get_sensors_panel_favorites().iter().find(|r|
        r.entity.as_str()==entity && r.server.as_str()==server) {
        w.set_ha_history_label(row.label);
    }
    let period=w.get_ha_history_period().clamp(0,16);
    let key=(server.clone(),entity.clone(),period);
    if s.key.as_ref()!=Some(&key) {
        s.cancel(); s.key=Some(key); s.history=None; s.attempted=None; s.style=None;
        w.set_ha_history_unit_kind(0);
        w.set_ha_history_has_data(false); w.set_ha_history_summary(Default::default());
        w.set_ha_history_status("Loading history...".into());
    }
    let result=s.pending.as_mut().and_then(|(_,rx)|match rx.try_recv(){
        Ok(result)=>Some(result),
        Err(oneshot::error::TryRecvError::Closed)=>Some(Err("History request interrupted".into())),
        Err(oneshot::error::TryRecvError::Empty)=>None,
    });
    if let Some(result)=result {
        s.pending=None;
        match result {
            Ok(history)=>{
                w.set_ha_history_unit_kind(unit_kind(&history.unit));
                s.history=Some(history); s.style=None; w.set_ha_history_status("Home Assistant history".into());}
            Err(error)=>{w.set_ha_history_status(error.into());}
        }
    }
    if s.pending.is_none() && (s.force || s.attempted.is_none_or(|t|t.elapsed()>=Duration::from_secs(
            if period >= 14 { 900 }
            else if period >= 12 { 300 }
            else { 60 }
        ))) {
        s.force=false; s.attempted=Some(Instant::now());
        w.set_ha_history_status("Loading history...".into());
        let seconds=[900,1800,3600,10800,21600,43200,
            86400,172800,259200,604800,1209600,1728000,
            2592000,5184000,7776000,15552000,31536000][period as usize];
        let end=Utc::now(); let start=end-chrono::Duration::seconds(seconds);
        let (tx,rx)=oneshot::channel(); let manager=manager.clone();
        let task=runtime.spawn(async move {let result=manager.sensor_history(&server,&entity,start,end).await; let _=tx.send(result);});
        s.pending=Some((task,rx));
    }
    let unit = if w.get_ha_history_unit_kind() == 2 {
        w.get_barograph_unit()
    } else {
        w.get_ha_history_unit()
    };
    let style=(w.get_barograph_style(),unit);
    if s.style!=Some(style) {
        s.style=Some(style);
        if let Some(history)=s.history.as_ref() {
            match chart_in_unit(history,style.0,style.1) {
                Some((svg,summary))=>match slint::Image::load_from_svg_data(svg.as_bytes()) {
                    Ok(image)=>{w.set_ha_history_image(image); w.set_ha_history_has_data(true); w.set_ha_history_summary(summary);}
                    Err(_)=>{w.set_ha_history_has_data(false); w.set_ha_history_status("Chart rendering failed".into());}
                },
                None=>{w.set_ha_history_has_data(false); w.set_ha_history_summary(Default::default()); w.set_ha_history_status("No numeric or binary history in selected period".into());}
            }
        }
    }
}

pub(crate) fn setup(w:&SettingsWindow, runtime:Handle, manager:Arc<Manager>) {
    let state=Rc::new(RefCell::new(State::default()));
    let weak=w.as_weak(); let timer=Timer::default(); let tick_state=state.clone();
    timer.start(TimerMode::Repeated,Duration::from_millis(300),move || {
        if let Some(w)=weak.upgrade() {tick(&w,&mut tick_state.borrow_mut(),&runtime,&manager);}
    });
    let weak=w.as_weak();
    w.on_ha_history_refresh(move || {
        let _keep_alive=&timer;
        let mut s=state.borrow_mut();
        s.cancel(); s.force=true;
        if let Some(w)=weak.upgrade() {
            let key=(w.get_ha_history_server().to_string(),w.get_ha_history_entity().to_string(),w.get_ha_history_period().clamp(0,16));
            if s.key.as_ref()!=Some(&key) {
                w.set_ha_history_has_data(false); w.set_ha_history_summary(Default::default()); w.set_ha_history_status("Loading history...".into());
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn numeric_history_and_unknown_gap() {
        let start=1704067200;
        let h=decode(&json!([[{"entity_id":"sensor.test","state":"23.25","last_changed":"2024-01-01T00:00:00Z","attributes":{"unit_of_measurement":"°C"}},{"state":"unavailable","last_changed":"2024-01-01T01:00:00Z"},{"state":"24.5","last_changed":"2024-01-01T02:00:00Z"}]]),"sensor.test","",start,start+86400).unwrap();
        assert_eq!(h.points,vec![(start,Some(23.25)),(start+3600,None),(start+7200,Some(24.5))]);
        for style in 0..7 {let (svg,_)=chart(&h,style).unwrap(); assert_eq!(svg.matches("<circle ").count(),2);}
    }
    #[test]
    fn binary_and_empty_history() {
        let start=1704067200;
        let h=decode(&json!([[{"state":"off","last_changed":"2024-01-01T00:00:00Z"},{"state":"on","last_changed":"2024-01-01T01:00:00Z"}]]),"binary_sensor.test","",start,start+86400).unwrap();
        assert!(h.binary); assert!(chart(&h,1).unwrap().0.contains(">On</text>"));
        let h=decode(&json!([]),"sensor.test","",start,start+86400).unwrap(); assert!(chart(&h,0).is_none());
    }
}


pub(crate) fn local_chart(
    points: Vec<(i64, Option<f64>)>,
    start: i64,
    end: i64,
    unit: &str,
    style: i32,
    temperature_unit: i32,
) -> Option<(String, crate::SensorChartStats)> {
    chart_in_unit(
        &History {
            start, end, points,
            unit: unit.to_owned(),
            binary: false,
            humidity: unit == "%",
        },
        style,
        temperature_unit,
    )
}
