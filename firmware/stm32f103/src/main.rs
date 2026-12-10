#![no_std]
#![no_main]

use embassy_executor::Spawner;
mod radio;

use core::cell::Cell;
use embassy_futures::join::{join, join4, join5};
use embassy_stm32::gpio::Pull;
use embassy_stm32::{
    Config, bind_interrupts,
    gpio::{Level, Output, Speed},
    peripherals,
    rcc::*,
    time::Hertz,
    uid::uid_hex,
    usb,
};
use embassy_stm32::{exti, exti::ExtiInput, interrupt::typelevel};
use embassy_time::Instant;
use embassy_time::Timer;
use embassy_usb::{
    Builder,
    class::cdc_acm::{CdcAcmClass, State},
};
use panic_halt as _;

bind_interrupts!(struct Irqs {
    USB_LP_CAN1_RX0 => usb::InterruptHandler<peripherals::USB>;
    EXTI15_10 => exti::InterruptHandler<typelevel::EXTI15_10>;
    EXTI0 => exti::InterruptHandler<typelevel::EXTI0>;
});

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let mut config = Config::default();

    config.rcc.hse = Some(Hse {
        freq: Hertz(8_000_000),
        mode: HseMode::Oscillator,
    });

    config.rcc.pll = Some(Pll {
        src: PllSource::HSE,
        prediv: PllPreDiv::DIV1,
        mul: PllMul::MUL9,
    });

    config.rcc.sys = Sysclk::PLL1_P;
    config.rcc.ahb_pre = AHBPrescaler::DIV1;
    config.rcc.apb1_pre = APBPrescaler::DIV2;
    config.rcc.apb2_pre = APBPrescaler::DIV1;

    let mut p = embassy_stm32::init(config);

    let mut led = Output::new(p.PC13, Level::High, Speed::Low);

    // Force USB re-enumeration.
    {
        let _dp = Output::new(p.PA12.reborrow(), Level::Low, Speed::Low);

        Timer::after_millis(20).await;
    }

    let driver = usb::Driver::new(p.USB, Irqs, p.PA12, p.PA11);

    let mut config = embassy_usb::Config::new(0xc0de, 0xcafe);

    config.manufacturer = Some("Misty Bridge");
    config.product = Some("Misty Bridge STM32F103");
    config.serial_number = Some(uid_hex());
    config.max_power = 100;
    config.max_packet_size_0 = 64;

    let mut descriptors = [0; 256];
    let mut bos = [0; 256];
    let mut control = [0; 64];
    let mut state = State::new();

    let mut builder = Builder::new(
        driver,
        config,
        &mut descriptors,
        &mut bos,
        &mut [],
        &mut control,
    );

    let serial = CdcAcmClass::new(&mut builder, &mut state, 64);

    let mut device = builder.build();

    let d0 = ExtiInput::new(p.PB12, p.EXTI12, Pull::Down, Irqs);
    let d1 = ExtiInput::new(p.PB13, p.EXTI13, Pull::Down, Irqs);
    let d2 = ExtiInput::new(p.PB14, p.EXTI14, Pull::Down, Irqs);
    let d3 = ExtiInput::new(p.PB15, p.EXTI15, Pull::Down, Irqs);
    let vt = ExtiInput::new(p.PA0, p.EXTI0, Pull::Down, Irqs);

    let (mut tx, mut rx, control) = serial.split_with_control();

    let events = radio::Events::new();
    let active = Cell::new(0u8);
    let activity = Cell::new(Instant::now());

    let receiver = join5(
        radio::monitor(
            d0,
            1,
            b"RF1 D0 PRESS\n",
            b"RF1 D0 RELEASE\n",
            &active,
            &activity,
            &events,
            &control,
        ),
        radio::monitor(
            d1,
            2,
            b"RF1 D1 PRESS\n",
            b"RF1 D1 RELEASE\n",
            &active,
            &activity,
            &events,
            &control,
        ),
        radio::monitor(
            d2,
            4,
            b"RF1 D2 PRESS\n",
            b"RF1 D2 RELEASE\n",
            &active,
            &activity,
            &events,
            &control,
        ),
        radio::monitor(
            d3,
            8,
            b"RF1 D3 PRESS\n",
            b"RF1 D3 RELEASE\n",
            &active,
            &activity,
            &events,
            &control,
        ),
        radio::monitor(
            vt,
            16,
            b"RF1 VT ON\n",
            b"RF1 VT OFF\n",
            &active,
            &activity,
            &events,
            &control,
        ),
    );

    let status = async {
        loop {
            let now = Instant::now();

            let on = if active.get() != 0 || now < activity.get() {
                (now.as_millis() / 50) % 2 == 0
            } else if control.dtr() {
                true
            } else {
                (now.as_millis() / 500) % 2 == 0
            };

            if on {
                led.set_low();
            } else {
                led.set_high();
            }

            Timer::after_millis(10).await;
        }
    };

    let writer = async {
        loop {
            let message = events.receive().await;

            if control.dtr() {
                let _ = tx.write_packet(message).await;
            }
        }
    };

    let commands = async {
        let mut packet = [0u8; 64];
        let mut line = [0u8; 128];

        loop {
            rx.wait_connection().await;

            let mut length = 0;
            let mut overflow = false;

            loop {
                let count = match rx.read_packet(&mut packet).await {
                    Ok(count) => count,
                    Err(_) => break,
                };

                for &byte in &packet[..count] {
                    if byte == b'\r' {
                        continue;
                    }

                    if byte == b'\n' {
                        let response: &[u8] = if overflow {
                            b"ERR COMMAND TOO LONG\n"
                        } else {
                            match &line[..length] {
                                b"PING" => b"PONG\n",
                                b"INFO" => b"Misty Bridge STM32F103 v0.2.0\n",
                                _ => b"ERR UNKNOWN COMMAND\n",
                            }
                        };

                        length = 0;
                        overflow = false;
                        events.send(response).await;
                    } else if length < line.len() {
                        line[length] = byte;
                        length += 1;
                    } else {
                        overflow = true;
                    }
                }
            }
        }
    };

    join4(device.run(), commands, writer, join(receiver, status)).await;
}
