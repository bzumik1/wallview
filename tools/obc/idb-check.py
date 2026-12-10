#!/usr/bin/env python3
import argparse
import hashlib
import struct
import sys

SECTOR = 512
RC4_KEY = bytes([124, 78, 3, 4, 85, 5, 9, 7, 45, 44, 123, 56, 23, 13, 23, 17])
IDB_MAGIC = 0x0FF0AA55
IDB_COPIES = (64, 1088, 2112, 3136, 4160)
BOOT_HEAD = struct.Struct("<4sHII7sIBIBBIBBIBBB")
BOOT_ENTRY = struct.Struct("<BI40sIII")
ENTRY_TYPES = {1: "471", 2: "472", 4: "loader"}
MARKERS = {b"TRIL": "TRIL", b"WTRY": "WTRY"}


def rc4(data):
    s = list(range(256))
    j = 0
    for i in range(256):
        j = (j + s[i] + RC4_KEY[i % len(RC4_KEY)]) & 0xFF
        s[i], s[j] = s[j], s[i]
    i = j = 0
    out = bytearray(len(data))
    for n, c in enumerate(data):
        i = (i + 1) & 0xFF
        j = (j + s[i]) & 0xFF
        s[i], s[j] = s[j], s[i]
        out[n] = c ^ s[(s[i] + s[j]) & 0xFF]
    return bytes(out)


def rc4_sectors(data):
    return b"".join(rc4(data[k:k + SECTOR]) for k in range(0, len(data), SECTOR))


def rk_crc32(data):
    table = []
    for i in range(256):
        c = i << 24
        for _ in range(8):
            c = ((c << 1) ^ 0x04C10DB7) if c & 0x80000000 else (c << 1)
            c &= 0xFFFFFFFF
        table.append(c)
    crc = 0
    for b in data:
        crc = ((crc << 8) & 0xFFFFFFFF) ^ table[(crc >> 24) ^ b]
    return crc


def sha(data):
    return hashlib.sha256(data).hexdigest()


def idb_header(sector):
    if sector[:4] == b"RKNS":
        return "RKNS", sector
    plain = rc4(sector)
    if struct.unpack_from("<I", plain)[0] == IDB_MAGIC:
        return "RC4", plain
    return None, None


