use crate::{FirmwareRow, SettingsWindow};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{self, PlatformError, WindowAdapter};
use slint::{ComponentHandle, ModelRc, PhysicalSize, Rgb8Pixel};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

struct TestPlatform(Rc<MinimalSoftwareWindow>, Rc<Cell<Duration>>);

impl platform::Platform for TestPlatform {
    fn duration_since_start(&self) -> Duration {
        self.1.get()
    }
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }
}

#[test]
fn update_requires_an_explicit_confirmation_on_the_same_row() {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(exercise_settings)
        .unwrap()
        .join()
        .unwrap();
}

fn exercise_settings() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    let clock = Rc::new(Cell::new(Duration::from_secs(1)));
    platform::set_platform(Box::new(TestPlatform(window.clone(), clock.clone()))).unwrap();
    let ui = SettingsWindow::new().unwrap();
    let calls = Rc::new(RefCell::new(Vec::new()));
    let sent = calls.clone();
    ui.on_firmware_update(move |uid, key| sent.borrow_mut().push((uid, key)));
    let rows = [
        FirmwareRow {
            uid: "000000000000000000000001".into(),
            update_key: "000000000000000000000001/app/1".into(),
            connect_enabled: true,
            connected: true,
            ..Default::default()
        },
        FirmwareRow {
            uid: "000000000000000000000002".into(),
            update_key: "000000000000000000000002/dfu/1-2/2".into(),
            bootloader: 3,
            ..Default::default()
        },
    ];
    ui.set_firmware_rows(ModelRc::from(&rows[..]));
    ui.show().unwrap();
    window.set_size(PhysicalSize::new(1880, 980));
    let mut pixels = vec![Rgb8Pixel::default(); 1880 * 980];
    for page in [0, 7, 12, 7] {
        ui.set_active_page(page);
        platform::update_timers_and_animations();
        ui.window().request_redraw();
        assert!(window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, 1880);
        }));
        assert!(pixels.iter().any(|v| *v != pixels[0]));
        assert!(calls.borrow().is_empty());
    }

    // Centers of Update and Recover at the preferred window size, scale 1.
    // The callback is local to this test and has no serial or DFU connection.
    let advance = |ms| {
        clock.set(clock.get() + Duration::from_millis(ms));
        platform::update_timers_and_animations();
    };
    let click = |y| {
        use platform::{PointerEventButton, WindowEvent};
        let position = slint::LogicalPosition::new(1718., y);
        let button = PointerEventButton::Left;
        window.dispatch_event(WindowEvent::PointerMoved { position });
        window.dispatch_event(WindowEvent::PointerPressed { position, button });
        window.dispatch_event(WindowEvent::PointerReleased { position, button });
        advance(60);
    };
    click(102.);
    click(102.);
    advance(600);
    assert!(calls.borrow().is_empty(), "double-click");
    click(142.);
    advance(650);
    assert!(calls.borrow().is_empty(), "different device");
    click(142.);
    assert_eq!(
        &*calls.borrow(),
        &[(rows[1].uid.clone(), rows[1].update_key.clone())]
    );
    calls.borrow_mut().clear();

    click(102.);
    advance(8100);
    click(102.);
    assert!(calls.borrow().is_empty(), "expired");
    ui.set_eeprom_busy(true);
    advance(700);
    click(102.);
    ui.set_eeprom_busy(false);
    advance(700);
    click(102.);
    assert!(calls.borrow().is_empty(), "EEPROM conflict");
    ui.set_active_page(0);
    advance(100);
    ui.set_active_page(7);
    advance(700);
    click(102.);
    assert!(calls.borrow().is_empty(), "page change");
    advance(700);
    click(102.);
    assert_eq!(
        &*calls.borrow(),
        &[(rows[0].uid.clone(), rows[0].update_key.clone())]
    );
    ui.hide().unwrap();
}
