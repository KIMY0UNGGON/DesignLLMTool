# -*- coding: utf-8 -*-
"""Measure Hancom Hangul's answers for crossed test conditions (docs/office/excel-test-method.md, applied to HWP/HWPX).

    python -I tests/hangul-oracle/hangul_axes.py specs WORK
    (cargo) DLT_HANGUL_WORK=WORK cargo test -p designllm-hwpx --lib hangul_axes_write_inputs -- --ignored
    (cargo) DLT_HANGUL_WORK=WORK cargo test -p designllm-hwp --lib hangul_axes_write_inputs -- --ignored
    python -I tests/hangul-oracle/hangul_axes.py measure WORK docs/office/hangul-axes.jsonl [id-prefix]

`specs` writes the cases, generated here from condition axes. The Rust side builds every input from its spec (HWPX:
plain XML in crates/formats/hwpx/src/hangul_axes.rs; HWP: the product's HWP engine, the only HWP writer there is), applies
the product's edit and writes both files with their hashes. `measure` opens each input in Hangul, checks that Hangul reads
the spec back (setup), applies the same edit with Hangul's own actions, and records what Hangul saved. It also opens every
file the product saved and records what Hangul reads there. The Rust replay never holds a hand-written expected value.

Families:
- layout (HWPX): paper and margins x fonts x size x line spacing x paragraph length, and page break, paragraph spacing,
  a table over pages, two columns, header and footer, footnotes. Truth: page count and the page each paragraph starts on.
- table (HWPX) and hwp-table (HWP): existing merge x cell text x edit (merge of rectangles that do or do not cut a merged
  cell, split, row and column insert and delete, cell text). Truth: every cell's address, spans and text in the file Hangul
  saved, and the paragraphs around the table.
- convert: HWPX -> HWP (HWPX engine) and HWP -> HWPX (HWP engine) x content kind. Truth: paragraphs and tables as Hangul
  reads the source.

Hangul runs in its own automation instance (HWPFrame.HwpObject), window hidden, quit in `finally`. A watchdog kills only
that instance's process when one case hangs, and the case is recorded as such. File access: the file path check module
"FilePathCheckerModule" is not registered on this machine, so the script registers the module that is already listed under
HKCU\\Software\\HNC\\HwpAutomation\\Modules (see docs/office/hangul-axes.md). No dialog is clicked.
Needs pywin32. Python: python -I.
"""
import datetime
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import winreg
import zipfile
import xml.etree.ElementTree as ET

HP = "http://www.hancom.co.kr/hwpml/2011/paragraph"
HS = "http://www.hancom.co.kr/hwpml/2011/section"
T = lambda tag: "{%s}%s" % (HP, tag)

A4 = {"width": 59528, "height": 84186, "left": 8504, "right": 8504, "top": 5668, "bottom": 4252, "header": 4252, "footer": 4252}
B5 = {"width": 51592, "height": 72852, "left": 11338, "right": 11338, "top": 8504, "bottom": 8504, "header": 2835, "footer": 2835}
FONTS = {
    "batang": {"hangul": "함초롬바탕", "latin": "함초롬바탕"},
    "dotum": {"hangul": "함초롬돋움", "latin": "함초롬돋움"},
    "batang+times": {"hangul": "함초롬바탕", "latin": "Times New Roman"},
}
WORDS = ["한글", "문서의", "쪽", "나눔을", "비교한다", "Layout", "page", "break", "글꼴", "크기와", "줄", "간격을", "2026년", "HWPX",
         "표와", "단락이", "이어진다", "measured", "by", "Hangul", "가나다라", "마바사", "아자차카", "타파하"]


# ---------------------------------------------------------------- case generation

def para_text(i, length):
    out, k = f"P{i:02d} 한", i * 7
    while len(out) < length:
        out += " " + WORDS[k % len(WORDS)]
        k += 3
    return out


def doc(page=A4, font="batang", size=1000, line=("PERCENT", 160), after=0, columns=1, header=None, footer=None, blocks=()):
    return {"page": dict(page), "font": dict(FONTS[font]), "size": size, "line": list(line), "after": after,
            "columns": columns, "header": header, "footer": footer, "blocks": list(blocks)}


def body(count, length, breaks=(), notes=()):
    # "gen": [i, length] stands for para_text(i, length); the Rust side generates the same text (checked by the setup).
    return [{"gen": [i, length], "break": i in breaks, "note": f"각주 {i} 내용" if i in notes else None} for i in range(count)]


