use core::fmt::Write;
use embassy_stm32::{
    i2c::{I2c, mode::Master},
    mode::Blocking,
};
use embassy_time::Timer;

type Bus<'a> = I2c<'a, Blocking, Master>;

// Select the actual EEPROM density before building. Do not guess from its I2C address.
const SIZE: usize = 4096;
const PAGE: usize = 32; // logical transfer/record size
const WRITE_PAGE: usize = if SIZE < 4096 { 16 } else { 32 };
const PROFILES: usize = match SIZE { 1024 => 1, 2048 => 2, 4096 => 1, 8192 | 16384 => 5, _ => 8 };
pub const ALARM_COUNT: usize = match SIZE { 1024 => 4, 2048 => 8, 4096 => 16, 8192 => 32, _ => 100 };
const REMOTE_COUNT: usize = match SIZE { 1024 => 24, 2048 => 48, 4096 => 128, 8192 => 200, 16384 => 304, _ => 1024 };
// MB03 4 KiB: system 0x0000, display 0x0080, reserve 0x00C0,
// RF 0x0200..0x0400, alarms 0x0400..0x0800, IR 0x0800..0x0C00.
const ALARM_BASE: usize = if SIZE == 4096 { 0x0400 } else { 128 + PROFILES * 64 };
const PRESSURE_BASE: usize = ALARM_BASE + ALARM_COUNT * 64 + REMOTE_COUNT * 8;
const PRESSURE_PAGES: usize = (SIZE - PRESSURE_BASE) / PAGE;
const PRESSURE_HOURS: u32 = 28;
const _: () = assert!(PRESSURE_BASE.is_multiple_of(PAGE) && PRESSURE_PAGES > 0);


fn detect(bus: &mut Bus<'_>) -> Option<u8> {
    let mut mask = 0u8;
    for address in 0x50..=0x57 {
        if bus.blocking_read(address, &mut [0]).is_ok() { mask |= 1 << (address - 0x50); }
    }
    match SIZE {
        1024 if mask == 0x0f => Some(0x50),
        1024 if mask == 0xf0 => Some(0x54),
        2048 if mask == 0xff => Some(0x50),
        4096..=65536 if mask.count_ones() == 1 => Some(0x50 + mask.trailing_zeros() as u8),
        _ => None,
    }
}

fn read(bus: &mut Bus<'_>, chip: u8, mut address: usize, mut data: &mut [u8]) -> Option<()> {
    if address.checked_add(data.len())? > SIZE { return None; }
    if SIZE >= 4096 {
        return bus.blocking_write_read(chip, &(address as u16).to_be_bytes(), data).ok();
    }
    while !data.is_empty() {
        let count = data.len().min(256 - address % 256);
        bus.blocking_write_read(chip | ((address >> 8) as u8), &[address as u8], &mut data[..count]).ok()?;
        address += count;
        data = &mut data[count..];
    }
    Some(())
}

async fn update(bus: &mut Bus<'_>, chip: u8, mut address: usize, mut data: &[u8]) -> Option<()> {
    if address.checked_add(data.len())? > SIZE {
        return None;
    }

    while !data.is_empty() {
        let count = data.len().min(WRITE_PAGE - address % WRITE_PAGE);
        let mut verify = [0u8; PAGE];

        // Read before writing to preserve EEPROM endurance.
        read(bus, chip, address, &mut verify[..count])?;

        if verify[..count] != data[..count] {
            // Trim unchanged bytes from both ends.
            let first = (0..count)
                .find(|&i| verify[i] != data[i])?;
            let last = (0..count)
                .rfind(|&i| verify[i] != data[i])? + 1;

            let target = address + first;
            let changed = &data[first..last];
            let len = changed.len();

            let mut packet = [0u8; PAGE + 2];

            if SIZE < 4096 {
                packet[0] = target as u8;
                packet[1..1 + len].copy_from_slice(changed);
                bus.blocking_write(
                    chip | ((target >> 8) as u8),
                    &packet[..len + 1],
                ).ok()?;
            } else {
                packet[..2].copy_from_slice(
                    &(target as u16).to_be_bytes()
                );
                packet[2..2 + len].copy_from_slice(changed);
                bus.blocking_write(
                    chip,
                    &packet[..len + 2],
                ).ok()?;
            }

            Timer::after_millis(10).await;

            // Verify the complete requested page segment.
            read(bus, chip, address, &mut verify[..count])?;

            if verify[..count] != data[..count] {
                return None;
            }
        }

        address += count;
        data = &data[count..];
    }

    Some(())
}

struct Frame {
    data: [u8; 137],
    len: usize,
}

