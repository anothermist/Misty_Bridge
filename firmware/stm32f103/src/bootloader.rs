use core::ptr::{read_volatile, write_volatile};

const RCC_APB1ENR: *mut u32 = 0x4002101C as *mut u32;
const PWR_CR: *mut u32 = 0x40007000 as *mut u32;
const BKP_DR1: *mut u16 = 0x40006C04 as *mut u16;
const BOOT_MAGIC: u16 = 0x4F42;

pub fn request() -> bool {
    unsafe {
        // Enable PWR and BKP peripheral clocks.
        write_volatile(RCC_APB1ENR, read_volatile(RCC_APB1ENR) | (3 << 27));
        let _ = read_volatile(RCC_APB1ENR);

        // Disable backup domain write protection.
        write_volatile(PWR_CR, read_volatile(PWR_CR) | (1 << 8));

        for _ in 0..1000 {
            if read_volatile(PWR_CR) & (1 << 8) != 0 {
                write_volatile(BKP_DR1, BOOT_MAGIC);
                cortex_m::asm::dsb();
                return read_volatile(BKP_DR1) == BOOT_MAGIC;
            }
        }

        false
    }
}

fn contains_marker(marker: &[u8]) -> bool {
    const BASE: usize = 0x08000000;
    const SIZE: usize = 8192;

    (0..=SIZE - marker.len()).any(|offset| {
        marker
            .iter()
            .enumerate()
            .all(|(i, &byte)| unsafe { read_volatile((BASE + offset + i) as *const u8) == byte })
    })
}

pub fn version() -> u8 {
    if !contains_marker(b"Misty Bridge STM32F103 Bootloader\0") {
        return 0;
    }

    if contains_marker(b"Misty Bridge STM32F103 DFU v2\0") {
        2
    } else if contains_marker(b"Misty Bridge STM32F103 DFU v1\0") {
        1
    } else {
        0
    }
}
