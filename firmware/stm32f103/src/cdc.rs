use embassy_futures::select::{Either, select};
use embassy_sync::{blocking_mutex::raw::NoopRawMutex, signal::Signal};
use embassy_time::{Duration, with_timeout};
use embassy_usb::{
    class::cdc_acm::{ControlChanged, Sender},
    driver::Driver,
};

pub type Disconnect = Signal<NoopRawMutex, ()>;

pub async fn send<'d, D: Driver<'d>>(
    tx: &mut Sender<'d, D>,
    control: &ControlChanged<'_>,
    disconnect: &Disconnect,
    interrupted: &mut bool,
    frame: &[u8],
) {
    if !control.dtr() {
        return;
    }
    disconnect.reset();
    let write = async {
        if *interrupted {
            tx.write_packet(b"\n").await?;
        }
        for packet in frame.chunks(64) {
            tx.write_packet(packet).await?;
        }
        if frame.len().is_multiple_of(64) {
            tx.write_packet(&[]).await?;
        }
        Ok::<(), embassy_usb::driver::EndpointError>(())
    };
    *interrupted = !matches!(
        select(
            disconnect.wait(),
            with_timeout(Duration::from_millis(500), write)
        )
        .await,
        Either::Second(Ok(Ok(())))
    );
}

pub async fn reply<T, const N: usize>(
    queue: &embassy_sync::channel::Channel<NoopRawMutex, T, N>,
    epoch: &core::cell::Cell<u32>,
    session: u32,
    value: T,
) {
    use core::{future::poll_fn, task::Poll};
    // Clearing the queue can wake a blocked producer from the old session.
    poll_fn(|cx| {
        if session == epoch.get() {
            queue.poll_ready_to_send(cx)
        } else {
            Poll::Ready(())
        }
    })
    .await;
    if session == epoch.get() {
        let _ = queue.try_send(value);
    }
}