impl Write for Frame {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.len + s.len();

        if end > self.data.len() {
            return Err(core::fmt::Error);
        }

        self.data[self.len..end].copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

pub async fn command(bus: &mut Bus<'_>, command: &[u8]) -> Option<([u8; 137], usize)> {
    let mut fields = core::str::from_utf8(command).ok()?.split_whitespace();

    if fields.next()? != "EEPROM" {
        return None;
    }

    let op = fields.next()?;
    let chip = detect(bus)?;
    let mut frame = Frame {
        data: [0; 137],
        len: 0,
    };

    match op {
        "INFO" => {
            if fields.next().is_some() {
                return None;
            }
            writeln!(frame, "AT24C{} 0x{chip:02X} {SIZE} bytes", SIZE / 128).ok()?;
        }

        "READ" => {
            let address =
                usize::from_str_radix(fields.next()?.trim_start_matches("0x"), 16).ok()?;

            let count: usize = fields.next()?.parse().ok()?;

            if !(1..=PAGE).contains(&count) || fields.next().is_some() {
                return None;
            }

            let mut data = [0u8; PAGE];
            read(bus, chip, address, &mut data[..count])?;

            write!(frame, "EEPROM {address:04X} ").ok()?;

            for byte in &data[..count] {
                write!(frame, "{byte:02X}").ok()?;
            }

            writeln!(frame).ok()?;
        }

        "WRITE" => return None,

        _ => return None,
    }

    Some((frame.data, frame.len))
}

const CAL_SLOTS: [usize; 2] = [128, 160]; // active display profile; other profiles reserved

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;

    for &byte in data {
        crc ^= byte as u32;

        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB88320 & 0u32.wrapping_sub(crc & 1));
        }
    }

    !crc
}

fn layout_header() -> [u8; 32] {
    let mut raw = [0u8; 32];
    raw[..4].copy_from_slice(if SIZE == 4096 { b"MB03" } else { b"MB02" });
    raw[4..8].copy_from_slice(&(SIZE as u32).to_le_bytes());
    raw[8..10].copy_from_slice(&(PROFILES as u16).to_le_bytes());
    raw[10..12].copy_from_slice(&(ALARM_COUNT as u16).to_le_bytes());
    raw[12..14].copy_from_slice(&(REMOTE_COUNT as u16).to_le_bytes());
    raw[16..20].copy_from_slice(&(PRESSURE_BASE as u32).to_le_bytes());
    let checksum = crc32(&raw[..28]);
    raw[28..32].copy_from_slice(&checksum.to_le_bytes());
    raw
}
fn map_version(bus: &mut Bus<'_>, chip: u8) -> Option<u8> {
    let mut raw = [0u8; 32];
    read(bus, chip, 0, &mut raw)?;

    let expected = layout_header();

    if raw == expected {
        return Some(if SIZE == 4096 { 3 } else { 2 });
    }

    if SIZE == 4096 {
        let mut old = expected;
        old[..4].copy_from_slice(b"MB02");
        old[8..10].copy_from_slice(&5u16.to_le_bytes());
        old[12..14].copy_from_slice(&200u16.to_le_bytes());
        let crc = crc32(&old[..28]);
        old[28..32].copy_from_slice(&crc.to_le_bytes());

        if raw == old {
            return Some(2);
        }
    }

    Some(0)
}

fn layout_valid(bus: &mut Bus<'_>, chip: u8) -> bool {
    let mut raw = [0u8; 32];
    read(bus,chip,0,&mut raw).is_some() && raw == layout_header()
}
pub fn configured_chip(bus: &mut Bus<'_>) -> Option<u8> {
    let chip = detect(bus)?;
    layout_valid(bus, chip).then_some(chip)
}

