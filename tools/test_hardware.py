"""Check wiring, USB identities, Flash layout and the SWD/DFU capacity guards."""
from pathlib import Path
import re
import struct
import unittest

ROOT = Path(__file__).resolve().parents[1]
PINS = [
    ['PB12', 'PB13', 'PB14', 'PB15'],
    ['PA1', 'PA2', 'PA3', 'PA4'],
    ['PB0', 'PB1', 'PB10', 'PB11'],
    ['PA15', 'PB3', 'PB4', 'PB5'],
]


class Wiring(unittest.TestCase):
    def test_usb_ids_and_access_rules(self):
        main = (ROOT / 'firmware/stm32f103/src/main.rs').read_text()
        serial = (ROOT / 'desktop/src/serial.rs').read_text()
        updater = (ROOT / 'desktop/src/firmware_update.rs').read_text()
        rules = (ROOT / 'packaging/70-misty-bridge.rules').read_text().splitlines()
        app_ids = re.search(r'embassy_usb::Config::new\(0x(\w+), 0x(\w+)\)', main).groups()
        self.assertEqual(app_ids, ('c0de', 'cafe'))
        self.assertIn('config.serial_number = Some(uid_hex())', main)
        for key, value in zip(('VID', 'PID'), app_ids):
            self.assertIn(f'const {key}: u16 = 0x{value}', serial)
        for ids, subsystem, attr in [(app_ids, 'tty', 'ATTRS'), (('1209', 'db42'), 'usb', 'ATTR')]:
            matches = [line for line in rules if f'SUBSYSTEM=="{subsystem}"' in line
                       and f'{attr}{{idVendor}}=="{ids[0]}"' in line
                       and f'{attr}{{idProduct}}=="{ids[1]}"' in line and 'TAG+="uaccess"' in line]
            self.assertEqual(len(matches), 1)
            for value in ids:
                self.assertIn(f'"{value}"', updater)
            if subsystem == 'usb':
                self.assertIn('ATTR{product}=="Misty Bridge STM32F103 Bootloader"', matches[0])

    def test_verified_flash_uid_and_slot(self):
        directory = ROOT / 'firmware/stm32f103'
        flash = (directory / 'flash.sh').read_text()
        updater = (ROOT / 'desktop/src/firmware_update.rs').read_text().split('#[cfg(test)]')[0]
        memory = (directory / 'memory.x').read_text()
        self.assertRegex(memory, r'FLASH\s*:\s*ORIGIN = 0x08002000, LENGTH = 120K')
        self.assertRegex(memory, r'RAM\s*:\s*ORIGIN = 0x20000000, LENGTH = 20K')
        self.assertIn('size > 57344', flash)
        self.assertIn('set FLASH_SIZE 0x20000', flash)
        self.assertIn('read_memory 0x1FFFF7E8 32 3', flash)
        words = re.findall(r'\[lindex \$uid (\d)\] != (0x[0-9A-Fa-f]+)', flash)
        self.assertEqual([i for i, _ in words], ['0', '1', '2'])
        uid = b''.join(struct.pack('<I', int(word, 16)) for _, word in words).hex().upper()
        self.assertIn('1 => 57344', updater)
        self.assertIn(f'2 if uid == "{uid}" => 122880', updater)
        self.assertLess(flash.index('"${guard_options[@]}"'), flash.index('flash write_image'))
        self.assertIn('flash write_image erase {$image} 0x08002000 bin', flash)
        self.assertIn('verify_image {$image} 0x08002000 bin', flash)

    def test_rf_inputs(self):
        main = (ROOT / 'firmware/stm32f103/src/main.rs').read_text()
        actions = (ROOT / 'desktop/src/actions.rs').read_text()
        doc = (ROOT / 'hardware/STM32F103.md').read_text()
        inputs = actions.split('pub const INPUTS:', 1)[1].split('= [', 1)[1].split('];', 1)[0]
        expected = [(pin, f'RF{group} D{index}') for group, pins in enumerate(PINS, 1)
                    for index, pin in enumerate(pins)]
        matches = re.findall(
            r'Input::new\(p\.(P[A-C]\d+),\s*Pull::Down\),\s*'
            r'b"(RF\d D\d) PRESS\\n",\s*b"(RF\d D\d) RELEASE\\n"', main)
        self.assertEqual(matches, [(pin, key, key) for pin, key in expected])
        self.assertEqual(re.findall(r'"([^"]+)"', inputs), [key for _, key in expected])
        for group, pins in enumerate(PINS, 1):
            self.assertIn(f'RF{group} D0–D3 | {", ".join(pins)} |', doc)


if __name__ == '__main__':
    unittest.main()
