# -*- coding: utf-8 -*-
"""Word 16's device layout of a document, read from its PCL XL print file (docs/office/word-justify-model.md U2).

Word prints through GDI: each text run reaches the printer driver as glyphs and their advances in device units. A PCL6 driver
(PCL XL) keeps them: `SetCursor` gives the start of a run, `Text` its glyph indices (`TextData`) and advances (`XSpacingData`), all
at the printer's resolution (600 dpi here). Comparing them with Word's PDF export shows where the PDF positions come from.

    python -I tests/word-oracle/pcl_positions.py print DOCX_DIR OUT_DIR NAME.docx...
    python -I tests/word-oracle/pcl_positions.py dump FILE.prn

`print` uses Word's active printer, which must have a PCL XL driver (a Samsung PCL6 class driver here); it prints to `NAME.prn`
(`PrintToFile`) and does not change the active or default printer. `dump` writes one JSON line per run: `[x, y]` in device units,
glyph indices, advances.
"""
import json
import os
import struct
import sys
import time

SCALAR = {0xC0: "B", 0xC1: "H", 0xC2: "I", 0xC3: "h", 0xC4: "i", 0xC5: "f"}
ARRAY = {0xC8: "B", 0xC9: "H", 0xCA: "I", 0xCB: "h", 0xCC: "i", 0xCD: "f"}
XY = {0xD0: "B", 0xD1: "H", 0xD2: "I", 0xD3: "h", 0xD4: "i", 0xD5: "f"}
BOX = {0xE0: "B", 0xE1: "H", 0xE2: "I", 0xE3: "h", 0xE4: "i", 0xE5: "f"}
SET_CURSOR, TEXT = 0x6B, 0xA8
POINT, TEXT_DATA, X_SPACING = 0x4C, 0xAB, 0xAF


def operators(data):
    """The operators of a little-endian PCL XL stream with their attributes: [(operator, {attribute: value})]."""
    i = data.find(b") HP-PCL XL")
    i = data.find(b"\n", i) + 1
    stack, attrs, ops = [], {}, []
    while i < len(data):
        b = data[i]
        i += 1
        if b in SCALAR:
            f = "<" + SCALAR[b]
            stack.append(struct.unpack_from(f, data, i)[0])
            i += struct.calcsize(f)
        elif b in ARRAY:
            kind = data[i]
            i += 1
            if kind == 0xC0:
                n = data[i]
                i += 1
            elif kind == 0xC1:
                n = struct.unpack_from("<H", data, i)[0]
                i += 2
            else:
                n = struct.unpack_from("<I", data, i)[0]
                i += 4
            f = "<%d%s" % (n, ARRAY[b])
            stack.append(list(struct.unpack_from(f, data, i)))
            i += struct.calcsize(f)
        elif b in XY or b in BOX:
            count, kind = (2, XY[b]) if b in XY else (4, BOX[b])
            f = "<%d%s" % (count, kind)
            stack.append(struct.unpack_from(f, data, i))
            i += struct.calcsize(f)
        elif b == 0xF8:
            attrs[data[i]] = stack.pop() if stack else None
            i += 1
        elif b == 0xF9:
            attrs[struct.unpack_from("<H", data, i)[0]] = stack.pop() if stack else None
            i += 2
        elif b == 0xFA:
            i += 4 + struct.unpack_from("<I", data, i)[0]
        elif b == 0xFB:
            i += 1 + data[i]
        elif b == 0x1B:
            break
        elif 0x41 <= b <= 0xBF:
            ops.append((b, attrs))
            attrs, stack = {}, []
    return ops


def runs(path):
    """The text runs of a print file: (cursor, glyph indices, advances); a run without advances has zeros."""
    with open(path, "rb") as f:
        ops = operators(f.read())
    out, cursor = [], None
    for op, attrs in ops:
        if op == SET_CURSOR:
            cursor = list(attrs.get(POINT, cursor or (0, 0)))
        elif op == TEXT and cursor is not None:
            glyphs = attrs.get(TEXT_DATA, [])
            out.append((cursor, glyphs, attrs.get(X_SPACING, [0] * len(glyphs))))
    return out


def print_files(src, out, names):
    import win32com.client
    word = win32com.client.DispatchEx("Word.Application")
    word.Visible, word.DisplayAlerts = False, 0
    word.Options.PrintBackground = False
    try:
        for name in names:
            doc = word.Documents.Open(os.path.abspath(os.path.join(src, name)), ReadOnly=True)
            target = os.path.abspath(os.path.join(out, os.path.splitext(name)[0] + ".prn"))
            # Background, Append, Range, OutputFileName, From, To, Item, Copies, Pages, PageType, PrintToFile
            doc.PrintOut(False, False, 0, target, "", "", 0, 1, "", 0, True)
            for _ in range(60):
                if word.BackgroundPrintingStatus == 0 and os.path.exists(target):
                    break
                time.sleep(0.5)
            print(name, word.ActivePrinter, os.path.getsize(target) if os.path.exists(target) else "missing")
            doc.Close(0)
    finally:
        word.Quit()


def main():
    if len(sys.argv) >= 5 and sys.argv[1] == "print":
        os.makedirs(sys.argv[3], exist_ok=True)
        print_files(sys.argv[2], sys.argv[3], sys.argv[4:])
    elif len(sys.argv) == 3 and sys.argv[1] == "dump":
        for cursor, glyphs, advances in runs(sys.argv[2]):
            print(json.dumps([cursor, glyphs, advances]))
    else:
        print(__doc__)


if __name__ == "__main__":
    main()