pub fn pressure_hour(dt: crate::rtc::DateTime) -> u32 {
    let year = u32::from(dt.year) - 2000;
    let month_days = [31u32,28,31,30,31,30,31,31,30,31,30,31];
    let mut days = year * 365 + year.div_ceil(4);
    for month in 1..u32::from(dt.month) {
        days += month_days[(month - 1) as usize];
        if month == 2 && year % 4 == 0 { days += 1; }
    }
    days += u32::from(dt.day) - 1;
    days * 24 + u32::from(dt.hour)
}
fn pressure_header(block: u16) -> [u8; 4] {
    let [lo, hi] = block.to_le_bytes();
    let tag = crc32(&[b'B',b'P',b'0',b'2',lo,hi]) as u16;
    let [a,b] = tag.to_le_bytes();
    [lo,hi,a,b]
}
fn pressure_block(raw: &[u8; 4], page: usize) -> Option<u16> {
    let block = u16::from_le_bytes([raw[0],raw[1]]);
    // Last hour of 2099 is below 876600; timestamps outside that epoch are invalid.
    (u32::from(block)*PRESSURE_HOURS < 876600 &&
        usize::from(block)%PRESSURE_PAGES == page && *raw == pressure_header(block)).then_some(block)
}
pub async fn record_pressure(bus: &mut Bus<'_>, hour: u32, pressure_pa: u32) -> Option<()> {
    let hpa = (pressure_pa.checked_add(50)?)/100;
    if !(850..=1103).contains(&hpa) { return Some(()); }
    let chip = configured_chip(bus)?;
    let block = u16::try_from(hour/PRESSURE_HOURS).ok()?;
    let page = usize::from(block)%PRESSURE_PAGES;
    let address = PRESSURE_BASE+page*PAGE;
    let offset = 4+(hour%PRESSURE_HOURS) as usize;
    let value = (hpa-849) as u8;
    let mut raw = [0u8;32];
    read(bus,chip,address,&mut raw)?;
    let old_header: [u8;4] = raw[..4].try_into().ok()?;
    match pressure_block(&old_header,page) {
        Some(old) if old > block => return Some(()), // clock moved backwards; preserve newer data
        Some(old) if old == block => {
            // Exactly one value per RTC hour, even after a reboot.
            if raw[offset] != 0 { return Some(()); }
            update(bus,chip,address+offset,&[value]).await?;
        }
        _ => {
            // Invalidate the previous header first. Publish the new block only
            // after its payload has been completely cleared and verified.
            update(bus,chip,address,&[0;4]).await?;
            let mut payload = [0u8;28];
            payload[offset-4] = value;
            update(bus,chip,address+4,&payload).await?;
            update(bus,chip,address,&pressure_header(block)).await?;
        }
    }
    Some(())
}

fn calibration_slot(
    bus: &mut Bus<'_>,
    chip: u8,
    slot: usize,
) -> Option<(u32, crate::calibration::Points)> {
    let mut record = [0u8; 32];
    read(bus, chip, CAL_SLOTS[slot], &mut record)?;

    if &record[..4] != b"TC01"
        || crc32(&record[..28]) != u32::from_le_bytes(record[28..32].try_into().ok()?)
    {
        return None;
    }

    let generation = u32::from_le_bytes(record[4..8].try_into().ok()?);

    let points = core::array::from_fn(|i| {
        core::array::from_fn(|axis| {
            let offset = 8 + i * 4 + axis * 2;
            u16::from_le_bytes([record[offset], record[offset + 1]])
        })
    });

    crate::calibration::valid(points).then_some((generation, points))
}

fn latest_calibration(
    bus: &mut Bus<'_>,
    chip: u8,
) -> Option<(usize, u32, crate::calibration::Points)> {
    let a = calibration_slot(bus, chip, 0);
    let b = calibration_slot(bus, chip, 1);

    match (a, b) {
        (Some((ga, pa)), Some((gb, pb))) => {
            if (gb.wrapping_sub(ga) as i32) > 0 {
                Some((1, gb, pb))
            } else {
                Some((0, ga, pa))
            }
        }
        (Some((g, p)), None) => Some((0, g, p)),
        (None, Some((g, p))) => Some((1, g, p)),
        _ => None,
    }
}

pub fn load_calibration(bus: &mut Bus<'_>) -> Option<crate::calibration::Points> {
    let chip = configured_chip(bus)?;
    latest_calibration(bus, chip).map(|(_, _, points)| points)
}

pub async fn save_calibration(bus: &mut Bus<'_>, points: crate::calibration::Points) -> Option<()> {
    if !crate::calibration::valid(points) {
        return None;
    }

    let chip = configured_chip(bus)?;

    let (slot, generation) = latest_calibration(bus, chip)
        .map_or((0, 1), |(slot, generation, _)| {
            (1 - slot, generation.wrapping_add(1))
        });

    let mut record = [0u8; 32];

    record[..4].copy_from_slice(b"TC01");
    record[4..8].copy_from_slice(&generation.to_le_bytes());

    for (i, point) in points.iter().flatten().enumerate() {
        let offset = 8 + i * 2;
        record[offset..offset + 2].copy_from_slice(&point.to_le_bytes());
    }

    let checksum = crc32(&record[..28]);
    record[28..32].copy_from_slice(&checksum.to_le_bytes());

    update(bus, chip, CAL_SLOTS[slot], &record).await?;

    (calibration_slot(bus, chip, slot) == Some((generation, points))).then_some(())
}

