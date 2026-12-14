use embassy_stm32::{
    exti::ExtiInput,
    gpio::Output,
    mode::{Async, Blocking},
    spi::{Spi, mode::Master},
    time::Hertz,
};

type Bus<'a> = Spi<'a, Blocking, Master>;

pub struct Touch<'a> {
    pub irq: ExtiInput<'a, Async>,
    cs: Output<'a>,
}

impl<'a> Touch<'a> {
    pub fn new(cs: Output<'a>, irq: ExtiInput<'a, Async>) -> Self {
        Self { cs, irq }
    }

    fn adc(&mut self, spi: &mut Bus<'_>, command: u8) -> Option<u16> {
        let mut data = [command, 0, 0];

        self.cs.set_low();
        let result = spi.blocking_transfer_in_place(&mut data);
        self.cs.set_high();

        result.ok()?;

        Some(u16::from_be_bytes([data[1], data[2]]) >> 3 & 0x0fff)
    }

    fn sample(&mut self, spi: &mut Bus<'_>) -> Option<[u16; 4]> {
        Some([
            self.adc(spi, 0xd0)?,
            self.adc(spi, 0x90)?,
            self.adc(spi, 0xb0)?,
            self.adc(spi, 0xc0)?,
        ])
    }

    pub fn calibration_read(&mut self, spi: &mut Bus<'_>) -> (bool, Option<[u16; 4]>) {
        let original = spi.get_current_config();
        let mut slow = spi.get_current_config();
        slow.frequency = Hertz(562_500);

        if spi.set_config(&slow).is_err() {
            return (true, None);
        }

        let first = self.sample(spi);
        let second = self.sample(spi);

        if spi.set_config(&original).is_err() {
            return (true, None);
        }

        let (Some(a), Some(b)) = (first, second) else {
            return (true, None);
        };

        let pressure = |v: [u16; 4]| v[2] >= 40 && v[3] > v[2] && v[2] + 4095 - v[3] >= 100;

        let pressed = pressure(a) || pressure(b);

        let stable =
            pressure(a) && pressure(b) && a[0].abs_diff(b[0]) <= 200 && a[1].abs_diff(b[1]) <= 200;

        (
            pressed,
            stable.then(|| core::array::from_fn(|i| (a[i] + b[i]) / 2)),
        )
    }

    pub fn read(&mut self, spi: &mut Bus<'_>) -> Option<[u16; 4]> {
        const TOUCH_ENABLED: bool = true;

        if !TOUCH_ENABLED {
            return None;
        }

        let original = spi.get_current_config();
        let mut slow = spi.get_current_config();
        slow.frequency = Hertz(562_500);

        spi.set_config(&slow).ok()?;

        let first = self.sample(spi);
        let second = self.sample(spi);

        spi.set_config(&original).ok()?;

        let a = first?;
        let b = second?;

        for [x, y, z1, z2] in [a, b] {
            if !(1..4095).contains(&x)
                || !(1..4095).contains(&y)
                || z1 < 80
                || z2 <= z1
                || z1 + 4095 - z2 < 150
            {
                return None;
            }
        }

        if a[0].abs_diff(b[0]) > 120 || a[1].abs_diff(b[1]) > 120 {
            return None;
        }

        Some(core::array::from_fn(|i| (a[i] + b[i]) / 2))
    }
}
