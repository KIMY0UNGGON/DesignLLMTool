"""Compare drawing-object geometry in one Hangul-saved HWPX and its HWP save (no Hangul is run here).

    python -I tests/hangul-oracle/hwp_shape_records.py FILE.hwpx FILE.hwp

Reads the HWPX drawing objects (rect, ellipse, polygon, container, pic, line, arc, curve, connectLine, textart, ole) in
document order (pre-order, a container before its children) and the HWP SHAPE_COMPONENT records (tag 76) in the same
order. Prints agreement counts. Layout of tag 76 (verified on the real sample, see docs/office/hangul-drawing-objects-model.md):

  top level (groupLevel 0):  w0 ctrl id, w1 ctrl id copy, w2 offset x, w3 offset y, w4 low16 level / high16 version,
                             w5 w6 orgSz, w7 w8 curSz, w10 low16 rotation angle, w10 high16 centre x, w11 high16 centre y,
                             matrices from byte 52
  child (groupLevel >= 1):   w0 ctrl id, w1 offset x, w2 offset y, w3 level/version, w4 w5 orgSz, w6 w7 curSz,
                             w9 low16 angle, w9 high16 centre x, w10 high16 centre y, matrices from byte 48
  matrix = 6 doubles (e1..e6), first is transMatrix, then (scaMatrix, rotMatrix) pairs.
  current size, per component = curSz, else orgSz (the hp:sz element is not used: SimplePolygon has sz 5259 and HWP 17925).
  w8, w9 high16 (top) and w11 (child) are not decoded. Flip is not decoded: the real file has no flipped object.
Units HWPUNIT. Offsets and sizes are read as signed 32-bit.
"""
import json
import math
import re
import struct
import sys
import xml.etree.ElementTree as ET
import zipfile
import zlib
from collections import Counter

KINDS = {"rect", "ellipse", "polygon", "container", "pic", "line", "arc", "curve", "connectLine", "textart", "ole"}


def _first_nonzero(*vals):
    for v in vals:
        if v is not None and int(v) != 0:
            return int(v)
    return 0


def _local(tag):
    return tag.split("}")[1] if "}" in tag else tag


def hwpx_objects(path):
    z = zipfile.ZipFile(path)
    out = []
    for name in sorted(n for n in z.namelist() if re.match(r"Contents/section\d+\.xml$", n)):
        root = ET.fromstring(z.read(name))

        def walk(el, depth):
            for ch in el:
                t = _local(ch.tag)
                if t in KINDS:
                    attrs = {}
                    for key in ("offset", "orgSz", "curSz", "rotationInfo", "sz"):
                        x = next((y for y in ch if _local(y.tag) == key), None)
                        attrs[key] = dict(x.attrib) if x is not None else None
                    ri = next((y for y in ch if _local(y.tag) == "renderingInfo"), None)
                    mats = []
                    if ri is not None:
                        for m in ri:
                            mats.append([_local(m.tag)] + [float(m.attrib[k]) for k in ("e1", "e2", "e3", "e4", "e5", "e6")])
                    out.append({"kind": t, "gl": int(ch.attrib.get("groupLevel", "0")), "mats": mats, **attrs})
                    walk(ch, depth + 1)
                else:
                    walk(ch, depth)

        walk(root, 0)
    return out


def hwp_shape_payloads(path):
    data = open(path, "rb").read()
    streams = _cfb_streams(data)
    comp = bool(struct.unpack_from("<I", streams["FileHeader"], 36)[0] & 1)
    out = []
    for name in ("Section0", "Section1", "Section2"):
        if name in streams:
            raw = zlib.decompress(streams[name], -15) if comp else streams[name]
            out += [b for tag, _lvl, b in _records(raw) if tag == 76]
    return out