// System pages 0x0040 and 0x0060: persistent peripheral configuration.
const PERIPHERAL_SLOTS: [usize; 2] = [64, 96];

type PeripheralSettings = crate::display_profile::Settings;

fn peripheral_slot(bus: &mut Bus<'_>, chip: u8, slot: usize) -> Option<(u32, PeripheralSettings)> {
    let mut raw = [0u8; PAGE];
    read(bus, chip, PERIPHERAL_SLOTS[slot], &mut raw)?;
    if &raw[..4] != b"DP01" || crc32(&raw[..28]) != u32::from_le_bytes(raw[28..32].try_into().ok()?)
        || raw[8] > 1 || raw[9] > 1 { return None; }
    let settings = PeripheralSettings {
        display: raw[8] == 1, touch: raw[9] == 1,
        lcd_hz: u32::from_le_bytes(raw[12..16].try_into().ok()?),
        touch_hz: u32::from_le_bytes(raw[16..20].try_into().ok()?),
    };
    settings.valid().then_some((u32::from_le_bytes(raw[4..8].try_into().ok()?), settings))
}

fn peripheral_latest(bus: &mut Bus<'_>, chip: u8) -> Option<(usize, u32, PeripheralSettings)> {
    match (peripheral_slot(bus, chip, 0), peripheral_slot(bus, chip, 1)) {
        (Some((a, x)), Some((b, y))) => {
            if (b.wrapping_sub(a) as i32) > 0 { Some((1, b, y)) } else { Some((0, a, x)) }
        }
        (Some((a, x)), None) => Some((0, a, x)),
        (None, Some((b, y))) => Some((1, b, y)),
        _ => None,
    }
}

pub fn load_peripherals(bus: &mut Bus<'_>) -> PeripheralSettings {
    configured_chip(bus).and_then(|chip| peripheral_latest(bus, chip))
        .map_or(PeripheralSettings::DEFAULT, |(_, _, settings)| settings)
}

pub async fn save_peripherals(bus: &mut Bus<'_>, settings: PeripheralSettings) -> Option<()> {
    if !settings.valid() { return None; }
    let chip = configured_chip(bus)?;
    let (slot, generation) = if let Some((old, generation, previous)) = peripheral_latest(bus, chip) {
        if previous == settings { return Some(()); }
        (1 - old, generation.wrapping_add(1))
    } else {
        // Never overwrite unknown system data. A failed first write requires recovery.
        for address in PERIPHERAL_SLOTS {
            let mut raw = [0u8; PAGE];
            read(bus, chip, address, &mut raw)?;
            if !raw.iter().all(|&b| b == 0) && !raw.iter().all(|&b| b == 0xff) { return None; }
        }
        (0, 1)
    };
    let mut raw = [0u8; PAGE];
    raw[..4].copy_from_slice(b"DP01");
    raw[4..8].copy_from_slice(&generation.to_le_bytes());
    raw[8] = u8::from(settings.display);
    raw[9] = u8::from(settings.touch);
    raw[12..16].copy_from_slice(&settings.lcd_hz.to_le_bytes());
    raw[16..20].copy_from_slice(&settings.touch_hz.to_le_bytes());
    let crc = crc32(&raw[..28]);
    raw[28..32].copy_from_slice(&crc.to_le_bytes());
    update(bus, chip, PERIPHERAL_SLOTS[slot], &raw).await?;
    (peripheral_slot(bus, chip, slot) == Some((generation, settings))).then_some(())
}

const COLOR_ADDRESS: usize = 32;

pub fn load_color(bus: &mut Bus<'_>) -> Option<u32> {
    let chip = configured_chip(bus)?;
    let mut record = [0u8; 12];

    read(bus, chip, COLOR_ADDRESS, &mut record)?;

    if &record[..4] != b"DC01"
        || crc32(&record[..8]) != u32::from_le_bytes(record[8..12].try_into().ok()?)
    {
        return None;
    }

    let color = u32::from_le_bytes(record[4..8].try_into().ok()?);
    (color <= 0xFFFFFF).then_some(color)
}

pub async fn save_color(bus: &mut Bus<'_>, color: u32) -> Option<()> {
    if color > 0xFFFFFF {
        return None;
    }

    if load_color(bus) == Some(color) {
        return Some(());
    }

    let chip = configured_chip(bus)?;
    let mut record = [0u8; 12];

    record[..4].copy_from_slice(b"DC01");
    record[4..8].copy_from_slice(&color.to_le_bytes());

    let checksum = crc32(&record[..8]);
    record[8..12].copy_from_slice(&checksum.to_le_bytes());

    update(bus, chip, COLOR_ADDRESS, &record).await?;

    (load_color(bus) == Some(color)).then_some(())
}

