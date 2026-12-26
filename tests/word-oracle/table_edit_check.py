"""Checks the Word table edit rules of docs/office/word-table-edit-model.md against every case in
docs/office/word-table-edit-model.jsonl (written by table_edit_cases.py).

Each rule is a function over (before table, after table, command, track). A rule applies to the cases of the commands
it names; the script prints, per rule, how many cases it applied to, how many passed, and the case ids of the
exceptions. Case id = "input.cmd", plus ".t" for TrackRevisions on. Rules were written from the plain-input cases
first; the other inputs are the check of those rules, and their failures are counted, not removed.

Scope: the insert and delete rules of the first matrix were removed; they used Rows.Add/Columns.Add and the
Rows(n)/Columns(n) accessors, not the UI commands. Those rules are checked in table_edit_select_check.py.

Usage: python -I table_edit_check.py [--verbose]
"""
import json
import os
import re
import sys
import xml.etree.ElementTree as ET

W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
HERE = os.path.dirname(os.path.abspath(__file__))
JSONL = os.path.normpath(os.path.join(HERE, "..", "..", "docs", "office", "word-table-edit-model.jsonl"))


def q(tag):
    return f"{{{W}}}{tag}"


def val(el, name="val"):
    return None if el is None else el.get(q(name))


class Tbl:
    """Parsed top-level w:tbl: grid, rows (trHeight, hRule, tblHeader, grid before/after, cells), tblPr values."""

    def __init__(self, xml):
        root = ET.fromstring(f'<root xmlns:w="{W}">{xml}</root>')
        t = root.find(q("tbl"))
        self.raw = xml
        self.grid = [int(g.get(q("w"))) for g in t.find(q("tblGrid")).findall(q("gridCol"))]
        pr = t.find(q("tblPr"))
        self.layout = val(pr.find(q("tblLayout")), "type") if pr is not None else None
        self.tblw = pr.find(q("tblW")) if pr is not None else None
        self.jc = val(pr.find(q("jc"))) if pr is not None else None
        borders = pr.find(q("tblBorders")) if pr is not None else None
        self.borders = {}
        if borders is not None:
            for side in borders:
                self.borders[side.tag.split("}")[1]] = side.get(q("val"))
        self.rows = []
        for tr in t.findall(q("tr")):
            trpr = tr.find(q("trPr"))
            height = rule = None
            header = False
            extra = 0
            tr_marks = 0
            if trpr is not None:
                he = trpr.find(q("trHeight"))
                if he is not None:
                    height = int(he.get(q("val")))
                    rule = he.get(q("hRule")) or "atLeast"  # OOXML default when hRule is omitted
                header = trpr.find(q("tblHeader")) is not None
                for tag in ("gridBefore", "gridAfter"):
                    el = trpr.find(q(tag))
                    extra += int(val(el)) if el is not None else 0
                tr_marks = len(trpr.findall(q("del"))) + len(trpr.findall(q("ins")))
            cells = []
            for tc in tr.findall(q("tc")):
                p = tc.find(q("tcPr"))
                cell = {"w": None, "wtype": None, "span": 1, "vm": None, "shd": None, "valign": None, "top": None}
                if p is not None:
                    tw = p.find(q("tcW"))
                    if tw is not None:
                        cell["w"], cell["wtype"] = int(tw.get(q("w"))), tw.get(q("type"))
                    gs = p.find(q("gridSpan"))
                    if gs is not None:
                        cell["span"] = int(val(gs))
                    vm = p.find(q("vMerge"))
                    if vm is not None:
                        cell["vm"] = vm.get(q("val")) or "continue"
                    shd = p.find(q("shd"))
                    if shd is not None:
                        cell["shd"] = shd.get(q("fill"))
                    cell["valign"] = val(p.find(q("vAlign")))
                    top = p.find(q("tcBorders"))
                    if top is not None and top.find(q("top")) is not None:
                        cell["top"] = top.find(q("top")).get(q("val"))
                cell["text"] = "".join(x.text or "" for x in tc.iter(q("t")))
                first = tc.find(q("p"))
                ppr = first.find(q("pPr")) if first is not None else None
                cell["ppr"] = None if ppr is None else (val(ppr.find(q("jc"))), ppr.find(q("numPr")) is not None)
                cells.append(cell)
            self.rows.append({"h": height, "rule": rule, "header": header, "cells": cells, "extra": extra,
                              "tr_marks": tr_marks})

    def tc_total(self):
        return sum(len(r["cells"]) for r in self.rows)

    def covered(self):
        return [sum(c["span"] for c in r["cells"]) + r["extra"] for r in self.rows]

    def marks(self):
        return sum(len(re.findall(rf"<w:{k}[ />]", self.raw)) for k in (
            "ins", "del", "cellIns", "cellDel", "tblPrChange", "trPrChange", "tcPrChange", "rPrChange", "pPrChange"))