def cmd_idb(args):
    with open(args.image, "rb") as f:
        image = f.read()
    found = []
    for n in range(len(image) // SECTOR):
        kind, header = idb_header(image[n * SECTOR:(n + 1) * SECTOR])
        if kind is None:
            continue
        init_size, init_boot_size = struct.unpack_from("<HH", header, 506)
        print(f"sector {n}: {kind} header, init_size {init_size}, init_boot_size {init_boot_size}")
        found.append(n)
    missing = [n for n in IDB_COPIES if n not in found]
    if missing:
        print("missing ID block copies at " + ", ".join(map(str, missing)))
        return 1
    print("all five ID block copies present")
    return 0


def parse_loader(data):
    head = BOOT_HEAD.unpack_from(data)
    (tag, size, version, merger, rtime, chip,
     n471, o471, s471, n472, o472, s472, nld, old, sld, sign, rc4flag) = head
    if tag != b"BOOT":
        raise ValueError("no BOOT header")
    year, month, day, hour, minute, second = struct.unpack("<HBBBBB", rtime)
    info = {
        "chip": chip.to_bytes(4, "little")[::-1].decode("ascii", "replace"),
        "version": f"{version >> 8 & 0xFF}.{version & 0xFF}",
        "time": f"{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}",
        "sign": sign,
        "rc4_off": rc4flag,
    }
    entries = []
    for count, offset, esize in ((n471, o471, s471), (n472, o472, s472), (nld, old, sld)):
        for i in range(count):
            _, etype, name, doff, dsize, delay = BOOT_ENTRY.unpack_from(data, offset + i * esize)
            payload = data[doff:doff + dsize]
            if len(payload) != dsize:
                raise ValueError("entry data beyond the end of the file")
            entries.append({
                "type": ENTRY_TYPES.get(etype, str(etype)),
                "name": name.decode("utf-16-le").split("\0")[0],
                "offset": doff,
                "size": dsize,
                "delay": delay,
                "payload": payload,
            })
    crc_ok = struct.unpack_from("<I", data, len(data) - 4)[0] == rk_crc32(data[:-4])
    return info, entries, crc_ok


def decoded_forms(entry):
    payload = entry["payload"]
    forms = [("rc4", rc4(payload)), ("rc4/512", rc4_sectors(payload)), ("raw", payload)]
    if entry["type"] == "loader":
        forms[0], forms[1] = forms[1], forms[0]
    return forms


def matches(decoded, part):
    return decoded[:len(part)] == part and not decoded[len(part):].strip(b"\0")


def read_file(path):
    with open(path, "rb") as f:
        return f.read()


def cmd_loader(args):
    data = read_file(args.file)
    info, entries, crc_ok = parse_loader(data)
    print(f"loader {args.file}: chip {info['chip']}, version {info['version']}, packed {info['time']}, "
          f"sign {info['sign']}, rc4_off {info['rc4_off']}, crc {'ok' if crc_ok else 'BAD'}")
    expected = {}
    if args.e471:
        expected["471"] = [args.e471]
    if args.e472:
        expected["472"] = [args.e472]
    if args.loaders:
        expected["loader"] = args.loaders
    status = 0 if crc_ok else 1
    for etype, paths in expected.items():
        found = [e for e in entries if e["type"] == etype]
        if len(found) != len(paths):
            print(f"{etype}: {len(found)} entries, expected {len(paths)}")
            status = 1
    seen = {}
    for e in entries:
        form, decoded = decoded_forms(e)[0]
        line = (f"{e['type']:6} {e['name']:20} offset {e['offset']} size {e['size']} delay {e['delay']} "
                f"sha256 {sha(decoded.rstrip(b'\0'))} ({form}, zero padding stripped)")
        if expected:
            index = seen.get(e["type"], 0)
            seen[e["type"]] = index + 1
            paths = expected.get(e["type"], [])
            if index < len(paths) and any(matches(d, read_file(paths[index])) for _, d in decoded_forms(e)):
                line += f" = {paths[index]}"
            else:
                line += " MISMATCH"
                status = 1
        print(line)
    if expected:
        print("PASS" if status == 0 else "FAIL")
    return status


def cmd_marker(args):
    with open(args.file, "rb") as f:
        sector = f.read()
    if len(sector) != SECTOR:
        print(f"other: {len(sector)} bytes, not one sector")
        return 1
    if not sector.strip(b"\0"):
        print("zero")
        return 0
    state = MARKERS.get(sector[:4], "other")
    print(state + ("" if not sector[4:].strip(b"\0") else " (non-zero bytes after the first word)"))
    return 0


def main():
    parser = argparse.ArgumentParser(description="Check Rockchip ID blocks, RKBOOT loaders and the WallView boot marker")
    sub = parser.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("idb", help="find ID block headers in a backup of sectors 0-16383")
    p.add_argument("image")
    p.set_defaults(func=cmd_idb)
    p = sub.add_parser("loader", help="list the entries of an RKBOOT loader")
    p.add_argument("file")
    p.add_argument("--471", dest="e471", help="file the 471 entry must equal, zero padded")
    p.add_argument("--472", dest="e472", help="file the 472 entry must equal, zero padded")
    p.add_argument("--loader", dest="loaders", action="append", help="files the loader entries must equal, in order")
    p.set_defaults(func=cmd_loader)
    p = sub.add_parser("marker", help="state of a 512-byte marker sector dump")
    p.add_argument("file")
    p.set_defaults(func=cmd_marker)
    args = parser.parse_args()
    try:
        return args.func(args)
    except (OSError, ValueError, struct.error) as err:
        print(f"error: {err}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
