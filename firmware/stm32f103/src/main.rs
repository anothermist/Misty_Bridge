#![no_std]
#![no_main]

use embassy_executor::Spawner;
use embassy_futures::join::join;
use embassy_stm32::{
    Config, bind_interrupts,
    gpio::{Level, Output, Speed},
    peripherals,
    rcc::*,
    time::Hertz,
    uid::uid_hex,
    usb,
};
use embassy_time::Timer;
use embassy_usb::{
    Builder,
    class::cdc_acm::{CdcAcmClass, State},
};
use panic_halt as _;

bind_interrupts!(struct Irqs {
    USB_LP_CAN1_RX0 => usb::InterruptHandler<peripherals::USB>;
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

    config.manufacturer = Some("HOMEBRIDGE");
    config.product = Some("HOMEBRIDGE STM32F103");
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

    let mut serial = CdcAcmClass::new(&mut builder, &mut state, 64);

    let mut device = builder.build();

    let commands = async {
        let mut packet = [0u8; 64];
        let mut line = [0u8; 128];

        loop {
            serial.wait_connection().await;

            let mut length = 0;
            let mut overflow = false;

            'connected: loop {
                let count = match serial.read_packet(&mut packet).await {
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
                                b"INFO" => b"HOMEBRIDGE STM32F103 v0.1.0\n",
                                b"LED ON" => {
                                    led.set_low();
                                    b"OK LED ON\n"
                                }
                                b"LED OFF" => {
                                    led.set_high();
                                    b"OK LED OFF\n"
                                }
                                _ => b"ERR UNKNOWN COMMAND\n",
                            }
                        };

                        length = 0;
                        overflow = false;

                        if serial.write_packet(response).await.is_err() {
                            break 'connected;
                        }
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

    join(device.run(), commands).await;
}
