use core::{cell::Cell, convert::Infallible};
use embassy_stm32::{
    gpio::Output,
    mode::Blocking,
    spi::{Spi, mode::Master},
};
use embassy_time::{Instant, Timer};
use embedded_graphics::{
    mono_font::{ascii::FONT_10X20, iso_8859_1::FONT_6X10, MonoFont, MonoTextStyle},
    pixelcolor::{Rgb565, IntoStorage},
    prelude::*,
    text::{Text, Baseline},
};

pub type Stats = Cell<Option<([u8; 3], Instant)>>;

struct Band([u8; 160 * 16 * 2]);

impl OriginDimensions for Band {
    fn size(&self) -> Size {
        Size::new(160, 16)
    }
}

impl DrawTarget for Band {
    type Color = Rgb565;
    type Error = Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Rgb565>>,
    {
        for Pixel(p, color) in pixels {
            if p.x >= 0 && p.x < 160 && p.y >= 0 && p.y < 16 {
                let i = (p.y as usize * 160 + p.x as usize) * 2;
                self.0[i..i+2]
                    .copy_from_slice(&color.into_storage().to_be_bytes());
            }
        }
        Ok(())
    }
}

type Bus<'a> = Spi<'a, Blocking, Master>;

fn command(
    spi: &mut Bus<'_>,
    cs: &mut Output<'_>,
    dc: &mut Output<'_>,
    cmd: u8,
    data: &[u8],
) {
    cs.set_low();
    dc.set_low();
    let _ = spi.blocking_write(&[cmd]);
    dc.set_high();
    let _ = spi.blocking_write(data);
    cs.set_high();
}

async fn flush(
    spi: &mut Bus<'_>,
    cs: &mut Output<'_>,
    dc: &mut Output<'_>,
    y: u8,
    band: &Band,
) {
    command(spi, cs, dc, 0x2a, &[0, 0, 0, 159]);
    command(spi, cs, dc, 0x2b, &[0, y, 0, y + 15]);
    command(spi, cs, dc, 0x2c, &band.0);

    embassy_futures::yield_now().await;
}

fn label(band: &mut Band, text: &str, x: i32, color: Rgb565) {
    let _ = Text::with_baseline(
        text, Point::new(x, 0),
        MonoTextStyle::new(&FONT_6X10, color),
        Baseline::Top,
    ).draw(band);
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
    let mut line = Line { data: [0; 32], len: 0 };
    let _ = core::fmt::write(&mut line, args);
    line
}

impl Line {
    fn text(&self) -> &str {
        core::str::from_utf8(&self.data[..self.len]).unwrap_or("")
    }
}

fn width(text: &str, font: &MonoFont<'_>) -> i32 {
    text.chars().count() as i32 *
        (font.character_size.width + font.character_spacing) as i32
}

fn paint(
    band: &mut Band,
    text: &str,
    x: i32,
    y: i32,
    font: &MonoFont<'_>,
    color: Rgb565,
) {
    let _ = Text::with_baseline(
        text, Point::new(x, y),
        MonoTextStyle::new(font, color),
        Baseline::Top,
    ).draw(band);
}

