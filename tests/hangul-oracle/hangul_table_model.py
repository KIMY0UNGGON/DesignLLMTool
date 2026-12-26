# -*- coding: utf-8 -*-
"""Hancom Hangul's table grid after structure edits: spans, cell widths and heights, and the cell a new cell copies.

    python -I tests/hangul-oracle/hangul_table_model.py measure BASE.hwpx docs/office/hangul-table-model.jsonl [id-prefix]
    python -I tests/hangul-oracle/hangul_table_model.py open DIR [OUT]      (does Hangul open every file, and what it reads;
                                                                            OUT keeps the files Hangul saves)

BASE is any input of the `table` family of hangul_axes.py (table/plain/empty/...): its package is kept, and its table and
border fills are replaced. Every column and every row of an input has its own size, and every cell its own background
colour, so a saved cell shows which column and row sizes it took and which cell a new cell copied. `measure` applies the
edits of a case one after the other with Hangul's own actions and records the table Hangul saves after each one.
The Hangul instance, its watchdog and the file path module are those of hangul_axes.py.
"""
import datetime
import json
import os
import re
import shutil
import sys
import tempfile
import time
import xml.etree.ElementTree as ET
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from hangul_axes import Hangul, Harness, T, anchor_of, para_text_of  # noqa: E402

HH = "http://www.hancom.co.kr/hwpml/2011/head"
HC = "http://www.hancom.co.kr/hwpml/2011/core"
WIDTHS = [6000, 9000, 13000, 4000, 7000]
HEIGHTS = [3000, 5000, 8000, 4000, 6000]


def colour(r, c):
    return f"#{0x40 + r:02X}{0x80 + c:02X}C0"


def spec(rows, cols, merges, text=False):
    covered, spans = set(), {}
    for r, c, rs, cs in merges:
        spans[(r, c)] = (rs, cs)
        covered |= {(rr, cc) for rr in range(r, r + rs) for cc in range(c, c + cs)} - {(r, c)}
    cells = []
    for r in range(rows):
        for c in range(cols):
            if (r, c) not in covered:
                rs, cs = spans.get((r, c), (1, 1))
                cells.append([r, c, rs, cs, f"r{r}c{c}" if text else ""])
    return {"rows": rows, "cols": cols, "cells": cells}


