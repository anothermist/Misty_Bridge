use core::cell::Cell;
use embassy_stm32::{
    gpio::Output,
    mode::Blocking,
    spi::{Spi, mode::Master},
};
use embassy_time::{Instant, Timer};
mod font {
    include!("display_font.rs");
}

#[derive(Clone, Copy)]
struct Rgb565(u16);

impl Rgb565 {
    const BLACK: Self = Self::new(0, 0, 0);
    const WHITE: Self = Self::new(31, 63, 31);
    const RED: Self = Self::new(31, 0, 0);
    const YELLOW: Self = Self::new(31, 63, 0);

    const fn new(r: u16, g: u16, b: u16) -> Self {
        Self((r << 11) | (g << 5) | b)
    }

    fn shade(self, alpha: u16) -> Self {
        Self::new(
            (((self.0 >> 11) & 31) * alpha + 1) / 3,
            (((self.0 >> 5) & 63) * alpha + 1) / 3,
            ((self.0 & 31) * alpha + 1) / 3,
        )
    }
}

pub type Stats = Cell<Option<([u8; 3], Instant)>>;
pub type Network = Cell<Option<([u32; 2], Instant)>>;

pub fn parse_network(data: &[u8]) -> Option<[u32; 2]> {
    let mut fields = core::str::from_utf8(data).ok()?.split_whitespace();
    let rx = fields.next()?.parse().ok()?;
    let tx = fields.next()?.parse().ok()?;

    if fields.next().is_some() {
        return None;
    }

    Some([rx, tx])
}

struct Band {
    pixels: [u8; 320 * 24 / 2],
    palette: [u16; 16],
    used: usize,
}

impl Band {
    fn new() -> Self {
        Self {
            pixels: [0; 320 * 24 / 2],
            palette: [0; 16],
            used: 1,
        }
    }

    fn clear(&mut self) {
        self.pixels.fill(0);
        self.used = 1;
    }

    fn set(&mut self, x: usize, y: usize, color: Rgb565) {
        let value = color.0;

        let index = if let Some(i) = self.palette[..self.used].iter().position(|v| *v == value) {
            i
        } else if self.used < self.palette.len() {
            let i = self.used;
            self.palette[i] = value;
            self.used += 1;
            i
        } else {
            0
        };

        let offset = y * 320 + x;
        let shift = (offset % 2) * 4;
        let byte = &mut self.pixels[offset / 2];
        *byte = (*byte & !(15u8 << shift)) | ((index as u8) << shift);
    }
}

type Bus<'a> = Spi<'a, Blocking, Master>;

fn command(spi: &mut Bus<'_>, cs: &mut Output<'_>, dc: &mut Output<'_>, cmd: u8, data: &[u8]) {
    cs.set_low();
    dc.set_low();
    let _ = spi.blocking_write(&[cmd]);
    dc.set_high();
    let _ = spi.blocking_write(data);
    cs.set_high();
}

async fn flush(spi: &mut Bus<'_>, cs: &mut Output<'_>, dc: &mut Output<'_>, y: u8, band: &Band) {
    let mut line = [0u8; 640];

    command(spi, cs, dc, 0x2a, &[0, 0, 1, 63]);

    for row in 0..24usize {
        for x in 0..320usize {
            let offset = row * 320 + x;
            let pixel = ((band.pixels[offset / 2] >> ((offset % 2) * 4)) & 15) as usize;
            line[x * 2..x * 2 + 2].copy_from_slice(&band.palette[pixel].to_be_bytes());
        }

        let target = y + row as u8;

        command(spi, cs, dc, 0x2b, &[0, target, 0, target]);
        command(spi, cs, dc, 0x2c, &line);

        embassy_futures::yield_now().await;
    }
}

fn label(band: &mut Band, text: &str, x: i32, color: Rgb565) {
    let shades = [color.shade(1), color.shade(2), color];

    for (i, c) in text.chars().enumerate() {
        let Some(index) = font::GLYPHS.chars().position(|g| g == c) else {
            continue;
        };

        let start = index * font::STRIDE;
        let glyph = &font::DATA[start..start + font::STRIDE];

        for pixel in 0..font::ADVANCE * font::HEIGHT {
            let alpha = (glyph[pixel / 4] >> ((pixel % 4) * 2)) & 3;

            if alpha == 0 {
                continue;
            }

            let px = x + (i * font::ADVANCE + pixel % font::ADVANCE) as i32;
            let py = pixel / font::ADVANCE;

            if (0..320).contains(&px) {
                band.set(px as usize, py, shades[alpha as usize - 1]);
            }
        }
    }
}

