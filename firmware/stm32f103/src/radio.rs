use core::cell::Cell;
use embassy_stm32::{exti::ExtiInput, mode::Async};
use embassy_sync::{blocking_mutex::raw::NoopRawMutex, channel::Channel};
use embassy_time::{Duration, Instant};
use embassy_usb::class::cdc_acm::ControlChanged;

pub type Events = Channel<NoopRawMutex, &'static [u8], 32>;

pub async fn monitor(
    mut input: ExtiInput<'_, Async>,
    bit: u8,
    pressed: &'static [u8],
    released: &'static [u8],
    active: &Cell<u8>,
    activity: &Cell<Instant>,
    events: &Events,
    control: &ControlChanged<'_>,
) {
    loop {
        input.wait_for_high().await;

        active.set(active.get() | bit);
        activity.set(Instant::now() + Duration::from_millis(300));

        if control.dtr() {
            let _ = events.try_send(pressed);
        }

        input.wait_for_low().await;

        active.set(active.get() & !bit);
        activity.set(Instant::now() + Duration::from_millis(300));

        if control.dtr() {
            let _ = events.try_send(released);
        }
    }
}
