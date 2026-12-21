use crate::{SettingsWindow, general};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, ModelRc, SharedString};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Clone, Serialize, Deserialize)]
struct Profile {
    camera: String,
    name: String,
    url: String,
    fps: u32,
}

fn list(v: Vec<String>) -> ModelRc<SharedString> {
    ModelRc::from(
        v.into_iter()
            .map(SharedString::from)
            .collect::<Vec<_>>()
            .as_slice(),
    )
}
fn select(w: &SettingsWindow, rows: &[Profile], c: &str, p: &str) {
    let mut names = Vec::new();
    for r in rows {
        if !names.contains(&r.camera) {
            names.push(r.camera.clone());
        }
    }
    let i = names.iter().position(|x| x == c).unwrap_or(0);
    let camera = names.get(i).cloned().unwrap_or_default();
    let profiles: Vec<_> = rows.iter().filter(|r| r.camera == camera).collect();
    let j = profiles.iter().position(|r| r.name == p).unwrap_or(0);
    w.set_cam_names(list(names));
    w.set_cam_index(if rows.is_empty() { -1 } else { i as i32 });
    w.set_cam_profiles(list(profiles.iter().map(|r| r.name.clone()).collect()));
    w.set_cam_sub(if profiles.is_empty() { -1 } else { j as i32 });
    w.set_cam_name(camera.into());
    w.set_cam_label(
        profiles
            .get(j)
            .map(|r| r.name.clone())
            .unwrap_or_default()
            .into(),
    );
    w.set_cam_url(
        profiles
            .get(j)
            .map(|r| r.url.clone())
            .unwrap_or_default()
            .into(),
    );
    w.set_cam_rate(profiles.get(j).map_or(5, |r| r.fps).to_string().into());
}

use crate::{CameraBox, CameraScreen};
type Detection = (f32, f32, f32, f32, String, f32);
type Frame = (Vec<u8>, u32, u32, String, Option<Vec<Detection>>);

#[derive(Default)]
struct CameraRate {
    start: Option<std::time::Instant>,
    frames: u32,
    best: f64,
}
impl CameraRate {
    fn reset(&mut self, w: &SettingsWindow) {
        *self = Self::default();
        w.set_cam_available(false);
        w.set_cam_fps(Default::default());
        w.set_cam_level(0);
    }
    fn tick(&mut self, w: &SettingsWindow, frame: bool) {
        let now = std::time::Instant::now();
        let Some(start) = self.start else {
            if frame {
                self.start = Some(now);
                w.set_cam_fps("… FPS".into());
            }
            return;
        };
        if frame {
            self.frames += 1;
        }
        let elapsed = now.duration_since(start).as_secs_f64();
        if elapsed < 2.0 {
            return;
        }
        let rate = self.frames as f64 / elapsed;
        self.best = self.best.max(rate);
        let level = if rate == 0.0 || rate < self.best * 0.70 {
            1
        } else if rate < self.best * 0.90 {
            2
        } else {
            3
        };
        w.set_cam_level(level);
        w.set_cam_fps(format!("{rate:.1} FPS").into());
        self.frames = 0;
        self.start = Some(now);
    }
}

fn overlays(items: Vec<Detection>) -> ModelRc<CameraBox> {
    let mut boxes = Vec::new();
    for (x, y, b, d, label, score) in items.into_iter().take(128) {
        // X-Detection uses a 640 x 360 reference plane.
        if !(0.0 <= x
            && x < b
            && b <= 640.0
            && 0.0 <= y
            && y < d
            && d <= 360.0
            && (0.0..=100.0).contains(&score))
        {
            continue;
        }
        let name: String = label.chars().filter(|c| !c.is_control()).take(48).collect();
        boxes.push(CameraBox {
            left: x / 640.,
            top: y / 360.,
            span: (b - x) / 640.,
            extent: (d - y) / 360.,
            caption: format!("{name} {score:.0}%").into(),
        });
    }
    ModelRc::from(boxes.as_slice())
}

