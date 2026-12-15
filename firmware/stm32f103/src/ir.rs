use core::cell::Cell;
use embassy_futures::select::select;
use embassy_stm32::{exti::ExtiInput, mode::Async};
use embassy_sync::{blocking_mutex::raw::NoopRawMutex, channel::Channel};
use embassy_time::{Duration, Instant, Timer};
use embassy_usb::class::cdc_acm::ControlChanged;

pub type Events = Channel<NoopRawMutex, u32, 16>;

fn decode_nec(raw: &[u32]) -> Option<u32> {
    // Pulse durations are measured in 50 us units.
    if raw.len() != 67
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
            5..=19 => {},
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

pub async fn monitor(
    mut input: ExtiInput<'_, Async>,
    events: &Events,
    last_code: &Cell<Option<u32>>,
    activity: &Cell<Instant>,
    known: &Cell<bool>,
    transmitting: &Cell<bool>,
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
