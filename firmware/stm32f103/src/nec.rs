pub const INTERVALS: usize = 67;

pub fn ticks(us: u64) -> u8 {
    (us / 50).min(u8::MAX as u64) as u8
}

pub fn decode_nec(raw: &[u8]) -> Option<u32> {
    // Pulse durations are measured in 50 us units.
    if raw.len() != INTERVALS
        || !(145..=215).contains(&raw[0])
        || !(70..=110).contains(&raw[1])
        || !(5..=19).contains(&raw[66])
    {
        return None;
    }

    let mut bytes = [0u8; 4];

    for bit in 0..32 {
        let mark = raw[2 + bit * 2];
        let space = raw[3 + bit * 2];

        if !(5..=19).contains(&mark) {
            return None;
        }

        match space {
            5..=19 => {}
            24..=44 => bytes[bit / 8] |= 1 << (bit % 8),
            _ => return None,
        }
    }

    // Validate command and its inverse.
    if bytes[2] ^ bytes[3] != 0xff {
        return None;
    }

    Some(u32::from_be_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(code: u32) -> [u8; INTERVALS] {
        let mut data = [11; INTERVALS];
        data[..2].copy_from_slice(&[180, 90]);
        for (i, b) in code.to_be_bytes().iter().enumerate() {
            for bit in 0..8 {
                if b & (1 << bit) != 0 {
                    data[3 + 16 * i + 2 * bit] = 34;
                }
            }
        }
        data
    }
    #[test]
    fn standard_and_extended() {
        for code in [0x00ffab54, 0x1234aa55] {
            assert_eq!(decode_nec(&frame(code)), Some(code));
        }
        assert!(decode_nec(&frame(0x1234aa54)).is_none());
    }
    #[test]
    fn reject_overflow_and_truncation() {
        let mut data = frame(0x1234aa55);
        assert!(decode_nec(&data[..66]).is_none());
        data[0] = ticks((180 + 256) * 50);
        assert_eq!(data[0], 255);
        assert!(decode_nec(&data).is_none());
        assert_eq!(ticks(u64::MAX), 255);
    }
}
