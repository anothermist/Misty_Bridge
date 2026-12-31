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

pub type Stats = Cell<Option<([u8; 2], Instant)>>;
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
    frame: Rgb565,
    pixels: [u8; 240 * 24 / 2],
    palette: [u16; 16],
    used: usize,
}

impl Band {
    fn new() -> Self {
        Self {
            pixels: [0; 240 * 24 / 2],
            palette: [0; 16],
            used: 1,
            frame: Rgb565::WHITE,
        }
    }

    fn clear(&mut self) {
        self.pixels.fill(0);
        self.used = 1;
    }

    fn set(&mut self, x: usize, y: usize, color: Rgb565) {
        if x >= 240 || y >= 24 { return; }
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

        let offset = y * 240 + x;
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

fn begin_pixels(
    spi: &mut Bus<'_>,
    cs: &mut Output<'_>,
    dc: &mut Output<'_>,
    first: u16,
    last: u16,
) {
    let [fh, fl] = first.to_be_bytes();
    let [lh, ll] = last.to_be_bytes();

    command(spi, cs, dc, 0x2b, &[fh, fl, lh, ll]);

    cs.set_low();
    dc.set_low();
    let _ = spi.blocking_write(&[0x2cu8]);
    dc.set_high();
}

async fn flush(spi: &mut Bus<'_>, cs: &mut Output<'_>, dc: &mut Output<'_>, y: u16, band: &Band) {
    let mut line = [0u8; 480];

    command(spi, cs, dc, 0x2a, &[0, 0, 0, 239]);
    if y >= 320 { return; }
    begin_pixels(spi, cs, dc, y, (y + 23).min(319));

    for row in 0..24usize {
        if y as usize + row >= 320 { break; }
        for x in 0..240usize {
            let offset = row * 240 + x;
            let pixel = ((band.pixels[offset / 2] >> ((offset % 2) * 4)) & 15) as usize;
            let gy = y as usize + row;
            let color = if x == 0 || x == 239 || gy == 0 || gy == 319 {
                band.frame.0
            } else {
                band.palette[pixel]
            };

            line[x * 2..x * 2 + 2].copy_from_slice(&color.to_be_bytes());
        }


        // Keep CS asserted. Bound each blocking write at the slowest LCD rate.
        for chunk in line.chunks(120) {
            let _ = spi.blocking_write(chunk);
            embassy_futures::yield_now().await;
        }

    }

    cs.set_high();
    embassy_futures::yield_now().await;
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


#[derive(Clone, Copy, PartialEq, Eq)]
pub struct AiStatus {
    name: [u8; 34],
    len: usize,
}

impl AiStatus {
    pub fn parse(data: &[u8]) -> Option<Self> {
        let mut name = [0u8; 34];

        if data == b"0 -" {
            return Some(Self { name, len: 0 });
        }

        let text = data.strip_prefix(b"1 ")?;
        if text.is_empty() || text.len() > name.len()
            || !text.iter().all(|b| (32..127).contains(b))
        {
            return None;
        }

        name[..text.len()].copy_from_slice(text);
        Some(Self { name, len: text.len() })
    }
}


pub struct PublicIp {
    local4: [u8; 15],
    local6: [u8; 39],
    local_revision: u32,
    address: [u8; 39],
    address_v6: [u8; 39],
    len_v6: usize,
    len: usize,
    flag: [u8; 560],
    flag_v6: [u8; 560],
    rows: u32,
    fresh: bool,
    ready: bool,
    revision: u32,
}

impl PublicIp {
    pub const fn new() -> Self {
        Self {
            local4: [0; 15],
            local6: [0; 39],
            local_revision: 0,
            address: [0; 39],
            address_v6: [0; 39],
            len_v6: 0,
            len: 0,
            flag: [0; 560],
            flag_v6: [0; 560],
            rows: 0,
            fresh: false,
            ready: true,
            revision: 0,
        }
    }

    pub fn receive(&mut self, data: &[u8]) -> Option<()> {
        let text = core::str::from_utf8(data).ok()?;
        let mut fields = text.split_ascii_whitespace();

        match fields.next()? {
            "LOCAL" => {
                let v4 = fields.next()?;
                let v6 = fields.next()?;

                if fields.next().is_some() {
                    return None;
                }

                let mut local4 = [0u8; 15];
                let mut local6 = [0u8; 39];

                if v4 != "-" {
                    v4.parse::<core::net::Ipv4Addr>().ok()?;
                    if v4.len() > local4.len() {
                        return None;
                    }
                    local4[..v4.len()].copy_from_slice(v4.as_bytes());
                }

                if v6 != "-" {
                    v6.parse::<core::net::Ipv6Addr>().ok()?;
                    if v6.len() > local6.len() {
                        return None;
                    }
                    local6[..v6.len()].copy_from_slice(v6.as_bytes());
                }

                if self.local4 != local4 || self.local6 != local6 {
                    self.local4 = local4;
                    self.local6 = local6;
                    self.local_revision = self.local_revision.wrapping_add(1);
                }
            }

            "BEGIN" => {
                let ip = fields.next()?;
                let primary = ip.parse::<core::net::IpAddr>().ok()?;

                let fresh = match fields.next()? {
                    "0" => false,
                    "1" => true,
                    _ => return None,
                };

                let secondary = fields.next();

                if let Some(ipv6) = secondary
                    && (!primary.is_ipv4()
                        || !ipv6.parse::<core::net::IpAddr>().ok()?.is_ipv6()
                        || ipv6.len() > self.address_v6.len())
                    {
                        return None;
                    }

                if ip.len() > self.address.len() || fields.next().is_some() {
                    return None;
                }

                self.address_v6.fill(0);
                self.len_v6 = 0;

                if let Some(ipv6) = secondary {
                    self.address_v6[..ipv6.len()]
                        .copy_from_slice(ipv6.as_bytes());
                    self.len_v6 = ipv6.len();
                }

                self.address.fill(0);
                self.address[..ip.len()].copy_from_slice(ip.as_bytes());
                self.len = ip.len();
                self.fresh = fresh;
                self.rows = 0;
                self.ready = false;
            }

            "ROW" => {
                let y = fields.next()?.parse::<usize>().ok()?;
                let hex = fields.next()?;

                if self.ready
                    || y >= if self.len_v6 == 0 { 14 } else { 28 }
                    || hex.len() != 80
                    || !hex.is_ascii() || fields.next().is_some()
                {
                    return None;
                }

                let flag = if y < 14 {
                    &mut self.flag
                } else {
                    &mut self.flag_v6
                };

                for x in 0..40 {
                    flag[(y % 14) * 40 + x] =
                        u8::from_str_radix(&hex[x * 2..x * 2 + 2], 16).ok()?;
                }

                self.rows |= 1u32 << y;
            }

            "END" => {
                let expected = if self.len_v6 == 0 {
                    0x3fff
                } else {
                    0x0fff_ffff
                };

                if self.rows != expected || fields.next().is_some() {
                    return None;
                }

                self.ready = true;
                self.revision = self.revision.wrapping_add(1);
            }

            "CLEAR" => {
                self.len = 0;
                self.len_v6 = 0;
                self.rows = 0;
                self.fresh = false;
                self.ready = true;
                self.revision = self.revision.wrapping_add(1);
            }

            _ => return None,
        }

        Some(())
    }
}


fn address_text(
    line: &mut [u8], text: &[u8],
    y: usize, height: usize, color: Rgb565,
) {
    const FONT: &[u8; 2660] = include_bytes!("address_font_8.bin");

    let top = if text.len() > 29 { 1 } else { (height - 14) / 2 };
    if y < top { return; }

    let row = y - top;
    let start = (row / 16) * 29;
    let glyph_y = row % 16;

    if glyph_y >= 14 || start >= text.len() { return; }

    for (i, &c) in text[start..].iter().take(29).enumerate() {
        if !(32..127).contains(&c) { continue; }

        let offset = ((c - 32) as usize * 14 + glyph_y) * 2;
        let bits = u16::from_le_bytes([FONT[offset], FONT[offset + 1]]);

        for x in 0..8 {
            let alpha = (bits >> (x * 2)) & 3;
            let px = (24 + i * 7 + x) * 2;

            if alpha != 0 {
                line[px..px + 2].copy_from_slice(
                    &color.shade(alpha).0.to_be_bytes()
                );
            }
        }
    }
}

async fn public_ip_footer(
    spi: &mut Bus<'_>, cs: &mut Output<'_>, dc: &mut Output<'_>,
    state: &core::cell::RefCell<PublicIp>, online: bool, local: bool,
) {
    let mut line = [0u8; 464];

    command(spi, cs, dc, 0x2a, &[0, 4, 0, 235]);
    let base = if local { 120 } else { 172 };
    begin_pixels(spi, cs, dc, base, base + 51);

    for row in 0..52usize {
        line.fill(0);

        {
            let s = state.borrow();
            let v6 = row >= 20;
            let (y, height) = if v6 { (row - 20, 32) } else { (row, 20) };
            let primary = &s.address[..s.len];
            let primary_v6 = primary.contains(&b':');

            let (text, flag): (&[u8], Option<&[u8; 560]>) = if !online {
                (b"", None)
            } else if local {
                let a: &[u8] = if v6 { &s.local6 } else { &s.local4 };
                (&a[..a.iter().position(|&b| b == 0).unwrap_or(a.len())], None)
            } else if !v6 && !primary_v6 {
                (primary, Some(&s.flag))
            } else if v6 && s.len_v6 != 0 {
                (&s.address_v6[..s.len_v6], Some(&s.flag_v6))
            } else if v6 && primary_v6 {
                (primary, Some(&s.flag))
            } else {
                (b"", None)
            };

            if !text.is_empty() {
                let top = if text.len() > 29 { 0 } else { (height - 20) / 2 };

                if y >= top && y < top + 20 {
                    let iy = y - top;

                    if local {
                        let color = Rgb565::new(0, 55, 17).0.to_be_bytes();

                        for x in 0..20usize {
                            let frame = (1..19).contains(&x) && (iy == 2 || iy == 12);
                            let sides = (2..=12).contains(&iy) && (x == 1 || x == 18);
                            let stand = (13..=15).contains(&iy) && (9..=10).contains(&x);
                            let base = iy == 16 && (5..15).contains(&x);

                            if frame || sides || stand || base {
                                line[x * 2..x * 2 + 2].copy_from_slice(&color);
                            }
                        }
                    } else if let Some(flag) = flag
                        && (3..17).contains(&iy) {
                            let offset = (iy - 3) * 40;
                            line[..40].copy_from_slice(&flag[offset..offset + 40]);
                        }
                }

                let color = if local || s.fresh {
                    Rgb565::new(27, 57, 29)
                } else {
                    Rgb565::new(14, 28, 14)
                };

                address_text(&mut line, text, y, height, color);
            }
        }


        // Keep CS asserted. Bound each blocking write at the slowest LCD rate.
        for chunk in line.chunks(120) {
            let _ = spi.blocking_write(chunk);
            embassy_futures::yield_now().await;
        }
    }

    cs.set_high();
    embassy_futures::yield_now().await;
}

async fn ai_footer(
    spi: &mut Bus<'_>, cs: &mut Output<'_>, dc: &mut Output<'_>,
    status: Option<AiStatus>, active: bool,
) {
    const ICON: [u32; 20] = [
        0x00000, 0x02480, 0x02480, 0x02480,
        0x07FE0, 0x08010, 0x08010, 0x7A11E,
        0x0A290, 0x0A290, 0x7A7DE, 0x0A450,
        0x0A450, 0x7801E, 0x08010, 0x07FE0,
        0x02480, 0x02480, 0x02480, 0x00000,
    ];


    let text = status.as_ref().map(|s| &s.name[..s.len]).unwrap_or(b"");
    let text = text.split(|&b| b == b' ').next().unwrap_or(b"");
    let mut line = [0u8; 464];

    command(spi, cs, dc, 0x2a, &[0, 4, 0, 235]);
    begin_pixels(spi, cs, dc, 256, 287);

    for y in 0..32usize {
        line.fill(0);

        if active {
            let top = if text.len() > 29 { 0 } else { 6 };

            if (top..top + 20).contains(&y) {
                for x in 0..20 {
                    if ICON[y - top] & (1 << x) != 0 {
                        line[x * 2..x * 2 + 2]
                            .copy_from_slice(&0xf81fu16.to_be_bytes());
                    }
                }
            }

            address_text(&mut line, text, y, 32, Rgb565::new(27, 57, 29));
        }


        // Keep CS asserted. Bound each blocking write at the slowest LCD rate.
        for chunk in line.chunks(120) {
            let _ = spi.blocking_write(chunk);
            embassy_futures::yield_now().await;
        }
    }

    cs.set_high();
    embassy_futures::yield_now().await;
}

async fn home_assistant_footer(
    spi: &mut Bus<'_>, cs: &mut Output<'_>, dc: &mut Output<'_>,
    status: Option<HaStatus>, active: bool,
) {
    let icon = include_bytes!("home_assistant.bin");

    let text = status.as_ref()
        .and_then(|s| s.addresses.iter().find(|a| a[0] != 0))
        .map(|a| &a[..a.iter().position(|&b| b == 0).unwrap_or(a.len())])
        .unwrap_or(b"-");

    let mut line = [0u8; 464];

    command(spi, cs, dc, 0x2a, &[0, 4, 0, 235]);
    begin_pixels(spi, cs, dc, 224, 255);

    for y in 0..32usize {
        line.fill(0);

        if active {
            let top = if text.len() > 29 { 0 } else { 6 };

            if (top..top + 20).contains(&y) {
                for x in 0..20 {
                    let i = (((y - top) * 28 / 20) * 28 + x * 28 / 20) * 2;
                    let rgb = u16::from_be_bytes([icon[i], icon[i + 1]]);
                    let color = if (rgb & 31) >= 8 { 0x073fu16 } else { 0 };

                    line[x * 2..x * 2 + 2].copy_from_slice(&color.to_be_bytes());
                }
            }

            address_text(&mut line, text, y, 32, Rgb565::new(27, 57, 29));
        }


        // Keep CS asserted. Bound each blocking write at the slowest LCD rate.
        for chunk in line.chunks(120) {
            let _ = spi.blocking_write(chunk);
            embassy_futures::yield_now().await;
        }
    }

    cs.set_high();
    embassy_futures::yield_now().await;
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

            if (0..240).contains(&px) {
                band.set(px as usize, py, shades[alpha as usize - 1]);
            }
        }
    }
}

pub fn parse(data: &[u8]) -> Option<[u8; 2]> {
    let mut values = core::str::from_utf8(data).ok()?.split_whitespace();
    let mut result = [255; 2];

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
    pub public_ip: &'a core::cell::RefCell<PublicIp>,
    pub ai_status: &'a Cell<Option<(AiStatus, Instant)>>,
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
    config: &Cell<crate::display_profile::Settings>,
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
        public_ip,
        ai_status,
        ha_status,
    } = state;

