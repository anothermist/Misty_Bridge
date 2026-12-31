use core::cell::Cell;
use embassy_futures::select::select;
use embassy_stm32::{exti::ExtiInput, mode::Async};
use embassy_sync::{blocking_mutex::raw::NoopRawMutex, channel::Channel};
use embassy_time::{Duration, Instant, Timer};
use embassy_usb::class::cdc_acm::ControlChanged;

pub type Events = Channel<NoopRawMutex, u32, 16>;

#[path = "nec.rs"]
mod nec;
use nec::{decode_nec, ticks, INTERVALS};

pub async fn monitor(
    mut input: ExtiInput<'_, Async>,
    events: &Events,
    last_code: &Cell<Option<u32>>,
    activity: &Cell<Instant>,
    known: &Cell<bool>,
    transmitting: &Cell<bool>,
    control: &ControlChanged<'_>,
) {
    let mut raw = [0u8; INTERVALS];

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

        let own_signal = transmitting.get();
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
            raw[count] = ticks((end - start).as_micros());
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

            raw[count] = ticks((next - end).as_micros());
            count += 1;
            start = next;
        }

        if count < 5 || own_signal || transmitting.get() {
            continue;
        }

        let Some(code) = decode_nec(&raw[..count]) else {
            continue;
        };

        last_code.set(Some(code));
        known.set(false);
        activity.set(Instant::now() + Duration::from_millis(750));

        if control.dtr() {
            let _ = events.try_send(code);
        }
    }
}