pub fn parse(data: &[u8]) -> Option<[u8; 3]> {
    let mut values = core::str::from_utf8(data).ok()?.split_whitespace();
    let mut result = [255; 3];

    for value in &mut result {
        let field = values.next()?;
        if field != "-" {
            *value = field.parse().ok()?;
            if *value > 100 {
                return None;
            }
        }
    }

    if values.next().is_some() {
        return None;
    }

    Some(result)
}

struct Line {
    data: [u8; 32],
    len: usize,
}

impl core::fmt::Write for Line {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        let end = self.len + text.len();
        if end > self.data.len() {
            return Err(core::fmt::Error);
        }
        self.data[self.len..end].copy_from_slice(text.as_bytes());
        self.len = end;
        Ok(())
    }
}

fn format(args: core::fmt::Arguments<'_>) -> Line {
    let mut line = Line {
        data: [0; 32],
        len: 0,
    };
    let _ = core::fmt::write(&mut line, args);
    line
}

impl Line {
    fn text(&self) -> &str {
        core::str::from_utf8(&self.data[..self.len]).unwrap_or("")
    }
}

fn width(text: &str) -> i32 {
    (text.chars().count() * font::ADVANCE) as i32
}

pub struct DisplayState<'a> {
    pub calibration: &'a Cell<u8>,
    pub calibration_points: &'a Cell<Option<[[u16; 2]; 5]>>,
    pub stats: &'a Stats,
    pub network: &'a Network,
    pub weather: &'a Cell<Option<crate::bme280::Reading>>,
    pub clock: &'a Cell<Option<crate::rtc::DateTime>>,
    pub update_state: &'a Cell<u8>,
}