    let mut band = Band::new();
    let mut current_color = display_color.get();
    band.frame = Rgb565::from_rgb888(current_color);

    const TARGETS: [(usize, u16); 4] = [(231, 8), (231, 311), (8, 311), (8, 8)];

    let mut calibration_index = 0usize;
    let mut samples = [[[0u16; 2]; 10]; 4];
    let mut taps = 0u8;

    let mut calibration_visible = false;
    let mut rendered = None;

    let mut touch_down = false;
    let mut released = false;

    let mut previous_weather = None;
    let mut previous_clock = None;
    let mut previous_load = None;
    let mut previous_public = None;
    let mut previous_local = None;
    let mut previous_online = false;
    let mut previous_ai = None;
    let mut previous_ha = None;
    let mut ever_connected = false;

    let mut initialized = false;
    let mut display_on = false;
    let mut active_hz = 0u32;

    loop {
        let settings = config.get();
        if active_hz != settings.lcd_hz {
            let mut spi_config = spi.get_current_config();
            spi_config.frequency = embassy_stm32::time::Hertz(settings.lcd_hz);
            if spi.set_config(&spi_config).is_ok() { active_hz = settings.lcd_hz; }
        }

        if update_state.get() == 1 && !settings.display {
            update_state.set(2);
            core::future::pending::<()>().await;
        }

        if !settings.display {
            if display_on {
                command(&mut spi, &mut cs, &mut dc, 0x28, &[]);
                display_on = false;
            }
            if settings.touch {
                let (pressed, sample) = touch.calibration_read(&mut spi, settings.touch_hz);
                if pressed {
                    released = false;
                    if !touch_down && let Some(raw) = sample {
                        touch_down = true;
                        on_touch(raw);
                    }
                } else if touch_down {
                    if released { touch_down = false; } else { released = true; }
                }
            } else {
                touch_down = false;
                released = false;
            }
            Timer::after_millis(40).await;
            continue;
        }

        if !display_on {
            if !initialized {
                command(&mut spi, &mut cs, &mut dc, 0x01, &[]);
                Timer::after_millis(150).await;
                command(&mut spi, &mut cs, &mut dc, 0x11, &[]);
                Timer::after_millis(500).await;

                let init: &[(u8, &[u8])] = &[
                    (0xc0, &[0x23]),
                    (0xc1, &[0x10]),
                    (0xc5, &[0x3e, 0x28]),
                    (0xc7, &[0x86]),
                    (0x36, &[0x48]),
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
                if settings.touch { let _ = touch.read(&mut spi, settings.touch_hz); }
                initialized = true;
            } else {
                command(&mut spi, &mut cs, &mut dc, 0x29, &[]);
            }
            display_on = true;
            calibration_visible = true;
            rendered = None;
        }

        if current_color != display_color.get() {
            current_color = display_color.get();
            band.frame = Rgb565::from_rgb888(current_color);
            calibration_visible = true;
            rendered = None;
        }

        if update_state.get() == 1 {
            for y in (0..320).step_by(24) {
                band.clear();

                let (message, color) = match y {
                    48 => ("UPDATING", Rgb565::YELLOW),
                    72 => ("FIRMWARE", Rgb565::YELLOW),
                    96 => ("Please wait...", Rgb565::WHITE),
                    144 => ("DO NOT", Rgb565::RED),
                    168 => ("DISCONNECT", Rgb565::RED),
                    _ => ("", Rgb565::BLACK),
                };

                label(&mut band, message, (240 - width(message)) / 2, color);

                flush(&mut spi, &mut cs, &mut dc, y, &band).await;
            }

            update_state.set(2);
            core::future::pending::<()>().await;
        }

        if calibration.get() == 1 && settings.touch {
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
            let end = if full { 320 } else { 168 };

            for y in (start..end).step_by(24) {
                band.clear();

                for py in 0..24usize {
                    let gy = y + py;

                    for x in 0..240usize {
                        let cross =
                            (x.abs_diff(tx) <= 7 && gy == ty) || (x == tx && gy.abs_diff(ty) <= 7);

                        let dx = if tx < 120 {
                            x as i32 - tx as i32
                        } else {
                            tx as i32 - x as i32
                        };

                        let dy = if ty < 160 {
                            gy as i32 - ty as i32
                        } else {
                            ty as i32 - gy as i32
                        };

                        let arrow = ((16..=48).contains(&dx) && dx.abs_diff(dy) <= 1)
                            || (dx == 16 && (16..=30).contains(&dy))
                            || (dy == 16 && (16..=30).contains(&dx));

                        if cross || arrow {
                            band.set(x, py, Rgb565::YELLOW);
                        } else if x == 0 || x == 239 || gy == 0 || gy == 319 {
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
                let x = (240 - width(text)) / 2;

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

                flush(&mut spi, &mut cs, &mut dc, y as u16, &band).await;
            }

            rendered = Some((calibration_index, taps));
            calibration_visible = true;
        }

        // Touch input
        let (pressed, sample) = if settings.touch {
            touch.calibration_read(&mut spi, settings.touch_hz)
        } else {
            (false, None)
        };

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

            for y in (0..320).step_by(24) {
                flush(&mut spi, &mut cs, &mut dc, y, &band).await;
            }

            previous_weather = None;
            previous_clock = None;
            previous_load = None;
            previous_public = None;
            previous_local = None;
            previous_ai = None;
            previous_ha = None;
            calibration_visible = false;
        }

        let online = connected();

        if previous_online && !online {
            let mut s = public_ip.borrow_mut();
            let _ = s.receive(b"CLEAR");
            let _ = s.receive(b"LOCAL - -");
        }

        previous_online = online;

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
                    "{:02}{}{:02} {} {:02}.{:02}.{:02}",
                    dt.hour,
                    if dt.second.is_multiple_of(2) { ":" } else { " " },
                    dt.minute,
                    dt.weekday_name(),
                    dt.day,
                    dt.month,
                    dt.year % 100
                )),
                None => format(format_args!("--:-- -- --.--.--")),
            };

            label(
                &mut band,
                text.text(),
                (240 - width(text.text())) / 2,
                Rgb565::new(27, 57, 29),
            );

            flush(&mut spi, &mut cs, &mut dc, 0, &band).await;

            previous_clock = Some(now);
        }

