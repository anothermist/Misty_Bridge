pub const POLL_MS: u64 = 1;
pub const PRESS_MS: u32 = 40;
pub const RELEASE_MS: u32 = 60;
pub const STARTUP_MS: u32 = 300;
pub const ARM_MS: u32 = 150;
const MAX_SAMPLE_GAP_MS: u32 = 5;

#[derive(Clone, Copy)]
pub struct Filter {
    raw: bool,
    pressed: bool,
    armed: bool,
    changed_at: u32,
    last_sample: u32,
}

impl Filter {
    pub const fn new(now: u32) -> Self {
        Self {
            raw: false,
            pressed: false,
            armed: false,
            changed_at: now,
            last_sample: now,
        }
    }

    pub fn update(&mut self, now: u32, high: bool) -> Option<bool> {
        if high != self.raw || now.wrapping_sub(self.last_sample) > MAX_SAMPLE_GAP_MS {
            self.raw = high;
            self.changed_at = now;
        }

        self.last_sample = now;
        let stable = now.wrapping_sub(self.changed_at);

        if !self.armed {
            if !high && stable >= ARM_MS {
                self.armed = true;
            }
            return None;
        }

        if high == self.pressed {
            return None;
        }

        let threshold = if high { PRESS_MS } else { RELEASE_MS };

        if stable < threshold {
            return None;
        }

        self.pressed = high;
        Some(high)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(f: &mut Filter, first: u32, last: u32, high: bool) -> Vec<(u32, bool)> {
        (first..=last)
            .filter_map(|t| f.update(t, high).map(|v| (t, v)))
            .collect()
    }

    #[test]
    fn short_spike_is_ignored() {
        let mut f = Filter::new(0);
        samples(&mut f, 0, 150, false);
        assert!(samples(&mut f, 151, 180, true).is_empty());
        assert!(samples(&mut f, 181, 300, false).is_empty());
    }

    #[test]
    fn held_high_at_startup_is_ignored() {
        let mut f = Filter::new(0);
        assert!(samples(&mut f, 0, 500, true).is_empty());
        samples(&mut f, 501, 651, false);
        assert_eq!(samples(&mut f, 652, 800, true), vec![(692, true)]);
    }

    #[test]
    fn held_button_generates_only_one_press() {
        let mut f = Filter::new(0);
        samples(&mut f, 0, 150, false);
        assert_eq!(samples(&mut f, 151, 2000, true), vec![(191, true)]);
    }

    #[test]
    fn short_release_does_not_repeat_press() {
        let mut f = Filter::new(0);
        samples(&mut f, 0, 150, false);
        samples(&mut f, 151, 200, true);

        assert!(samples(&mut f, 201, 230, false).is_empty());
        assert!(samples(&mut f, 231, 300, true).is_empty());

        assert_eq!(samples(&mut f, 301, 400, false), vec![(361, false)]);

        assert_eq!(samples(&mut f, 401, 500, true), vec![(441, true)]);
    }

    #[test]
    fn sampling_gap_restarts_validation() {
        let mut f = Filter::new(0);
        samples(&mut f, 0, 150, false);
        samples(&mut f, 151, 160, true);
        assert_eq!(samples(&mut f, 300, 400, true), vec![(340, true)]);
    }

    #[test]
    fn channels_remain_independent_across_clock_wrap() {
        let base = u32::MAX - 185;
        let mut filters = [Filter::new(base); 2];
        let mut seen = Vec::new();
        for elapsed in 0..400u32 {
            for (channel, filter) in filters.iter_mut().enumerate() {
                let high = if channel == 0 { (160..265).contains(&elapsed) }
                    else { (170..240).contains(&elapsed) };
                if let Some(pressed) = filter.update(base.wrapping_add(elapsed), high) {
                    seen.push((elapsed, channel, pressed));
                }
            }
        }
        assert_eq!(seen, [(200,0,true),(210,1,true),(300,1,false),(325,0,false)]);
    }
}
