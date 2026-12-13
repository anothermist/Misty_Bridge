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

            write(bus, chip, address, &data[..hex.len() / 2]).await?;
            writeln!(frame, "OK EEPROM VERIFIED").ok()?;
        }

        _ => return None,
    }

    Some((frame.data, frame.len))
}