        // Weather
        let reading = weather.get();

        if previous_weather != Some(reading) {
            band.clear();

            let (temp, pressure, humidity) = match reading {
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


            label(&mut band, temp.text(), 4, Rgb565::new(31, 45, 8));

            label(&mut band, humidity.text(),
                236 - width(humidity.text()),
                Rgb565::new(9, 48, 31));

            flush(&mut spi, &mut cs, &mut dc, 24, &band).await;

            band.clear();

            label(&mut band, pressure.text(),
                (240 - width(pressure.text())) / 2,
                Rgb565::new(13, 60, 21));

            flush(&mut spi, &mut cs, &mut dc, 48, &band).await;

            previous_weather = Some(reading);
        }

        // System load
        let fresh = stats.get().filter(|(_, t)| t.elapsed().as_secs() < 45);
        let values = fresh.map(|(v, _)| v).unwrap_or([255; 2]);
        let current = (online, values, fresh.is_some());

        if previous_load.is_none() {
            previous_ai = None;
            previous_ha = None;
        }

        if previous_load != Some(current) {
            band.clear();

            if online && fresh.is_some() {
                for (i, (center, color)) in [
                    (60, Rgb565::new(14, 49, 28)),
                    (180, Rgb565::new(17, 52, 19)),

                ].into_iter().enumerate() {
                    let text = if values[i] <= 100 {
                        format(format_args!("{}{}%", ["CPU:", "RAM:", ""][i], values[i]))
                    } else {
                        format(format_args!("--"))
                    };

                    label(
                        &mut band,
                        text.text(),
                        center - width(text.text()) / 2,
                        color,
                    );
                }
            } else {
                let (message, color) = if !online {
                    if ever_connected {
                        ("DISCONNECTED", Rgb565::RED)
                    } else {
                        ("WAITING FOR PC", Rgb565::YELLOW)
                    }
                } else {
                    ("WAITING FOR DATA", Rgb565::YELLOW)
                };

                label(
                    &mut band,
                    message,
                    (240 - width(message)) / 2,
                    color,
                );
            }

            flush(&mut spi, &mut cs, &mut dc, 72, &band).await;


            previous_load = Some(current);
        }

        let ai_report = ai_status.get();
        let ai = ai_report.map(|(s, _)| s);
        let ai_active = online && ai_report.is_some_and(
            |(s, t)| s.len != 0 && t.elapsed().as_secs() < 60
        );

        if previous_ai != Some((ai, ai_active)) {
            ai_footer(&mut spi, &mut cs, &mut dc, ai, ai_active).await;
            previous_ai = Some((ai, ai_active));
        }

        let local_state = (public_ip.borrow().local_revision, online);

        if previous_local != Some(local_state) {
            public_ip_footer(
                &mut spi, &mut cs, &mut dc, public_ip, online, true
            ).await;
            previous_local = Some(local_state);
        }

        let public_state = {
            let s = public_ip.borrow();
            (s.ready || !online).then_some((s.revision, online))
        };

        if let Some(key) = public_state
            && previous_public != Some(key) {
                public_ip_footer(&mut spi, &mut cs, &mut dc, public_ip, online, false).await;
                previous_public = Some(key);
            }

        let report = ha_status.get();
        let status = report.map(|(s, _)| s);

        let active = online && report.is_some_and(|(s, t)| s.active && t.elapsed().as_secs() < 30);

        if previous_ha != Some((status, active)) {
            home_assistant_footer(&mut spi, &mut cs, &mut dc, status, active).await;

            previous_ha = Some((status, active));
        }

        if touch_down {
            Timer::after_millis(20).await;
        } else {
            Timer::after_millis(40).await;
        }
    }
}
