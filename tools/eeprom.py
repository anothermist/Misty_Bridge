#!/usr/bin/env python3
"""Misty Bridge MB02/MB03 EEPROM formats: migration, initialization and pressure CSV.
All times are DS3231 local wall-clock timestamps; no time zone is inferred.
"""
from pathlib import Path
from datetime import datetime, timedelta
import argparse
import csv
import struct
import zlib

PAGE = 32
SYSTEM = 128
EPOCH = datetime(2000, 1, 1)
BLOCK_HOURS = 28
SIZES = (1, 2, 4, 8, 16, 32, 64)


def geometry(size, version=None):
    if size == 4096 and version != b'MB02':
        return 1, 16, 128, 0x0400, 0x0800, 0x0C00, 32
    p, a, r = {1024: (1,4,24), 2048: (2,8,48), 4096: (5,16,200),
               8192: (5,32,200), 16384: (5,100,304),
               32768: (8,100,1024), 65536: (8,100,1024)}[size]
    alarm = SYSTEM + p * 64
    remote = alarm + a * 64
    pressure = remote + r * 8
    if pressure % PAGE or pressure >= size:
        raise ValueError('Invalid pressure region')
    return p, a, r, alarm, remote, pressure, (size-pressure)//PAGE


def header(size, version=None):
    if version is None:
        version = b'MB03' if size == 4096 else b'MB02'
    if version not in (b'MB02', b'MB03') or (version == b'MB03' and size != 4096):
        raise ValueError('Unsupported EEPROM format')
    p, a, r, _, _, pressure, _ = geometry(size, version)
    out = bytearray(PAGE)
    struct.pack_into('<4sIHHH',out,0,version,size,p,a,r)
    struct.pack_into('<I',out,16,pressure)
    struct.pack_into('<I',out,28,zlib.crc32(out[:28]))
    return bytes(out)


def check(data):
    size = len(data)
    if size not in [s*1024 for s in SIZES] or data[:PAGE] != header(size, bytes(data[:4])):
        raise ValueError('Invalid EEPROM image for its declared size and version')
    return size


def empty(size):
    image = bytearray(size)
    image[:PAGE] = header(size)
    return image


def record_ok(raw, magic):
    return raw.startswith(magic) and zlib.crc32(raw[:-4]) == int.from_bytes(raw[-4:], 'little')


def blank(raw):
    return all(b == 0 for b in raw) or all(b == 255 for b in raw)


def block_header(block):
    stamp = struct.pack('<H',block)
    return stamp + struct.pack('<H',zlib.crc32(b'BP02'+stamp)&0xffff)


def pressure_block(page, index, count):
    block = int.from_bytes(page[:2], 'little')
    if block * BLOCK_HOURS < 876600 and block % count == index and page[:4] == block_header(block):
        return block
    return None


def pages(image):
    size = check(image)
    *_, base, count = geometry(size, bytes(image[:4]))
    out = []
    for i in range(count):
        page = image[base+i*PAGE:base+(i+1)*PAGE]
        block = pressure_block(page, i, count)
        if block is not None:
            out.append((block,page))
    if out:
        newest = max(b for b,_ in out)
        out = [(b,p) for b,p in out if b > newest-count]
    return sorted(out)


