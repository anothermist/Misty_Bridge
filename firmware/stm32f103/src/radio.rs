use core::cell::Cell;
use embassy_stm32::gpio::Input;
use embassy_sync::{blocking_mutex::raw::NoopRawMutex, channel::Channel};
use embassy_time::{Duration, Instant, Timer};
use embassy_usb::class::cdc_acm::ControlChanged;

use crate::radio_filter::*;

pub type Events = Channel<NoopRawMutex, &'static [u8], 32>;

pub async fn monitor(
    inputs: [(Input<'_>, &'static [u8], &'static [u8]); 16],
    active: &Cell<u32>,
    activity: &Cell<Instant>,
    events: &Events,
    control: &ControlChanged<'_>,
) {
    let mut filters = [Filter::new(0); 16];
    let mut connected_at = None;

    loop {
        let sample = Instant::now();
        let now = sample.as_millis() as u32;

        if !control.dtr() {
            if connected_at.take().is_some() {
                active.set(0);
                filters = [Filter::new(now); 16];
            }

            Timer::after_millis(POLL_MS).await;
            continue;
        }

        let started = *connected_at.get_or_insert(sample);

        if sample - started < Duration::from_millis(u64::from(STARTUP_MS)) {
            filters = [Filter::new(now); 16];
            active.set(0);

            Timer::after_millis(POLL_MS).await;
            continue;
        }

        let mut mask = active.get();

        for (index, (input, pressed, released)) in inputs.iter().enumerate() {
            if let Some(high) = filters[index].update(now, input.is_high()) {
                let bit = 1u32 << index;

                if high {
                    mask |= bit;
                } else {
                    mask &= !bit;
                }

                activity.set(Instant::now() + Duration::from_millis(750));

                if control.dtr() {
                    let _ = events.try_send(if high { *pressed } else { *released });
                }
            }
        }

        active.set(mask);
        Timer::after_millis(POLL_MS).await;
    }
}