pub fn color_frame(color: u32) -> ([u8; 137], usize) {
    let mut frame = Frame {
        data: [0; 137],
        len: 0,
    };

    let _ = writeln!(frame, "DISPLAY COLOR {color:06X}");
    (frame.data, frame.len)
}


// Two independently verified 32-byte pages per alarm. The layout defines capacity.

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Alarm {
    // 0 = empty, 1 = disabled, 2 = enabled.
    state: u8,
    repeat: u8,
    hour: u8,
    minute: u8,
    date: u32,
    pub duration: u16,
    pub count: u8,
    pub output: u8, // 0 = Both, 1 = PC, 2 = MC
    last_run: u32,
}

impl Alarm {
    const EMPTY: Self = Self {
        state: 0, repeat: 1, hour: 0, minute: 0,
        date: 0, duration: 500, count: 1, output: 0, last_run: 0,
    };

    fn valid(self) -> bool {
        self.state <= 2 && self.repeat <= 10 && self.hour < 24 && self.minute < 60
            && self.output <= 2 && valid_beep(self.duration, self.count)
            && (valid_alarm_date(self.date) || (self.repeat != 0 && self.date == 0))
            && (self.last_run == 0 || valid_alarm_date(self.last_run))
    }

    pub fn due(self, dt: crate::rtc::DateTime) -> bool {
        let day = alarm_day(dt);
        if self.state != 2 || self.hour != dt.hour || self.minute != dt.minute
            || self.last_run >= day || (self.date != 0 && day < self.date) {
            return false;
        }
        let weekday = match dt.weekday_name() {
            "Mo" => 0, "Tu" => 1, "We" => 2, "Th" => 3,
            "Fr" => 4, "Sa" => 5, _ => 6,
        };
        match self.repeat {
            0 => self.date == day,
            1 => true,
            2 => weekday < 5,
            3 => weekday >= 5,
            4..=10 => self.repeat - 4 == weekday,
            _ => false,
        }
    }

    pub fn fired(mut self, dt: crate::rtc::DateTime) -> Self {
        self.last_run = alarm_day(dt);
        if self.repeat == 0 { self.state = 1; }
        self
    }
}

fn alarm_day(dt: crate::rtc::DateTime) -> u32 {
    u32::from(dt.year) * 10000 + u32::from(dt.month) * 100 + u32::from(dt.day)
}

fn valid_alarm_date(date: u32) -> bool {
    let year = date / 10000;
    let month = date / 100 % 100;
    let day = date % 100;
    let days = match month {
        2 if year.is_multiple_of(4) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => 0,
    };
    (2000..=2099).contains(&year) && (1..=days).contains(&day)
}

fn alarm_address(index: usize, copy: usize) -> usize {
    ALARM_BASE + (index * 2 + copy) * PAGE
}

fn decode_alarm(raw: &[u8; 32]) -> Option<(u32, Alarm)> {
    if &raw[..4] != b"AL01" || crc32(&raw[..28]) != u32::from_le_bytes(raw[28..32].try_into().ok()?) {
        return None;
    }
    let a = Alarm {
        state: raw[8], repeat: raw[9], hour: raw[10], minute: raw[11],
        date: u32::from_le_bytes(raw[12..16].try_into().ok()?),
        duration: u16::from_le_bytes(raw[16..18].try_into().ok()?),
        count: raw[18], output: raw[19], last_run: u32::from_le_bytes(raw[20..24].try_into().ok()?),
    };
    a.valid().then_some((u32::from_le_bytes(raw[4..8].try_into().ok()?), a))
}

fn alarm_latest(bus: &mut Bus<'_>, chip: u8, index: usize) -> Option<(usize, u32, Alarm)> {
    if index >= ALARM_COUNT { return None; }
    let mut a = [0u8; 32];
    let mut b = [0u8; 32];
    read(bus, chip, alarm_address(index, 0), &mut a)?;
    read(bus, chip, alarm_address(index, 1), &mut b)?;
    match (decode_alarm(&a), decode_alarm(&b)) {
        (Some((ga, aa)), Some((gb, ab))) => {
            if (gb.wrapping_sub(ga) as i32) > 0 { Some((1, gb, ab)) }
            else { Some((0, ga, aa)) }
        }
        (Some((g, a)), None) => Some((0, g, a)),
        (None, Some((g, a))) => Some((1, g, a)),
        (None, None) if [a, b].iter().all(|page| {
            page.iter().all(|&v| v == 0) || page.iter().all(|&v| v == 0xff)
        }) => Some((1, 0, Alarm::EMPTY)),
        // Never initialize a region containing unrecognized data.
        _ => None,
    }
}