def cases():
    """[id, table, edits]. An edit is [kind, row, column, ...] and names the caret cell; `at` lines are those of the caret."""
    P3, H, V, B = [], [[0, 0, 1, 2]], [[0, 0, 2, 1]], [[1, 1, 2, 2]]
    out = []

    def add(name, table, *edits):
        out.append({"id": name, "table": table, "edits": [list(e) for e in edits]})

    t3 = lambda m, text=False: spec(3, 3, m, text)
    # Lines that no cell starts on, after a merge.
    add("collapse/rows/plain", t3(P3), ("merge", 1, 0, 2, 3))
    add("collapse/rows/first-two", t3(P3), ("merge", 0, 0, 2, 3))
    add("collapse/rows/text", t3(P3, True), ("merge", 1, 0, 2, 3))
    add("collapse/cols/plain", t3(P3), ("merge", 0, 1, 3, 2))
    add("collapse/cols/first-two", t3(P3), ("merge", 0, 0, 3, 2))
    add("collapse/all", t3(P3), ("merge", 0, 0, 3, 3))
    add("collapse/rows/beside-vertical", t3(V), ("merge", 0, 1, 2, 2))
    add("collapse/cols/beside-horizontal", t3(H), ("merge", 1, 0, 2, 2))
    add("collapse/rows/block", t3(B), ("merge", 1, 0, 2, 3))
    add("collapse/cols/block", t3(B), ("merge", 0, 1, 3, 2))
    add("collapse/both", t3(H), ("merge", 1, 0, 2, 3))
    # A selection from the area's first cell to its last one: the rectangle that holds both, and cells that it cuts.
    add("grow/top-left-inside", t3(V), ("merge", 1, 0, 2, 3))
    add("grow/chain", spec(5, 5, [[1, 1, 1, 2], [0, 2, 1, 2]], True), ("merge", 0, 0, 2, 2))
    add("grow/chain-rows", spec(5, 5, [[1, 1, 2, 1], [2, 0, 2, 1]], True), ("merge", 0, 0, 2, 2))
    add("grow/cut-top-right", spec(5, 5, [[0, 1, 1, 2]], True), ("merge", 0, 0, 2, 2))
    add("grow/cut-bottom-left", spec(5, 5, [[1, 0, 2, 1]], True), ("merge", 0, 0, 2, 2))
    add("grow/start-covered", spec(5, 5, [[1, 1, 2, 2]], True), ("merge", 2, 2, 1, 2))
    # A column or row without a cell of its own size: its size shows in later edits, before and after a reopen.
    for name, base, merge in (("col-hmerged", H, ("merge", 1, 1, 2, 2)), ("col-block", B, ("merge", 0, 0, 1, 2)),
                              ("row-vmerged", V, ("merge", 1, 1, 2, 2)), ("row-block", B, ("merge", 0, 0, 2, 1))):
        by_col = name.startswith("col")
        line = ("left", "right") if by_col else ("upper", "lower")
        at = (1, 1)
        add(f"nosingle/{name}/merge", t3(base), merge)
        add(f"nosingle/{name}/{line[0]}", t3(base), merge, (line[0], *at))
        add(f"nosingle/{name}/{line[0]}-reopened", t3(base), merge, ("reopen",), (line[0], *at))
        add(f"nosingle/{name}/{line[1]}", t3(base), merge, (line[1], *at))
        add(f"nosingle/{name}/split", t3(base), merge, ("split", *at))
        add(f"nosingle/{name}/split-reopened", t3(base), merge, ("reopen",), ("split", *at))
        other = ("delcol", 0, 2) if by_col else ("delrow", 2, 0)
        add(f"nosingle/{name}/delete-other", t3(base), merge, ("reopen",), other)
    # Inserted lines: which line the new cells copy (spans, size, colour).
    for base_name, base in (("plain", P3), ("hmerged", H), ("vmerged", V), ("block", B)):
        for r in range(3):
            anchors = [c for c in t3(base)["cells"] if c[0] == r and c[2] == 1]
            if anchors:
                add(f"insert/{base_name}/upper-{r}", t3(base), ("upper", r, anchors[-1][1]))
                add(f"insert/{base_name}/lower-{r}", t3(base), ("lower", r, anchors[-1][1]))
        for k in range(3):
            anchors = [c for c in t3(base)["cells"] if c[1] == k and c[3] == 1]
            if anchors:
                add(f"insert/{base_name}/left-{k}", t3(base), ("left", anchors[-1][0], k))
                add(f"insert/{base_name}/right-{k}", t3(base), ("right", anchors[-1][0], k))
    # The caret in the merged cell itself.
    for kind in ("upper", "lower", "left", "right", "delrow", "delcol"):
        add(f"merged-caret/{kind}", t3(B), (kind, 1, 1))
    # A reference line that crosses the middle of merged cells and starts others. In 5 x 5: a cell over rows 1-3, one
    # over columns 3-4 of row 2, one over rows 2-3.
    mixed = spec(5, 5, [[1, 1, 3, 1], [2, 3, 1, 2], [2, 2, 2, 1]])
    for kind in ("upper", "lower"):
        add(f"cross/rows/{kind}-2", mixed, (kind, 2, 0))
        add(f"cross/rows/{kind}-3", mixed, (kind, 3, 0))
        add(f"cross/rows/{kind}-1", mixed, (kind, 1, 0))
    mixed_c = spec(5, 5, [[1, 1, 1, 3], [3, 2, 2, 1], [2, 2, 1, 2]])
    for kind in ("left", "right"):
        add(f"cross/cols/{kind}-2", mixed_c, (kind, 0, 2))
        add(f"cross/cols/{kind}-3", mixed_c, (kind, 0, 3))
        add(f"cross/cols/{kind}-1", mixed_c, (kind, 0, 1))
    # Deleted lines.
    for base_name, base in (("plain", P3), ("hmerged", H), ("vmerged", V), ("block", B)):
        for r in range(3):
            anchors = [c for c in t3(base)["cells"] if c[0] == r and c[2] == 1]
            if anchors:
                add(f"delete/{base_name}/row-{r}", t3(base), ("delrow", r, anchors[0][1]))
        for k in range(3):
            anchors = [c for c in t3(base)["cells"] if c[1] == k and c[3] == 1]
            if anchors:
                add(f"delete/{base_name}/col-{k}", t3(base), ("delcol", anchors[0][0], k))
    add("delete/mixed/row-2", mixed, ("delrow", 2, 0))
    add("delete/mixed/col-2", mixed_c, ("delcol", 0, 2))
    add("delete/mixed/col-0", mixed, ("delcol", 0, 0))
    ids = [c["id"] for c in out]
    assert len(ids) == len(set(ids)), "duplicate case id"
    return out


