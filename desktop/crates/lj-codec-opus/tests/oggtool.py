# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Test tooling for make-fixtures.sh (not part of the build): small Ogg Opus rewrites.
#   oggtool.py bit IN.opus OUT.bit          packets of the Opus stream in opus_demo's .bit format
#                                           (4-byte BE length, 4-byte BE range = 0, payload)
#   oggtool.py gain IN OUT Q8               set OpusHead's output gain
#   oggtool.py shift IN OUT N               add N to every audio page's granule (mid-way start)
#   oggtool.py droppages IN OUT i,j,...     drop audio pages by index (0 = first audio page,
#                                           -1 = last)
#   oggtool.py bitdrop IN OUT.bit i,j,...   like bit, with the packets on the given audio pages
#                                           written as lost (length 0, which opus_demo conceals)
#   oggtool.py cut IN OUT FRACTION          keep the first FRACTION of the bytes
#   oggtool.py info IN                      channels pre_skip gain family last_granule pages
import struct
import sys


def crc_table():
    t = []
    for i in range(256):
        r = i << 24
        for _ in range(8):
            r = ((r << 1) ^ 0x04C11DB7) if r & 0x80000000 else (r << 1)
            r &= 0xFFFFFFFF
        t.append(r)
    return t


TABLE = crc_table()


def crc(data):
    c = 0
    for b in data:
        c = ((c << 8) & 0xFFFFFFFF) ^ TABLE[((c >> 24) ^ b) & 0xFF]
    return c


def pages(buf):
    pos = 0
    out = []
    while pos + 27 <= len(buf):
        if buf[pos:pos + 4] != b"OggS":
            pos += 1
            continue
        nseg = buf[pos + 26]
        lacing = buf[pos + 27:pos + 27 + nseg]
        body_len = sum(lacing)
        end = pos + 27 + nseg + body_len
        if end > len(buf):
            break
        flags = buf[pos + 5]
        granule, serial, seq = struct.unpack("<qII", buf[pos + 6:pos + 22])
        out.append({
            "flags": flags, "granule": granule, "serial": serial, "seq": seq,
            "lacing": bytes(lacing), "body": bytes(buf[pos + 27 + nseg:end]),
        })
        pos = end
    return out


def write_page(p):
    hdr = b"OggS" + bytes([0, p["flags"]]) + struct.pack("<qIII", p["granule"], p["serial"], p["seq"], 0)
    hdr += bytes([len(p["lacing"])]) + p["lacing"]
    data = bytearray(hdr + p["body"])
    c = crc(data)
    data[22:26] = struct.pack("<I", c)
    return bytes(data)


def packets(ps):
    """Packets of the first stream, in order."""
    serial = ps[0]["serial"]
    cur = b""
    out = []
    for p in ps:
        if p["serial"] != serial:
            continue
        pos = 0
        for l in p["lacing"]:
            cur += p["body"][pos:pos + l]
            pos += l
            if l < 255:
                out.append(cur)
                cur = b""
    return out


def packets_with_pages(ps):
    """Packets of the first stream with the indices (into ps) of the pages they touch."""
    serial = ps[0]["serial"]
    cur = b""
    touched = []
    out = []
    for i, p in enumerate(ps):
        if p["serial"] != serial:
            continue
        pos = 0
        for l in p["lacing"]:
            cur += p["body"][pos:pos + l]
            if i not in touched:
                touched.append(i)
            pos += l
            if l < 255:
                out.append((cur, touched))
                cur = b""
                touched = []
    return out


def audio_page_indices(ps):
    """Indices of the first stream's pages after the two header packets."""
    serial = ps[0]["serial"]
    n = 0
    out = []
    for i, p in enumerate(ps):
        if p["serial"] != serial:
            continue
        if n >= 2:
            out.append(i)
        n += sum(1 for l in p["lacing"] if l < 255)
    return out


def main():
    cmd = sys.argv[1]
    buf = open(sys.argv[2], "rb").read()
    ps = pages(buf)
    if cmd == "info":
        head = packets(ps)[0]
        ch, pre, rate, gain, fam = struct.unpack("<BHIhB", head[9:19])
        print(ch, pre, gain, fam, ps[-1]["granule"], len(ps))
        return
    out = sys.argv[3]
    if cmd == "bit":
        with open(out, "wb") as f:
            for pk in packets(ps)[2:]:
                f.write(struct.pack(">II", len(pk), 0) + pk)
        return
    if cmd == "bitdrop":
        idx = audio_page_indices(ps)
        drop = set(idx[int(x)] for x in sys.argv[4].split(","))
        with open(out, "wb") as f:
            for pk, touched in packets_with_pages(ps)[2:]:
                if drop.intersection(touched):
                    pk = b""
                f.write(struct.pack(">II", len(pk), 0) + pk)
        return
    if cmd == "gain":
        g = int(sys.argv[4])
        b = bytearray(ps[0]["body"])
        b[16:18] = struct.pack("<h", g)
        ps[0]["body"] = bytes(b)
    elif cmd == "shift":
        n = int(sys.argv[4])
        for i in audio_page_indices(ps):
            if ps[i]["granule"] != -1:
                ps[i]["granule"] += n
    elif cmd == "droppages":
        drop = set(int(x) for x in sys.argv[4].split(","))
        idx = audio_page_indices(ps)
        gone = set(idx[i] for i in drop if -len(idx) <= i < len(idx))
        ps = [p for i, p in enumerate(ps) if i not in gone]
    elif cmd == "cut":
        frac = float(sys.argv[4])
        open(out, "wb").write(buf[:int(len(buf) * frac)])
        return
    else:
        raise SystemExit("unknown command " + cmd)
    open(out, "wb").write(b"".join(write_page(p) for p in ps))


if __name__ == "__main__":
    main()
