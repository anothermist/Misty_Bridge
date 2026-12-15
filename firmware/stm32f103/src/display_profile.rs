//! The only implemented display profile. This is a firmware capability,
//! not a physical presence test. Extend when additional drivers are ready.
macro_rules! profile {
    ($driver:literal, $orientation:literal, $mhz:literal, $touch:literal) => {
        pub const SPI_HZ: u32 = $mhz * 1_000_000;
        pub const INFO: &[u8] = concat!(
            "DISPLAY CONFIG ", $driver, "|", $orientation, "|",
            stringify!($mhz), " MHz|", $touch, "\n"
        ).as_bytes();
    };
}
profile!("ILI9341 240x320", "Portrait", 36, "XPT2046");