pub fn alarm_at(bus: &mut Bus<'_>, chip: u8, index: usize) -> Option<Alarm> {
    alarm_latest(bus,chip,index).map(|(_,_,a)| a)
}
pub async fn save_alarm(bus: &mut Bus<'_>, chip: u8, index: usize, alarm: Alarm) -> Option<()> {
    if !alarm.valid() { return None; }
    let (copy, generation, previous) = alarm_latest(bus, chip, index)?;
    if previous == alarm { return Some(()); }
    let mut raw = [0u8; 32];
    let generation = generation.wrapping_add(1);
    raw[..4].copy_from_slice(b"AL01");
    raw[4..8].copy_from_slice(&generation.to_le_bytes());
    raw[8..12].copy_from_slice(&[alarm.state, alarm.repeat, alarm.hour, alarm.minute]);
    raw[12..16].copy_from_slice(&alarm.date.to_le_bytes());
    raw[16..18].copy_from_slice(&alarm.duration.to_le_bytes());
    raw[18] = alarm.count;
    raw[19] = alarm.output;
    raw[20..24].copy_from_slice(&alarm.last_run.to_le_bytes());
    let checksum = crc32(&raw[..28]);
    raw[28..32].copy_from_slice(&checksum.to_le_bytes());
    let addr = alarm_address(index, 1 - copy);
    update(bus, chip, addr, &raw).await?;
    let mut verify = [0u8; 32];
    read(bus, chip, addr, &mut verify)?;
    (decode_alarm(&verify) == Some((generation, alarm))).then_some(())
}

fn valid_beep(duration: u16, count: u8) -> bool {
    (50..=5000).contains(&duration) && (1..=120).contains(&count)
        && (u32::from(duration) + 250) * u32::from(count) <= 65250
}

pub fn parse_beep(command: &[u8]) -> Option<(u16, u8, u8)> {
    let mut f = core::str::from_utf8(command).ok()?.split_whitespace();
    let duration: u16 = f.next()?.parse().ok()?;
    let count: u8 = f.next()?.parse().ok()?;
    let output: u8 = match f.next() { Some(v) => v.parse().ok()?, None => 0 };
    (valid_beep(duration, count) && output <= 2
        && f.next().is_none()).then_some((duration, count, output))
}

async fn alarm_command_inner(
    bus: &mut Bus<'_>, command: &[u8],
) -> Option<([u8; 137], usize)> {
    let mut f = core::str::from_utf8(command).ok()?.split_whitespace();
    if f.next()? != "ALARM" { return None; }
    let op = f.next()?;
    let mut frame = Frame { data: [0; 137], len: 0 };
    if op == "INFO" {
        if f.next().is_some() { return None; }
        let chip = configured_chip(bus)?;
        let mut available = 0usize;
        for index in 0..ALARM_COUNT {
            if alarm_at(bus,chip,index).is_some() { available += 1; }
            Timer::after_millis(1).await;
        }
        writeln!(frame, "ALARM INFO {available}/{ALARM_COUNT} EEPROM").ok()?;
        return Some((frame.data, frame.len));
    }
    let number: usize = f.next()?.parse().ok()?;
    let index = number.checked_sub(1)?;
    let chip = configured_chip(bus)?;
    let (_, _, mut alarm) = alarm_latest(bus, chip, index)?;
    match op {
        "GET" => {},
        "SET" | "PUT" | "CREATE" => {
            if op == "CREATE" && alarm.state != 0 { return None; }
            if op == "PUT" && alarm.state == 0 { return None; }
            let state = if op == "SET" { 2 } else {
                match f.next()? { "0" => 1, "1" => 2, _ => return None }
            };
            let hour = f.next()?.parse().ok()?;
            let minute = f.next()?.parse().ok()?;
            let repeat = f.next()?.parse().ok()?;
            let date = f.next()?.parse().ok()?;
            let duration = f.next()?.parse().ok()?;
            let count = f.next()?.parse().ok()?;
            let output: u8 = match f.next() { Some(v) => v.parse().ok()?, None => 0 };
            let last_run = if alarm.state != 0 && (alarm.hour, alarm.minute, alarm.repeat, alarm.date)
                == (hour, minute, repeat, date) { alarm.last_run } else { 0 };
            alarm = Alarm { state, repeat, hour, minute, date, duration, count, output, last_run };
            if op == "CREATE" {
                for i in 0..ALARM_COUNT {
                    if alarm_at(bus,chip,i).is_some_and(|a|
                        a.state != 0 && (a.repeat,a.hour,a.minute,a.date,a.duration,a.count,a.output)
                            == (repeat,hour,minute,date,duration,count,output)) { return None; }
                    Timer::after_millis(1).await;
                }
            }
        }
        "ENABLE" => {
            if alarm.state == 0 { return None; }
            alarm.state = match f.next()? { "0" => 1, "1" => 2, _ => return None };
        }
        "REMOVE" => { alarm = Alarm::EMPTY; }
        _ => return None,
    }
    if f.next().is_some() { return None; }
    if op != "GET" { save_alarm(bus, chip, index, alarm).await?; }
    if alarm.state == 0 {
        writeln!(frame, "ALARM {number} EMPTY").ok()?;
    } else {
        writeln!(frame, "ALARM {number} {} {:02} {:02} {} {} {} {} {} {}",
            u8::from(alarm.state == 2), alarm.hour, alarm.minute,
            alarm.repeat, alarm.date, alarm.duration, alarm.count, alarm.last_run, alarm.output).ok()?;
    }
    Some((frame.data, frame.len))
}

