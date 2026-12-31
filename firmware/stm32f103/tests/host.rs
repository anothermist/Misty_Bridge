// Run rustc --edition 2024 --test tests/host.rs on the host.
#![allow(dead_code)]
#[path = "../src/radio_filter.rs"]
mod radio_filter;
#[path = "../src/rtc.rs"]
mod rtc;
#[path = "../src/nec.rs"]
mod nec;
#[path = "../src/wire.rs"]
mod wire;
#[path = "../src/hid.rs"]
mod hid;

#[test]
fn keyboard_and_media_release_the_correct_report() {
    let (keys, release, len) = hid::Report::parse(b"HID KEY 02 04").unwrap().packets();
    assert_eq!(&keys[..len], &[1, 2, 0, 4, 0, 0, 0, 0, 0]);
    assert_eq!(&release[..len], &[1, 0, 0, 0, 0, 0, 0, 0, 0]);
    let (media, release, len) = hid::Report::parse(b"HID MEDIA 0123").unwrap().packets();
    assert_eq!(&media[..len], &[2, 0x23, 1]);
    assert_eq!(&release[..len], &[2, 0, 0]);
    for invalid in ["HID KEY 00 74", "HID KEY 00 04 X", "HID MEDIA 0", "HID MEDIA 400"] {
        assert!(hid::Report::parse(invalid.as_bytes()).is_none());
    }
}
