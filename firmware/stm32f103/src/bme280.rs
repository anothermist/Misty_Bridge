use core::fmt::{self, Write};
use embassy_stm32::{
    i2c::{I2c, mode::Master},
    mode::Blocking,
};
use embassy_time::Timer;

type Bus<'a> = I2c<'a, Blocking, Master>;

fn unsigned(b: &[u8], n: usize) -> i64 {
    u16::from_le_bytes([b[n], b[n + 1]]) as i64
}

fn signed(b: &[u8], n: usize) -> i64 {
    i16::from_le_bytes([b[n], b[n + 1]]) as i64
}

fn raw20(b: &[u8]) -> i64 {
    ((b[0] as i64) << 12)
        | ((b[1] as i64) << 4)
        | ((b[2] as i64) >> 4)
}

struct Frame {
    data: [u8; 137],
    len: usize,
}

impl Write for Frame {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let end = self.len + s.len();

        if end > self.data.len() {
            return Err(fmt::Error);
        }

        self.data[self.len..end].copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

pub async fn read(bus: &mut Bus<'_>) -> Option<Reading> {
    let mut id = [0u8; 1];

    let address = [0x76u8, 0x77].into_iter().find(|&addr| {
        bus.blocking_write_read(addr, &[0xd0], &mut id).is_ok()
            && id[0] == 0x60
    })?;

    let mut status = [0u8; 1];
    bus.blocking_write_read(address, &[0xf3], &mut status).ok()?;

    if status[0] & 0x09 != 0 {
        return None;
    }

    let mut c = [0u8; 26];
    let mut h = [0u8; 7];

    bus.blocking_write_read(address, &[0x88], &mut c).ok()?;
    bus.blocking_write_read(address, &[0xe1], &mut h).ok()?;

    let t1 = unsigned(&c, 0);
    let t2 = signed(&c, 2);
    let t3 = signed(&c, 4);

    let p1 = unsigned(&c, 6);
    let p2 = signed(&c, 8);
    let p3 = signed(&c, 10);
    let p4 = signed(&c, 12);
    let p5 = signed(&c, 14);
    let p6 = signed(&c, 16);
    let p7 = signed(&c, 18);
    let p8 = signed(&c, 20);
    let p9 = signed(&c, 22);

    let h1 = c[25] as i64;
    let h2 = signed(&h, 0);
    let h3 = h[2] as i64;
    let h4 = ((h[3] as i8 as i64) << 4) | (h[4] & 15) as i64;
    let h5 = ((h[5] as i8 as i64) << 4) | (h[4] >> 4) as i64;
    let h6 = h[6] as i8 as i64;

    if t1 == 0 || p1 == 0 {
        return None;
    }

    // Humidity x1, temperature x1, pressure x1, forced mode.
    bus.blocking_write(address, &[0xf2, 0x01]).ok()?;
    bus.blocking_write(address, &[0xf4, 0x25]).ok()?;

    Timer::after_millis(15).await;

    bus.blocking_write_read(address, &[0xf3], &mut status).ok()?;

    if status[0] & 0x09 != 0 {
        return None;
    }

    let mut data = [0u8; 8];
    bus.blocking_write_read(address, &[0xf7], &mut data).ok()?;

    let adc_p = raw20(&data[0..3]);
    let adc_t = raw20(&data[3..6]);
    let adc_h = u16::from_be_bytes([data[6], data[7]]) as i64;

    if adc_t == 0x80000 || adc_p == 0x80000 || adc_h == 0x8000 {
        return None;
    }

    // Temperature in hundredths of a degree Celsius.
    let v1 = (((adc_t >> 3) - (t1 << 1)) * t2) >> 11;
    let v2 = (((((adc_t >> 4) - t1).pow(2)) >> 12) * t3) >> 14;
    let fine = v1 + v2;
    let temperature = (fine * 5 + 128) >> 8;

    // Pressure in pascals.
    let mut v1 = fine - 128000;
    let mut v2 = v1 * v1 * p6;

    v2 += (v1 * p5) << 17;
    v2 += p4 << 35;
    v1 = ((v1 * v1 * p3) >> 8) + ((v1 * p2) << 12);
    v1 = (((1i64 << 47) + v1) * p1) >> 33;

    if v1 == 0 {
        return None;
    }

    let mut pressure = 1048576 - adc_p;
    pressure = (((pressure << 31) - v2) * 3125) / v1;

    v1 = (p9 * (pressure >> 13) * (pressure >> 13)) >> 25;
    v2 = (p8 * pressure) >> 19;

    pressure = ((pressure + v1 + v2) >> 8) + (p7 << 4);
    pressure = (pressure + 128) >> 8;

    // Humidity in hundredths of a percent.
    let mut v = fine - 76800;

    let a = ((adc_h << 14) - (h4 << 20) - h5 * v + 16384) >> 15;
    let b = ((((((v * h6) >> 10)
        * (((v * h3) >> 11) + 32768)) >> 10)
        + 2097152) * h2 + 8192) >> 14;

    v = a * b;
    v -= ((((v >> 15) * (v >> 15)) >> 7) * h1) >> 4;
    v = v.clamp(0, 419430400);

    let humidity = ((v >> 12) * 100 + 512) / 1024;

    if !(-4000..=8500).contains(&temperature)
        || !(30000..=110000).contains(&pressure)
    {
        return None;
    }

    Some(Reading {
        address,
        temperature: temperature as i32,
        humidity: humidity as u32,
        pressure: pressure as u32,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    pub address: u8,
    pub temperature: i32,
    pub humidity: u32,
    pub pressure: u32,
}

impl Reading {
    pub fn frame(self) -> Option<([u8; 137], usize)> {
        let mut frame = Frame {
            data: [0; 137],
            len: 0,
        };

        writeln!(
            frame,
            "BME DATA 0x{:02X} {} {} {}",
            self.address,
            self.temperature,
            self.humidity,
            self.pressure,
        ).ok()?;

        Some((frame.data, frame.len))
    }
}
