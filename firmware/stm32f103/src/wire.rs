#[derive(Default)]
pub struct Line {
    len: usize,
    overflow: bool,
    epoch: u32,
}

impl Line {
    // The caller owns the bytes, allowing a complete line to stay borrowed
    // across an await with no second 128-byte copy.
    pub fn push<'a>(
        &mut self,
        buffer: &'a mut [u8; 128],
        epoch: u32,
        byte: u8,
    ) -> Option<(&'a [u8], bool)> {
        if self.epoch != epoch {
            *self = Self {
                epoch,
                ..Self::default()
            };
        }
        match byte {
            b'\r' => {}
            b'\n' => {
                let len = core::mem::take(&mut self.len);
                return Some((&buffer[..len], core::mem::take(&mut self.overflow)));
            }
            _ if self.len == buffer.len() => self.overflow = true,
            _ => {
                buffer[self.len] = byte;
                self.len += 1;
            }
        }
        None
    }
}

pub fn coordinates(position: [u16; 2]) -> ([u8; 137], usize) {
    let mut frame = [0u8; 137];
    let line = b"TOUCH XY 000 000\n";
    frame[..line.len()].copy_from_slice(line);
    for (offset, mut value) in [9, 13].into_iter().zip(position) {
        for digit in (offset..offset + 3).rev() {
            frame[digit] = b'0' + (value % 10) as u8;
            value /= 10;
        }
    }
    (frame, line.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coordinates_are_one_complete_line() {
        let (buf, n) = coordinates([9, 319]);
        assert_eq!(&buf[..n], b"TOUCH XY 009 319\n");
    }
    #[test]
    fn changes_of_session_do_not_join_commands() {
        let mut l = Line::default();
        let mut b = [0; 128];
        for byte in b"BOOT" {
            l.push(&mut b, 0, *byte);
        }
        for byte in b"LOADER\r" {
            l.push(&mut b, 1, *byte);
        }
        assert_eq!(l.push(&mut b, 1, b'\n'), Some((&b"LOADER"[..], false)));
    }
    #[test]
    fn exact_limit_overflow_and_resync() {
        let mut l = Line::default();
        let mut b = [0; 128];
        for n in [128, 129, 1000, 4] {
            for _ in 0..n {
                assert!(l.push(&mut b, 0, b'X').is_none());
            }
            let (line, overflow) = l.push(&mut b, 0, b'\n').unwrap();
            assert_eq!(overflow, n > 128);
            assert_eq!(line.len(), n.min(128));
        }
    }
}
