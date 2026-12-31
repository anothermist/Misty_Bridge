use std::{
    collections::VecDeque,
    io,
    time::{Duration, Instant},
};
use tokio_util::{bytes::BytesMut, codec::Decoder};

const LIMIT: usize = 1024;

#[derive(Default)]
pub(super) struct Lines {
    discarding: bool,
}

impl Decoder for Lines {
    type Item = String;
    type Error = io::Error;

    fn decode(&mut self, src: &mut BytesMut) -> io::Result<Option<String>> {
        loop {
            let Some(end) = src.iter().position(|b| *b == b'\n') else {
                if self.discarding || src.len() > LIMIT {
                    self.discarding = true;
                    src.clear();
                }
                return Ok(None);
            };
            let raw = src.split_to(end + 1);
            if std::mem::take(&mut self.discarding) || end > LIMIT {
                continue;
            }
            let bytes = &raw[..end];
            if let Ok(text) = std::str::from_utf8(bytes.strip_suffix(b"\r").unwrap_or(bytes)) {
                return Ok(Some(text.to_owned()));
            }
        }
    }

    fn decode_eof(&mut self, src: &mut BytesMut) -> io::Result<Option<String>> {
        // An unplug must not turn an unterminated command into an input event.
        let line = self.decode(src)?;
        if line.is_none() {
            src.clear();
            self.discarding = false;
        }
        Ok(line)
    }
}

#[derive(Default)]
pub(super) struct Replies {
    pending: VecDeque<bool>,
    uncertain: bool,
}

impl Replies {
    pub fn record(&mut self, mirrored: bool) {
        if self.uncertain {
            return;
        }
        if self.pending.len() >= 128 {
            // No request identifiers are on the wire. Once out of sync,
            // show all replies until reconnect and never hide a user error.
            self.uncertain = true;
            self.pending.clear();
        } else {
            self.pending.push_back(mirrored);
        }
    }
    pub fn mirrored(&mut self) -> bool {
        self.pending.pop_front().unwrap_or(false)
    }
}

// Arm only after a known STM32 has answered INFO. Unidentified devices keep
// their normal discovery backoff and raw serial monitors remain passive.
#[derive(Default)]
pub(super) struct Heartbeat {
    last_rx: Option<Instant>,
    sent: Option<Instant>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Probe {
    Idle,
    Ping,
    Reopen,
}

impl Heartbeat {
    pub fn received(&mut self, now: Instant, line: &str) -> bool {
        if line.is_empty() {
            return false;
        }
        if self.last_rx.is_none() {
            if !line.starts_with("Misty Bridge STM32F103 v") {
                return false;
            }
            let Some(info) = crate::firmware_check::parse_info(&format!("RX > {line}")) else {
                return false;
            };
            if info.version < semver::Version::new(0, 0, 4) {
                return false;
            }
        }
        self.last_rx = Some(now);
        self.sent.take().is_some() && line == "PONG"
    }

    pub fn tick(&mut self, now: Instant) -> Probe {
        if let Some(sent) = self.sent {
            if now.duration_since(sent) >= Duration::from_secs(10) {
                return Probe::Reopen;
            }
        } else if self
            .last_rx
            .is_some_and(|last| now.duration_since(last) >= Duration::from_secs(20))
        {
            self.sent = Some(now);
            return Probe::Ping;
        }
        Probe::Idle
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_an_identified_silent_controller_is_reopened() {
        let mut h = Heartbeat::default();
        let t = Instant::now();
        let at = |seconds| t + Duration::from_secs(seconds);
        for line in [
            "PONG",
            "Misty Bridge ESP32 v1.1.0",
            "Misty Bridge STM32F103 v0.0.3",
            "Misty Bridge STM32F103 vbad",
        ] {
            assert!(!h.received(t, line));
            assert_eq!(h.tick(at(99)), Probe::Idle);
        }
        assert!(!h.received(t, "Misty Bridge STM32F103 v0.0.4"));
        assert_eq!(h.tick(at(19)), Probe::Idle);
        assert_eq!(h.tick(at(20)), Probe::Ping);
        assert_eq!(h.tick(at(21)), Probe::Idle);
        assert!(h.received(at(22), "PONG"));
        assert!(!h.received(at(23), "PONG"));
        assert_eq!(h.tick(at(43)), Probe::Ping);
        assert!(!h.received(at(45), "RF2 D1 PRESS"));
        assert_eq!(h.tick(at(53)), Probe::Idle);
        assert_eq!(h.tick(at(65)), Probe::Ping);
        assert!(!h.received(at(70), ""));
        assert_eq!(h.tick(at(74)), Probe::Idle);
        assert_eq!(h.tick(at(75)), Probe::Reopen);
    }

    #[test]
    fn malformed_input_recovers_without_reopening() {
        let mut lines = Lines::default();
        let mut bytes = BytesMut::from(&vec![1; 1025][..]);
        assert_eq!(lines.decode(&mut bytes).unwrap(), None);
        bytes.extend_from_slice(b"tail\n\xff\nvalid\r\n");
        assert_eq!(lines.decode(&mut bytes).unwrap().as_deref(), Some("valid"));
        let mut bytes = BytesMut::from(&vec![b'A'; 1024][..]);
        bytes.extend_from_slice(b"\n");
        assert_eq!(lines.decode(&mut bytes).unwrap().unwrap().len(), 1024);
    }

    #[test]
    fn truncated_event_does_not_fire() {
        let mut lines = Lines::default();
        let mut bytes = BytesMut::from(&b"OK\nRF1 D0 PRESS"[..]);
        assert_eq!(lines.decode_eof(&mut bytes).unwrap().as_deref(), Some("OK"));
        assert!(lines.decode_eof(&mut bytes).unwrap().is_none());
        assert!(bytes.is_empty());
    }

    #[test]
    fn missing_replies_preserve_visibility_and_bound_memory() {
        let mut replies = Replies::default();
        replies.record(true);
        replies.record(false);
        assert!(replies.mirrored());
        assert!(!replies.mirrored());
        for _ in 0..10000 {
            replies.record(true);
        }
        assert!(replies.pending.is_empty());
        assert!(!replies.mirrored());
    }
}