def layout_cases():
    cases = []
    lines = {"pct160": ("PERCENT", 160), "pct100": ("PERCENT", 100), "fixed18": ("FIXED", 1800)}
    lengths = {"short": (60, 60), "long": (8, 600)}
    for paper_name, paper in (("A4", A4), ("B5", B5)):
        for font in FONTS:
            for size in (1000, 1200):
                for line_name, line in lines.items():
                    for length_name, (count, length) in lengths.items():
                        if paper_name == "B5" and (size == 1200 or line_name == "pct100"):
                            continue  # B5 crosses fonts, two line spacings and lengths at 10 pt
                        cases.append({
                            "id": f"layout/{paper_name}/{font}/{size}/{line_name}/{length_name}", "family": "layout",
                            "axes": {"paper": paper_name, "font": font, "size": size, "line": line_name, "length": length_name},
                            "doc": doc(paper, font, size, line, blocks=body(count, length)),
                        })
    for font in ("batang", "dotum"):
        for length_name, (count, length) in lengths.items():
            base = {"font": font, "length": length_name}
            paras = body(count // 2 + 1, length)
            features = {
                "after10": doc(font=font, after=1000, blocks=body(count, length)),
                "pagebreak": doc(font=font, blocks=body(count, length, breaks=(count // 4, count // 2))),
                # Block 2 is the table, so paragraph i keeps the marker Pi.
                "table30": doc(font=font, blocks=paras[:2] + [{"table": table_spec(30, 2, [], True, "T")}] + paras[3:]),
                "columns2": doc(font=font, columns=2, blocks=body(count, length)),
                "headerfooter": doc(font=font, header="머리말 글", footer="꼬리말 글", blocks=body(count, length)),
                "footnotes": doc(font=font, blocks=body(count, length, notes=tuple(range(0, count, max(1, count // 6))))),
            }
            for name, d in features.items():
                cases.append({"id": f"layout/feature/{name}/{font}/{length_name}", "family": "layout",
                              "axes": dict(base, feature=name), "doc": d})
    return cases


def table_spec(rows, cols, merges, filled, prefix="r"):
    """Cells in reading order as [row, col, row span, col span, text]; `merges` are [row, col, row span, col span]."""
    covered = set()
    anchors = {}
    for r, c, rs, cs in merges:
        anchors[(r, c)] = (rs, cs)
        covered |= {(rr, cc) for rr in range(r, r + rs) for cc in range(c, c + cs)} - {(r, c)}
    cells = []
    for r in range(rows):
        for c in range(cols):
            if (r, c) in covered:
                continue
            rs, cs = anchors.get((r, c), (1, 1))
            text = (f"{prefix}{r}c{c}" if prefix == "r" else f"{prefix}{r:02d}") if filled else ""
            cells.append([r, c, rs, cs, text])
    return {"rows": rows, "cols": cols, "cells": cells}


BASES = {"plain": [], "hmerged": [[0, 0, 1, 2]], "vmerged": [[0, 0, 2, 1]], "blockmerged": [[1, 1, 2, 2]]}
MERGES = [[0, 0, 1, 2], [0, 0, 2, 1], [0, 0, 2, 2], [1, 1, 2, 2], [0, 1, 2, 2], [1, 0, 2, 3]]
LINES = [("insert_rows", 0), ("insert_rows", 1), ("insert_rows", 3), ("delete_rows", 0), ("delete_rows", 1),
         ("insert_cols", 1), ("insert_cols", 3), ("delete_cols", 0), ("delete_cols", 1)]


def table_ops(base):
    ops = []
    for filled in (True, False):
        for r, c, rs, cs in MERGES:
            ops.append((f"merge/{r}{c}{rs}{cs}", filled, {"kind": "merge", "row": r, "col": c, "rows": rs, "cols": cs}))
    if BASES[base]:
        r, c, _, _ = BASES[base][0]
        for filled in (True, False):
            ops.append(("split", filled, {"kind": "split", "row": r, "col": c}))
    for kind, at in LINES:
        ops.append((f"{kind}/{at}", True, {"kind": kind, "at": at, "count": 1}))
    for r, c in ((2, 2), (0, 0)):
        ops.append((f"text/{r}{c}", True, {"kind": "text", "row": r, "col": c, "text": "새 글 X"}))
    return ops


def table_cases(family, short=False):
    cases = []
    for base in BASES:
        for name, filled, op in table_ops(base):
            if short and not (filled and (name.startswith(("merge/0012", "merge/0022", "merge/0122", "split", "text"))
                                          or name in ("insert_rows/1", "delete_rows/1", "insert_cols/1", "delete_cols/1"))):
                continue
            blocks = [{"p": "표 앞 문단"}, {"table": table_spec(3, 3, BASES[base], filled)}, {"p": "표 뒤 문단"}]
            cases.append({"id": f"{family}/{base}/{'filled' if filled else 'empty'}/{name}", "family": family,
                          "axes": {"base": base, "filled": filled, "op": name}, "doc": doc(blocks=blocks), "op": op})
    if not short:
        # A table that is not treated as a character (floating, wrapped top and bottom), with two edits.
        for name, op in (("merge/0012", {"kind": "merge", "row": 0, "col": 0, "rows": 1, "cols": 2}),
                         ("insert_rows/1", {"kind": "insert_rows", "at": 1, "count": 1})):
            table = dict(table_spec(3, 3, [], True), float=True)
            blocks = [{"p": "표 앞 문단"}, {"table": table}, {"p": "표 뒤 문단"}]
            cases.append({"id": f"{family}/floating/filled/{name}", "family": family,
                          "axes": {"base": "floating", "filled": True, "op": name}, "doc": doc(blocks=blocks), "op": op})
    return cases


def convert_cases():
    kinds = {
        "text": [{"p": "첫 문단 한글 ABC"}, {"p": "둘째 문단 123"}, {"p": "셋째 문단 끝"}],
        "table": [{"p": "표 앞"}, {"table": table_spec(3, 3, [], True)}, {"p": "표 뒤"}],
        "merged": [{"p": "표 앞"}, {"table": table_spec(3, 3, [[0, 0, 1, 2], [1, 2, 2, 1]], True)}, {"p": "표 뒤"}],
        "long": body(12, 300),
    }
    cases = []
    for direction in ("hwpx-to-hwp", "hwp-to-hwpx"):
        for kind, blocks in kinds.items():
            cases.append({"id": f"convert/{direction}/{kind}", "family": "convert", "axes": {"direction": direction, "kind": kind},
                          "doc": doc(blocks=blocks)})
    return cases


def all_cases():
    cases = layout_cases() + table_cases("table") + table_cases("hwp-table", short=True) + convert_cases()
    ids = [c["id"] for c in cases]
    assert len(ids) == len(set(ids)), "duplicate case id"
    return cases


# ---------------------------------------------------------------- reading a saved HWPX

def para_text_of(p):
    out = []
    for run in p.findall(T("run")):
        for child in run:
            if child.tag == T("t"):
                out.append("".join(child.itertext()))
    return "".join(out)


def table_cells(tbl):
    cells = []
    for tr in tbl.findall(T("tr")):
        for tc in tr.findall(T("tc")):
            addr, span = tc.find(T("cellAddr")), tc.find(T("cellSpan"))
            sub = tc.find(T("subList"))
            text = "\n".join(para_text_of(p) for p in (sub.findall(T("p")) if sub is not None else []))
            cells.append([int(addr.get("rowAddr")), int(addr.get("colAddr")), int(span.get("rowSpan")), int(span.get("colSpan")), text])
    cells.sort(key=lambda c: (c[0], c[1]))
    return {"rows": int(tbl.get("rowCnt")), "cols": int(tbl.get("colCnt")), "cells": cells}


def read_hwpx(path):
    """Body paragraphs (text outside tables and controls) and every top-level table, from the first section."""
    with zipfile.ZipFile(path) as z:
        names = sorted(n for n in z.namelist() if n.startswith("Contents/section") and n.endswith(".xml"))
        paras, tables = [], []
        for name in names:
            root = ET.fromstring(z.read(name))
            for p in root.findall(T("p")):
                paras.append(para_text_of(p))
                for run in p.findall(T("run")):
                    for tbl in run.findall(T("tbl")):
                        tables.append(table_cells(tbl))
    return {"paras": paras, "tables": tables}


def check_format(path, d):
    """The page, fonts and paragraph shape Hangul saved for an HWPX input: what the spec asked for, or a harness error."""
    HH = "http://www.hancom.co.kr/hwpml/2011/head"
    with zipfile.ZipFile(path) as z:
        header, section = ET.fromstring(z.read("Contents/header.xml")), ET.fromstring(z.read("Contents/section0.xml"))
    page = section.find(".//" + T("pagePr"))
    margin = page.find(T("margin"))
    got = {k: int(page.get(k)) for k in ("width", "height")} | {k: int(margin.get(k)) for k in ("left", "right", "top", "bottom", "header", "footer")}
    if got != d["page"]:
        raise Harness(f"Hangul saved page {got}, spec {d['page']}")
    faces = {f.get("face") for f in header.iter("{%s}font" % HH)}
    if not set(d["font"].values()) <= faces:
        raise Harness(f"Hangul saved fonts {faces}, spec {d['font']}")
    spacing = {(e.get("type"), int(e.get("value"))) for e in header.iter("{%s}lineSpacing" % HH)}
    if (d["line"][0], d["line"][1]) not in spacing:
        raise Harness(f"Hangul saved line spacings {spacing}, spec {d['line']}")
    sizes = {int(e.get("height")) for e in header.iter("{%s}charPr" % HH)}
    cols = section.find(".//" + T("colPr"))
    if d["size"] not in sizes or int(cols.get("colCount")) != d["columns"]:
        raise Harness(f"Hangul saved sizes {sizes} and {cols.get('colCount')} columns, spec {d['size']} and {d['columns']}")


def parts_sha(path):
    with zipfile.ZipFile(path) as z:
        return hashlib.sha256(z.read("Contents/header.xml") + b"\0" + z.read("Contents/section0.xml")).hexdigest()


def file_sha(path):
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


# ---------------------------------------------------------------- Hangul side

class Harness(Exception):
    """The oracle could not set up or perform the case as specified."""


class Refused(Exception):
    """Hangul's action returned false on a correctly placed caret or selection: Hangul does not do the edit."""


def hwp_pids():
    out = subprocess.run(["tasklist", "/FI", "IMAGENAME eq Hwp.exe", "/FO", "CSV", "/NH"], capture_output=True, text=True).stdout
    return {int(l.split('","')[1]) for l in out.strip().splitlines() if l.startswith('"Hwp')}


def registered_modules():
    try:
        key = winreg.OpenKey(winreg.HKEY_CURRENT_USER, r"Software\HNC\HwpAutomation\Modules")
    except OSError:
        return []
    names, i = [], 0
    while True:
        try:
            names.append(winreg.EnumValue(key, i)[0])
        except OSError:
            return names
        i += 1


class Hangul:
    def __init__(self):
        import pythoncom
        import win32com.client as wc
        pythoncom.CoInitialize()
        before = hwp_pids()
        self.hwp = wc.DispatchEx("HWPFrame.HwpObject")
        self.pids = hwp_pids() - before
        if len(self.pids) != 1:
            self.close()
            raise Harness(f"expected one new Hwp.exe, found {self.pids}")
        self.hwp.XHwpWindows.Item(0).Visible = False
        self.module = None
        for name in ["FilePathCheckerModule"] + [m for m in registered_modules() if m != "FilePathCheckerModule"]:
            if self.hwp.RegisterModule("FilePathCheckDLL", name):
                self.module = name
                break
        if self.module is None:
            self.close()
            raise Harness("no file path check module could be registered; Hangul would ask on screen")
        self.deadline = None
        self.killed = False
        self.retries = 0
        threading.Thread(target=self.watch, daemon=True).start()

    def watch(self):
        while self.pids:
            time.sleep(1)
            if self.deadline and time.time() > self.deadline:
                self.killed = True
                for pid in self.pids:
                    subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
                self.pids = set()

    def close(self):
        try:
            self.hwp.Clear(1)
            self.hwp.Quit()
        except Exception:
            pass
        self.pids = set()

    # -- primitives
    def run(self, action):
        return self.hwp.HAction.Run(action)

    def insert_text(self, text):
        h = self.hwp
        h.HAction.GetDefault("InsertText", h.HParameterSet.HInsertText.HSet)
        h.HParameterSet.HInsertText.Text = text
        h.HAction.Execute("InsertText", h.HParameterSet.HInsertText.HSet)

    def open(self, path):
        fmt = "HWPX" if path.lower().endswith(".hwpx") else "HWP"
        self.hwp.Clear(1)  # drop the previous document unsaved, so no state of it carries over
        if self.hwp.XHwpDocuments.Count != 1:
            raise Harness(f"{self.hwp.XHwpDocuments.Count} documents are open")
        if not self.hwp.Open(os.path.abspath(path), fmt, "forceopen:true"):
            raise Harness(f"Hangul did not open {path}")

    def save_hwpx(self, path):
        if os.path.exists(path):
            os.remove(path)
        if not self.hwp.SaveAs(os.path.abspath(path), "HWPX", ""):
            raise Harness("Hangul did not save HWPX")
        return read_hwpx(path)

    def address(self):
        name = self.hwp.KeyIndicator()[-1]
        if not name.startswith("("):
            raise Harness(f"caret is not in a table cell: {name!r}")
        return name[1:name.index(")")]

    def enter_table(self):
        c = self.hwp.HeadCtrl
        while c is not None and c.CtrlID != "tbl":
            c = c.Next
        if c is None:
            raise Harness("no table in the document")
        self.hwp.SetPosBySet(c.GetAnchorPos(0))
        self.hwp.FindCtrl()
        self.run("ShapeObjTableSelCell")
        self.run("Cancel")

    def goto(self, row, col):
        target = f"{chr(65 + col)}{row + 1}"
        # Once in a full run the walk did not reach a cell it reaches alone; a new walk from A1 is tried then.
        for attempt in range(3):
            self.enter_table()
            seen = []
            for _ in range(64):
                seen.append(self.address())
                if seen[-1] == target:
                    self.retries += attempt
                    return
                self.run("TableRightCell")
        raise Harness(f"cell {target} not reached: {seen[:12]}")

    # -- layout
    def pages(self, count):
        h = self.hwp
        total = h.PageCount
        starts = []
        for i in range(count):
            h.SetPos(0, i, 0)
            pos = h.GetPos()
            if (pos[0], pos[1]) != (0, i):
                raise Harness(f"paragraph {i} not reached: {pos}")
            starts.append(h.KeyIndicator()[3])
        h.SetPos(0, count, 0)
        if h.GetPos()[:2] == (0, count):
            raise Harness(f"Hangul has more than {count} body paragraphs")
        return {"pages": total, "starts": starts}


def anchor_of(table, row, col):
    for r, c, rs, cs, _ in table["cells"]:
        if r <= row < r + rs and c <= col < c + cs:
            return r, c, rs, cs
    raise Harness(f"no cell covers ({row}, {col})")


def apply_table_op(h, table, op):
    kind = op["kind"]
    if kind == "merge":
        r2, c2 = op["row"] + op["rows"] - 1, op["col"] + op["cols"] - 1
        ar, ac, _, _ = anchor_of(table, op["row"], op["col"])
        h.goto(ar, ac)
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
        if not h.run("TableMergeCell"):
            raise Refused("TableMergeCell")
        h.run("Cancel")
    elif kind == "split":
        _, _, rs, cs = anchor_of(table, op["row"], op["col"])
        h.goto(op["row"], op["col"])
        ps = h.hwp.HParameterSet.HTableSplitCell
        h.hwp.HAction.GetDefault("TableSplitCell", ps.HSet)
        ps.Rows, ps.Cols = rs, cs
        if not h.hwp.HAction.Execute("TableSplitCell", ps.HSet):
            raise Refused("TableSplitCell")
        h.run("Cancel")
    elif kind in ("insert_rows", "delete_rows", "insert_cols", "delete_cols"):
        rows_axis = kind.endswith("rows")
        at, extent = op["at"], table["rows" if rows_axis else "cols"]
        line = min(at, extent - 1)
        # The caret cell: one that starts on the line and spans only it, so the action means that line.
        pick = [c for c in table["cells"] if (c[0] if rows_axis else c[1]) == line and (c[2] if rows_axis else c[3]) == 1]
        if at == extent:
            pick = [c for c in table["cells"] if (c[0] + c[2] if rows_axis else c[1] + c[3]) == extent]
        if not pick:
            raise Harness(f"no caret cell for {kind} at {at}")
        h.goto(pick[0][0], pick[0][1])
        action = {"insert_rows": "TableInsertUpperRow" if at < extent else "TableInsertLowerRow",
                  "insert_cols": "TableInsertLeftColumn" if at < extent else "TableInsertRightColumn",
                  "delete_rows": "TableDeleteRow", "delete_cols": "TableDeleteColumn"}[kind]
        if not h.run(action):
            raise Refused(action)
    elif kind == "text":
        # A position inside a merged cell is that cell, as a click there is.
        r, c, _, _ = anchor_of(table, op["row"], op["col"])
        h.goto(r, c)
        h.run("MoveListBegin")
        h.run("MoveSelListEnd")
        h.run("Delete")
        h.insert_text(op["text"])
    else:
        raise Harness(f"unknown op {kind}")


def block_text(b):
    if "table" in b:
        return ""
    return para_text(*b["gen"]) if "gen" in b else b["p"]


SWAP = ("한", "환")  # the product's layout-neutral edit (hangul_axes.rs, swap_edit)


def expected_product_paras(case):
    """The paragraphs the product means to write for a layout case: the spec's, with SWAP in the last marked paragraph."""
    paras = expected_setup(case)["paras"]
    last = max(i for i, p in enumerate(paras) if p.startswith("P"))
    paras[last] = paras[last].replace(SWAP[0], SWAP[1], 1)
    return paras


def expected_setup(case):
    blocks = case["doc"]["blocks"]
    return {"paras": [block_text(b) for b in blocks],
            "tables": [{"rows": b["table"]["rows"], "cols": b["table"]["cols"], "cells": b["table"]["cells"]} for b in blocks if "table" in b]}


def lines_of(text):
    return text.replace("\r\n", "\n").split("\n")


def measure_case(h, case, product, scratch):
    """Hangul's answer for one case, and what Hangul reads in the file the product saved."""
    family = case["family"]
    source = product["input_file"]
    temp = os.path.join(scratch, "hangul.hwpx")
    h.open(source)
    setup = h.save_hwpx(temp)
    h.open(source)  # SaveAs made the temp file the current document; work on the input again
    expected = expected_setup(case)
    if source.endswith(".hwpx"):
        check_format(temp, case["doc"])
    answer = {}
    setup_ok = setup == expected
    if not setup_ok:
        # The HWPX inputs are plain XML written for the spec: a different reading is a fault of that XML (harness).
        if source.endswith(".hwpx"):
            raise Harness(f"Hangul reads the input differently: {json.dumps(setup, ensure_ascii=False)[:400]}")
        answer["setup"] = setup
    if family == "layout":
        answer.update(h.pages(len(case["doc"]["blocks"])))
    elif family in ("table", "hwp-table"):
        table = expected["tables"][0] if setup_ok else setup["tables"][0]
        try:
            apply_table_op(h, table, case["op"])
        except Refused as e:
            h.run("Cancel")
            answer["refused"] = str(e)
        result = h.save_hwpx(temp)
        answer["paras"] = result["paras"]
        answer["table"] = result["tables"][0] if result["tables"] else None
        op = case["op"]
        if "refused" in answer:
            if result["tables"] != [table]:
                raise Harness(f"Hangul refused the edit but the table changed: {result['tables']}")
        elif op["kind"] == "merge":
            # Hangul drops rows or columns that a merge leaves without their own cell, so the area is checked through
            # the cells it held: fewer cells, and the texts of the cells inside the area in the cell at its top left.
            if len(answer["table"]["cells"]) >= len(table["cells"]):
                raise Harness(f"Hangul did not merge: {answer['table']}")
            inside = [x[4] for x in table["cells"] if op["row"] <= x[0] < op["row"] + op["rows"] and op["col"] <= x[1] < op["col"] + op["cols"] and x[4]]
            if not any(all(t in x[4].split("\n") for t in inside) for x in answer["table"]["cells"]):
                raise Harness(f"Hangul's merge does not hold the area's cells: {answer['table']}")
        if op["kind"] == "text":
            r, c, _, _ = anchor_of(answer["table"], op["row"], op["col"])
            got = [x[4] for x in answer["table"]["cells"] if (x[0], x[1]) == (r, c)][0]
            if got != op["text"]:
                raise Harness(f"cell text after the edit is {got!r}")
    elif family == "convert":
        if case["axes"]["direction"] == "hwpx-to-hwp":
            # The same conversion done by Hangul: save as HWP, reopen it, and read it.
            hwp_path = os.path.join(scratch, "hangul.hwp")
            if os.path.exists(hwp_path):
                os.remove(hwp_path)
            if not h.hwp.SaveAs(os.path.abspath(hwp_path), "HWP", ""):
                raise Harness("Hangul did not save HWP")
            h.open(hwp_path)
            answer["converted"] = h.save_hwpx(temp)
        else:
            answer.update(setup)
    # What Hangul reads in the product's file.
    out = product.get("output_file")
    if out:
        read = {"sha": product["output_sha"]}
        try:
            h.open(out)
            got = h.save_hwpx(temp)
            if family == "layout":
                h.open(out)
                read.update(h.pages(len(case["doc"]["blocks"])))
            # Layout paragraphs are long: when Hangul reads what the product meant to write, only that fact is kept.
            same = family == "layout" and got["paras"] == expected_product_paras(case)
            read["paras"] = "as-intended" if same else got["paras"]
            read["tables"] = got["tables"]
        except Harness as e:
            read["error"] = str(e)
        answer["product_read"] = read
    return answer


def load_jsonl(path):
    with open(path, encoding="utf-8") as f:
        return [json.loads(line) for line in f if line.strip()]


def measure(work, out, prefix):
    specs = load_jsonl(os.path.join(work, "specs.jsonl"))
    products = {}
    for name in ("product-hwpx.jsonl", "product-hwp.jsonl"):
        path = os.path.join(work, name)
        if os.path.exists(path):
            for p in load_jsonl(path):
                products[p["id"]] = p
    missing = [c["id"] for c in specs if c["id"] not in products]
    if missing and not prefix:
        raise SystemExit(f"{len(missing)} cases have no product files; run the write_inputs tests first: {missing[:3]}")
    old = {}
    if prefix and os.path.exists(out):
        lines = load_jsonl(out)
        old = {c["id"]: c for c in lines[1:]}
    h = Hangul()
    scratch = tempfile.mkdtemp(prefix="hangul-axes-")
    meta = {"hangul": h.hwp.Version, "module": h.module, "measured": datetime.date.today().isoformat(),
            "generator": "tests/hangul-oracle/hangul_axes.py", "cases": 0}
    lines = []
    try:
        if True:
            for i, case in enumerate(specs, start=1):
                if prefix and not case["id"].startswith(prefix):
                    if case["id"] in old:
                        lines.append(json.dumps(old[case["id"]], ensure_ascii=False))
                    continue
                if case["id"] not in products:
                    print("no product files, skipped:", case["id"], flush=True)
                    continue
                product = products[case["id"]]
                case["input_sha"] = product["input_sha"]
                if product["input_file"].endswith(".hwpx") and parts_sha(product["input_file"]) != product["input_sha"]:
                    raise SystemExit(f"{case['id']}: the input file does not match its recorded hash")
                h.deadline = time.time() + 90
                try:
                    case["hangul"] = measure_case(h, case, product, scratch)
                except Exception as e:
                    if not h.killed:
                        print("failed case", case["id"], flush=True)
                        raise
                    print("hung case", case["id"], e, flush=True)
                    case["hangul"] = {"hang": True}
                    h = Hangul()
                h.deadline = None
                lines.append(json.dumps(case, ensure_ascii=False))
                if i % 20 == 0:
                    print(f"{i}/{len(specs)}", flush=True)
    finally:
        h.close()
        time.sleep(1)
        import shutil
        shutil.rmtree(scratch, ignore_errors=True)
    meta["cases"] = len(lines)
    print("cell walks repeated:", h.retries)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join([json.dumps({"meta": meta}, ensure_ascii=False)] + lines) + "\n")
    print(f"{len(lines)} cases -> {out}")


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    command, work = sys.argv[1], sys.argv[2]
    if command == "specs":
        os.makedirs(work, exist_ok=True)
        cases = all_cases()
        with open(os.path.join(work, "specs.jsonl"), "w", encoding="utf-8", newline="\n") as f:
            f.write("".join(json.dumps(c, ensure_ascii=False) + "\n" for c in cases))
        print(f"{len(cases)} specs -> {work}")
    elif command == "measure":
        measure(work, sys.argv[3], sys.argv[4] if len(sys.argv) > 4 else None)
    else:
        raise SystemExit(f"unknown command {command}")


if __name__ == "__main__":
    main()
