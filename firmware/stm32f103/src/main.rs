#![no_std]
#![no_main]

use embassy_executor::Spawner;
use embassy_stm32::usart;
use embedded_io_async::{Read, Write};
mod bme280;
mod bootloader;
mod calibration;
mod display;
mod display_profile;
mod eeprom;
mod hid;
mod ir;
mod memory;
mod radio;
mod radio_filter;
mod rtc;
mod touch;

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
    EXTI15_10 => exti::InterruptHandler<typelevel::EXTI15_10>;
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
    config.rcc.ls = embassy_stm32::rcc::LsConfig::off();

    let mut p = embassy_stm32::init(config);

    // SPI chip selects
    let lcd_cs = Output::new(p.PB8, Level::High, Speed::Low);
    let touch_cs = Output::new(p.PB9, Level::High, Speed::Low);

    // SPI1 master
    let mut spi_config = embassy_stm32::spi::Config::default();
    spi_config.frequency = Hertz(display_profile::SPI_HZ);

    let spi = embassy_stm32::spi::Spi::new_blocking(p.SPI1, p.PA5, p.PA7, p.PA6, spi_config);

    // Continuous hardware PWM
    use embassy_stm32::gpio::{AfioRemap, OutputType};
    use embassy_stm32::timer::{
        Ch1,
        low_level::CountingMode,
        simple_pwm::{PwmPin, SimplePwm},
    };

    let pwm_pin = PwmPin::<peripherals::TIM2, Ch1, AfioRemap<0>>::new(p.PA0, OutputType::PushPull);

    let mut pwm = SimplePwm::new(
        p.TIM2,
        Some(pwm_pin),
        None,
        None,
        None,
        Hertz(4_000),
        CountingMode::EdgeAlignedUp,
    );

    pwm.ch1().set_duty_cycle_percent(0);
    pwm.ch1().enable();

    let mut i2c_config = embassy_stm32::i2c::Config::default();
    i2c_config.frequency = Hertz(100_000);
    i2c_config.timeout = Duration::from_millis(20);

    let i2c = embassy_stm32::i2c::I2c::new_blocking(p.I2C1, p.PB6, p.PB7, i2c_config);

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

    let ir_pin = PwmPin::<peripherals::TIM1, Ch1, AfioRemap<0>>::new(
        p.PA8, OutputType::PushPull
    );

    let mut ir_pwm = SimplePwm::new(
        p.TIM1,
        Some(ir_pin),
        None,
        None,
        None,
        Hertz(38_000),
        CountingMode::EdgeAlignedUp,
    );

    ir_pwm.ch1().set_duty_cycle_percent(0);
    ir_pwm.ch1().enable();

    let ir_transmitting = Cell::new(false);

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

    let ir_input = ExtiInput::new(p.PC14, p.EXTI14, Pull::Up, Irqs);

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
        &ir_transmitting,
        &control,
    );

    let receiver = radio::monitor(rf_inputs, &active, &activity, &events, &control);

    let touch_beep = Cell::new(Instant::now());
    let alarm_beep = Cell::new(None::<(Instant, u16, u8, u8, Option<Instant>)>);
    let alarm_cancel = Cell::new(0u32);
    let stop_alarm = || {
        if alarm_beep.take().is_some() {
            alarm_cancel.set(alarm_cancel.get().wrapping_add(1));
            if control.dtr() { let _ = events.try_send(b"BUZZER END\n"); }
        }
    };

    let status = async {
        let mut last_ir = ir_activity.get();
        let mut ir_beep_until = Instant::now();
        let mut was_connected = false;
        let mut sound_started = None;
        let mut sounding = false;
        let mut last_alarm_pulse = None::<(Instant, u64)>;
        let mut last_rf = active.get();
        let mut last_touch = touch_beep.get();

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

                    let duration = if connected { 500 } else { 2900 };

                    if elapsed >= duration {
                        sound_started = None;
                        false
                    } else {
                        connected || elapsed % 1050 < 800
                    }
                }
                None => false,
            };

            let rf = active.get();
            if rf & !last_rf != 0 || touch_beep.get() != last_touch {
                stop_alarm();
            }
            last_rf = rf;
            last_touch = touch_beep.get();
            if ir_activity.get() != last_ir {
                stop_alarm();
                last_ir = ir_activity.get();
                ir_beep_until = now + Duration::from_millis(45);
            }

            let alarm_sound = if let Some((start, duration, count, output, scheduled)) = alarm_beep.get() {
                let elapsed = now.as_millis().saturating_sub(start.as_millis());
                let period = u64::from(duration) + 250;
                if scheduled.map_or_else(
                    || elapsed >= period * u64::from(count) - 250,
                    |deadline| now >= deadline,
                ) {
                    alarm_beep.set(None);
                    if connected && output != 2 { let _ = events.try_send(b"BUZZER END\n"); }
                    false
                } else {
                    let on = elapsed % period < u64::from(duration);
                    let pulse = (start, elapsed / period);
                    if on && last_alarm_pulse != Some(pulse) {
                        last_alarm_pulse = Some(pulse);
                        if connected && output != 2 { let _ = events.try_send(b"BUZZER PULSE\n"); }
                    }
                    on && output != 1
                }
            } else { last_alarm_pulse = None; false };
            let sound = if alarm_beep.get().is_some() { alarm_sound }
                else { sound || now < ir_beep_until || now < touch_beep.get() };

            if sound != sounding {
                sounding = sound;
                pwm.ch1().set_duty_cycle_percent(if sound { 50 } else { 0 });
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
                    let mut packet = *b"IR1 NEC 00000000 PRESS\n";
                    let hex = b"0123456789ABCDEF";

                    for i in 0..8 {
                        packet[8 + i] = hex[((code >> ((7 - i) * 4)) & 15) as usize];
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

    let i2c = embassy_sync::mutex::Mutex::<NoopRawMutex, _>::new(i2c);
    let clock = Cell::new(None::<rtc::DateTime>);
    let alarm_revision = Cell::new(0u32);

    let calibration = Cell::new(0u8);
    let calibration_points = Cell::new(None::<calibration::Points>);
    let peripheral_config = Cell::new({
        let mut bus = i2c.lock().await;
        eeprom::load_peripherals(&mut bus)
    });

    let calibration_data = Cell::new({
        let mut bus = i2c.lock().await;
        eeprom::load_calibration(&mut bus)
    });

    if calibration_data.get().is_none() && peripheral_config.get().display && peripheral_config.get().touch {
        calibration.set(1);
    }

    let public_ip = core::cell::RefCell::new(display::PublicIp::new());
    let ai_status = Cell::new(None);
    let ha_status = Cell::new(None);
    let display_color = Cell::new({
        let mut bus = i2c.lock().await;
        eeprom::load_color(&mut bus).unwrap_or(0xFF00FF)
    });

    let eeprom_lease = Cell::new(None::<(Instant, u8, bool)>);
    let reload_eeprom = |bus: &mut _| {
        alarm_revision.set(alarm_revision.get().wrapping_add(1));
        calibration_data.set(eeprom::load_calibration(bus));
        calibration_points.set(None);
        peripheral_config.set(eeprom::load_peripherals(bus));
        calibration.set(if calibration_data.get().is_none() && peripheral_config.get().display && peripheral_config.get().touch { 1 } else { 0 });
        display_color.set(eeprom::load_color(bus).unwrap_or(0xFF00FF));
    };
    let bme_task = async {
        let minute_key = |dt: rtc::DateTime| (dt.year, dt.month, dt.day, dt.hour, dt.minute);
        let mut scan_minute = None;
        let mut muted_minute = None;
        let mut scan_index = eeprom::ALARM_COUNT;
        let mut scan_chip = None;
        let mut scan_retry = Instant::now();
        let mut revision_seen = alarm_revision.get();
        let mut cancel_seen = alarm_cancel.get();
        let mut last_pressure_hour = None;
        let mut pressure_revision = alarm_revision.get();
        let mut next_weather = Instant::now();
        let mut temperature = 0i32;
        let mut humidity = 0u32;
        let mut pressure = 0u32;
        let mut address = 0u8;
        let mut samples = 0u32;
        let mut attempts = 0u32;

        loop {
            if eeprom_lease.get().is_some() {
                let mut bus = i2c.lock().await;
                if let Some((until, _, dirty)) = eeprom_lease.get() {
                    if Instant::now() >= until {
                        if dirty { reload_eeprom(&mut bus); }
                        eeprom_lease.set(None);
                    } else {
                        drop(bus);
                        Timer::after_millis(100).await;
                        continue;
                    }
                }
            }
            if calibration.get() == 3
                && let Some(points) = calibration_points.take()
            {
                if !calibration::valid(points) {
                    calibration.set(5);
                } else {
                    let mut bus = i2c.lock().await;
                    if eeprom_lease.get().is_some() {
                        calibration_points.set(Some(points));
                        continue;
                    }

                    if eeprom::save_calibration(&mut bus, points).await.is_some() {
                        calibration_data.set(Some(points));
                        calibration.set(4);
                    } else {
                        calibration.set(6);
                    }
                }
            }

            {
                let mut bus = i2c.lock().await;
                if eeprom_lease.get().is_some() { continue; }
                clock.set(rtc::read(&mut bus));
                if cancel_seen != alarm_cancel.get() {
                    muted_minute = clock.get().map(minute_key);
                    cancel_seen = alarm_cancel.get();
                }
                if let Some(dt) = clock.get() {
                    let key = minute_key(dt);
                    if scan_minute != Some(key) || revision_seen != alarm_revision.get()
                        || (scan_chip.is_none() && Instant::now() >= scan_retry) {
                        scan_retry = Instant::now() + Duration::from_secs(2);
                        scan_minute = Some(key);
                        revision_seen = alarm_revision.get();
                        scan_index = 0;
                        scan_chip = eeprom::configured_chip(&mut bus);
                    }
                    if let Some(chip) = scan_chip {
                        // Four slots per 250 ms iteration: even 100 slots fit comfortably in a minute.
                        for _ in 0..4 {
                            if scan_index >= eeprom::ALARM_COUNT { break; }
                            let index = scan_index;
                            scan_index += 1;
                            if let Some(alarm) = eeprom::alarm_at(&mut bus,chip,index)
                                && alarm.due(dt) {
                                    let fired = alarm.fired(dt);
                                    if eeprom::save_alarm(&mut bus,chip,index,fired).await.is_some()
                                        && cancel_seen == alarm_cancel.get()
                                        && muted_minute != Some(key) && alarm_beep.get().is_none() {
                                        alarm_beep.set(Some((Instant::now(),alarm.duration,alarm.count,alarm.output,
                                            Some(Instant::now()+Duration::from_secs(60)))));
                                    }
                                }
                        }
                    }
                }
                if pressure_revision != alarm_revision.get() {
                    pressure_revision = alarm_revision.get();
                    last_pressure_hour = None;
                }

                if Instant::now() >= next_weather {
                    if let Some(r) = bme280::read(&mut bus).await {
                        if weather.get().is_none() {
                            weather.set(Some(r));
                        }

                        if address != r.address {
                            temperature = 0;
                            humidity = 0;
                            pressure = 0;
                            samples = 0;
                            address = r.address;
                        }

                        temperature += r.temperature;
                        humidity += r.humidity;
                        pressure += r.pressure;
                        samples += 1;
                        if let Some(dt) = clock.get() {
                            let hour = eeprom::pressure_hour(dt);
                            if last_pressure_hour != Some(hour)
                                && eeprom::record_pressure(&mut bus,hour,r.pressure).await.is_some() {
                                    last_pressure_hour = Some(hour);
                                }
                        }
                    }

                    attempts += 1;

                    if attempts == 12 {
                        weather.set(if samples > 0 {
                            Some(bme280::Reading {
                                address,
                                temperature: temperature / samples as i32,
                                humidity: humidity / samples,
                                pressure: pressure / samples,
                            })
                        } else {
                            None
                        });

                        temperature = 0;
                        humidity = 0;
                        pressure = 0;
                        samples = 0;
                        attempts = 0;
                    }

                    // Skip missed samples after a long EEPROM lease.
                    let period = Duration::from_secs(5);
                    next_weather += period;
                    let now = Instant::now();
                    if next_weather <= now { next_weather = now + period; }
                }
            }

            Timer::after_millis(250).await;
        }
    };

    let update_state = Cell::new(0u8);
    let pc_stats = display::Stats::new(None);
    let network = display::Network::new(None);
    let lcd_dc = Output::new(p.PC15, Level::Low, Speed::Low);
    let display_task = display::run(
        spi,
        lcd_cs,
        lcd_dc,
        display::DisplayState {
            calibration: &calibration,
            calibration_points: &calibration_points,
            display_color: &display_color,
            public_ip: &public_ip,
            ai_status: &ai_status,
            ha_status: &ha_status,
            stats: &pc_stats,
            network: &network,
            weather: &weather,
            clock: &clock,
            update_state: &update_state,
        },
        || control.dtr(),
        touch::Touch::new(touch_cs),
        &peripheral_config,
        |raw| {
            touch_beep.set(Instant::now() + Duration::from_millis(45));

            if control.dtr() {
                let mut frame = [0u8; 137];
                let line = b"TOUCH RAW 0000 0000 0000 0000\n";
                frame[..line.len()].copy_from_slice(line);

                for (offset, mut value) in [10, 15, 20, 25].into_iter().zip(raw) {
                    for digit in (offset..offset + 4).rev() {
                        frame[digit] = b'0' + (value % 10) as u8;
                        value /= 10;
                    }
                }

                let _ = data_events.try_send((frame, line.len()));
                if let Some(position) = calibration_data
                    .get()
                    .and_then(|p| calibration::position(p, [raw[0], raw[1]]))
                {
                    let mut frame = [0u8; 137];
                    let line = b"TOUCH XY 000 000\\n";
                    frame[..line.len()].copy_from_slice(line);

                    for (offset, mut value) in [9, 13].into_iter().zip(position) {
                        for digit in (offset..offset + 3).rev() {
                            frame[digit] = b'0' + (value % 10) as u8;
                            value /= 10;
                        }
                    }

                    let _ = data_events.try_send((frame, line.len()));
                }
            }
        },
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
                            let command = &line[..length];
                            // Read-only polling and automatic telemetry must not acknowledge alarms.
                            let service = matches!(command, b"INFO" | b"PING" | b"BOOTLOADER INFO" | b"MEM INFO" | b"BME READ" | b"BME INFO" | b"RTC READ" | b"RTC INFO" | b"NET INFO" | b"I2C INFO" | b"TOUCH CAL INFO" | b"DISPLAY INFO" | b"DISPLAY COLOR INFO" | b"EEPROM INFO" | b"ALARM INFO")
                                || [b"STATS ".as_slice(), b"NET ", b"PUBLIC ", b"AI STATUS ", b"HA STATUS ", b"RTC SET ", b"IR KNOWN ", b"UART TX [Bridge Log] ", b"EEPROM READ ", b"ALARM GET ", b"BUZZER PLAY "].iter().any(|prefix| command.starts_with(prefix))
                                || (command.starts_with(b"ALARM RPC ") && core::str::from_utf8(command).ok().is_some_and(|s| matches!(s.split_whitespace().nth(3), Some("LIST" | "CAPACITY" | "EINFO" | "EREAD" | "EWRITE"))));
                            if !command.is_empty() && !service { stop_alarm(); }
                            match command {
                                command if eeprom::transfer_op(command).is_some() => {
                                    let result = {
                                        let mut bus = i2c.lock().await;
                                        let result = eeprom::transfer_command(&mut bus, command, &eeprom_lease, calibration.get() == 3).await;
                                        if eeprom::transfer_op(command) == Some("EEND")
                                            && let Some((_, _, dirty)) = eeprom_lease.get() {
                                                if dirty { reload_eeprom(&mut bus); }
                                                eeprom_lease.set(None);
                                            }
                                        result
                                    };
                                    if let Some(frame) = result {
                                        data_events.send(frame).await;
                                        length = 0;
                                        overflow = false;
                                        continue;
                                    }
                                    b"ERR EEPROM\n"
                                }
                                command if eeprom_lease.get().is_some() && (command.starts_with(b"ALARM ") || command.starts_with(b"EEPROM WRITE ") || command.starts_with(b"DISPLAY COLOR SET ") || command == b"TOUCH CAL START") => b"ERR EEPROM BUSY\n",
                                b"BOOTLOADER INFO" => match bootloader::version() {
                                    2 => b"BOOTLOADER MISTY V2\n",
                                    1 => b"BOOTLOADER MISTY V1\n",
                                    _ => b"BOOTLOADER LEGACY\n",
                                },
                                b"BOOTLOADER" => {
                                    if bootloader::request() {
                                        update_state.set(1);

                                        let deadline = Instant::now() + Duration::from_secs(2);

                                        while update_state.get() != 2 && Instant::now() < deadline {
                                            Timer::after_millis(10).await;
                                        }

                                        let _ = events.try_send(b"OK BOOTLOADER\n");
                                        Timer::after_millis(100).await;
                                        cortex_m::peripheral::SCB::sys_reset();
                                    }

                                    b"ERR BOOTLOADER\n"
                                }
                                b"RESET" => {
                                    let _ = events.try_send(b"OK RESET\n");
                                    Timer::after_millis(100).await;
                                    cortex_m::peripheral::SCB::sys_reset();
                                }
                                b"NET INFO" => b"NET READY\n",
                                command if command.starts_with(b"NET ") => {
                                    if let Some(values) = display::parse_network(&command[4..]) {
                                        network.set(Some((values, Instant::now())));
                                        b"OK NET\n"
                                    } else {
                                        b"ERR NET\n"
                                    }
                                }
                                command if command.starts_with(b"STATS ") => {
                                    if let Some(values) = display::parse(&command[6..]) {
                                        pc_stats.set(Some((values, embassy_time::Instant::now())));
                                        b"OK STATS\n"
                                    } else {
                                        b"ERR STATS\n"
                                    }
                                }
                                b"RTC READ" => {
                                    let reading = {
                                        let mut bus = i2c.lock().await;
                                        rtc::read(&mut bus)
                                    };

                                    if let Some(dt) = reading {
                                        clock.set(Some(dt));
                                        data_events.send(rtc::frame(dt)).await;
                                        length = 0;
                                        overflow = false;
                                        continue;
                                    }

                                    b"ERR RTC READ\n"
                                }

                                b"TOUCH CAL START" => {
                                    if !peripheral_config.get().display || !peripheral_config.get().touch {
                                        b"ERR TOUCH DISABLED\n"
                                    } else if calibration.get() == 3 {
                                        b"TOUCH CAL RUNNING\n"
                                    } else {
                                        calibration_points.set(None);
                                        calibration.set(1);
                                        b"OK TOUCH CAL START\n"
                                    }
                                }

                                b"TOUCH CAL CANCEL" => {
                                    if calibration.get() == 3 {
                                        b"TOUCH CAL RUNNING\n"
                                    } else {
                                        calibration.set(0);
                                        b"OK TOUCH CAL CANCEL\n"
                                    }
                                }

                                b"TOUCH CAL INFO" => match calibration.get() {
                                    1..=3 => b"TOUCH CAL RUNNING\n",
                                    5 => b"TOUCH CAL INVALID\n",
                                    6 => b"TOUCH CAL EEPROM ERROR\n",
                                    _ if calibration_data.get().is_some() => {
                                        b"TOUCH CAL CAPTURED\n"
                                    }
                                    _ => b"TOUCH CAL REQUIRED\n",
                                },

                                command if command.starts_with(b"PUBLIC ") => {
                                    if public_ip.borrow_mut().receive(&command[7..]).is_some() {
                                        b"OK PUBLIC\n"
                                    } else {
                                        b"ERR PUBLIC\n"
                                    }
                                }

                                command if command.starts_with(b"AI STATUS ") => {
                                    if let Some(status) = display::AiStatus::parse(&command[10..]) {
                                        ai_status.set(Some((status, embassy_time::Instant::now())));
                                        b"OK AI STATUS\n"
                                    } else {
                                        b"ERR AI STATUS\n"
                                    }
                                }

                                command if command.starts_with(b"HA STATUS ") => {
                                    if let Some(status) = display::HaStatus::parse(&command[10..]) {
                                        ha_status.set(Some((status, embassy_time::Instant::now())));

                                        b"OK HA STATUS\n"
                                    } else {
                                        b"ERR HA STATUS\n"
                                    }
                                }

                                b"DISPLAY INFO" => {
                                    data_events.send(peripheral_config.get().frame()).await;
                                    length = 0;
                                    overflow = false;
                                    continue;
                                }
                                command if command.starts_with(b"DISPLAY SET ") || command.starts_with(b"TOUCH SET ") => {
                                    let mut saved = false;
                                    if let Some(next) = peripheral_config.get().changed(command)
                                        && eeprom_lease.get().is_none() && calibration.get() != 3 {
                                        let mut bus = i2c.lock().await;
                                        if eeprom_lease.get().is_none() && eeprom::save_peripherals(&mut bus, next).await.is_some() {
                                            peripheral_config.set(next);
                                            if !next.display || !next.touch {
                                                calibration.set(0);
                                                calibration_points.set(None);
                                            }
                                            saved = true;
                                        }
                                    }
                                    data_events.send(peripheral_config.get().frame()).await;
                                    if saved { b"OK PERIPHERAL CONFIG\n" } else { b"ERR PERIPHERAL CONFIG\n" }
                                }
                                b"DISPLAY COLOR INFO" => {
                                    data_events
                                        .send(eeprom::color_frame(display_color.get()))
                                        .await;
                                    length = 0;
                                    overflow = false;
                                    continue;
                                }

                                command if command.starts_with(b"DISPLAY COLOR SET ") => {
                                    let value = core::str::from_utf8(&command[18..])
                                        .ok()
                                        .filter(|s| s.len() == 6)
                                        .and_then(|s| u32::from_str_radix(s, 16).ok());

                                    if let Some(color) = value {
                                        let mut bus = i2c.lock().await;

                                        if eeprom::save_color(&mut bus, color).await.is_some() {
                                            display_color.set(color);
                                            data_events.send(eeprom::color_frame(color)).await;
                                            length = 0;
                                            overflow = false;
                                            continue;
                                        }
                                    }

                                    b"ERR DISPLAY COLOR\n"
                                }

                                b"MEM INFO" => {
                                    data_events.send(memory::frame()).await;
                                    length = 0;
                                    overflow = false;
                                    continue;
                                }

                                b"RTC INFO" => {
                                    let mut bus = i2c.lock().await;

                                    if rtc::present(&mut bus) {
                                        if rtc::read(&mut bus).is_some() {
                                            b"RTC DS3231 READY\n"
                                        } else {
                                            b"RTC DS3231 UNSYNCED\n"
                                        }
                                    } else {
                                        b"ERR RTC NOT FOUND\n"
                                    }
                                }

                                command if command.starts_with(b"RTC SET ") => {
                                    let mut bus = i2c.lock().await;

                                    if rtc::parse(&command[8..])
                                        .and_then(|dt| rtc::set(&mut bus, dt))
                                        .is_some()
                                    {
                                        clock.set(rtc::read(&mut bus));
                                        b"OK RTC SET\n"
                                    } else {
                                        b"ERR RTC SET\n"
                                    }
                                }

                                command if command.starts_with(b"BUZZER PLAY ") => {
                                    if let Some((duration, count, output)) = eeprom::parse_beep(&command[12..]) {
                                        stop_alarm();
                                        alarm_beep.set(Some((Instant::now(), duration, count, output, None)));
                                        b"OK BUZZER PLAY\n"
                                    } else { b"ERR BUZZER PLAY\n" }
                                }
                                b"BUZZER STOP" => {
                                    stop_alarm();
                                    b"OK BUZZER STOP\n"
                                }
                                command if command.starts_with(b"ALARM ") => {
                                    let result = {
                                        let mut bus = i2c.lock().await;
                                        let result = eeprom::alarm_command(&mut bus, command).await;
                                        if result.is_some() && !service {
                                            alarm_revision.set(alarm_revision.get().wrapping_add(1));
                                        }
                                        result
                                    };
                                    if let Some(frame) = result {
                                        data_events.send(frame).await;
                                        length = 0;
                                        overflow = false;
                                        continue;
                                    }
                                    b"ERR ALARM\n"
                                }
                                command if command.starts_with(b"EEPROM ") => {
                                    let result = {
                                        let mut bus = i2c.lock().await;
                                        eeprom::command(&mut bus, command).await
                                    };

                                    if let Some(frame) = result {
                                        data_events.send(frame).await;
                                        length = 0;
                                        overflow = false;
                                        continue;
                                    }

                                    b"ERR EEPROM\n"
                                }

                                b"PING" => b"PONG\n",
                                b"I2C INFO" => b"I2C1 PB6 PB7 100000\n",
                                b"BME READ" => {
                                    if let Some(frame) =
                                        weather.get().and_then(|reading| reading.frame())
                                    {
                                        data_events.send(frame).await;
                                        length = 0;
                                        overflow = false;
                                        continue;
                                    }

                                    b"ERR BME280 READ\n"
                                }

                                b"BME INFO" => match weather.get().map(|r| r.address) {
                                    Some(0x76) => b"BME280 0x76 ID 0x60\n",
                                    Some(0x77) => b"BME280 0x77 ID 0x60\n",
                                    _ => b"ERR BME280 NOT FOUND\n",
                                },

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
                                command if command == b"IR SEND REPEAT" => {
                                    ir_transmitting.set(true);

                                    ir_pwm.ch1().set_duty_cycle_percent(33);
                                    Timer::after_micros(9000).await;
                                    ir_pwm.ch1().set_duty_cycle_percent(0);
                                    Timer::after_micros(2250).await;
                                    ir_pwm.ch1().set_duty_cycle_percent(33);
                                    Timer::after_micros(560).await;
                                    ir_pwm.ch1().set_duty_cycle_percent(0);

                                    Timer::after_millis(20).await;
                                    ir_transmitting.set(false);

                                    b"OK IR SEND\n"
                                }
                                command if command.starts_with(b"IR SEND NEC ")
                                    || command.starts_with(b"IR SEND BURST ") => {
                                    let burst = command.starts_with(b"IR SEND BURST ");
                                    let code = core::str::from_utf8(&command[if burst { 14 } else { 12 }..])
                                        .ok()
                                        .filter(|s| s.len() == 8)
                                        .and_then(|s| u32::from_str_radix(s, 16).ok());

                                    if let Some(code) = code {
                                        ir_transmitting.set(true);
                                        let started = Instant::now();

                                        ir_pwm.ch1().set_duty_cycle_percent(33);
                                        Timer::after_micros(9000).await;
                                        ir_pwm.ch1().set_duty_cycle_percent(0);
                                        Timer::after_micros(4500).await;

                                        for byte in code.to_be_bytes() {
                                            for bit in 0..8 {
                                                ir_pwm.ch1().set_duty_cycle_percent(33);
                                                Timer::after_micros(560).await;
                                                ir_pwm.ch1().set_duty_cycle_percent(0);

                                                Timer::after_micros(
                                                    if byte & (1 << bit) != 0 {
                                                        1690
                                                    } else {
                                                        560
                                                    }
                                                ).await;
                                            }
                                        }

                                        ir_pwm.ch1().set_duty_cycle_percent(33);
                                        Timer::after_micros(560).await;
                                        ir_pwm.ch1().set_duty_cycle_percent(0);

                                        if burst {
                                            for repeat in 1..=3 {
                                                Timer::at(started + Duration::from_millis(108 * repeat)).await;

                                                ir_pwm.ch1().set_duty_cycle_percent(33);
                                                Timer::after_micros(9000).await;
                                                ir_pwm.ch1().set_duty_cycle_percent(0);
                                                Timer::after_micros(2250).await;
                                                ir_pwm.ch1().set_duty_cycle_percent(33);
                                                Timer::after_micros(560).await;
                                                ir_pwm.ch1().set_duty_cycle_percent(0);
                                            }
                                        }

                                        Timer::after_millis(20).await;
                                        ir_transmitting.set(false);

                                        b"OK IR SEND\n"
                                    } else {
                                        b"ERR IR SEND\n"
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
            join(
                receiver,
                join(
                    status,
                    join(infrared, join(hid_task, join(display_task, bme_task))),
                ),
            ),
        ),
    )
    .await;
}