def _cfb_streams(data):
    """Minimal OLE compound-file reader for the streams of an HWP file (named streams only)."""
    if data[:8] != bytes.fromhex("D0CF11E0A1B11AE1"):
        raise ValueError("not a compound file")
    ssz = 1 << struct.unpack_from("<H", data, 30)[0]
    mssz = 1 << struct.unpack_from("<H", data, 32)[0]
    nfat = struct.unpack_from("<I", data, 44)[0]
    dir_start = struct.unpack_from("<I", data, 48)[0]
    mini_cut = struct.unpack_from("<I", data, 56)[0]
    minifat_start = struct.unpack_from("<I", data, 60)[0]
    difat = list(struct.unpack_from("<109I", data, 76))

    def sector(i):
        return data[(i + 1) * ssz:(i + 2) * ssz]

    sec = struct.unpack_from("<I", data, 68)[0]
    while sec < 0xFFFFFFF0:
        vals = struct.unpack("<%dI" % (ssz // 4), sector(sec))
        difat += list(vals[:-1])
        sec = vals[-1]
    fat = []
    for f in difat[:nfat]:
        if f < 0xFFFFFFF0:
            fat += list(struct.unpack("<%dI" % (ssz // 4), sector(f)))

    def chain(start):
        out, s = [], start
        while s < 0xFFFFFFF0:
            out.append(s)
            s = fat[s]
        return out

    def read_chain(start):
        return b"".join(sector(s) for s in chain(start))

    dirs = read_chain(dir_start)
    entries = []
    for i in range(len(dirs) // 128):
        e = dirs[i * 128:(i + 1) * 128]
        nl = struct.unpack_from("<H", e, 64)[0]
        entries.append((e[:max(nl - 2, 0)].decode("utf-16le", "replace"), e[66],
                        struct.unpack_from("<I", e, 116)[0], struct.unpack_from("<Q", e, 120)[0] & 0xFFFFFFFF))
    root = next(x for x in entries if x[1] == 5)
    mini = read_chain(root[2])[:root[3]] if root[3] else b""
    minifat = list(struct.unpack("<%dI" % (len(read_chain(minifat_start)) // 4), read_chain(minifat_start))) \
        if minifat_start < 0xFFFFFFF0 else []
    streams = {}
    for name, typ, start, size in entries:
        if typ != 2:
            continue
        if size >= mini_cut:
            streams[name] = read_chain(start)[:size]
        else:
            buf, s = b"", start
            while s < 0xFFFFFFF0 and len(buf) < size:
                buf += mini[s * mssz:(s + 1) * mssz]
                s = minifat[s]
            streams[name] = buf[:size]
    return streams


def _records(buf):
    i = 0
    while i + 4 <= len(buf):
        v = struct.unpack_from("<I", buf, i)[0]
        tag, lvl, size = v & 0x3FF, (v >> 10) & 0x3FF, (v >> 20) & 0xFFF
        i += 4
        if size == 0xFFF:
            size = struct.unpack_from("<I", buf, i)[0]
            i += 4
        yield tag, lvl, buf[i:i + size]
        i += size


def _i32(b, idx):
    return struct.unpack_from("<i", b, 4 * idx)[0]


def _u32(b, idx):
    return struct.unpack_from("<I", b, 4 * idx)[0]


def _f64(b, off):
    return struct.unpack_from("<d", b, off)[0]


def compare(hwpx_path, hwp_path):
    xml = hwpx_objects(hwpx_path)
    recs = hwp_shape_payloads(hwp_path)
    if len(xml) != len(recs):
        raise SystemExit("object count differs: hwpx %d, hwp %d" % (len(xml), len(recs)))
    c = Counter()
    for o, b in zip(xml, recs):
        top = o["gl"] == 0
        base = 2 if top else 1
        off = o["offset"]
        c["offset"] += (_i32(b, base) == int(off["x"]) - (1 << 32) * (int(off["x"]) >= 1 << 31)
                        and _i32(b, base + 1) == int(off["y"]) - (1 << 32) * (int(off["y"]) >= 1 << 31))
        org = o["orgSz"]
        c["orgSz"] += (_i32(b, base + 3) == int(org["width"]) and _i32(b, base + 4) == int(org["height"]))
        cur = o["curSz"] or {}
        sz = o.get("sz") or {}
        cw = _first_nonzero(cur.get("width"), org["width"])
        ch = _first_nonzero(cur.get("height"), org["height"])
        c["curSz"] += (_i32(b, base + 5) == cw and _i32(b, base + 6) == ch)
        rot = o["rotationInfo"] or {}
        if top:
            ang = _u32(b, 10) & 0xFFFF
            cx, cy = _u32(b, 10) >> 16, _u32(b, 11) >> 16
            mstart = 52
        else:
            ang = _u32(b, 9) & 0xFFFF
            cx, cy = _u32(b, 9) >> 16, _u32(b, 10) >> 16
            mstart = 48
        c["rotation"] += (ang == int(rot.get("angle", 0)) and cx == int(rot.get("centerX", 0))
                          and cy == int(rot.get("centerY", 0)))
        ok = True
        for j, m in enumerate(o["mats"]):
            vals = [_f64(b, mstart + 48 * j + 8 * e) for e in range(6)]
            if any(abs(v - x) > 1e-5 * max(1.0, abs(x)) for v, x in zip(vals, m[1:])):
                ok = False
                break
        c["matrices"] += ok
        c["n"] += 1
    return dict(c)


if __name__ == "__main__":
    if len(sys.argv) != 3:
        raise SystemExit(__doc__)
    print(json.dumps(compare(sys.argv[1], sys.argv[2]), ensure_ascii=False))
