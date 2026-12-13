use embassy_stm32::{
    i2c::{I2c, mode::Master},
    mode::Blocking,
};

type Bus<'a> = I2c<'a, Blocking, Master>;

const ADDRESS: u8 = 0x68;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl DateTime {
    fn valid(self) -> bool {
        let days = match self.month {
            2 if self.year.is_multiple_of(4) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            _ => 0,
        };

        (2000..=2099).contains(&self.year)
            && (1..=days).contains(&self.day)
            && self.hour < 24
            && self.minute < 60
            && self.second < 60
    }

    fn weekday(self) -> usize {
        let offsets = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
        let y = self.year as usize - usize::from(self.month < 3);

        (y + y / 4 - y / 100 + y / 400 + offsets[self.month as usize - 1] + self.day as usize) % 7
    }

    pub fn weekday_name(self) -> &'static str {
        ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][self.weekday()]
    }
}

fn bcd(n: u8) -> u8 {
    ((n / 10) << 4) | (n % 10)
}

fn decimal(n: u8) -> Option<u8> {
    let high = n >> 4;
    let low = n & 15;
    (high < 10 && low < 10).then_some(high * 10 + low)
}

pub fn present(bus: &mut Bus<'_>) -> bool {
    bus.blocking_write_read(ADDRESS, &[0x0f], &mut [0]).is_ok()
}

pub fn read(bus: &mut Bus<'_>) -> Option<DateTime> {
    let mut r = [0u8; 16];

    bus.blocking_write_read(ADDRESS, &[0], &mut r).ok()?;

    if r[15] & 0x80 != 0 || r[5] & 0x80 != 0 {
        return None;
    }

    let hour = if r[2] & 0x40 != 0 {
        decimal(r[2] & 0x1f)? % 12 + if r[2] & 0x20 != 0 { 12 } else { 0 }
    } else {
        decimal(r[2] & 0x3f)?
    };

    let dt = DateTime {
        year: 2000 + decimal(r[6])? as u16,
        month: decimal(r[5] & 0x1f)?,
        day: decimal(r[4] & 0x3f)?,
        hour,
        minute: decimal(r[1] & 0x7f)?,
        second: decimal(r[0] & 0x7f)?,
    };

    dt.valid().then_some(dt)
}

pub fn parse(data: &[u8]) -> Option<DateTime> {
    let mut fields = core::str::from_utf8(data).ok()?.split_whitespace();

    let dt = DateTime {
        year: fields.next()?.parse().ok()?,
        month: fields.next()?.parse().ok()?,
        day: fields.next()?.parse().ok()?,
        hour: fields.next()?.parse().ok()?,
        minute: fields.next()?.parse().ok()?,
        second: fields.next()?.parse().ok()?,
    };

    (dt.valid() && fields.next().is_none()).then_some(dt)
}

pub fn set(bus: &mut Bus<'_>, dt: DateTime) -> Option<()> {
    if !dt.valid() {
        return None;
    }

    let mut control = [0u8; 2];
    bus.blocking_write_read(ADDRESS, &[0x0e], &mut control)
        .ok()?;

    bus.blocking_write(ADDRESS, &[0x0e, control[0] & 0x7f])
        .ok()?;

    bus.blocking_write(
        ADDRESS,
        &[
            0,
            bcd(dt.second),
            bcd(dt.minute),
            bcd(dt.hour),
            ((dt.weekday() + 6) % 7 + 1) as u8,
            bcd(dt.day),
            bcd(dt.month),
            bcd((dt.year - 2000) as u8),
        ],
    )
    .ok()?;

    bus.blocking_write(ADDRESS, &[0x0f, (control[1] & 0x08) | 3])
        .ok()?;
    Some(())
}

pub fn frame(dt: DateTime) -> ([u8; 137], usize) {
    let mut data = [0u8; 137];
    let mut line = *b"RTC DATA 0000-00-00 00:00:00 Sun\n";

    for (offset, value) in [
        (9, (dt.year / 100) as u8),
        (11, (dt.year % 100) as u8),
        (14, dt.month),
        (17, dt.day),
        (20, dt.hour),
        (23, dt.minute),
        (26, dt.second),
    ] {
        line[offset] = b'0' + value / 10;
        line[offset + 1] = b'0' + value % 10;
    }

    line[29..32].copy_from_slice(dt.weekday_name().as_bytes());
    data[..line.len()].copy_from_slice(&line);

    (data, line.len())
}
