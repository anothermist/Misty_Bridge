unsafe extern "C" {
    static __sidata: u8;
    static __sdata: u8;
    static __edata: u8;
    static __sheap: u8;
    static _stack_start: u8;
}

pub fn frame() -> ([u8; 137], usize) {
    let (flash_used, flash_total, ram_used, ram_total) = unsafe {
        let data_size = &raw const __edata as usize - &raw const __sdata as usize;

        let flash_used = &raw const __sidata as usize + data_size - 0x08002000;

        let factory_kib = core::ptr::read_volatile(0x1ffff7e0 as *const u16) as usize;

        let flash_kib =
            if embassy_stm32::uid::uid_hex().eq_ignore_ascii_case("51FF74064970515631122487") {
                128
            } else {
                factory_kib
            };

        (
            flash_used,
            flash_kib.saturating_sub(8) * 1024,
            &raw const __sheap as usize - 0x20000000,
            &raw const _stack_start as usize - 0x20000000,
        )
    };

    let mut frame = [0u8; 137];
    let line = b"MEM DATA 000000 000000 000000 000000\n";
    frame[..line.len()].copy_from_slice(line);

    for (offset, mut value) in
        [9, 16, 23, 30]
            .into_iter()
            .zip([flash_used, flash_total, ram_used, ram_total])
    {
        for digit in (offset..offset + 6).rev() {
            frame[digit] = b'0' + (value % 10) as u8;
            value /= 10;
        }
    }

    (frame, line.len())
}
