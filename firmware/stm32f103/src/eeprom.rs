use core::fmt::Write;
use embassy_stm32::{
    i2c::{I2c, mode::Master},
    mode::Blocking,
};
use embassy_time::Timer;

type Bus<'a> = I2c<'a, Blocking, Master>;

const SIZE: usize = 4096;
const PAGE: usize = 32;

fn detect(bus: &mut Bus<'_>) -> Option<u8> {
    let mut found = None;

    for address in 0x50..=0x57 {
        if bus.blocking_read(address, &mut [0]).is_ok() {
            if found.is_some() {
                return None;
            }
            found = Some(address);
        }
    }

    found
}

fn read(bus: &mut Bus<'_>, chip: u8, address: usize, data: &mut [u8]) -> Option<()> {
    if address.checked_add(data.len())? > SIZE {
        return None;
    }

    bus.blocking_write_read(chip, &(address as u16).to_be_bytes(), data)
        .ok()
}

async fn write(bus: &mut Bus<'_>, chip: u8, mut address: usize, mut data: &[u8]) -> Option<()> {
    if address.checked_add(data.len())? > SIZE {
        return None;
    }

    while !data.is_empty() {
        let count = data.len().min(PAGE - address % PAGE);
        let mut packet = [0u8; PAGE + 2];

        packet[..2].copy_from_slice(&(address as u16).to_be_bytes());
        packet[2..2 + count].copy_from_slice(&data[..count]);

        bus.blocking_write(chip, &packet[..count + 2]).ok()?;
        Timer::after_millis(10).await;

        let mut verify = [0u8; PAGE];
        read(bus, chip, address, &mut verify[..count])?;

        if verify[..count] != data[..count] {
            return None;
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
            writeln!(frame, "AT24C32 0x{chip:02X} 4096 bytes").ok()?;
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

        "WRITE" => {
            let address =
                usize::from_str_radix(fields.next()?.trim_start_matches("0x"), 16).ok()?;

            let hex = fields.next()?.as_bytes();

            if hex.is_empty()
                || hex.len() > PAGE * 2
                || !hex.len().is_multiple_of(2)
                || fields.next().is_some()
            {
                return None;
            }

            let mut data = [0u8; PAGE];

            for (i, pair) in hex.chunks_exact(2).enumerate() {
                data[i] = u8::from_str_radix(core::str::from_utf8(pair).ok()?, 16).ok()?;
            }

            if address.checked_add(hex.len() / 2)? > COLOR_ADDRESS {
                return None;
            }

            write(bus, chip, address, &data[..hex.len() / 2]).await?;
            writeln!(frame, "OK EEPROM VERIFIED").ok()?;
        }

        _ => return None,
    }

    Some((frame.data, frame.len))
}

const CAL_SLOTS: [usize; 2] = [0x0FC0, 0x0FE0];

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
    let chip = detect(bus)?;
    latest_calibration(bus, chip).map(|(_, _, points)| points)
}

pub async fn save_calibration(bus: &mut Bus<'_>, points: crate::calibration::Points) -> Option<()> {
    if !crate::calibration::valid(points) {
        return None;
    }

    let chip = detect(bus)?;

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

    write(bus, chip, CAL_SLOTS[slot], &record).await?;

    (calibration_slot(bus, chip, slot) == Some((generation, points))).then_some(())
}

const COLOR_ADDRESS: usize = 0x0FA0;

pub fn load_color(bus: &mut Bus<'_>) -> Option<u32> {
    let chip = detect(bus)?;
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

    let chip = detect(bus)?;
    let mut record = [0u8; 12];

    record[..4].copy_from_slice(b"DC01");
    record[4..8].copy_from_slice(&color.to_le_bytes());

    let checksum = crc32(&record[..8]);
    record[8..12].copy_from_slice(&checksum.to_le_bytes());

    write(bus, chip, COLOR_ADDRESS, &record).await?;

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
