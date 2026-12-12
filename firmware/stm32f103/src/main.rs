#![no_std]
#![no_main]

use embassy_executor::Spawner;
use embassy_stm32::usart;
use embedded_io_async::{Read, Write};
mod bme280;
mod display;
mod hid;
mod ir;
mod radio;
mod radio_filter;

use core::cell::Cell;
use embassy_futures::join::{join, join4};
use embassy_futures::select::{Either, select};
use embassy_stm32::gpio::Pull;
use embassy_stm32::{
    Config, bind_interrupts,
    gpio::{Input, Level, Output, Speed, SwjCfg},
    peripherals,
    rcc::*,
    time::Hertz,
    uid::uid_hex,
    usb,
};
use embassy_stm32::{exti, exti::ExtiInput, interrupt::typelevel};
use embassy_sync::{blocking_mutex::raw::NoopRawMutex, channel::Channel};
use embassy_time::Timer;
use embassy_time::{Duration, Instant};
use embassy_usb::class::hid as usb_hid;
use embassy_usb::{
    Builder,
    class::cdc_acm::{CdcAcmClass, State},
};
use panic_halt as _;

bind_interrupts!(struct Irqs {
    USART1 => usart::BufferedInterruptHandler<peripherals::USART1>;
    USB_LP_CAN1_RX0 => usb::InterruptHandler<peripherals::USB>;
    EXTI9_5 => exti::InterruptHandler<typelevel::EXTI9_5>;
});

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let mut config = Config::default();
    config.swj = SwjCfg::SwdOnly;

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

    // SPI chip selects
    let _spi_cs1 = Output::new(p.PB8, Level::High, Speed::Low);
    let _spi_cs2 = Output::new(p.PB9, Level::High, Speed::Low);

    // SPI1 master
    let mut spi_config = embassy_stm32::spi::Config::default();
    spi_config.frequency = Hertz(36_000_000);

    let _spi = embassy_stm32::spi::Spi::new_blocking_txonly(
        p.SPI1, p.PA5, p.PA7, spi_config,
    );

    // Continuous hardware PWM
    use embassy_stm32::gpio::{AfioRemap, OutputType};
    use embassy_stm32::timer::{
        Ch1,
        low_level::CountingMode,
        simple_pwm::{PwmPin, SimplePwm},
    };

    let pwm_pin = PwmPin::<
        peripherals::TIM2, Ch1, AfioRemap<0>
    >::new(p.PA0, OutputType::PushPull);

    let mut pwm = SimplePwm::new(
        p.TIM2,
        Some(pwm_pin),
        None, None, None,
        Hertz(4_000),
        CountingMode::EdgeAlignedUp,
    );

    pwm.ch1().set_duty_cycle_percent(0);
    pwm.ch1().enable();


    let mut i2c_config = embassy_stm32::i2c::Config::default();
    i2c_config.frequency = Hertz(100_000);
    i2c_config.timeout = Duration::from_millis(20);

    let mut i2c = embassy_stm32::i2c::I2c::new_blocking(p.I2C1, p.PB6, p.PB7, i2c_config);

    let mut uart_config = usart::Config::default();
    uart_config.baudrate = 115_200;
    uart_config.rx_pull = Pull::Up;

    let mut uart_tx_buffer = [0u8; 256];
    let mut uart_rx_buffer = [0u8; 256];

    let uart = usart::BufferedUart::new(
        p.USART1,
        p.PA10,
        p.PA9,
        &mut uart_tx_buffer,
        &mut uart_rx_buffer,
        Irqs,
        uart_config,
    )
    .unwrap();

    let (mut uart_tx, mut uart_rx) = uart.split();

    let data_events = Channel::<NoopRawMutex, ([u8; 137], usize), 4>::new();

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

    let mut hid_state = usb_hid::State::new();

    let mut builder = Builder::new(
        driver,
        config,
        &mut descriptors,
        &mut bos,
        &mut [],
        &mut control,
    );

    let serial = CdcAcmClass::new(&mut builder, &mut state, 64);

    let mut hid_writer = usb_hid::HidWriter::<_, 9>::new(
        &mut builder,
        &mut hid_state,
        usb_hid::Config {
            report_descriptor: hid::DESCRIPTOR,
            request_handler: None,
            poll_ms: 10,
            max_packet_size: 16,
            hid_subclass: usb_hid::HidSubclass::No,
            hid_boot_protocol: usb_hid::HidBootProtocol::None,
        },
    );

    let mut device = builder.build();

    let hid_events = Channel::<NoopRawMutex, hid::Report, 8>::new();

    let rf_inputs: [(Input<'_>, &'static [u8], &'static [u8]); 16] = [
        (
            Input::new(p.PB12, Pull::Down),
            b"RF1 D0 PRESS\n",
            b"RF1 D0 RELEASE\n",
        ),
        (
            Input::new(p.PB13, Pull::Down),
            b"RF1 D1 PRESS\n",
            b"RF1 D1 RELEASE\n",
        ),
        (
            Input::new(p.PB14, Pull::Down),
            b"RF1 D2 PRESS\n",
            b"RF1 D2 RELEASE\n",
        ),
        (
            Input::new(p.PB15, Pull::Down),
            b"RF1 D3 PRESS\n",
            b"RF1 D3 RELEASE\n",
        ),
        (
            Input::new(p.PA1, Pull::Down),
            b"RF2 D0 PRESS\n",
            b"RF2 D0 RELEASE\n",
        ),
        (
            Input::new(p.PA2, Pull::Down),
            b"RF2 D1 PRESS\n",
            b"RF2 D1 RELEASE\n",
        ),
        (
            Input::new(p.PA3, Pull::Down),
            b"RF2 D2 PRESS\n",
            b"RF2 D2 RELEASE\n",
        ),
        (
            Input::new(p.PA4, Pull::Down),
            b"RF2 D3 PRESS\n",
            b"RF2 D3 RELEASE\n",
        ),
        (
            Input::new(p.PB0, Pull::Down),
            b"RF3 D0 PRESS\n",
            b"RF3 D0 RELEASE\n",
        ),
        (
            Input::new(p.PB1, Pull::Down),
            b"RF3 D1 PRESS\n",
            b"RF3 D1 RELEASE\n",
        ),
        (
            Input::new(p.PB10, Pull::Down),
            b"RF3 D2 PRESS\n",
            b"RF3 D2 RELEASE\n",
        ),
        (
            Input::new(p.PB11, Pull::Down),
            b"RF3 D3 PRESS\n",
            b"RF3 D3 RELEASE\n",
        ),
        (
            Input::new(p.PA15, Pull::Down),
            b"RF4 D0 PRESS\n",
            b"RF4 D0 RELEASE\n",
        ),
        (
            Input::new(p.PB3, Pull::Down),
            b"RF4 D1 PRESS\n",
            b"RF4 D1 RELEASE\n",
        ),
        (
            Input::new(p.PB4, Pull::Down),
            b"RF4 D2 PRESS\n",
            b"RF4 D2 RELEASE\n",
        ),
        (
            Input::new(p.PB5, Pull::Down),
            b"RF4 D3 PRESS\n",
            b"RF4 D3 RELEASE\n",
        ),
    ];

    let ir_input = ExtiInput::new(p.PA8, p.EXTI8, Pull::Up, Irqs);

    let (mut tx, mut rx, control) = serial.split_with_control();

    let events = radio::Events::new();
    let active = Cell::new(0u32);
    let activity = Cell::new(Instant::now());

    let ir_events = ir::Events::new();
    let ir_code = Cell::new(None::<u32>);
    let ir_activity = Cell::new(Instant::now());
    let ir_known = Cell::new(false);

    let infrared = ir::monitor(
        ir_input,
        &ir_events,
        &ir_code,
        &ir_activity,
        &ir_known,
        &control,
    );

    let receiver = radio::monitor(rf_inputs, &active, &activity, &events, &control);

    let status = async {
        let mut was_connected = false;
        let mut sound_started = None;
        let mut sounding = false;

        loop {
            let now = Instant::now();
            let connected = control.dtr();

            if connected != was_connected {
                was_connected = connected;
                sound_started = Some(now.as_millis());
            }

            let sound = match sound_started {
                Some(start) => {
                    let elapsed = now.as_millis() - start;

                    if connected {
                        elapsed < 500
                    } else {
                        elapsed < 2900 && elapsed % 1050 < 800
                    }
                }
                None => false,
            };

            if sound != sounding {
                sounding = sound;
                pwm.ch1().set_duty_cycle_percent(
                    if sound { 50 } else { 0 }
                );
            }


            let on = if now < ir_activity.get() {
                let period = if ir_known.get() { 250 } else { 50 };
                (now.as_millis() / period) % 2 == 0
            } else if active.get() != 0 || now < activity.get() {
                (now.as_millis() / 250) % 2 == 0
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

    let uart_receiver = async {
        let mut chunk = [0u8; 64];
        let mut line = [0u8; 128];
        let mut length = 0usize;
        let mut overflow = false;

        loop {
            let count = match uart_rx.read(&mut chunk).await {
                Ok(count) => count,
                Err(_) => {
                    length = 0;
                    overflow = false;
                    Timer::after_millis(1).await;
                    continue;
                }
            };

            for &byte in &chunk[..count] {
                if byte == b'\r' {
                    continue;
                }

                if byte == b'\n' {
                    if control.dtr() {
                        if overflow {
                            let _ = events.try_send(b"ERR UART LINE TOO LONG\n");
                        } else if core::str::from_utf8(&line[..length]).is_err() {
                            let _ = events.try_send(b"ERR UART INVALID UTF8\n");
                        } else if length != 0 {
                            let mut frame = [0u8; 137];

                            frame[..8].copy_from_slice(b"UART RX ");
                            frame[8..8 + length].copy_from_slice(&line[..length]);
                            frame[8 + length] = b'\n';

                            if data_events.try_send((frame, length + 9)).is_err() {
                                let _ = events.try_send(b"ERR UART RX QUEUE FULL\n");
                            }
                        }
                    }

                    length = 0;
                    overflow = false;
                } else if length < line.len() {
                    line[length] = byte;
                    length += 1;
                } else {
                    overflow = true;
                }
            }
        }
    };

    let writer = async {
        loop {
            match select(
                select(events.receive(), ir_events.receive()),
                data_events.receive(),
            )
            .await
            {
                Either::First(Either::First(message)) => {
                    if control.dtr() {
                        let _ = tx.write_packet(message).await;
                    }
                }
                Either::First(Either::Second(code)) => {
                    let mut packet = *b"IR1 HASH 00000000 PRESS\n";
                    let hex = b"0123456789ABCDEF";

                    for i in 0..8 {
                        packet[9 + i] = hex[((code >> ((7 - i) * 4)) & 15) as usize];
                    }

                    if control.dtr() {
                        let _ = tx.write_packet(&packet).await;
                    }
                }
                Either::Second((frame, length)) => {
                    if control.dtr() {
                        let mut sent = true;

                        for packet in frame[..length].chunks(64) {
                            if tx.write_packet(packet).await.is_err() {
                                sent = false;
                                break;
                            }
                        }

                        if sent && length % 64 == 0 {
                            let _ = tx.write_packet(&[]).await;
                        }
                    }
                }
            }
        }
    };

    let hid_task = async {
        loop {
            let report = hid_events.receive().await;
            let (press, release, len) = report.packets();

            let pressed = embassy_time::with_timeout(
                Duration::from_millis(250),
                hid_writer.write(&press[..len]),
            )
            .await;

            Timer::after_millis(30).await;

            let released = embassy_time::with_timeout(
                Duration::from_millis(250),
                hid_writer.write(&release[..len]),
            )
            .await;

            let result: &[u8] = if matches!(pressed, Ok(Ok(()))) && matches!(released, Ok(Ok(()))) {
                b"OK HID\n"
            } else {
                b"ERR HID WRITE\n"
            };

            let _ = events.try_send(result);
        }
    };

    let weather = Cell::new(None::<bme280::Reading>);
    let clock = Cell::new(None::<(u32, Instant)>);

    let bme_task = async {
        loop {
            weather.set(bme280::read(&mut i2c).await);
            Timer::after_millis(60_000).await;
        }
    };

    let pc_stats = display::Stats::new(None);
    let lcd_dc = Output::new(p.PA6, Level::Low, Speed::Low);
    let display_task = display::run(
        _spi, _spi_cs1, lcd_dc,
        &pc_stats, &weather, &clock,
        || control.dtr()
    );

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
                                b"RESET" => {
                                    let _ = events.try_send(b"OK RESET\n");
                                    Timer::after_millis(100).await;
                                    cortex_m::peripheral::SCB::sys_reset();
                                }
                                command if command.starts_with(b"STATS ") => {
                                    if let Some(values) = display::parse(&command[6..]) {
                                        pc_stats.set(Some((values, embassy_time::Instant::now())));
                                        b"OK STATS\n"
                                    } else {
                                        b"ERR STATS\n"
                                    }
                                }
                                b"PING" => b"PONG\n",
                                b"I2C INFO" => b"I2C1 PB6 PB7 100000\n",
                                b"BME READ" => {
                                    if let Some(frame) = weather.get()
                                        .and_then(|reading| reading.frame())
                                    {
                                        data_events.send(frame).await;
                                        length = 0;
                                        overflow = false;
                                        continue;
                                    }

                                    b"ERR BME280 READ\\n"
                                }

                                b"BME INFO" => {
                                    match weather.get().map(|r| r.address) {
                                        Some(0x76) => b"BME280 0x76 ID 0x60\\n",
                                        Some(0x77) => b"BME280 0x77 ID 0x60\\n",
                                        _ => b"ERR BME280 NOT FOUND\\n",
                                    }
                                }

                                command if command.starts_with(b"TIME ") => {
                                    let timestamp = core::str::from_utf8(&command[5..])
                                        .ok()
                                        .and_then(|s| s.parse::<u32>().ok());

                                    match timestamp {
                                        Some(t) if (946684800..4102444800).contains(&t) => {
                                            clock.set(Some((t, Instant::now())));
                                            b"OK TIME\\n"
                                        }
                                        _ => b"ERR TIME\\n",
                                    }
                                }

                                command if command.starts_with(b"UART TX ") => {
                                    let result = embassy_time::with_timeout(
                                        Duration::from_millis(250),
                                        async {
                                            uart_tx.write_all(&command[8..]).await?;
                                            uart_tx.write_all(b"\n").await?;
                                            uart_tx.flush().await
                                        },
                                    )
                                    .await;

                                    match result {
                                        Ok(Ok(())) => b"OK UART TX\n",
                                        _ => b"ERR UART TX\n",
                                    }
                                }
                                command if command.starts_with(b"HID ") => {
                                    match hid::Report::parse(command) {
                                        Some(report) => {
                                            if hid_events.try_send(report).is_ok() {
                                                b"OK HID QUEUED\n"
                                            } else {
                                                b"ERR HID BUSY\n"
                                            }
                                        }
                                        None => b"ERR HID COMMAND\n",
                                    }
                                }
                                command if command.starts_with(b"IR KNOWN ") => {
                                    let code = core::str::from_utf8(&command[9..])
                                        .ok()
                                        .and_then(|s| u32::from_str_radix(s, 16).ok());

                                    if code.is_some()
                                        && code == ir_code.get()
                                        && Instant::now() < ir_activity.get()
                                    {
                                        ir_known.set(true);
                                        ir_activity
                                            .set(Instant::now() + Duration::from_millis(750));

                                        b"OK IR KNOWN\n"
                                    } else {
                                        b"ERR IR CODE\n"
                                    }
                                }
                                b"INFO" => concat!(
                                    "Misty Bridge STM32F103 v",
                                    env!("CARGO_PKG_VERSION"),
                                    "\n"
                                )
                                .as_bytes(),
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

    join4(
        device.run(),
        commands,
        writer,
        join(
            uart_receiver,
            join(receiver, join(status, join(infrared, join(hid_task, join(display_task, bme_task))))),
        ),
    )
    .await;
}
