use serde::Deserialize;

pub(super) type Detection = (f32, f32, f32, f32, String, f32);

pub(super) fn detections(header: &[u8]) -> Option<Vec<Detection>> {
    #[derive(Deserialize)]
    struct Header {
        objects: Vec<Detection>,
    }
    serde_json::from_slice::<Header>(header)
        .ok()
        .map(|v| v.objects)
}

const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Stream {
    pub(super) buf: Vec<u8>,
    scan: usize,
    start: Option<usize>,
}

impl Stream {
    // Retain split markers across reads. The renderer has one slot, so avoid
    // decoding frames that would immediately be overwritten in the same read.
    pub(super) fn push(&mut self, chunk: &[u8], live: bool) -> Result<Option<Vec<u8>>, ()> {
        if chunk.len() > MAX_BYTES - self.buf.len() {
            return Err(());
        }
        self.buf.extend_from_slice(chunk);
        if !live {
            return Ok(None);
        }
        let mut latest = None;
        for (i, marker) in self.buf[self.scan..].windows(2).enumerate() {
            match marker {
                [0xff, 0xd8] if self.start.is_none() => self.start = Some(self.scan + i),
                [0xff, 0xd9] => {
                    if let Some(begin) = self.start.take() {
                        latest = Some(begin..self.scan + i + 2);
                    }
                }
                _ => {}
            }
        }
        let frame = latest.map(|range| {
            let end = range.end;
            let data = self.buf[range].to_vec();
            self.buf.drain(..end);
            self.start = self.start.map(|pos| pos - end);
            data
        });
        self.scan = self.buf.len().saturating_sub(1);
        Ok(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_headers_do_not_stop_stream() {
        for bad in ["null", "[]", "false", "3", "{", r#"{"objects":false}"#] {
            assert!(detections(bad.as_bytes()).is_none());
        }
        assert_eq!(
            detections(br#"{"objects":[[1,2,3,4,"person",95]]}"#).unwrap()[0].4,
            "person"
        );
    }

    #[test]
    fn split_markers_and_burst_keep_latest_complete_frame_and_tail() {
        let mut stream = Stream::default();
        assert!(stream.push(&[255, 217, 0, 255], true).unwrap().is_none());
        assert!(stream.push(&[216, 1, 255], true).unwrap().is_none());
        let frame = stream
            .push(&[217, 255, 216, 2, 255, 217, 255, 216, 3], true)
            .unwrap();
        assert_eq!(frame.unwrap(), [255, 216, 2, 255, 217]);
        let last = stream.push(&[255, 217], true).unwrap();
        assert_eq!(last.unwrap(), [255, 216, 3, 255, 217]);
        assert!(stream.buf.is_empty());
    }

    #[test]
    fn snapshot_and_incomplete_frame_are_bounded() {
        let mut stream = Stream::default();
        let data = [255, 216, 1, 255, 217];
        assert!(stream.push(&data, false).unwrap().is_none());
        assert_eq!(stream.buf, data);
        stream.buf.resize(MAX_BYTES, 0);
        assert!(stream.push(&[0], true).is_err());
    }
}