type Slot = Arc<Mutex<Option<Result<Frame, String>>>>;
async fn display(
    items: Option<Vec<Detection>>,
    bytes: Vec<u8>,
    kind: &'static str,
    slot: &Slot,
) -> Result<(), ()> {
    let frame = tokio::task::spawn_blocking(move || {
        let mut d =
            image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Jpeg);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(128 * 1024 * 1024);
        d.limits(limits);
        let rgb = d.decode().ok()?.into_rgb8();
        let (x, y) = rgb.dimensions();
        Some((rgb.into_raw(), x, y, format!("{kind}   {x} × {y}"), items))
    })
    .await
    .map_err(|_| ())?
    .ok_or(())?;
    *slot.lock().unwrap() = Some(Ok(frame));
    Ok(())
}
async fn receive(client: &reqwest::Client, r: &Profile, slot: &Slot) -> Result<(), ()> {
    const MAX: usize = 16 * 1024 * 1024;
    loop {
        let start = tokio::time::Instant::now();
        let mut res = client
            .get(&r.url)
            .send()
            .await
            .map_err(|_| ())?
            .error_for_status()
            .map_err(|_| ())?;
        let mime = res
            .headers()
            .get("content-type")
            .and_then(|x| x.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let live = mime.starts_with("multipart/x-mixed-replace");
        if !live && !mime.starts_with("image/jpeg") {
            return Err(());
        }
        let items = res
            .headers()
            .get("x-detection")
            .and_then(|h| serde_json::from_slice::<serde_json::Value>(h.as_bytes()).ok())
            .and_then(|mut v| serde_json::from_value::<Vec<Detection>>(v["objects"].take()).ok());
        let mut buf = Vec::new();
        let mut scan: usize = 0;
        while let Some(chunk) = res.chunk().await.map_err(|_| ())? {
            if buf.len() + chunk.len() > MAX {
                return Err(());
            }
            buf.extend_from_slice(&chunk);
            if !live {
                continue;
            }
            while let Some(n) = buf[scan..].windows(2).position(|x| x == [255, 217]) {
                let end = scan + n + 2;
                let begin = buf[..end]
                    .windows(2)
                    .position(|x| x == [255, 216])
                    .ok_or(())?;
                let data = buf[begin..end].to_vec();
                buf.drain(..end);
                scan = 0;
                display(None, data, "MJPEG", slot).await?;
            }
            scan = buf.len().saturating_sub(1);
        }
        if live {
            return Err(());
        }
        display(items, buf, "JPEG", slot).await?;
        tokio::time::sleep_until(start + Duration::from_secs_f64(1. / r.fps.clamp(1, 30) as f64))
            .await;
    }
}

pub fn attach(w: &SettingsWindow, rt: tokio::runtime::Handle) -> std::rc::Rc<slint::Timer> {
    let path = general::config_dir().join("cameras.json");
    let loaded = match std::fs::read(&path) {
        Ok(data) => serde_json::from_slice::<Vec<Profile>>(&data).ok(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(vec![]),
        _ => None,
    };
    let readonly = loaded.is_none();
    let mut rows = loaded.unwrap_or_default();
    let last_path = path.with_file_name("camera-selection.json");
    let (camera, profile) = std::fs::read(&last_path)
        .ok()
        .and_then(|data| serde_json::from_slice::<(String, String)>(&data).ok())
        .unwrap_or_default();
    select(w, &rows, &camera, &profile);
    let mut was_open = false;
    if readonly {
        w.set_cam_status("Cannot read cameras.json".into())
    }
    let weak = w.as_weak();
    let screen = CameraScreen::new().ok();
    let last_motion = std::rc::Rc::new(std::cell::Cell::new(std::time::Instant::now()));
    if let Some(view) = screen.as_ref() {
        let target = view.as_weak();
        let motion = last_motion.clone();
        view.on_activity(move || {
            motion.set(std::time::Instant::now());
            if let Some(v) = target.upgrade() {
                v.set_controls(true);
            }
        });
        let source = w.as_weak();
        view.on_set_overlay(move |enabled| {
            if let Some(src) = source.upgrade() {
                src.set_cam_detection(enabled);
            }
        });
        let previous = std::rc::Rc::new(std::cell::Cell::new(false));
        let history = previous.clone();
        let target = view.as_weak();
        view.on_change_mode(move |full| {
            if let Some(v) = target.upgrade() {
                history.set(full && !v.get_full_mode());
                v.set_full_mode(full);
                v.invoke_activity();
                v.window().set_fullscreen(full);
                if !full {
                    v.window().set_maximized(true);
                }
            }
        });
        let target = view.as_weak();
        let history = previous.clone();
        view.on_back(move || {
            if let Some(v) = target.upgrade() {
                if v.get_full_mode() && history.get() {
                    v.invoke_change_mode(false);
                } else {
                    let _ = v.hide();
                }
            }
        });
        let target = view.as_weak();
        let source = w.as_weak();
        w.on_cam_open(move |full| {
            if let (Some(v), Some(src)) = (target.upgrade(), source.upgrade()) {
                v.set_frame(src.get_cam_image());
                v.set_boxes(src.get_cam_boxes());
                v.set_overlay_available(src.get_cam_available());
                v.set_detection(src.get_cam_detection());
                previous.set(false);
                v.set_full_mode(full);
                v.invoke_activity();
                if v.show().is_err() {
                    src.set_cam_status("Cannot open camera window".into());
                    return;
                }
                let weak = v.as_weak();
                slint::Timer::single_shot(Duration::from_millis(80), move || {
                    if let Some(v) = weak
                        .upgrade()
                        .filter(|v| v.window().is_visible() && v.get_full_mode() == full)
                    {
                        v.window().set_fullscreen(full);
                        if !full {
                            v.window().set_maximized(true);
                        }
                    }
                });
            }
        });
    } else {
        let source = w.as_weak();
        w.on_cam_open(move |_| {
            if let Some(src) = source.upgrade() {
                src.set_cam_status("Camera window unavailable".into());
            }
        });
    }
    let mut rate = CameraRate::default();
    let mut job: Option<tokio::task::JoinHandle<()>> = None;
    let mut slot = Slot::default();
    let timer = std::rc::Rc::new(slint::Timer::default());
    let wake = std::rc::Rc::downgrade(&timer);
    w.on_cam_wake(move || {
        if let Some(t) = wake.upgrade() {
            t.restart();
        }
    });
    let idle = std::rc::Rc::downgrade(&timer);
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(33),
        move || {
            let Some(w) = weak.upgrade() else { return };
            if let Some(v) = screen.as_ref().filter(|v| v.window().is_visible()) {
                if v.get_controls() && last_motion.get().elapsed() >= Duration::from_secs(3) {
                    v.set_controls(false);
                }
                if v.get_detection() != w.get_cam_detection() {
                    v.set_detection(w.get_cam_detection());
                }
            }
            let mut op = w.get_cam_action();
            let away = w.get_active_page() != 12;
            let hidden = away || !w.window().is_visible();
            if !hidden && !was_open && op == 0 && !w.get_cam_edit() && !rows.is_empty() {
                op = 5;
            }
            was_open = !hidden;
            if away {
                if let Some(t) = idle.upgrade() {
                    t.stop();
                }
            }
            if op == 0 && job.is_none() {
                return;
            }
            if op != 0 || hidden {
                w.set_cam_action(0);
                if let Some(j) = job.take() {
                    j.abort()
                }
                slot = Slot::default();
                if let Some(v) = screen.as_ref() {
                    let _ = v.hide();
                    v.set_frame(Default::default());
                    v.set_boxes(Default::default());
                }
                rate.reset(&w);
                w.set_cam_boxes(Default::default());
                w.set_cam_running(false);
                w.set_cam_image(Default::default());
                w.set_cam_status("Disconnected".into());
                let c = w.get_cam_name().to_string();
                let p = w.get_cam_label().to_string();
                let pos = rows.iter().position(|r| r.camera == c && r.name == p);
                if op == 1 || op == 2 {
                    let mut names = Vec::new();
                    for r in &rows {
                        if !names.contains(&r.camera) {
                            names.push(r.camera.clone())
                        }
                    }
                    let name = names
                        .get(w.get_cam_index() as usize)
                        .cloned()
                        .unwrap_or_default();
                    let label = if op == 2 {
                        rows.iter()
                            .filter(|r| r.camera == name)
                            .nth(w.get_cam_sub() as usize)
                            .map(|r| r.name.as_str())
                            .unwrap_or("")
                    } else {
                        ""
                    };
                    select(&w, &rows, &name, label);
                }
                if op == 3 || op == 4 {
                    if readonly {
                        w.set_cam_status("Cannot read cameras.json".into());
                        return;
                    }
                    let mut next = rows.clone();
                    let mut name = c.clone();
                    let mut label = p.clone();
                    if op == 4 {
                        if let Some(i) = pos {
                            next.remove(i);
                        } else {
                            return;
                        }
                    } else {
                        name = w.get_cam_edit_name().trim().to_owned();
                        label = w.get_cam_edit_label().trim().to_owned();
                        let url = w.get_cam_edit_url().trim().to_owned();
                        let fps = w.get_cam_edit_rate().parse::<u32>().unwrap_or(0);
                        if name.is_empty()
                            || label.is_empty()
                            || !(1..=30).contains(&fps)
                            || !reqwest::Url::parse(&url).is_ok_and(|u| {
                                matches!(u.scheme(), "http" | "https")
                                    && u.has_host()
                                    && u.username().is_empty()
                                    && u.password().is_none()
                            })
                        {
                            w.set_cam_status(
                                "Enter camera, profile, HTTP(S) URL and 1–30 FPS".into(),
                            );
                            return;
                        }
                        let old = if w.get_cam_new() { None } else { pos };
                        if next
                            .iter()
                            .enumerate()
                            .any(|(i, r)| Some(i) != old && r.camera == name && r.name == label)
                        {
                            w.set_cam_status("Profile already exists".into());
                            return;
                        }
                        let item = Profile {
                            camera: name.clone(),
                            name: label.clone(),
                            url,
                            fps,
                        };
                        if let Some(i) = old {
                            next[i] = item
                        } else {
                            next.push(item)
                        }
                    }
                    let tmp = path.with_extension("json.tmp");
                    if std::fs::create_dir_all(path.parent().unwrap())
                        .and_then(|_| {
                            std::fs::write(&tmp, serde_json::to_vec_pretty(&next).unwrap())
                        })
                        .and_then(|_| std::fs::rename(tmp, &path))
                        .is_err()
                    {
                        w.set_cam_status("Cannot save cameras.json".into());
                        return;
                    }
                    rows = next;
                    select(&w, &rows, &name, &label);
                    w.set_cam_edit(false);
                    w.set_cam_status(if op == 3 { "Saved" } else { "Removed" }.into());
                }
                if matches!(op, 1 | 2 | 3 | 4) {
                    let selection = (w.get_cam_name().to_string(), w.get_cam_label().to_string());
                    let tmp = last_path.with_extension("json.tmp");
                    if let Ok(bytes) = serde_json::to_vec(&selection) {
                        if let Err(err) = std::fs::write(&tmp, bytes)
                            .and_then(|_| std::fs::rename(&tmp, &last_path))
                        {
                            eprintln!("Cannot save camera selection: {err}");
                        }
                    }
                }
                if hidden || !matches!(op, 1 | 2 | 5) {
                    return;
                }
                let Some(r) = rows
                    .iter()
                    .find(|r| {
                        r.camera == w.get_cam_name().as_str()
                            && r.name == w.get_cam_label().as_str()
                    })
                    .cloned()
                else {
                    return;
                };
                w.set_cam_running(true);
                w.set_cam_status("Connecting…".into());
                let out = slot.clone();
                job = Some(rt.spawn(async move {
                    loop {
                        if let Ok(client) = reqwest::Client::builder()
                            .connect_timeout(Duration::from_secs(5))
                            .read_timeout(Duration::from_secs(6))
                            .build()
                        {
                            let _ = receive(&client, &r, &out).await;
                        }
                        *out.lock().unwrap() = Some(Err("Stream unavailable · retrying…".into()));
                        tokio::time::sleep(Duration::from_secs(3)).await;
                    }
                }));
            }
            let update = slot.lock().unwrap().take();
            match update {
                Some(Ok((rgb, x, y, status, items))) => {
                    let pixels =
                        slint::SharedPixelBuffer::<slint::Rgb8Pixel>::clone_from_slice(&rgb, x, y);
                    w.set_cam_image(slint::Image::from_rgb8(pixels));
                    w.set_cam_available(items.is_some());
                    w.set_cam_boxes(overlays(items.unwrap_or_default()));
                    w.set_cam_status(status.into());
                    rate.tick(&w, true);
                    if let Some(v) = screen.as_ref().filter(|v| v.window().is_visible()) {
                        v.set_overlay_available(w.get_cam_available());
                        v.set_frame(w.get_cam_image());
                        v.set_boxes(w.get_cam_boxes());
                    }
                }
                Some(Err(e)) => {
                    rate.reset(&w);
                    if let Some(v) = screen.as_ref() {
                        v.set_overlay_available(false);
                    }
                    w.set_cam_boxes(Default::default());
                    if let Some(v) = screen.as_ref() {
                        v.set_frame(Default::default());
                        v.set_boxes(Default::default());
                    }

                    w.set_cam_image(Default::default());
                    w.set_cam_status(e.into())
                }
                None => {
                    rate.tick(&w, false);
                }
            }
        },
    );
    timer
}