def load():
    with open(JSONL, encoding="utf-8") as f:
        return [json.loads(line) for line in f]


def cid(c):
    return f"{c['input']}.{c['cmd']}" + (".t" if c["track"] else "")


def tcw_list(row):
    return [c["w"] for c in row["cells"]]


def props_list(row):
    return [(c["shd"], c["valign"], c["top"]) for c in row["cells"]]


def row_props(row):
    return (row["h"], row["rule"], row["header"])


ROW_ADD = ("ins_row_above", "ins_row_below", "tab_last_newrow")
COL_ADD = ("ins_col_left", "ins_col_right")
ROW_DEL = ("del_row",)
COL_DEL = ("del_col",)
CELL_DEL = ("del_cell_shift_left", "del_cell_shift_up")
SPLIT_1X2 = ("split_1x2", "split_1_1_h")
SPLIT_2X1 = ("split_2x1", "split_2_1_v")
MERGE = ("merge_h", "merge_v", "merge_2x2")
STRUCTURAL = ROW_ADD + COL_ADD + ROW_DEL + COL_DEL + CELL_DEL + SPLIT_1X2 + SPLIT_2X1 + ("split_2x2",) + MERGE + ("del_table",)
FORMAT_ONLY = ("header_on", "header_off", "height_exact", "height_atleast", "col_width", "dist_rows", "dist_cols",
               "valign_center", "valign_bottom", "autofit_content", "autofit_window", "autofit_fixed", "shade_cell",
               "borders_all", "borders_outside", "borders_inside", "borders_none", "table_align_center")


def ref_index(cmd, rows_after):
    """(new row index in the after table, reference row index in the before table) for a row add.

    Rows.Add(BeforeRow) inserts above BeforeRow: ins_row_above uses row 2, ins_row_below uses row 3 (BeforeRow)."""
    if cmd == "ins_row_above":
        return 1, 1
    if cmd == "ins_row_below":
        return 2, 2
    return rows_after - 1, -1  # tab_last_newrow: appended after the last row


DXA_INPUTS = ("plain", "hspan", "vmerge", "both4", "heights", "header", "style", "wdxa", "fixed", "autofit", "nested", "paras")