fn leap(year: u64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn date(days: u64) -> Line {
    let weekdays = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
    let months = ["JAN", "FEB", "MAR", "APR", "MAY", "JUN",
                  "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"];

    let mut year = 1970;
    let mut day = days;

    loop {
        let length = if leap(year) { 366 } else { 365 };
        if day < length { break; }
        day -= length;
        year += 1;
    }

    let lengths = [31, if leap(year) { 29 } else { 28 },
                   31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

    let mut month = 0;
    while day >= lengths[month] {
        day -= lengths[month];
        month += 1;
    }

    format(format_args!(
        "{}, {:02} {} {}",
        weekdays[((days + 4) % 7) as usize],
        day + 1, months[month], year
    ))
}

pub async fn run(
    mut spi: Bus<'_>,
    mut cs: Output<'_>,
    mut dc: Output<'_>,
    stats: &Stats,
    weather: &Cell<Option<crate::bme280::Reading>>,
    clock: &Cell<Option<(u32, Instant)>>,
    connected: impl Fn() -> bool,
) {
    command(&mut spi, &mut cs, &mut dc, 0x01, &[]);
    Timer::after_millis(150).await;
    command(&mut spi, &mut cs, &mut dc, 0x11, &[]);
    Timer::after_millis(500).await;

    let init: &[(u8, &[u8])] = &[
        (0xb1, &[1, 0x2c, 0x2d]),
        (0xb2, &[1, 0x2c, 0x2d]),
        (0xb3, &[1, 0x2c, 0x2d, 1, 0x2c, 0x2d]),
        (0xb4, &[7]),
        (0xc0, &[0xa2, 2, 0x84]),
        (0xc1, &[0xc5]),
        (0xc2, &[0x0a, 0]),
        (0xc3, &[0x8a, 0x2a]),
        (0xc4, &[0x8a, 0xee]),
        (0xc5, &[0x0e]),
        (0x20, &[]),
        (0x36, &[0x68]),
        (0x3a, &[0x05]),
        (0x13, &[]),
        (0x29, &[]),
    ];

    for (cmd, data) in init {
        command(&mut spi, &mut cs, &mut dc, *cmd, data);
    }
    Timer::after_millis(100).await;

    let mut band = Band([0; 160 * 16 * 2]);

    let mut previous_time = None;
    let mut previous_date = None;
    let mut previous_weather = None;
    let mut previous_load = None;
    let mut ever_connected = false;

    for y in (0..128).step_by(16) {
        flush(&mut spi, &mut cs, &mut dc, y, &band).await;
    }

    loop {
        let online = connected();

        if online {
            ever_connected = true;
        } else {
            stats.set(None);
        }

        let timestamp = clock.get().map(|(t, instant)| {
            t as u64 + instant.elapsed().as_secs()
        });

        // Clock
        if previous_time != Some(timestamp) {
            let time = match timestamp {
                Some(t) => format(format_args!(
                    "{:02}:{:02}:{:02}",
                    (t / 3600) % 24, (t / 60) % 60, t % 60
                )),
                None => format(format_args!("--:--:--")),
            };

            let x = (160 - width(time.text(), &FONT_10X20)) / 2;

            for y in [0u8, 16] {
                band.0.fill(0);
                paint(
                    &mut band, time.text(), x, 4 - y as i32,
                    &FONT_10X20, Rgb565::CYAN
                );
                flush(&mut spi, &mut cs, &mut dc, y, &band).await;
            }

            previous_time = Some(timestamp);
        }

        // Calendar
        let day = timestamp.map(|t| t / 86400);

        if previous_date != Some(day) {
            let text = match day {
                Some(d) => date(d),
                None => format(format_args!("---, -- --- ----")),
            };

            band.0.fill(0);
            let x = (160 - width(text.text(), &FONT_6X10)) / 2;
            paint(&mut band, text.text(), x, 0,
                &FONT_6X10, Rgb565::WHITE);

            band.0[14 * 320..15 * 320].fill(0x21);
            flush(&mut spi, &mut cs, &mut dc, 32, &band).await;

            previous_date = Some(day);
        }

        // Weather
        let reading = weather.get();

        if previous_weather != Some(reading) {
            band.0.fill(0);

            let (temp, pressure, humidity) = match reading {
                Some(r) => {
                    let t = (r.temperature.unsigned_abs() + 5) / 10;
                    let p = (r.pressure + 5) / 10;
                    let h = (r.humidity + 5) / 10;

                    (
                        format(format_args!("{}{}.{}°C",
                            if r.temperature < 0 { "-" } else { "" },
                            t / 10, t % 10)),
                        format(format_args!("{}.{} hPa", p / 10, p % 10)),
                        format(format_args!("{}.{}%", h / 10, h % 10)),
                    )
                }
                None => (
                    format(format_args!("--°C")),
                    format(format_args!("-- hPa")),
                    format(format_args!("--%")),
                ),
            };

            label(&mut band, temp.text(), 4, Rgb565::new(31, 45, 8));
            label(&mut band, pressure.text(),
                (160 - width(pressure.text(), &FONT_6X10)) / 2,
                Rgb565::new(13, 60, 21));
            label(&mut band, humidity.text(),
                156 - width(humidity.text(), &FONT_6X10),
                Rgb565::new(9, 48, 31));

            flush(&mut spi, &mut cs, &mut dc, 48, &band).await;
            previous_weather = Some(reading);
        }

        // System load
        let fresh = stats.get().filter(|(_, t)| t.elapsed().as_secs() < 5);
        let values = fresh.map(|(v, _)| v).unwrap_or([255; 3]);
        let current = (online, values, fresh.is_some());

        if previous_load != Some(current) {
            for (i, (name, color)) in [
                ("CPU", Rgb565::CYAN),
                ("RAM", Rgb565::GREEN),
                ("GPU", Rgb565::MAGENTA),
            ].into_iter().enumerate() {
                band.0.fill(0);

                if online {
                    label(&mut band, name, 4, Rgb565::WHITE);

                    let value = values[i];
                    let text = if value <= 100 {
                        format(format_args!("{}%", value))
                    } else {
                        format(format_args!("--"))
                    };

                    label(&mut band, text.text(),
                        156 - width(text.text(), &FONT_6X10), color);

                    let filled = if value <= 100 {
                        value as usize * 96 / 100
                    } else { 0 };

                    for row in 3..9 {
                        for x in 28..124 {
                            let c = if x < 28 + filled {
                                color
                            } else {
                                Rgb565::new(4, 8, 4)
                            };
                            let j = (row * 160 + x) * 2;
                            band.0[j..j+2].copy_from_slice(
                                &c.into_storage().to_be_bytes()
                            );
                        }
                    }
                }

                flush(&mut spi, &mut cs, &mut dc,
                    64 + i as u8 * 16, &band).await;
            }

            band.0.fill(0);

            let (message, color) = if !online {
                if ever_connected {
                    ("DISCONNECTED", Rgb565::RED)
                } else {
                    ("WAITING FOR PC", Rgb565::YELLOW)
                }
            } else if fresh.is_none() {
                ("WAITING FOR DATA", Rgb565::YELLOW)
            } else {
                ("", Rgb565::GREEN)
            };

            label(&mut band, message,
                (160 - width(message, &FONT_6X10)) / 2, color);

            flush(&mut spi, &mut cs, &mut dc, 112, &band).await;
            previous_load = Some(current);
        }

        Timer::after_millis(250).await;
    }
}
