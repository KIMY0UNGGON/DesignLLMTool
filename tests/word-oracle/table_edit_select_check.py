"""Checks the Selection-command rules of docs/office/word-table-edit-model.md (family "sel") against
docs/office/word-table-edit-select.jsonl (written by table_edit_cases.py sel).

Caret = the cell (RowIndex, ColumnIndex) that Word reports for the caret cell, read in the BEFORE table. Grid
positions are 0-based: a cell's start is its first grid column. Each rule is applied only to the cases it names;
the script prints n (applicable), pass, exceptions and the case ids of the exceptions.
Case id = input.pos.cmd, plus ".t" for TrackRevisions on.

Usage: python -I table_edit_select_check.py [--verbose]
"""
import json
import os
import re
import sys
import xml.etree.ElementTree as ET

W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
HERE = os.path.dirname(os.path.abspath(__file__))
JSONL = os.path.normpath(os.path.join(HERE, "..", "..", "docs", "office", "word-table-edit-select.jsonl"))


def q(tag):
    return f"{{{W}}}{tag}"


def attr(el, name="val"):
    return None if el is None else el.get(q(name))


class Tbl:
    def __init__(self, xml):
        root = ET.fromstring(f'<root xmlns:w="{W}">{xml}</root>')
        t = root.find(q("tbl"))
        self.grid = [int(g.get(q("w"))) for g in t.find(q("tblGrid")).findall(q("gridCol"))]
        pr = t.find(q("tblPr"))
        tw = pr.find(q("tblW"))
        self.tblw_type = attr(tw, "type") if tw is not None else None
        self.tblw = int(attr(tw, "w")) if tw is not None else None
        lay = pr.find(q("tblLayout"))
        self.layout = attr(lay, "type") if lay is not None else None
        self.rows = []
        for tr in t.findall(q("tr")):
            trpr = tr.find(q("trPr"))
            h = rule = None
            gb = 0
            if trpr is not None:
                he = trpr.find(q("trHeight"))
                if he is not None:
                    h = int(attr(he))
                    rule = he.get(q("hRule")) or "atLeast"
                gbe = trpr.find(q("gridBefore"))
                gb = int(attr(gbe)) if gbe is not None else 0
            cells, pos = [], gb
            for tc in tr.findall(q("tc")):
                p = tc.find(q("tcPr"))
                span, vm, tcw, shd, valign, top = 1, None, None, None, None, None
                if p is not None:
                    gs = p.find(q("gridSpan"))
                    span = int(attr(gs)) if gs is not None else 1
                    v = p.find(q("vMerge"))
                    if v is not None:
                        vm = v.get(q("val")) or "continue"
                    twe = p.find(q("tcW"))
                    if twe is not None:
                        tcw = (twe.get(q("type")), int(twe.get(q("w"))))
                    s = p.find(q("shd"))
                    shd = s.get(q("fill")) if s is not None else None
                    valign = attr(p.find(q("vAlign")))
                    tb = p.find(q("tcBorders"))
                    top = ET.tostring(tb) if tb is not None else None
                para = tc.find(q("p"))
                ppr = None
                if para is not None and para.find(q("pPr")) is not None:
                    ppr = ET.tostring(para.find(q("pPr")))
                text = "".join(x.text or "" for x in tc.iter(q("t")))
                cells.append({"start": pos, "span": span, "vm": vm, "tcw": tcw, "shd": shd, "valign": valign,
                              "top": top, "ppr": ppr, "text": text})
                pos += span
            self.rows.append({"h": h, "rule": rule, "cells": cells, "gb": gb})

    def cell_at(self, r0, start):
        if not (0 <= r0 < len(self.rows)):
            return None
        for c in self.rows[r0]["cells"]:
            if c["start"] == start:
                return c
        return None

    def covering(self, r0, x):
        """Cell whose grid span covers grid column x (Word reports a spanned cell's ColumnIndex as its last column)."""
        if not (0 <= r0 < len(self.rows)):
            return None
        for c in self.rows[r0]["cells"]:
            if c["start"] <= x < c["start"] + c["span"]:
                return c
        return None

    def tc_total(self):
        return sum(len(r["cells"]) for r in self.rows)

    def row_sig(self, r0):
        r = self.rows[r0]
        return (r["h"], r["rule"], tuple((c["start"], c["span"], c["vm"], c["tcw"], c["shd"], c["valign"], c["top"],
                                          c["ppr"]) for c in r["cells"]))

    def cell_sig(self, c):
        return (c["tcw"], c["shd"], c["valign"], c["top"], c["ppr"])

    def continues(self):
        return sum(1 for r in self.rows for c in r["cells"] if c["vm"] == "continue")