def make_rules():
    rules = []

    def rule(rid, desc, cmds, track, fn, inputs=None):
        rules.append((rid, desc, cmds, track, fn, inputs))

    rule("R1", "every row covers the tblGrid: gridSpan sum + gridBefore/gridAfter = grid columns", None, None,
         lambda b, a, c, t: all(x == len(a.grid) for x in a.covered()))
    rule("R12", "table delete, TrackRevisions off: no table remains", ("del_table",), 0, lambda b, a, c, t: a is None)
    rule("R13", "table delete, TrackRevisions on: table stays, every row carries a tracked-deletion mark",
         ("del_table",), 1, lambda b, a, c, t: all(r["tr_marks"] >= 1 for r in a.rows))
    rule("R16", "split 1x2 (Split(1,2)): gridCol +1, tc +1", SPLIT_1X2, 0,
         lambda b, a, c, t: len(a.grid) == len(b.grid) + 1 and a.tc_total() - b.tc_total() == 1)
    rule("R17", "split 2x1 (Split(2,1)): row count +1, tc +3", SPLIT_2X1, 0,
         lambda b, a, c, t: len(a.rows) == len(b.rows) + 1 and a.tc_total() - b.tc_total() == 3)
    rule("R18", "split 2x2: row count +1, gridCol +1, tc +5", ("split_2x2",), 0,
         lambda b, a, c, t: len(a.rows) == len(b.rows) + 1 and len(a.grid) == len(b.grid) + 1
         and a.tc_total() - b.tc_total() == 5)
    rule("R19", "merge_h (2,1)+(2,2): gridSpan 2, tcW = sum of the two widths, tc -1", ("merge_h",), 0,
         lambda b, a, c, t: a.rows[1]["cells"][0]["span"] == 2 and a.rows[1]["cells"][0]["w"]
         == b.rows[1]["cells"][0]["w"] + b.rows[1]["cells"][1]["w"] and a.tc_total() == b.tc_total() - 1)
    rule("R20", "merge_v (2,2)+(3,2): row 2 restart, row 3 continue (both cells kept), tcW unchanged, tc unchanged",
         ("merge_v",), 0,
         lambda b, a, c, t: a.rows[1]["cells"][1]["vm"] == "restart" and a.rows[2]["cells"][1]["vm"] == "continue"
         and a.rows[1]["cells"][1]["w"] == b.rows[1]["cells"][1]["w"] and a.tc_total() == b.tc_total())
    rule("R21", "merge_2x2 (2,1)-(3,2): tc -2; both rows keep a gridSpan-2 cell; row 2 restart, row 3 continue",
         ("merge_2x2",), 0,
         lambda b, a, c, t: a.tc_total() == b.tc_total() - 2 and a.rows[1]["cells"][0]["span"] == 2
         and a.rows[1]["cells"][0]["vm"] == "restart" and a.rows[2]["cells"][0]["vm"] == "continue")
    rule("R22", "header_on: row 1 tblHeader set", ("header_on",), 0, lambda b, a, c, t: a.rows[0]["header"] is True)
    rule("R23", "header_off: row 1 tblHeader cleared", ("header_off",), 0,
         lambda b, a, c, t: a.rows[0]["header"] is False)
    rule("R24", "height_exact (36 pt): row 2 trHeight 720, hRule exact", ("height_exact",), 0,
         lambda b, a, c, t: a.rows[1]["h"] == 720 and a.rows[1]["rule"] == "exact")
    rule("R25", "height_atleast (36 pt): row 2 trHeight 720, hRule atLeast (or omitted)", ("height_atleast",), 0,
         lambda b, a, c, t: a.rows[1]["h"] == 720 and a.rows[1]["rule"] == "atLeast")
    rule("R26", "col_width (100 pt): gridCol 2 = 2000 twips", ("col_width",), 0, lambda b, a, c, t: a.grid[1] == 2000)
    rule("R27", "dist_cols: all gridCol values equal", ("dist_cols",), 0, lambda b, a, c, t: len(set(a.grid)) == 1)
    rule("R28", "dist_rows: all rows have the same trHeight", ("dist_rows",), 0,
         lambda b, a, c, t: len({r["h"] for r in a.rows}) == 1 and a.rows[0]["h"] is not None)
    rule("R29", "valign: row 2 col 2 vAlign = requested value", ("valign_center", "valign_bottom"), 0,
         lambda b, a, c, t: a.rows[1]["cells"][1]["valign"] == ("center" if c == "valign_center" else "bottom"))
    rule("R30", "autofit to contents: tblW auto and every tcW auto", ("autofit_content",), 0,
         lambda b, a, c, t: a.tblw is not None and a.tblw.get(q("type")) == "auto"
         and all(x["wtype"] == "auto" for r in a.rows for x in r["cells"]))
    rule("R31", "autofit to window: tblW pct 5000 and every tcW pct", ("autofit_window",), 0,
         lambda b, a, c, t: a.tblw is not None and a.tblw.get(q("type")) == "pct"
         and all(x["wtype"] == "pct" for r in a.rows for x in r["cells"]))
    rule("R32", "autofit to fixed: tblLayout fixed", ("autofit_fixed",), 0, lambda b, a, c, t: a.layout == "fixed")
    rule("R33", "shade_cell: row 2 col 2 shd fill FFCC00", ("shade_cell",), 0,
         lambda b, a, c, t: a.rows[1]["cells"][1]["shd"] == "FFCC00")

    def borders(b, a, c, t):
        outer, inner = ("top", "left", "bottom", "right"), ("insideH", "insideV")
        on = lambda s: a.borders.get(s) not in (None, "none", "nil")  # noqa: E731
        if c == "borders_all":
            return all(on(s) for s in outer + inner)
        if c == "borders_outside":
            return all(on(s) for s in outer) and not any(on(s) for s in inner)
        if c == "borders_inside":
            return all(on(s) for s in inner) and not any(on(s) for s in outer)
        return not any(on(s) for s in outer + inner)

    rule("R34", "borders: all / outside only / inside only / none", ("borders_all", "borders_outside",
                                                                  "borders_inside", "borders_none"), 0, borders)
    rule("R35", "table_align_center: tblPr jc = center", ("table_align_center",), 0, lambda b, a, c, t: a.jc == "center")
    rule("R39", "TrackRevisions on: split and merge leave no revision mark", SPLIT_1X2 + SPLIT_2X1 + ("split_2x2",)
         + MERGE, 1, lambda b, a, c, t: a.marks() == 0)
    rule("R41", "TrackRevisions on: header, height, width, shading, border, alignment, autofit leave a *PrChange mark",
         FORMAT_ONLY, 1, lambda b, a, c, t: a.marks() >= 1)
    return rules