// Tagged requests keep console replies and delayed USB replies separate from UI transactions.
pub async fn alarm_command(
    bus: &mut Bus<'_>, command: &[u8],
) -> Option<([u8; 137], usize)> {
    let text = core::str::from_utf8(command).ok()?;
    let Some(rest) = text.strip_prefix("ALARM RPC ") else {
        return alarm_command_inner(bus, command).await;
    };
    let (token, request) = rest.split_once(' ')?;
    let token: u32 = token.parse().ok()?;
    let mut frame = Frame { data: [0; 137], len: 0 };
    write!(frame, "AR {token} ").ok()?;
    if request == "CAPACITY" {
        if configured_chip(bus).is_some() { writeln!(frame,"{ALARM_COUNT}").ok()?; }
        else { writeln!(frame,"ERR").ok()?; }
    } else if let Some(half) = request.strip_prefix("LIST ") {
        if let Ok(half) = half.parse::<usize>()
            && half < ALARM_COUNT / 4 {
                let chip = configured_chip(bus)?;
                // 4 records of 8 bytes; state 0 = empty, FF = unavailable.
                for index in half*4..half*4+4 {
                    let mut raw = [0u8; 8];
                    if let Some(a) = alarm_at(bus,chip,index) {
                        raw[0] = (a.output << 6) | (a.state << 4) | a.repeat;
                        raw[1] = a.hour;
                        raw[2] = a.minute;
                        let date = if a.date == 0 { 0 } else {
                            (((a.date / 10000 - 2000) << 9)
                                | ((a.date / 100 % 100) << 5) | (a.date % 100)) as u16
                        };
                        raw[3..5].copy_from_slice(&date.to_le_bytes());
                        raw[5..7].copy_from_slice(&a.duration.to_le_bytes());
                        raw[7] = a.count;
                    } else { raw[0] = 0xff; }
                    for byte in raw { write!(frame, "{byte:02X}").ok()?; }
                }
                writeln!(frame).ok()?;
                return Some((frame.data, frame.len));
            }
        writeln!(frame, "ERR").ok()?;
    } else {
        let mut inner = Frame { data: [0; 137], len: 0 };
        write!(inner, "ALARM {request}").ok()?;
        let result = alarm_command_inner(bus, &inner.data[..inner.len]).await;
        writeln!(frame, "{}", if result.is_some() { "OK" } else { "ERR" }).ok()?;
    }
    Some((frame.data, frame.len))
}


pub fn transfer_op(command: &[u8]) -> Option<&str> {
    let mut f = core::str::from_utf8(command).ok()?.split_whitespace();
    if f.next()? != "ALARM" || f.next()? != "RPC" { return None; }
    let _: u32 = f.next()?.parse().ok()?;
    let op = f.next()?;
    matches!(op, "EINFO" | "ELOCK" | "EREAD" | "EWRITE" | "EEND").then_some(op)
}

pub struct TransferReply {
    pub frame: ([u8; 137], usize),
    pub release: bool,
}

