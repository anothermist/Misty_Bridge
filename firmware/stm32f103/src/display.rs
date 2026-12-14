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

    fn from_rgb888(rgb: u32) -> Self {
        Self::new(
            ((rgb >> 19) & 31) as u16,
            ((rgb >> 10) & 63) as u16,
            ((rgb >> 3) & 31) as u16,
        )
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

const ANIMATED_BORDER: bool = false;

struct Band {
    border_phase: u8,
    frame: Rgb565,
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
            frame: Rgb565::WHITE,
            border_phase: 0,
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

fn border_pixel(band: &Band, x: usize, y: usize) -> u16 {
    if !ANIMATED_BORDER {
        return band.frame.0;
    }

    let position = if y == 0 {
        x
    } else if x == 319 {
        319 + y
    } else if y == 239 {
        558 + 319 - x
    } else {
        877 + 239 - y
    };

    let phase = ((position * 256 / 1116) as u8).wrapping_sub(band.border_phase) as u16;

    let mix = if phase < 128 { phase } else { 255 - phase };

    Rgb565::new(
        (23 * (127 - mix) + 63) / 127,
        (23 * (127 - mix) + 57 * mix + 63) / 127,
        31,
    )
    .0
}

async fn draw_border(spi: &mut Bus<'_>, cs: &mut Output<'_>, dc: &mut Output<'_>, band: &Band) {
    let mut line = [0u8; 640];

    for (x, y, len, horizontal) in [
        (0usize, 0usize, 320usize, true),
        (319, 1, 238, false),
        (0, 239, 320, true),
        (0, 1, 238, false),
    ] {
        for i in 0..len {
            let px = x + if horizontal { i } else { 0 };
            let py = y + if horizontal { 0 } else { i };

            line[i * 2..i * 2 + 2].copy_from_slice(&border_pixel(band, px, py).to_be_bytes());
        }

        let xe = x + if horizontal { len - 1 } else { 0 };
        let ye = y + if horizontal { 0 } else { len - 1 };

        command(
            spi,
            cs,
            dc,
            0x2a,
            &[(x >> 8) as u8, x as u8, (xe >> 8) as u8, xe as u8],
        );

        command(spi, cs, dc, 0x2b, &[0, y as u8, 0, ye as u8]);

        command(spi, cs, dc, 0x2c, &line[..len * 2]);

        embassy_futures::yield_now().await;
    }
}

async fn flush(spi: &mut Bus<'_>, cs: &mut Output<'_>, dc: &mut Output<'_>, y: u8, band: &Band) {
    let mut line = [0u8; 640];

    command(spi, cs, dc, 0x2a, &[0, 0, 1, 63]);

    for row in 0..24usize {
        for x in 0..320usize {
            let offset = row * 320 + x;
            let pixel = ((band.pixels[offset / 2] >> ((offset % 2) * 4)) & 15) as usize;
            let gy = y as usize + row;
            let color = if x == 0 || x == 319 || gy == 0 || gy == 239 {
                border_pixel(band, x, gy)
            } else {
                band.palette[pixel]
            };

            line[x * 2..x * 2 + 2].copy_from_slice(&color.to_be_bytes());
        }

        let target = y + row as u8;

        command(spi, cs, dc, 0x2b, &[0, target, 0, target]);
        command(spi, cs, dc, 0x2c, &line);

        embassy_futures::yield_now().await;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct HaStatus {
    active: bool,
    addresses: [[u8; 47]; 2],
}

impl HaStatus {
    pub fn parse(data: &[u8]) -> Option<Self> {
        let mut fields = core::str::from_utf8(data).ok()?.split_ascii_whitespace();

        let active = match fields.next()? {
            "1" => true,
            "0" => false,
            _ => return None,
        };

        let mut addresses = [[0u8; 47]; 2];

        for (i, dst) in addresses.iter_mut().enumerate() {
            let text = fields.next()?;

            if text == "-" {
                continue;
            }

            let addr = text.parse::<core::net::SocketAddr>().ok()?;

            if addr.is_ipv4() != (i == 0) || text.len() > dst.len() || text.contains('%') {
                return None;
            }

            dst[..text.len()].copy_from_slice(text.as_bytes());
        }

        if fields.next().is_some() {
            return None;
        }

        Some(Self { active, addresses })
    }
}

async fn home_assistant_footer(
    spi: &mut Bus<'_>,
    cs: &mut Output<'_>,
    dc: &mut Output<'_>,
    status: Option<HaStatus>,
    active: bool,
) {
    let icon = include_bytes!("home_assistant.bin");
    let addresses = status.map(|s| s.addresses).unwrap_or([[0; 47]; 2]);
    let mut line = [0u8; 570];

    command(spi, cs, dc, 0x2a, &[0, 4, 1, 32]);

    for y in 0..38usize {
        line.fill(0);

        for x in 0..28 {
            if !(8..36).contains(&y) {
                continue;
            }
            let i = ((y - 8) * 28 + x) * 2;
            let rgb = u16::from_be_bytes([icon[i], icon[i + 1]]);

            let color = if active {
                rgb
            } else {
                let r = ((rgb >> 11) & 31) as u32 * 255 / 31;
                let g = ((rgb >> 5) & 63) as u32 * 255 / 63;
                let b = (rgb & 31) as u32 * 255 / 31;
                let gray = (r * 54 + g * 183 + b * 19) / 384;

                Rgb565::from_rgb888((gray << 16) | (gray << 8) | gray).0
            };

            line[x * 2..x * 2 + 2].copy_from_slice(&color.to_be_bytes());
        }

        if !active {
            if (12..36).contains(&y) {
                let bitmap = include_bytes!("ha_waiting.bin");

                for x in 0..240 {
                    let i = (y - 12) * 240 + x;
                    let alpha = (bitmap[i / 4] >> ((i % 4) * 2)) & 3;
                    let color = Rgb565::new(27, 57, 29).shade(alpha as u16);
                    let px = (32 + x) * 2;

                    line[px..px + 2].copy_from_slice(&color.0.to_be_bytes());
                }
            }
        } else if (8..36).contains(&y) {
            let text: &[u8] = if y < 22 {
                b"Home Assistant IP"
            } else if let Some(address) = addresses.iter().find(|a| a[0] != 0) {
                let len = address
                    .iter()
                    .position(|&b| b == 0)
                    .unwrap_or(address.len());

                &address[..len]
            } else {
                b"-"
            };

            let advance = if text.len() <= 30 { 8 } else { 5 };

            let font: &[u8] = if advance == 8 {
                include_bytes!("address_font_8.bin")
            } else {
                include_bytes!("address_font_5.bin")
            };

            for (i, c) in text.iter().enumerate() {
                if !(32..127).contains(c) {
                    continue;
                }

                let glyph = (*c - 32) as usize;

                let offset = (glyph * 14 + (y - 8) % 14) * 2;
                let bits = u16::from_le_bytes([font[offset], font[offset + 1]]);

                for x in 0..advance {
                    let alpha = (bits >> (x * 2)) & 3;
                    let color = Rgb565::new(27, 57, 29).shade(alpha);
                    let px = (32 + i * advance + x) * 2;

                    line[px..px + 2].copy_from_slice(&color.0.to_be_bytes());
                }
            }
        }

        let row = 201 + y as u8;
        command(spi, cs, dc, 0x2b, &[0, row, 0, row]);
        command(spi, cs, dc, 0x2c, &line);

        embassy_futures::yield_now().await;
    }
}

async fn settings_gear(
    spi: &mut Bus<'_>,
    cs: &mut Output<'_>,
    dc: &mut Output<'_>,
    accent: Rgb565,
) {
    let icon = include_bytes!("settings_gear.bin");
    let mut line = [0u8; 56];

    command(spi, cs, dc, 0x2a, &[1, 33, 1, 60]);

    for y in 0..28usize {
        for x in 0..28usize {
            let i = y * 28 + x;
            let alpha = (icon[i / 4] >> ((i % 4) * 2)) & 3;
            let color = accent.shade(alpha as u16);

            line[x * 2..x * 2 + 2].copy_from_slice(&color.0.to_be_bytes());
        }

        let row = 209 + y as u8;
        command(spi, cs, dc, 0x2b, &[0, row, 0, row]);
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

fn outermost(samples: &[[[u16; 2]; 10]; 4]) -> [[u16; 2]; 4] {
    let sums: [[i32; 2]; 4] = core::array::from_fn(|i| {
        core::array::from_fn(|axis| samples[i].iter().map(|p| p[axis] as i32).sum())
    });

    let center: [i32; 2] = core::array::from_fn(|axis| sums.iter().map(|p| p[axis]).sum::<i32>());

    core::array::from_fn(|i| {
        let dx = (sums[i][0] * 4 - center[0]).signum();
        let dy = (sums[i][1] * 4 - center[1]).signum();

        *samples[i]
            .iter()
            .max_by_key(|p| dx * p[0] as i32 + dy * p[1] as i32)
            .unwrap()
    })
}

pub struct DisplayState<'a> {
    pub gear_preview: &'a Cell<bool>,
    pub ha_status: &'a Cell<Option<(HaStatus, Instant)>>,
    pub display_color: &'a Cell<u32>,
    pub calibration: &'a Cell<u8>,
    pub calibration_points: &'a Cell<Option<[[u16; 2]; 4]>>,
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
        display_color,
        ha_status,
        gear_preview,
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
    let mut border_tick = Instant::now();
    let mut current_color = display_color.get();
    band.frame = Rgb565::from_rgb888(current_color);

    const TARGETS: [(usize, u8); 4] = [(8, 8), (311, 8), (311, 231), (8, 231)];

    let mut calibration_index = 0usize;
    let mut samples = [[[0u16; 2]; 10]; 4];
    let mut taps = 0u8;

    let mut calibration_visible = false;
    let mut preview_drawn = false;
    let mut rendered = None;

    let mut touch_down = false;
    let mut released = false;
    let _ = touch.read(&mut spi);

    let mut previous_weather = None;
    let mut previous_clock = None;
    let mut previous_load = None;
    let mut previous_ha = None;
    let mut previous_network = None;
    let mut ever_connected = false;

    for y in (0..240).step_by(24) {
        flush(&mut spi, &mut cs, &mut dc, y, &band).await;
    }

    loop {
        if current_color != display_color.get() {
            current_color = display_color.get();
            band.frame = Rgb565::from_rgb888(current_color);
            calibration_visible = true;
            rendered = None;
            preview_drawn = false;
        }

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

        if matches!(calibration.get(), 1..=3) {
            gear_preview.set(false);
        }

        if gear_preview.get() {
            if !preview_drawn {
                let icons = include_bytes!("gear_preview.bin");

                for y in (0..240usize).step_by(24) {
                    band.clear();

                    let row = y / 48;

                    for col in 0..8 {
                        let index = row * 8 + col;

                        if y % 48 == 0 {
                            for pixel in 0..576 {
                                let alpha =
                                    (icons[index * 144 + pixel / 4] >> ((pixel % 4) * 2)) & 3;

                                if alpha != 0 {
                                    band.set(
                                        col * 40 + 8 + pixel % 24,
                                        pixel / 24,
                                        Rgb565::WHITE.shade(alpha as u16),
                                    );
                                }
                            }
                        } else {
                            let number = format(format_args!("{}", index + 1));
                            label(
                                &mut band,
                                number.text(),
                                (col * 40 + 20) as i32 - width(number.text()) / 2,
                                Rgb565::WHITE,
                            );
                        }
                    }

                    flush(&mut spi, &mut cs, &mut dc, y as u8, &band).await;
                }

                preview_drawn = true;
                calibration_visible = true;
            }

            Timer::after_millis(50).await;
            continue;
        }

        preview_drawn = false;

        if calibration.get() == 1 {
            calibration.set(2);
            calibration_index = 0;
            taps = 0;
            rendered = None;
            touch_down = false;
            released = false;
        }

        if calibration.get() == 2 && rendered != Some((calibration_index, taps)) {
            let full = rendered.is_none_or(|(index, _)| index != calibration_index);

            let (tx, ty) = TARGETS[calibration_index];
            let ty = ty as usize;

            let start = if full { 0 } else { 144 };
            let end = if full { 240 } else { 168 };

            for y in (start..end).step_by(24) {
                band.clear();

                for py in 0..24usize {
                    let gy = y + py;

                    for x in 0..320usize {
                        let cross =
                            (x.abs_diff(tx) <= 7 && gy == ty) || (x == tx && gy.abs_diff(ty) <= 7);

                        let dx = if tx < 160 {
                            x as i32 - tx as i32
                        } else {
                            tx as i32 - x as i32
                        };

                        let dy = if ty < 120 {
                            gy as i32 - ty as i32
                        } else {
                            ty as i32 - gy as i32
                        };

                        let arrow = ((16..=48).contains(&dx) && dx.abs_diff(dy) <= 1)
                            || (dx == 16 && (16..=30).contains(&dy))
                            || (dy == 16 && (16..=30).contains(&dx));

                        if cross || arrow {
                            band.set(x, py, Rgb565::YELLOW);
                        } else if x == 0 || x == 319 || gy == 0 || gy == 239 {
                            band.set(x, py, Rgb565::new(6, 12, 6));
                        }
                    }
                }

                let message = match y {
                    72 => format(format_args!("TOUCH THE CROSS")),
                    96 => format(format_args!("CORNER {}/4", calibration_index + 1)),
                    144 => format(format_args!("{}/10", taps)),
                    _ => format(format_args!("")),
                };

                let text = message.text();
                let x = (320 - width(text)) / 2;

                label(&mut band, text, x, Rgb565::WHITE);

                for (i, c) in text.chars().enumerate() {
                    if c == '/' {
                        for n in 0..16usize {
                            band.set(
                                x as usize + i * font::ADVANCE + 11 - n / 2,
                                4 + n,
                                Rgb565::WHITE,
                            );
                        }
                    }
                }

                flush(&mut spi, &mut cs, &mut dc, y as u8, &band).await;
            }

            rendered = Some((calibration_index, taps));
            calibration_visible = true;
        }

        // Touch input
        let (pressed, sample) = touch.calibration_read(&mut spi);

        if pressed {
            released = false;

            if !touch_down && let Some(raw) = sample {
                touch_down = true;
                on_touch(raw);

                if calibration.get() == 2 && rendered == Some((calibration_index, taps)) {
                    samples[calibration_index][taps as usize] = [raw[0], raw[1]];

                    taps += 1;

                    if taps == 10 {
                        calibration_index += 1;
                        taps = 0;

                        if calibration_index == TARGETS.len() {
                            calibration_points.set(Some(outermost(&samples)));
                            calibration.set(3);
                        }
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
                    "{:02}{}{:02}  {:02}.{:02}.{:02}  {}",
                    dt.hour,
                    if dt.second.is_multiple_of(2) {
                        ":"
                    } else {
                        " "
                    },
                    dt.minute,
                    dt.day,
                    dt.month,
                    dt.year % 100,
                    dt.weekday_name()
                )),
                None => format(format_args!("--:--  --.--.--  ---")),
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

        if previous_load.is_none() {
            previous_ha = None;
        }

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

                if online && fresh.is_some() {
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

            if !message.is_empty() {
                label(&mut band, message, (320 - width(message)) / 2, color);
                flush(&mut spi, &mut cs, &mut dc, 88, &band).await;
            }
            settings_gear(&mut spi, &mut cs, &mut dc, Rgb565::new(27, 57, 29)).await;
            previous_load = Some(current);
        }

        let report = ha_status.get();
        let status = report.map(|(s, _)| s);

        let active = online && report.is_some_and(|(s, t)| s.active && t.elapsed().as_secs() < 15);

        if previous_ha != Some((status, active)) {
            home_assistant_footer(&mut spi, &mut cs, &mut dc, status, active).await;

            previous_ha = Some((status, active));
        }

        if ANIMATED_BORDER && border_tick.elapsed().as_millis() >= 40 {
            border_tick = Instant::now();
            band.border_phase = band.border_phase.wrapping_add(2);

            draw_border(&mut spi, &mut cs, &mut dc, &band).await;
        }

        if touch_down || touch.irq.is_low() {
            Timer::after_millis(20).await;
        } else {
            Timer::after_millis(40).await;
        }
    }
}