# ---------------------------------------------------------------- input files

def table_xml(table):
    rows, cols = table["rows"], table["cols"]
    trs = ""
    for r in range(rows):
        tcs = ""
        for rr, c, rs, cs, text in table["cells"]:
            if rr != r:
                continue
            run = f'<hp:run charPrIDRef="0"><hp:t>{text}</hp:t></hp:run>' if text else '<hp:run charPrIDRef="0"/>'
            tcs += (f'<hp:tc name="" header="0" hasMargin="0" protect="0" editable="0" dirty="0" borderFillIDRef="{3 + r * cols + c}">'
                    '<hp:subList id="" textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="CENTER" linkListIDRef="0" linkListNextIDRef="0" textWidth="0" textHeight="0" hasTextRef="0" hasNumRef="0">'
                    f'<hp:p id="0" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0">{run}</hp:p></hp:subList>'
                    f'<hp:cellAddr colAddr="{c}" rowAddr="{r}"/><hp:cellSpan colSpan="{cs}" rowSpan="{rs}"/>'
                    f'<hp:cellSz width="{sum(WIDTHS[c:c + cs])}" height="{sum(HEIGHTS[r:r + rs])}"/><hp:cellMargin left="510" right="510" top="141" bottom="141"/></hp:tc>')
        trs += f"<hp:tr>{tcs}</hp:tr>"
    return (f'rowCnt="{rows}" colCnt="{cols}"', f'width="{sum(WIDTHS[:cols])}" widthRelTo="ABSOLUTE" height="{sum(HEIGHTS[:rows])}"', trs)


def write_input(base, table, path):
    size, sz, trs = table_xml(table)
    fills = ""
    side = lambda tag: f'<hh:{tag} type="SOLID" width="0.12 mm" color="#000000"/>'
    for r in range(table["rows"]):
        for c in range(table["cols"]):
            fills += (f'<hh:borderFill id="{3 + r * table["cols"] + c}" threeD="0" shadow="0" centerLine="NONE" breakCellSeparateLine="0">'
                      '<hh:slash type="NONE" Crooked="0" isCounter="0"/><hh:backSlash type="NONE" Crooked="0" isCounter="0"/>'
                      f'{side("leftBorder")}{side("rightBorder")}{side("topBorder")}{side("bottomBorder")}<hh:diagonal type="SOLID" width="0.1 mm" color="#000000"/>'
                      f'<hc:fillBrush><hc:winBrush faceColor="{colour(r, c)}" hatchColor="#000000" alpha="0"/></hc:fillBrush></hh:borderFill>')
    with zipfile.ZipFile(base) as src, zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as dst:
        for info in src.infolist():
            data = src.read(info.filename)
            if info.filename == "Contents/section0.xml":
                text = data.decode("utf-8")
                text = re.sub(r'rowCnt="\d+" colCnt="\d+"', size, text, count=1)
                text = re.sub(r'<hp:sz width="\d+" widthRelTo="ABSOLUTE" height="\d+"', "<hp:sz " + sz, text, count=1)
                text, n = re.subn(r"<hp:tr>.*</hp:tr>", lambda _: trs, text, count=1, flags=re.S)
                assert n == 1, "the base has no table"
                data = text.encode("utf-8")
            elif info.filename == "Contents/header.xml":
                text = data.decode("utf-8")
                text, n = re.subn(r'<hh:borderFills itemCnt="2">(.*?)</hh:borderFills>', lambda m: f'<hh:borderFills itemCnt="{2 + table["rows"] * table["cols"]}">{m.group(1)}{fills}</hh:borderFills>', text, count=1, flags=re.S)
                assert n == 1, "the base has other border fills"
                data = text.encode("utf-8")
            dst.writestr(info, data)


