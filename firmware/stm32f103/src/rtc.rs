#[cfg(not(test))]
use embassy_stm32::{
    i2c::{I2c, mode::Master},
    mode::Blocking,
};

#[cfg(not(test))]
type Bus<'a> = I2c<'a, Blocking, Master>;

#[cfg(not(test))]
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
        ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"][self.weekday()]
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

#[cfg(not(test))]
pub fn present(bus: &mut Bus<'_>) -> bool {
    bus.blocking_write_read(ADDRESS, &[0x0f], &mut [0]).is_ok()
}

#[cfg(not(test))]
pub fn read(bus: &mut Bus<'_>) -> Option<DateTime> {
    let mut r = [0u8; 16];

    bus.blocking_write_read(ADDRESS, &[0], &mut r).ok()?;

    decode(&r)
}

fn decode(r: &[u8; 16]) -> Option<DateTime> {
    // Reject oscillator stop, unsupported century and reserved time bits.
    if r[15] & 0x80 != 0 || r[5] & 0xe0 != 0 || r[4] & 0xc0 != 0 || (r[0] | r[1] | r[2]) & 0x80 != 0
    {
        return None;
    }

    let hour = if r[2] & 0x40 != 0 {
        let h = decimal(r[2] & 0x1f)?;
        if !(1..=12).contains(&h) {
            return None;
        }
        h % 12 + if r[2] & 0x20 != 0 { 12 } else { 0 }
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

#[cfg(not(test))]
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

    // The LCD and alarm logic use two-letter names. The wire field is three bytes.
    const DAYS: [&[u8; 3]; 7] = [b"Sun", b"Mon", b"Tue", b"Wed", b"Thu", b"Fri", b"Sat"];
    line[29..32].copy_from_slice(DAYS[dt.weekday()]);
    data[..line.len()].copy_from_slice(&line);

    (data, line.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wire_width_and_alarm_days() {
        for (i, day) in ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"]
            .iter()
            .enumerate()
        {
            let text = format!("2024 03 {:02} 04 05 06", i + 3);
            let dt = parse(text.as_bytes()).unwrap();
            let (data, len) = frame(dt);
            let expected = format!("RTC DATA 2024-03-{:02} 04:05:06 {day}\n", i + 3);
            assert_eq!(&data[..len], expected.as_bytes());
            assert_eq!(dt.weekday_name(), &day[..2]);
        }
    }
    #[test]
    fn registers_and_hour_boundaries() {
        let mut raw = [0u8; 16];
        raw[4..7].copy_from_slice(&[0x29, 0x02, 0x24]);
        for (hour, expected) in [(0x52, 0), (0x72, 12), (0x61, 13), (0x71, 23), (0x23, 23)] {
            raw[2] = hour;
            assert_eq!(decode(&raw).unwrap().hour, expected);
        }
        for h in [0x40, 0x53, 0x60, 0x73, 0x24, 0x2a, 0x81] {
            raw[2] = h;
            assert!(decode(&raw).is_none());
        }
        raw[2] = 0;
        for (index, value) in [(0, 0x60), (1, 0x6a), (5, 0x82), (6, 0x23), (15, 0x80)] {
            let mut bad = raw;
            bad[index] = value;
            assert!(decode(&bad).is_none());
        }
    }
}