def migrate(data, size):
    new = empty(size)
    p, a, r, alarm, remote, pressure, count = geometry(size)
    if data.startswith(b'MB03'):
        previous = check(data)
        if size != previous:
            raise ValueError('MB03 resizing is not supported yet; preserve the RF region')
        return bytearray(data)
    if data.startswith(b'MB02'):
        previous = check(data)
        if previous == size and size != 4096:
            # No format change. Keep even stale and damaged pressure pages intact.
            return bytearray(data)
        if previous == size == 4096:
            # Preserve system, calibration, all 16 alarm slots and all barograph bytes.
            # Reserved old display profiles remain at their original offsets.
            if any(not blank(data[i:i+PAGE]) for i in range(0x05C0, 0x0C00, PAGE)):
                raise ValueError('Old remote area contains data; refusing to discard it')
            new[32:0x01C0] = data[32:0x01C0]
            new[0x0400:0x0800] = data[0x01C0:0x05C0]
            new[0x0C00:0x1000] = data[0x0C00:0x1000]
            return new
        if size < previous:
            raise ValueError('Shrinking an EEPROM image is deliberately unsupported')
        if size == 4096:
            raise ValueError('First migrate a smaller MB02 image using a dedicated MB03 converter')
        op, oa, ore, oalarm, oremote, opressure, _ = geometry(previous, b'MB02')
        new[32:SYSTEM] = data[32:SYSTEM]
        new[SYSTEM:SYSTEM+op*64] = data[SYSTEM:oalarm]
        new[alarm:alarm+oa*64] = data[oalarm:oremote]
        new[remote:remote+ore*8] = data[oremote:opressure]
        for block, page in pages(data):
            offset = pressure + (block%count)*PAGE
            new[offset:offset+PAGE] = page
        return new
    if len(data) != 4096:
        raise ValueError('Legacy format must be a complete 4096-byte AT24C32 image')
    if data.startswith(b'MB') or any(
        data[4:PAGE] == header(4096, v)[4:] for v in (b'MB02', b'MB03')
    ):
        raise ValueError('Unsupported or damaged MB header. Preserve the original dump.')
    # A desktop restore invalidates page zero first. Never reinterpret the
    # remaining modern records as a legacy image, even if a legacy copy exists.
    if any(data[i:i+4] in (b'DC01', b'DP01', b'TC01', b'AL01')
           for i in range(PAGE, 0x0800, PAGE)):
        raise ValueError('Modern records without a valid header. Use the complete backup.')
    *_, base, slots = geometry(len(data))
    for i in range(slots):
        start = base + i * PAGE
        if pressure_block(data[start:start+PAGE], i, slots) is not None:
            raise ValueError('Pressure history without a valid header. Use the complete backup.')
    # The original dump must remain untouched. Unknown legacy bytes cannot be
    # interpreted; they are retained only in that original backup.
    if data[4000:4004] == b'DC01':
        if not record_ok(data[4000:4012],b'DC01'):
            raise ValueError('Legacy display color CRC mismatch')
        new[32:44] = data[4000:4012]
    elif not blank(data[4000:4032]):
        print('Warning: unrecognized legacy color page retained only in original backup')
    for i in range(2):
        raw = data[4032+i*PAGE:4032+(i+1)*PAGE]
        if record_ok(raw,b'TC01'):
            new[SYSTEM+i*PAGE:SYSTEM+(i+1)*PAGE] = raw
        elif not blank(raw):
            print(f'Warning: invalid legacy calibration copy {i+1} retained only in original backup')
    for i in range(8):
        copies = [data[3488+i*64+j*PAGE:3488+i*64+(j+1)*PAGE] for j in range(2)]
        valid = [record_ok(raw,b'AL01') for raw in copies]
        if i >= a and any(valid):
            raise ValueError('Target is too small for existing alarm slots')
        for j, raw in enumerate(copies):
            if valid[j]:
                new[alarm+i*64+j*PAGE:alarm+i*64+(j+1)*PAGE] = raw
            elif not blank(raw):
                print(f'Warning: unrecognized legacy alarm {i+1} copy {j+1} retained only in original backup')
    if not blank(data) and not any(new[PAGE:]):
        raise ValueError('Nonblank image without valid legacy records. Preserve the original dump.')
    if any(b not in (0,255) for b in data[:3488]):
        print('Warning: unrecognized data in the old free area remains in the original backup only')
    return new


def export(data, out):
    entries = {}
    for block, page in pages(data):
        for i, v in enumerate(page[4:]):
            hour = block*BLOCK_HOURS+i
            if 1 <= v <= 254 and hour < 876600:
                entries[hour] = v+849
    with out.open('x', newline='', encoding='utf-8') as f:
        writer = csv.writer(f)
        writer.writerow(['timestamp_local','pressure_hPa'])
        if entries:
            for hour in range(min(entries),max(entries)+1):
                writer.writerow([(EPOCH+timedelta(hours=hour)).isoformat(timespec='minutes'),entries.get(hour,'')])
    print(f'{len(entries)} measurements: {out}')


def save_new(path, data):
    try:
        with path.open('xb') as f:
            f.write(data)
    except FileExistsError:
        if path.read_bytes() != data:
            raise ValueError(f'Output already exists with different contents: {path}')
    print(path)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    commands = p.add_subparsers(dest='op',required=True)
    m = commands.add_parser('migrate')
    m.add_argument('source',type=Path)
    m.add_argument('--size-kib',type=int,choices=SIZES)
    i = commands.add_parser('init')
    i.add_argument('output',type=Path)
    i.add_argument('--size-kib',type=int,choices=SIZES,default=4)
    e = commands.add_parser('export')
    e.add_argument('source',type=Path)
    e.add_argument('--output',type=Path)
    args = p.parse_args()
    if args.op == 'init':
        save_new(args.output,empty(args.size_kib*1024))
    else:
        data = args.source.read_bytes()
        if args.op == 'migrate':
            size = args.size_kib*1024 if args.size_kib else len(data)
            if size not in [s*1024 for s in SIZES]:
                raise ValueError('Unsupported EEPROM size')
            version = 'v3' if size == 4096 else 'v2'
            out = args.source.with_name(args.source.stem+f'.{version}-{size//1024}KiB.bin')
            save_new(out,migrate(data,size))
        else:
            out = args.output or args.source.with_suffix('.pressure.csv')
            export(data,out)


if __name__ == '__main__':
    try:
        main()
    except (ValueError, KeyError, OSError) as exc:
        raise SystemExit(f'Error: {exc}')