pub async fn run(
    mut spi: Bus<'_>,
    mut cs: Output<'_>,
    mut dc: Output<'_>,
    state: DisplayState<'_>,
    connected: impl Fn() -> bool,
    mut touch: crate::touch::Touch<'_>,
    on_touch: impl Fn([u16; 4]),
) {
    let DisplayState {
        stats,
        network,
        weather,
        clock,
        update_state,
        calibration,
        calibration_points,
    } = state;

    command(&mut spi, &mut cs, &mut dc, 0x01, &[]);
    Timer::after_millis(150).await;
    command(&mut spi, &mut cs, &mut dc, 0x11, &[]);
    Timer::after_millis(500).await;

    let init: &[(u8, &[u8])] = &[
        (0xc0, &[0x23]),
        (0xc1, &[0x10]),
        (0xc5, &[0x3e, 0x28]),
        (0xc7, &[0x86]),
        (0x36, &[0x28]),
        (0x3a, &[0x55]),
        (0xb1, &[0x00, 0x18]),
        (0xb6, &[0x08, 0x82, 0x27]),
        (0x20, &[]),
        (0x13, &[]),
        (0x29, &[]),
    ];

    for (cmd, data) in init {
        command(&mut spi, &mut cs, &mut dc, *cmd, data);
    }
    Timer::after_millis(100).await;

    let mut band = Band::new();

    const TARGETS: [(usize, u8); 5] = [(24, 36), (296, 36), (296, 204), (24, 204), (160, 120)];

    let mut calibration_index = 0usize;
    let mut points = [[0u16; 2]; 5];
    let mut calibration_visible = false;
    let mut target_visible = false;

    let mut touch_down = false;
    let mut released = false;
    let _ = touch.read(&mut spi);

    let mut previous_weather = None;
    let mut previous_clock = None;
    let mut previous_load = None;
    let mut previous_network = None;
    let mut ever_connected = false;

    for y in (0..240).step_by(24) {
        flush(&mut spi, &mut cs, &mut dc, y, &band).await;
    }

    loop {
        if update_state.get() == 1 {
            for y in (0..240).step_by(24) {
                band.clear();

                let (message, color) = match y {
                    48 => ("UPDATING FIRMWARE", Rgb565::YELLOW),
                    96 => ("Please wait...", Rgb565::WHITE),
                    144 => ("DO NOT DISCONNECT", Rgb565::RED),
                    _ => ("", Rgb565::BLACK),
                };

                label(&mut band, message, (320 - width(message)) / 2, color);

                flush(&mut spi, &mut cs, &mut dc, y, &band).await;
            }

            update_state.set(2);
            core::future::pending::<()>().await;
        }

        if calibration.get() == 1 {
            calibration.set(2);
            calibration_index = 0;
            target_visible = false;
            touch_down = true;
            released = false;
        }

        if calibration.get() == 2 && !target_visible {
            band.clear();

            for y in (0..240).step_by(24) {
                flush(&mut spi, &mut cs, &mut dc, y, &band).await;
            }

            let (x, y) = TARGETS[calibration_index];

            for i in 0..21 {
                band.set(x - 10 + i, 12, Rgb565::WHITE);
                band.set(x, 2 + i, Rgb565::WHITE);
            }

            flush(&mut spi, &mut cs, &mut dc, y - 12, &band).await;

            target_visible = true;
            calibration_visible = true;
        }

        // Touch input
        if touch.irq.is_low() {
            released = false;

            if !touch_down && let Some(raw) = touch.read(&mut spi) {
                touch_down = true;
                on_touch(raw);

                if calibration.get() == 2 && target_visible {
                    points[calibration_index] = [raw[0], raw[1]];
                    calibration_index += 1;
                    target_visible = false;

                    if calibration_index == TARGETS.len() {
                        calibration_points.set(Some(points));
                        calibration.set(3);
                    }
                }
            }
        } else if touch_down {
            if released {
                touch_down = false;
            } else {
                released = true;
            }
        }

        if calibration.get() == 2 {
            Timer::after_millis(20).await;
            continue;
        }

        if calibration_visible {
            band.clear();

            for y in (0..240).step_by(24) {
                flush(&mut spi, &mut cs, &mut dc, y, &band).await;
            }

            previous_weather = None;
            previous_clock = None;
            previous_load = None;
            previous_network = None;
            calibration_visible = false;
        }

        let online = connected();

        if online {
            ever_connected = true;
        } else {
            stats.set(None);
            network.set(None);
        }

        // Calendar and clock
        let now = clock.get();

        if previous_clock != Some(now) {
            band.clear();

            let text = match now {
                Some(dt) => format(format_args!(
                    "{:02}{}{:02}  {:02}.{:02}.{:04}  {}",
                    dt.hour,
                    if dt.second.is_multiple_of(2) {
                        ":"
                    } else {
                        " "
                    },
                    dt.minute,
                    dt.day,
                    dt.month,
                    dt.year,
                    dt.weekday_name()
                )),
                None => format(format_args!("--:--  --.--.----  ---")),
            };

            label(
                &mut band,
                text.text(),
                (320 - width(text.text())) / 2,
                Rgb565::new(27, 57, 29),
            );

            flush(&mut spi, &mut cs, &mut dc, 0, &band).await;
            previous_clock = Some(now);
        }

        // Weather
        let reading = weather.get();

        if previous_weather != Some(reading) {
            band.clear();

            let (temp, mut pressure, humidity) = match reading {
                Some(r) => {
                    let t = (r.temperature.unsigned_abs() + 5) / 10;
                    let p = (r.pressure + 5) / 10;
                    let h = (r.humidity + 5) / 10;

                    (
                        format(format_args!(
                            "{}{}.{}°C",
                            if r.temperature < 0 { "-" } else { "" },
                            t / 10,
                            t % 10
                        )),
                        format(format_args!("{}.{}hPa", p / 10, p % 10)),
                        format(format_args!("{}.{}%", h / 10, h % 10)),
                    )
                }
                None => (
                    format(format_args!("--°C")),
                    format(format_args!("--hPa")),
                    format(format_args!("--%")),
                ),
            };

            let tw = width(temp.text());
            let hw = width(humidity.text());

            if tw + width(pressure.text()) + hw > 312 {
                pressure = format(format_args!(
                    "{}hPa",
                    pressure.text().split_whitespace().next().unwrap_or("--")
                ));
            }

            let pw = width(pressure.text());
            let total = tw + pw + hw;

            if total <= 312 {
                let gap = (312 - total) / 2;

                label(&mut band, temp.text(), 4, Rgb565::new(31, 45, 8));

                label(
                    &mut band,
                    pressure.text(),
                    4 + tw + gap,
                    Rgb565::new(13, 60, 21),
                );

                label(&mut band, humidity.text(), 316 - hw, Rgb565::new(9, 48, 31));
            } else {
                let message = "WEATHER OUT OF RANGE";

                label(
                    &mut band,
                    message,
                    (320 - width(message)) / 2,
                    Rgb565::YELLOW,
                );
            }

            flush(&mut spi, &mut cs, &mut dc, 32, &band).await;
            previous_weather = Some(reading);
        }

        // Network throughput
        let rates = network
            .get()
            .filter(|(_, t)| t.elapsed().as_secs() < 20)
            .map(|(values, _)| values);

        if previous_network != Some((online, rates)) {
            for (i, (name, color)) in [
                ("DWL", Rgb565::new(9, 48, 31)),
                ("UPL", Rgb565::new(13, 60, 21)),
            ]
            .into_iter()
            .enumerate()
            {
                band.clear();

                if online {
                    label(&mut band, name, 4, Rgb565::WHITE);

                    let value = rates.map(|v| v[i]);

                    let text = match value {
                        Some(v) if v < 100_000 => {
                            format(format_args!("{}.{}M", v / 1000, v / 100 % 10))
                        }
                        Some(v) => format(format_args!("{}M", v / 1000)),
                        None => format(format_args!("--")),
                    };

                    label(&mut band, text.text(), 244, color);

                    let filled = value.unwrap_or(0).min(100_000) as usize * 180 / 100_000;

                    for row in 7..17 {
                        for x in 56..236 {
                            band.set(
                                x,
                                row,
                                if x < 56 + filled {
                                    color
                                } else {
                                    Rgb565::new(4, 8, 4)
                                },
                            );
                        }
                    }
                }

                flush(&mut spi, &mut cs, &mut dc, 136 + i as u8 * 24, &band).await;
            }

            previous_network = Some((online, rates));
        }

        // System load
        let fresh = stats.get().filter(|(_, t)| t.elapsed().as_secs() < 45);
        let values = fresh.map(|(v, _)| v).unwrap_or([255; 3]);
        let current = (online, values, fresh.is_some());

        if previous_load != Some(current) {
            for (i, (name, color)) in [
                ("CPU", Rgb565::new(14, 49, 28)),
                ("RAM", Rgb565::new(17, 52, 19)),
                ("GPU", Rgb565::new(24, 40, 27)),
            ]
            .into_iter()
            .enumerate()
            {
                band.clear();

                if online {
                    label(&mut band, name, 4, Rgb565::WHITE);

                    let value = values[i];
                    let text = if value <= 100 {
                        format(format_args!("{}%", value))
                    } else {
                        format(format_args!("--"))
                    };

                    label(&mut band, text.text(), 244, color);

                    let bar_left = 56;
                    let bar_right = 236usize;

                    let filled = if value <= 100 {
                        value as usize * (bar_right - bar_left) / 100
                    } else {
                        0
                    };

                    for row in 7..17 {
                        for x in bar_left..bar_right {
                            let c = if x < bar_left + filled {
                                color
                            } else {
                                Rgb565::new(4, 8, 4)
                            };
                            band.set(x, row, c);
                        }
                    }
                }

                flush(&mut spi, &mut cs, &mut dc, 64 + i as u8 * 24, &band).await;
            }

            band.clear();

            let (message, color) = if !online {
                if ever_connected {
                    ("DISCONNECTED", Rgb565::RED)
                } else {
                    ("WAITING FOR PC", Rgb565::YELLOW)
                }
            } else if fresh.is_none() {
                ("WAITING FOR DATA", Rgb565::YELLOW)
            } else {
                ("", Rgb565::new(17, 52, 19))
            };

            label(&mut band, message, (320 - width(message)) / 2, color);

            flush(&mut spi, &mut cs, &mut dc, 200, &band).await;
            previous_load = Some(current);
        }

        if touch_down || touch.irq.is_low() {
            Timer::after_millis(20).await;
        } else {
            embassy_futures::select::select(touch.irq.wait_for_low(), Timer::after_millis(250))
                .await;
        }
    }
}
