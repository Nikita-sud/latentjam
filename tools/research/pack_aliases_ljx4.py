#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Losslessly repack an LJENT3 artist index for the LJX4 reader. Standard library, Python 3.10+.

From the repository root, reproduce both assets from the released source:

    git show v0.9.9:androidApp/src/main/assets/ml/music_entities_250k.bin | \
        python3 tools/research/pack_aliases_ljx4.py - \
        androidApp/src/main/assets/ml/music_entities_250k.bin iosApp/iosApp/ml/music_entities_250k.bin

Add --check to compare without writing. Each key and its ordered answers are verified before any write.
"""

import argparse
import hashlib
import random
import struct
import sys
from pathlib import Path

HEADER = struct.Struct("<8sIIII")
BUCKETS = 1 << 16
MASK = (1 << 24) - 1
KEYS = HEADER.size + (BUCKETS + 1) * 3
MAX_KEYS = 1_500_000
REFERENCES = 1 << 19


def check(valid, message):
    if not valid:
        raise ValueError(message)


def read_source(data):
    """Read LJENT3 in its original sorted order. Reject damaged or ambiguous input."""
    check(len(data) >= HEADER.size + (BUCKETS + 1) * 4, "short LJENT3")
    magic, count, values, entities, reserved = HEADER.unpack_from(data)
    check(magic == b"LJENT3\0\0" and not reserved, "expected LJENT3")
    check(
        1 <= count <= MAX_KEYS and 1 <= entities <= REFERENCES, "unsupported dimensions"
    )
    base = HEADER.size + (BUCKETS + 1) * 4
    directory = struct.unpack_from("<65537I", data, HEADER.size)
    check(directory[0] == 0 and base + directory[-1] == len(data), "bad directory")
    table = {}
    at = base
    previous = -1
    total = 0

    def varint(end):
        nonlocal at
        result = 0
        for shift in range(0, 28, 7):
            check(at < end, "truncated varint")
            part = data[at]
            at += 1
            result |= (part & 127) << shift
            if part < 128:
                return result
        raise ValueError("oversized varint")

    for bucket in range(BUCKETS):
        end = base + directory[bucket + 1]
        check(at <= end <= len(data), "invalid bucket end")
        while at < end:
            check(at + 3 <= end, "missing key")
            key = bucket << 24 | u24(data, at)
            check(key > previous, "unsorted keys")
            previous = key
            at += 3
            size = varint(end)
            check(1 <= size <= min(65535, entities, end - at), "invalid answer length")
            result = []
            for _ in range(size):
                delta = varint(end)
                check(not result or delta > 0, "repeated id")
                entity = (result[-1] if result else 0) + delta
                check(entity < entities, "unknown id")
                result.append(entity)
            table[key] = tuple(result)
            total += size
    check(len(table) == count and total == values, "inconsistent totals")
    return entities, table


def u24(data, at):
    return data[at] | data[at + 1] << 8 | data[at + 2] << 16


def pack_list(ids, limit):
    # Elias-Fano for strictly increasing integers in [0, limit).
    count = len(ids)
    width = (limit // count).bit_length() - 1
    mask = (1 << width) - 1
    bits = 0
    for i, value in enumerate(ids):
        bits |= (value & mask) << (i * width)
        bits |= 1 << (count * width + (value >> width) + i)
    return struct.pack("<H", count) + bits.to_bytes(
        (bits.bit_length() + 7) // 8, "little"
    )


def pack(limit, table):
    # 16-bit prefix directory, 24-bit suffix, 19-bit reference. The tail group is zero padded.
    directory = bytearray()
    records = bytearray()
    offsets = bytearray(3)
    payload = bytearray()
    lists = {}
    prefix = 0
    block = 0
    for i, (key, ids) in enumerate(table.items()):
        while prefix <= key >> 24:
            directory.extend(i.to_bytes(3, "little"))
            prefix += 1
        if len(ids) == 1:
            ref = ids[0]
        else:
            if ids not in lists:
                lists[ids] = limit + len(lists)
                check(lists[ids] < REFERENCES, "19-bit reference overflow")
                payload.extend(pack_list(ids, limit))
                check(len(payload) <= MASK, "24-bit offset overflow")
                offsets.extend(len(payload).to_bytes(3, "little"))
            ref = lists[ids]
        block |= ((key & MASK) | ref << 24) << (43 * (i % 8))
        if i % 8 == 7 or i == len(table) - 1:
            records.extend(block.to_bytes(43, "little"))
            block = 0
    directory.extend(len(table).to_bytes(3, "little") * (BUCKETS + 1 - prefix))
    header = HEADER.pack(b"LJX4", len(table), len(lists), limit, len(payload))
    return header + directory + records + offsets + payload


def verify(packed, table, entities):
    magic, count, lists, limit, size = HEADER.unpack_from(packed)
    offsets = KEYS + ((count + 7) // 8) * 43
    payload = offsets + 3 * (lists + 1)
    check(
        magic == b"LJX4\0\0\0\0" and limit == entities and count == len(table),
        "header mismatch",
    )
    check(payload + size == len(packed), "invalid file size")

    def lookup(key):
        offset = HEADER.size + (key >> 24) * 3
        start, end = u24(packed, offset), u24(packed, offset + 3)
        while start < end:
            mid = (start + end) // 2
            byte, bit = divmod(mid * 43, 8)
            word = (
                int.from_bytes(packed[KEYS + byte : KEYS + byte + 7], "little") >> bit
            )
            if word & MASK < key & MASK:
                start = mid + 1
            elif word & MASK > key & MASK:
                end = mid
            else:
                ref = (word >> 24) & (REFERENCES - 1)
                if ref < limit:
                    return (ref,)
                check(ref - limit < lists, "bad reference")
                pos = offsets + (ref - limit) * 3
                idx = payload + u24(packed, pos)
                stop = payload + u24(packed, pos + 3)
                n = struct.unpack_from("<H", packed, idx)[0]
                bits = int.from_bytes(packed[idx + 2 : stop], "little")
                width = (limit // n).bit_length() - 1
                high = bits >> (width * n)
                check(high.bit_count() == n, "bad unary bits")
                ids = []
                for i in range(n):
                    one = (high & -high).bit_length() - 1
                    ids.append(((one - i) << width) | (bits & ((1 << width) - 1)))
                    bits >>= width
                    high &= high - 1
                return tuple(ids)
        return ()

    # Canonical stream of little-endian u64 keys, u32 counts and u32 IDs for the JVM parity test.
    reference = hashlib.sha256()
    for key, ids in table.items():
        check(lookup(key) == ids, f"wrong entity list for {key:#x}")
        reference.update(struct.pack(f"<QI{len(ids)}I", key, len(ids), *ids))
    rng = random.Random(23)
    for _ in range(50_000):
        key = rng.getrandbits(40)
        check(lookup(key) == table.get(key, ()), f"unexpected answer for {key:#x}")
    print(
        f"{count} keys, {sum(map(len, table.values()))} IDs, {lists} distinct lists, 50000 probes"
    )
    print("ordered answers sha256", reference.hexdigest())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", help="LJENT3 file, or - for stdin")
    parser.add_argument("targets", type=Path, nargs="+")
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    original = (
        sys.stdin.buffer.read()
        if args.source == "-"
        else Path(args.source).read_bytes()
    )
    entities, table = read_source(original)
    packed = pack(entities, table)
    verify(packed, table, entities)
    print("LJENT3", len(original), hashlib.sha256(original).hexdigest())
    print("LJX4", len(packed), hashlib.sha256(packed).hexdigest())
    for path in args.targets:
        if not args.check:
            path.write_bytes(packed)
        check(path.read_bytes() == packed, f"mismatch at {path}")


if __name__ == "__main__":
    main()