def load():
    rows = []
    with open(JSONL, encoding="utf-8") as f:
        for line in f:
            rows.append(json.loads(line))
    before = {r["input"]: Tbl(r["tbl"][0]) for r in rows if r["kind"] == "before"}
    cases = [r for r in rows if r["kind"] == "case"]
    return before, cases


def cid(c):
    return f"{c['input']}.{c['pos']}.{c['cmd']}" + (".t" if c["track"] else "")


def rows_without_one(seq, idx):
    return seq[:idx] + seq[idx + 1:]


def rules():
    R = []

    def rule(rid, desc, cmds, fn, track=0, inputs=None, when=None):
        R.append((rid, desc, cmds, track, fn, inputs, when))

    ROWINS = ("ins_above", "ins_below")
    COLINS = ("ins_left", "ins_right")

    def g_of(c, b):
        """Caret's first grid column (0-based) and its span in the before table."""
        cell = b.covering(c["row"] - 1, c["col"] - 1)
        return cell["start"], cell["span"]

    # ---- row insert ----
    def rowins_idx(c):
        return c["row"] - 1 if c["cmd"] == "ins_above" else c["row"]

    rule("S1", "ins_above: rows +1, the new row sits at the caret row (index r-1)", ("ins_above",),
         lambda b, a, c: len(a.rows) == len(b.rows) + 1
         and [a.row_sig(i) for i in range(len(a.rows)) if i != rowins_idx(c)] == [b.row_sig(i) for i in range(len(b.rows))])
    rule("S2", "ins_below: rows +1, the new row sits after the caret row (index r)", ("ins_below",),
         lambda b, a, c: len(a.rows) == len(b.rows) + 1
         and [a.row_sig(i) for i in range(len(a.rows)) if i != rowins_idx(c)] == [b.row_sig(i) for i in range(len(b.rows))])
    rule("S10", "row insert: new row cells copy the caret row (tcW, shd, vAlign, top border, pPr)", ROWINS,
         lambda b, a, c: [b.cell_sig(x) for x in b.rows[c["row"] - 1]["cells"]] ==
         [a.cell_sig(x) for x in a.rows[rowins_idx(c)]["cells"]])
    rule("S11", "row insert: new row trHeight and hRule = caret row's", ROWINS,
         lambda b, a, c: (a.rows[rowins_idx(c)]["h"], a.rows[rowins_idx(c)]["rule"])
         == (b.rows[c["row"] - 1]["h"], b.rows[c["row"] - 1]["rule"]))

    # ---- column insert ----
    def colins_g(c, b):
        start, span = g_of(c, b)
        return start if c["cmd"] == "ins_left" else start + span

    def grid_inserted(c, b, a):
        g = colins_g(c, b)
        return len(a.grid) == len(b.grid) + 1 and a.grid[:g] == b.grid[:g] and a.grid[g + 1:] == b.grid[g:]

    rule("S3", "ins_left: tblGrid +1, the new column sits at the caret's first grid column", ("ins_left",),
         lambda b, a, c: grid_inserted(c, b, a))
    rule("S4", "ins_right: tblGrid +1, the new column sits after the caret cell's last grid column", ("ins_right",),
         lambda b, a, c: grid_inserted(c, b, a))

    def new_col_width(b, a, c):
        g = colins_g(c, b)
        ref = b.grid[g] if g < len(b.grid) else b.grid[g - 1]
        return a.grid[g] == ref

    rule("S5", "column insert: new gridCol = width of the column that moved right (at the table end: last column)",
         COLINS, new_col_width)
    rule("S6", "column insert, tblW dxa: tblW grows by the new column width", COLINS,
         lambda b, a, c: a.tblw_type == "dxa" and a.tblw == b.tblw + a.grid[colins_g(c, b)],
         when=lambda b, c: b.tblw_type == "dxa")
    rule("S7", "column insert, tblW pct: tblW scales by (new grid sum / old grid sum)", COLINS,
         lambda b, a, c: a.tblw_type == "pct" and abs(a.tblw - b.tblw * sum(a.grid) / sum(b.grid)) <= 1,
         when=lambda b, c: b.tblw_type == "pct")
    rule("S7b", "column insert, tblW auto: tblW becomes dxa equal to the grid sum", COLINS,
         lambda b, a, c: a.tblw_type == "dxa" and a.tblw == sum(a.grid),
         when=lambda b, c: b.tblw_type == "auto")

    def new_cells(b, a, c):
        """(new cell, cell that moved right) per row where the column insert made a new cell."""
        g = colins_g(c, b)
        out = []
        for i in range(len(a.rows)):
            if crossing_spans(b, g) and any(s < g < s + k for ri, s, k in crossing_spans(b, g) if ri == i):
                continue  # the row's span grew instead (M1)
            out.append((a.cell_at(i, g), b.cell_at(i, g)))
        return out

    def new_cell_no_props(b, a, c):
        cells = new_cells(b, a, c)
        return all(x is not None and x["shd"] is None and x["valign"] is None and x["top"] is None for x, _ in cells)

    def new_cell_ppr(b, a, c):
        cells = new_cells(b, a, c)
        return all(x is None or m is None or x["ppr"] == m["ppr"] for x, m in cells)

    rule("S8", "column insert: new cell shading = the moved-right cell's shading", COLINS,
         lambda b, a, c: all(x["shd"] == m["shd"] for x, m in new_cells(b, a, c) if x is not None and m is not None))
    rule("S8b", "column insert: new cell top border = the moved-right cell's top border", COLINS,
         lambda b, a, c: all(x["top"] == m["top"] for x, m in new_cells(b, a, c) if x is not None and m is not None))
    rule("S8c", "column insert: new cell vAlign is not copied (absent)", COLINS,
         lambda b, a, c: all(x["valign"] is None for x, m in new_cells(b, a, c) if x is not None))
    rule("S9", "column insert: new cells' pPr = the cell that moved right (before cell at the insert grid column)",
         COLINS, new_cell_ppr)

    # ---- row / column delete ----
    rule("S12", "row delete: the caret row is removed (rows -1, keys equal after removing index r-1)", ("del_row",),
         lambda b, a, c: len(a.rows) == len(b.rows) - 1 and [a.row_sig(i) for i in range(len(a.rows))]
         == [b.row_sig(i) for i in range(len(b.rows)) if i != c["row"] - 1])
    rule("S13", "row delete: tc count -= number of cells in the caret row", ("del_row",),
         lambda b, a, c: a.tc_total() == b.tc_total() - len(b.rows[c["row"] - 1]["cells"]))

    def col_del_ok(b, a, c):
        g, _ = g_of(c, b)
        return len(a.grid) == len(b.grid) - 1 and a.grid == b.grid[:g] + b.grid[g + 1:]

    rule("S14", "column delete: tblGrid -1, the caret's first grid column is removed", ("del_col",), col_del_ok)
    rule("S15", "column delete, tblW dxa: tblW shrinks by the removed column width", ("del_col",),
         lambda b, a, c: a.tblw is not None and a.tblw == b.tblw - b.grid[g_of(c, b)[0]],
         when=lambda b, c: b.tblw_type == "dxa")

    # ---- cell delete ----
    rule("S16", "cell delete shift left: caret row loses 1 tc, other rows and tblGrid unchanged", ("cell_del_left",),
         lambda b, a, c: a.tc_total() == b.tc_total() - 1 and a.grid == b.grid
         and [len(r["cells"]) for r in a.rows] == [len(r["cells"]) - (1 if i == c["row"] - 1 else 0)
                                                    for i, r in enumerate(b.rows)])
    rule("S17", "cell delete shift up: tc count and tblGrid unchanged; the cell below moves up in the caret column",
         ("cell_del_up",),
         lambda b, a, c: a.tc_total() == b.tc_total() and a.grid == b.grid
         and a.cell_at(c["row"] - 1, g_of(c, b)[0])["text"] == b.cell_at(c["row"], g_of(c, b)[0])["text"],
         when=lambda b, c: c["row"] < len(b.rows))

    # ---- tab ----
    rule("S18", "Tab (MoveRight wdCell) from the last cell: one row appended; its cells copy tcW, shd, vAlign, top "
         "border, pPr and trHeight of the last row", ("tab_next",),
         lambda b, a, c: len(a.rows) == len(b.rows) + 1 and [a.row_sig(i) for i in range(len(b.rows) - 1)]
         == [b.row_sig(i) for i in range(len(b.rows) - 1)]
         and [(x["tcw"], x["shd"], x["valign"], x["top"]) for x in a.rows[-1]["cells"]]
         == [(x["tcw"], x["shd"], x["valign"], x["top"]) for x in b.rows[-1]["cells"]]
         and (a.rows[-1]["h"], a.rows[-1]["rule"]) == (b.rows[-1]["h"], b.rows[-1]["rule"])
         and [x["ppr"] for x in a.rows[-1]["cells"]] == [x["ppr"] for x in b.rows[-1]["cells"]])

    # ---- merges crossed by an insert or delete ----
    def crossing_spans(b, g):
        out = []
        for i, row in enumerate(b.rows):
            for cell in row["cells"]:
                if cell["start"] < g < cell["start"] + cell["span"]:
                    out.append((i, cell["start"], cell["span"]))
        return out

    def m1(b, a, c):
        g = colins_g(c, b)
        cr = crossing_spans(b, g)
        return all(a.cell_at(i, s) is not None and a.cell_at(i, s)["span"] == k for i, s, k in cr) and \
            all(len(a.rows[i]["cells"]) == len(b.rows[i]["cells"]) + 1 for i, _, _ in cr)

    def m1_when(b, c):
        return len(crossing_spans(b, colins_g(c, b))) > 0

    rule("M1", "column insert strictly inside another row's gridSpan: span kept, one new cell in that row", COLINS,
         m1, when=m1_when)

    def boundary_idx(c):
        return rowins_idx(c)

    def m2_cols(b, c):
        bi = boundary_idx(c)
        if bi >= len(b.rows):
            return []
        return [cell["start"] for cell in b.rows[bi]["cells"] if cell["vm"] == "continue"]

    rule("M2", "row insert across a vMerge (merge spans the boundary): new cell in that column is vMerge continue",
         ROWINS, lambda b, a, c: all(a.cell_at(boundary_idx(c), s)["vm"] == "continue" for s in m2_cols(b, c)),
         when=lambda b, c: len(m2_cols(b, c)) > 0)

    def m3_cols(b, c):
        return [cell["start"] for cell in b.rows[c["row"] - 1]["cells"] if cell["vm"] == "restart"]

    rule("M3", "row delete of a row holding a vMerge restart: the row below's cell is a plain cell (no promotion), empty",
         ("del_row",),
         lambda b, a, c: all((a.cell_at(c["row"] - 1, s) or {"vm": "x", "text": "x"})["vm"] is None
                             and a.cell_at(c["row"] - 1, s)["text"] == "" for s in m3_cols(b, c)),
         when=lambda b, c: len(m3_cols(b, c)) > 0)
    rule("M4", "row delete of a row holding vMerge continue cells: continue count drops by that many",
         ("del_row",),
         lambda b, a, c: a.continues() == b.continues() - sum(1 for x in b.rows[c["row"] - 1]["cells"] if x["vm"] == "continue"),
         when=lambda b, c: any(x["vm"] == "continue" for x in b.rows[c["row"] - 1]["cells"]))
    rule("M5", "column delete strictly inside another row's gridSpan: that span shrinks by 1", ("del_col",),
         lambda b, a, c: all(a.cell_at(i, s) is not None and a.cell_at(i, s)["span"] == k - 1
                             for i, s, k in crossing_spans(b, g_of(c, b)[0])),
         when=lambda b, c: len(crossing_spans(b, g_of(c, b)[0])) > 0)

    # ---- tracked ----
    rule("T1", "TrackRevisions on: the command leaves a revision mark (w:ins, w:del, cellIns, cellDel, *PrChange)",
         ("ins_above", "ins_below", "ins_left", "ins_right", "del_row", "del_col", "cell_del_left", "cell_del_up"),
         None, track=1)
    return R