# ---------------------------------------------------------------- reading what Hangul saved

def read_table(path):
    """{rows, cols, width, height, cells: [row, col, row span, col span, width, height, [row, col] of the colour, text]}."""
    with zipfile.ZipFile(path) as z:
        header, section = ET.fromstring(z.read("Contents/header.xml")), ET.fromstring(z.read("Contents/section0.xml"))
    faces = {}
    for bf in header.iter("{%s}borderFill" % HH):
        brush = bf.find(".//{%s}winBrush" % HC)
        face = brush.get("faceColor") if brush is not None else None
        faces[bf.get("id")] = [int(face[1:3], 16) - 0x40, int(face[3:5], 16) - 0x80] if face and re.fullmatch("#[0-9A-F]{4}C0", face) else None
    tbl = next(section.iter(T("tbl")), None)
    if tbl is None:
        raise Harness("no table in the saved file")
    cells = []
    for tc in tbl.iter(T("tc")):
        addr, span, size, sub = (tc.find(T(n)) for n in ("cellAddr", "cellSpan", "cellSz", "subList"))
        cells.append([int(addr.get("rowAddr")), int(addr.get("colAddr")), int(span.get("rowSpan")), int(span.get("colSpan")),
                      int(size.get("width")), int(size.get("height")), faces.get(tc.get("borderFillIDRef")),
                      "\n".join(para_text_of(p) for p in sub.findall(T("p")))])
    cells.sort(key=lambda c: (c[0], c[1]))
    sz = tbl.find(T("sz"))
    return {"rows": int(tbl.get("rowCnt")), "cols": int(tbl.get("colCnt")), "width": int(sz.get("width")), "height": int(sz.get("height")), "cells": cells}


# ---------------------------------------------------------------- Hangul's edits

ACTIONS = {"upper": "TableInsertUpperRow", "lower": "TableInsertLowerRow", "left": "TableInsertLeftColumn",
           "right": "TableInsertRightColumn", "delrow": "TableDeleteRow", "delcol": "TableDeleteColumn"}


def apply(h, table, edit):
    """`table` is the table before the edit: {"cells": [[r, c, rs, cs, text], ...]}."""
    kind = edit[0]
    if kind == "merge":
        _, row, col, rows, cols = edit
        r2, c2 = row + rows - 1, col + cols - 1
        h.goto(*anchor_of(table, row, col)[:2])
        h.run("TableCellBlock")
        h.run("TableCellBlockExtend")
        for _ in range(16):
            cur = h.address()
            r, c, rs, cs = anchor_of(table, int(cur[1:]) - 1, ord(cur[0]) - 65)
            if r + rs - 1 < r2:
                h.run("TableLowerCell")
            elif c + cs - 1 < c2:
                h.run("TableRightCell")
            else:
                break
        ok = h.run("TableMergeCell")
        h.run("Cancel")
        return ok
    r, c, rs, cs = anchor_of(table, edit[1], edit[2])
    h.goto(r, c)
    if kind == "split":
        ps = h.hwp.HParameterSet.HTableSplitCell
        h.hwp.HAction.GetDefault("TableSplitCell", ps.HSet)
        ps.Rows, ps.Cols = rs, cs
        ok = h.hwp.HAction.Execute("TableSplitCell", ps.HSet)
        h.run("Cancel")
        return ok
    return h.run(ACTIONS[kind])


