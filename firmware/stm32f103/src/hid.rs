pub const DESCRIPTOR: &[u8] = &[
    // Keyboard - Report ID 1
    0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x85, 0x01, 0x05, 0x07, 0x19, 0xE0, 0x29, 0xE7, 0x15, 0x00,
    0x25, 0x01, 0x75, 0x01, 0x95, 0x08, 0x81, 0x02, 0x75, 0x08, 0x95, 0x01, 0x81, 0x03, 0x19, 0x00,
    0x29, 0x73, 0x15, 0x00, 0x25, 0x73, 0x75, 0x08, 0x95, 0x06, 0x81, 0x00, 0xC0,
    // Consumer Control - Report ID 2
    0x05, 0x0C, 0x09, 0x01, 0xA1, 0x01, 0x85, 0x02, 0x15, 0x00, 0x26, 0xFF, 0x03, 0x19, 0x00, 0x2A,
    0xFF, 0x03, 0x75, 0x10, 0x95, 0x01, 0x81, 0x00, 0xC0,
];

pub enum Report {
    Keyboard { modifiers: u8, key: u8 },
    Media(u16),
}

impl Report {
    pub fn parse(command: &[u8]) -> Option<Self> {
        let text = core::str::from_utf8(command).ok()?;
        let mut words = text.split_ascii_whitespace();

        if words.next()? != "HID" {
            return None;
        }

        let report = match words.next()? {
            "KEY" => {
                let modifiers = u8::from_str_radix(words.next()?, 16).ok()?;
                let key = u8::from_str_radix(words.next()?, 16).ok()?;

                if key > 0x73 {
                    return None;
                }

                Self::Keyboard { modifiers, key }
            }
            "MEDIA" => {
                let usage = u16::from_str_radix(words.next()?, 16).ok()?;

                if usage == 0 || usage > 0x03FF {
                    return None;
                }

                Self::Media(usage)
            }
            _ => return None,
        };

        if words.next().is_some() {
            return None;
        }

        Some(report)
    }

    pub fn packets(self) -> ([u8; 9], [u8; 9], usize) {
        let mut press = [0u8; 9];
        let mut release = [0u8; 9];

        match self {
            Self::Keyboard { modifiers, key } => {
                press[0] = 1;
                press[1] = modifiers;
                press[3] = key;
                release[0] = 1;

                (press, release, 9)
            }
            Self::Media(usage) => {
                press[0] = 2;
                press[1..3].copy_from_slice(&usage.to_le_bytes());
                release[0] = 2;

                (press, release, 3)
            }
        }
    }
}