pub async fn transfer_command(
    bus: &mut Bus<'_>, command: &[u8],
    lease: &core::cell::Cell<Option<(embassy_time::Instant, u8, bool)>>,
    calibration_busy: bool,
) -> Option<TransferReply> {
    use embassy_time::{Duration, Instant};
    let mut f = core::str::from_utf8(command).ok()?.split_whitespace();
    f.next()?; f.next()?;
    let token: u32 = f.next()?.parse().ok()?;
    let op = f.next()?;
    let mut frame = Frame { data: [0; 137], len: 0 };
    write!(frame, "AR {token} ").ok()?;
    let prefix = frame.len;
    let result = async {
        if op == "EEND" {
            if f.next().is_some() || lease.get().is_none() { return None; }
            // Caller reloads all cached records before releasing the lease.
            writeln!(frame, "OK").ok()?;
            return Some(());
        }
        if op == "EINFO" {
            if f.next().is_some() { return None; }
            let chip = detect(bus)?;
            let map = map_version(bus, chip)?;
            let initialized = map == if SIZE == 4096 { 3 } else { 2 };
                // System, Display, Reserved, RF, Schedules, IR, Barograph.
                let mut used = [0usize; 7];
                if initialized {
                    used[0] = PAGE;
                    if peripheral_latest(bus, chip).is_some() { used[0] += 2 * PAGE; }
                    let mut color = [0u8; 12];
                    read(bus, chip, COLOR_ADDRESS, &mut color)?;
                    if &color[..4] == b"DC01"
                        && crc32(&color[..8]) == u32::from_le_bytes(color[8..12].try_into().ok()?)
                        && u32::from_le_bytes(color[4..8].try_into().ok()?) <= 0xFFFFFF {
                        used[0] += PAGE;
                    }
                    if latest_calibration(bus, chip).is_some() { used[1] = 2 * PAGE; }
                    for index in 0..ALARM_COUNT {
                        if alarm_latest(bus, chip, index).is_some_and(|(_, _, a)| a.state != 0) {
                            used[4] += 2 * PAGE;
                        }
                        Timer::after_millis(1).await;
                    }
                    let mut header = [0u8; 4];
                    for page in 0..PRESSURE_PAGES {
                        read(bus, chip, PRESSURE_BASE + page * PAGE, &mut header)?;
                        if pressure_block(&header, page).is_some() { used[6] += PAGE; }
                        Timer::after_millis(1).await;
                    }
                    if SIZE == 4096 && map == 3 {
                        let mut raw = [0u8; PAGE];
                        for (index, start, end) in [(2usize, 0x00C0usize, 0x0200usize),
                            (3, 0x0200, 0x0400), (5, 0x0800, 0x0C00)] {
                            for address in (start..end).step_by(PAGE) {
                                read(bus, chip, address, &mut raw)?;
                                if !raw.iter().all(|&b| b == 0) && !raw.iter().all(|&b| b == 0xff) {
                                    used[index] += PAGE;
                                }
                                Timer::after_millis(1).await;
                            }
                        }
                    }
                }
                let total: usize = used.iter().sum();
                write!(frame, "0x{chip:02X} {total} {SIZE} {map}").ok()?;
                if initialized && SIZE == 4096 && map == 3 {
                    for value in used { write!(frame, " {value}").ok()?; }
                }
                writeln!(frame).ok()?;
                return Some(());
        }
        if op == "ELOCK" {
            if f.next().is_some() || lease.get().is_some() || calibration_busy { return None; }
            let chip = detect(bus)?;
            lease.set(Some((Instant::now() + Duration::from_secs(8), chip, false)));
            writeln!(frame, "OK").ok()?;
            return Some(());
        }
        let (until, chip, mut dirty) = lease.get()?;
        if Instant::now() >= until { return None; }
        let address: usize = usize::from_str_radix(f.next()?,16).ok()?;
        if !address.is_multiple_of(PAGE) || address >= SIZE { return None; }
        let mut data = [0u8; PAGE];
        match op {
            "EREAD" => {
                if f.next().is_some() { return None; }
                read(bus,chip,address,&mut data)?;
                for byte in data { write!(frame,"{byte:02X}").ok()?; }
                writeln!(frame).ok()?;
            }
            "EWRITE" => {
                let hex = f.next()?;
                if hex.len() != PAGE*2 || !hex.is_ascii() || f.next().is_some() { return None; }
                for (i, byte) in data.iter_mut().enumerate() {
                    *byte = u8::from_str_radix(&hex[i*2..i*2+2],16).ok()?;
                }
                let mut old = [0u8; PAGE];
                read(bus,chip,address,&mut old)?;
                if old != data {
                    // A failed write may have modified the chip as well.
                    dirty = true;
                    lease.set(Some((Instant::now() + Duration::from_secs(8), chip, dirty)));
                    update(bus,chip,address,&data).await?;
                }
                writeln!(frame,"OK").ok()?;
            }
            _ => return None,
        }
        lease.set(Some((Instant::now() + Duration::from_secs(8), chip, dirty)));
        Some(())
    }.await;
    if result.is_none() {
        frame.len = prefix;
        writeln!(frame,"ERR").ok()?;
    }
    Some(TransferReply { frame: (frame.data,frame.len), release: result.is_some() && op == "EEND" })
}