def measure(base, out, prefix):
    all_cases = cases()
    old = {}
    if prefix and os.path.exists(out):
        with open(out, encoding="utf-8") as f:
            old = {c["id"]: c for c in map(json.loads, f) if "id" in c}
    scratch = tempfile.mkdtemp(prefix="hangul-table-model-")
    h = Hangul()
    meta = {"hangul": h.hwp.Version, "measured": datetime.date.today().isoformat(), "generator": "tests/hangul-oracle/hangul_table_model.py",
            "widths": WIDTHS, "heights": HEIGHTS, "cases": 0}
    lines = []
    try:
        for i, case in enumerate(all_cases, start=1):
            if prefix and not case["id"].startswith(prefix):
                if case["id"] in old:
                    lines.append(old[case["id"]])
                continue
            source, saved = os.path.join(scratch, f"{i}.hwpx"), os.path.join(scratch, f"{i}.saved.hwpx")  # Hangul keeps the last one open
            write_input(base, case["table"], source)
            h.deadline = time.time() + 90
            try:
                h.open(source)
                h.save_hwpx(saved)
                setup = read_table(saved)
                if [c[:4] + c[7:] for c in setup["cells"]] != case["table"]["cells"]:
                    raise Harness(f"{case['id']}: Hangul reads the input differently: {setup}")
                before = {"cells": [c[:4] + [""] for c in setup["cells"]]}
                case["setup"] = setup
                case["steps"] = []
                for n, edit in enumerate(case["edits"]):
                    if edit[0] == "reopen":
                        h.open(saved)
                        case["steps"].append({"ok": True})
                        continue
                    ok = bool(apply(h, before, edit))
                    saved = os.path.join(scratch, f"{i}.{n}.hwpx")
                    h.save_hwpx(saved)
                    table = read_table(saved)
                    before = {"cells": [c[:4] + [""] for c in table["cells"]]}
                    case["steps"].append({"ok": ok, "table": table})
            except Exception as e:
                if not h.killed:
                    print("failed case", case["id"], flush=True)
                    raise
                print("hung case", case["id"], e, flush=True)
                case["hang"] = True
                h = Hangul()
            h.deadline = None
            lines.append(case)
            if i % 20 == 0:
                print(f"{i}/{len(all_cases)}", flush=True)
    finally:
        h.close()
        time.sleep(1)
        shutil.rmtree(scratch, ignore_errors=True)
    meta["cases"] = len(lines)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("".join(json.dumps(x, ensure_ascii=False) + "\n" for x in [{"meta": meta}] + lines))
    print(f"{len(lines)} cases -> {out}")


def open_all(folder, keep=None):
    """Opens every .hwpx and .hwp file of `folder` and prints the table Hangul saves from it, or that it did not open."""
    scratch = tempfile.mkdtemp(prefix="hangul-table-open-")
    h = Hangul()
    try:
        for name in sorted(n for n in os.listdir(folder) if n.lower().endswith((".hwpx", ".hwp"))):
            h.deadline = time.time() + 90
            try:
                h.open(os.path.join(folder, name))
                saved = os.path.join(scratch, name + ".out.hwpx")
                h.save_hwpx(saved)
                print(json.dumps({"file": name, "table": read_table(saved)}, ensure_ascii=False), flush=True)
                if keep:
                    shutil.copyfile(saved, os.path.join(keep, name + ".out.hwpx"))
            except Harness as e:
                print(json.dumps({"file": name, "error": str(e)}, ensure_ascii=False), flush=True)
            h.deadline = None
    finally:
        h.close()
        time.sleep(1)
        shutil.rmtree(scratch, ignore_errors=True)


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    if sys.argv[1] == "measure":
        measure(sys.argv[2], sys.argv[3], sys.argv[4] if len(sys.argv) > 4 else None)
    elif sys.argv[1] == "open":
        open_all(sys.argv[2], sys.argv[3] if len(sys.argv) > 3 else None)
    else:
        raise SystemExit(f"unknown command {sys.argv[1]}")