def main():
    verbose = "--verbose" in sys.argv
    cases = load()
    rules = make_rules()
    results = {rid: {"desc": desc, "n": 0, "ok": 0, "bad": []} for rid, desc, *_ in rules}
    refusals = {}
    for c in cases:
        if c["status"] != "ok":
            refusals.setdefault(c["cmd"], []).append((c["input"], c["track"], c["error"]))
            continue
        b = Tbl(c["before"][0]) if c["before"] else None
        a = Tbl(c["after"][0]) if len(c["after"]) == 1 else None
        for rid, desc, cmds, track, fn, inputs in rules:
            if rid == "R12":
                applies = c["cmd"] == "del_table" and c["track"] == 0
                passed = len(c["after"]) == 0
            elif rid == "R13":
                applies = c["cmd"] == "del_table" and c["track"] == 1
                passed = a is not None and fn(b, a, c["cmd"], c["track"])
            else:
                applies = ((cmds is None or c["cmd"] in cmds) and (track is None or c["track"] == track)
                           and (inputs is None or c["input"] in inputs))
                # a table delete without tracking leaves no table: only R12 applies to it
                if c["cmd"] == "del_table" and c["track"] == 0:
                    applies = False
                passed = applies and a is not None and fn(b, a, c["cmd"], c["track"])
            if not applies:
                continue
            r = results[rid]
            r["n"] += 1
            if passed:
                r["ok"] += 1
            else:
                r["bad"].append(cid(c))
    ok_n = sum(1 for c in cases if c["status"] == "ok")
    print(f"cases: {len(cases)}  ok: {ok_n}  refused: {len(cases) - ok_n}")
    for rid, desc, *_ in rules:
        r = results[rid]
        print(f"{rid}: n={r['n']} pass={r['ok']} exc={len(r['bad'])} | {desc}")
        if r["bad"] and (verbose or len(r["bad"]) <= 30):
            print("    exc:", " ".join(r["bad"]))
    print("refusals by command:")
    for cmd, items in refusals.items():
        kinds = sorted({e for _, _, e in items if e})
        print(f"  {cmd}: {len(items)} | " + " / ".join(k[:100] for k in kinds[:2]))


if __name__ == "__main__":
    main()
