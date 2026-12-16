//! Runtime settings for the implemented ILI9341 and XPT2046 drivers.
use core::fmt::Write;

pub const SPI_HZ: u32 = 36_000_000;
pub const LCD_HZ: [u32; 4] = [4_500_000, 9_000_000, 18_000_000, 36_000_000];
pub const TOUCH_HZ: [u32; 3] = [281_250, 562_500, 1_125_000];

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub display: bool,
    pub touch: bool,
    pub lcd_hz: u32,
    pub touch_hz: u32,
}

impl Settings {
    pub const DEFAULT: Self = Self {
        display: true, touch: true, lcd_hz: SPI_HZ, touch_hz: 562_500,
    };

    pub fn valid(self) -> bool {
        LCD_HZ.contains(&self.lcd_hz) && TOUCH_HZ.contains(&self.touch_hz)
    }

    pub fn changed(mut self, command: &[u8]) -> Option<Self> {
        let text = core::str::from_utf8(command).ok()?;
        let (device, rest) = text.split_once(" SET ")?;
        let (field, value) = rest.split_once(' ')?;
        match (device, field) {
            ("DISPLAY", "FREQ") => self.lcd_hz = match value {
                "4.5 MHz" => 4_500_000, "9 MHz" => 9_000_000,
                "18 MHz" => 18_000_000, "36 MHz" => 36_000_000,
                _ => return None,
            },
            ("TOUCH", "FREQ") => self.touch_hz = match value {
                "0.28125 MHz" => 281_250, "0.5625 MHz" => 562_500,
                "1.125 MHz" => 1_125_000, _ => return None,
            },
            ("DISPLAY", "ENABLE") => self.display = match value {
                "0" => false, "1" => true, _ => return None,
            },
            ("TOUCH", "ENABLE") => self.touch = match value {
                "0" => false, "1" => true, _ => return None,
            },
            _ => return None,
        }
        self.valid().then_some(self)
    }

    pub fn frame(self) -> ([u8; 137], usize) {
        struct Frame { data: [u8; 137], len: usize }
        impl Write for Frame {
            fn write_str(&mut self, s: &str) -> core::fmt::Result {
                let end = self.len + s.len();
                if end > self.data.len() { return Err(core::fmt::Error); }
                self.data[self.len..end].copy_from_slice(s.as_bytes());
                self.len = end;
                Ok(())
            }
        }
        let lcd = match self.lcd_hz {
            4_500_000 => "4.5 MHz", 9_000_000 => "9 MHz",
            18_000_000 => "18 MHz", _ => "36 MHz",
        };
        let touch = match self.touch_hz {
            281_250 => "0.28125 MHz", 1_125_000 => "1.125 MHz", _ => "0.5625 MHz",
        };
        let mut frame = Frame { data: [0; 137], len: 0 };
        let _ = writeln!(frame, "DISPLAY CONFIG ILI9341 240x320|Portrait|{lcd}|XPT2046|{touch}|{}|{}",
            u8::from(self.display), u8::from(self.touch));
        (frame.data, frame.len)
    }
}
