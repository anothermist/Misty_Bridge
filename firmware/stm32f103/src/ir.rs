use core::cell::Cell;
use embassy_futures::select::select;
use embassy_stm32::{exti::ExtiInput, mode::Async};
use embassy_sync::{blocking_mutex::raw::NoopRawMutex, channel::Channel};
use embassy_time::{Duration, Instant, Timer};
use embassy_usb::class::cdc_acm::ControlChanged;

pub type Events = Channel<NoopRawMutex, u32, 16>;

pub async fn monitor(
    mut input: ExtiInput<'_, Async>,
    events: &Events,
    last_code: &Cell<Option<u32>>,
    activity: &Cell<Instant>,
    known: &Cell<bool>,
    control: &ControlChanged<'_>,
) {
    let mut raw = [0u32; 256];

    'frames: loop {
        // Wait for a clean idle gap.
        loop {
            input.wait_for_high().await;

            if select(input.wait_for_low(), Timer::after_millis(5))
                .await
                .is_second()
            {
                break;
            }
        }

        input.wait_for_low().await;

        let mut start = Instant::now();
        let mut count = 0;

        loop {
            if select(input.wait_for_high(), Timer::after_millis(20))
                .await
                .is_second()
            {
                continue 'frames;
            }

            let end = Instant::now();
            raw[count] = ((end - start).as_micros() / 50) as u32;
            count += 1;

            if select(input.wait_for_low(), Timer::after_millis(5))
                .await
                .is_second()
            {
                break;
            }

            let next = Instant::now();

            if count + 1 >= raw.len() {
                continue 'frames;
            }

            raw[count] = ((next - end).as_micros() / 50) as u32;
            count += 1;
            start = next;
        }

        if count < 5 {
            continue;
        }

        // FNV hash of relative pulse durations.
        let mut hash = 2166136261u32;

        for i in 0..count - 2 {
            let old = raw[i];
            let new = raw[i + 2];

            let value = if new * 5 < old * 4 {
                0
            } else if old * 5 < new * 4 {
                2
            } else {
                1
            };

            hash = hash.wrapping_mul(16777619) ^ value;
        }

        last_code.set(Some(hash));
        known.set(false);
        activity.set(Instant::now() + Duration::from_millis(750));

        if control.dtr() {
            let _ = events.try_send(hash);
        }
    }
}
