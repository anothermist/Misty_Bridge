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
