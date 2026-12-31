"""Offline regression tests for Misty Bridge EEPROM handling."""
import csv
import tempfile
import unittest
import zlib
from pathlib import Path

import eeprom as ee


class Images(unittest.TestCase):
    def test_supported_sizes_and_corrupt_headers(self):
        for kib in ee.SIZES:
            size = kib * 1024
            data = ee.empty(size)
            self.assertEqual(ee.check(data), size)
            self.assertEqual(ee.migrate(data, size), data)
            data[31] ^= 1
            with self.assertRaises(ValueError):
                ee.migrate(data, size)

    def test_unknown_and_damaged_signatures_are_not_legacy(self):
        for version in (b'MB02', b'MB03'):
            for bad in (b'MB04', b'XB02', b'ABCD'):
                with self.subTest(version=version, bad=bad):
                    image = bytearray(4096)
                    image[:32] = ee.header(4096, version)
                    image[:4] = bad
                    with self.assertRaises(ValueError):
                        ee.migrate(image, 4096)
        self.assertEqual(ee.migrate(bytes(4096), 4096), ee.empty(4096))

    def test_noop_migration_is_byte_exact_including_damaged_history(self):
        for kib in ee.SIZES:
            data = ee.empty(kib * 1024)
            data[32:] = (bytes(range(256)) * (4 * kib))[32:]
            self.assertEqual(ee.migrate(data, len(data)), data)

    def test_invalidated_page_zero_cannot_produce_an_empty_replacement(self):
        for offset, value in [(32, b'DC01'), (128, b'TC01'), (0x0200, b'RF'),
                              (0x0400, b'AL01'), (0x0C00, ee.block_header(0))]:
            with self.subTest(offset=offset):
                data = bytearray(4096)
                data[offset:offset+len(value)] = value
                with self.assertRaises(ValueError):
                    ee.migrate(data, 4096)

    def test_legacy_records_and_mixed_layout(self):
        data = bytearray(b'\xff' * 4096)
        alarm = b'AL01' + bytes(24)
        data[3488:3520] = alarm + zlib.crc32(alarm).to_bytes(4, 'little')
        self.assertEqual(ee.migrate(data, 4096)[1024:1056], data[3488:3520])
        data[1024:1056] = data[3488:3520]
        with self.assertRaises(ValueError):
            ee.migrate(data, 4096)

    def test_preserve_old_alarms_barograph_and_remote_data(self):
        data = bytearray(4096)
        data[:32] = ee.header(4096, b'MB02')
        data[0x01C0:0x05C0] = bytes(range(256)) * 4
        data[0x0C00:] = b'X' * 1024
        migrated = ee.migrate(data, 4096)
        self.assertEqual(migrated[0x0400:0x0800], data[0x01C0:0x05C0])
        self.assertEqual(migrated[0x0C00:], data[0x0C00:])
        data[0x05C0] = 42
        with self.assertRaises(ValueError):
            ee.migrate(data, 4096)

    def test_csv_matches_desktop_epoch_and_preserves_existing_file(self):
        data = ee.empty(4096)
        block, pos = divmod(876599, ee.BLOCK_HOURS)
        start = 0x0C00 + (block % 32) * 32
        data[start:start+4] = ee.block_header(block)
        data[start+4+pos:start+32] = bytes([151]) * (28 - pos)
        with tempfile.TemporaryDirectory() as root:
            out = Path(root) / 'test.csv'
            ee.export(data, out)
            with out.open(newline='') as f:
                self.assertEqual(list(csv.reader(f))[1:], [['2099-12-31T23:00', '1000']])
            with self.assertRaises(FileExistsError):
                ee.export(data, out)

    def test_save_new_refuses_replacement(self):
        with tempfile.TemporaryDirectory() as root:
            dest = Path(root) / 'dump.bin'
            ee.save_new(dest, b'old')
            ee.save_new(dest, b'old')
            with self.assertRaises(ValueError):
                ee.save_new(dest, b'new')
            self.assertEqual(dest.read_bytes(), b'old')


if __name__ == '__main__':
    unittest.main()