MARK_RE = re.compile(r"<(?:\w+:)?(ins|del|cellIns|cellDel|tblPrChange|trPrChange|tcPrChange)[ />]")


def main():
    verbose = "--verbose" in sys.argv
    before, cases = load()
    rules_list = rules()
    res = {r[0]: {"desc": r[1], "n": 0, "ok": 0, "bad": []} for r in rules_list}
    refused = {}
    marks = {}
    no_caret = 0
    for c in cases:
        if c["status"] != "ok":
            refused.setdefault(c["cmd"], []).append((c["input"], c["error"]))
            continue
        b = before[c["input"]]
        if c["track"]:
            marks.setdefault(c["cmd"], set()).update(MARK_RE.findall(json.dumps(c["after"])))
        if b.covering(c["row"] - 1, c["col"] - 1) is None:
            no_caret += 1
            continue
        a = Tbl(c["after"][0]) if len(c["after"]) == 1 else None
        for rid, desc, cmds, track, fn, inputs, when in rules_list:
            if c["cmd"] not in (cmds or ()) or c["track"] != track:
                continue
            if inputs and c["input"] not in inputs:
                continue
            if when and not when(b, c):
                continue
            r = res[rid]
            r["n"] += 1
            if rid == "T1":
                ok = bool(c["after"]) and any(MARK_RE.search(x) for x in c["after"])
            else:
                try:
                    ok = a is not None and bool(fn(b, a, c))
                except (IndexError, TypeError, KeyError, AttributeError):
                    ok = False
            if ok:
                r["ok"] += 1
            else:
                r["bad"].append(cid(c))
    n_ok = sum(1 for c in cases if c["status"] == "ok")
    print(f"cases: {len(cases)} ok: {n_ok} refused: {len(cases) - n_ok} caret-not-found: {no_caret}")
    for rid, desc, *_ in rules_list:
        r = res[rid]
        print(f"{rid}: n={r['n']} pass={r['ok']} exc={len(r['bad'])} | {desc}")
        if r["bad"] and (verbose or len(r["bad"]) <= 12):
            print("    exc:", " ".join(r["bad"]))
    print("refusals by command:")
    for cmd, items in refused.items():
        kinds = sorted({e for _, e in items if e})
        print(f"  {cmd}: {len(items)} | " + " / ".join(k[:90] for k in kinds[:2]))
    print("tracked mark kinds by command:")
    for cmd, kinds in marks.items():
        print(f"  {cmd}: {sorted(kinds)}")


if __name__ == "__main__":
    main()
