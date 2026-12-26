"""The cases of Word 16's table row, column and split commands that table_edit_cases.py "sel" left open
(docs/office/word-table-edit-model.md section 8): borders on all four sides of a cell, several paragraphs in a cell, a
paragraph mark whose rPr is not the run's, a merge of three rows, rows with gridBefore / gridAfter, several rows or columns
in one command, tcW in pct and auto, a table style with banding (cnfStyle), a nested table, tracked commands on merged
tables, and cell splits.

The commands are the Selection calls the ribbon makes. Output: docs/office/word-table-edit-fill.jsonl, one line per input
({"kind": "before", "input", "tbl"}) and one per case ({"kind": "case", "input", "sel", "cmd", "track", "status", "error",
"after"}). `sel` is the caret cell [row, first grid column] or the two corner cells of the selection, 0-based, found by its
place in the source XML.

Usage: python -I table_edit_fill_cases.py WORK_FOLDER [input ...]
"""
import json
import os
import subprocess
import sys

import pythoncom
import win32com.client

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import table_edit_cases as base  # noqa: E402

OUT = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "docs", "office", "word-table-edit-fill.jsonl"))
W = base.W
STYLES = (
    base.HEAD + f'<w:styles xmlns:w="{W}"><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults>'
    '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
    '<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/>'
    '<w:pPr><w:keepNext/><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:sz w:val="32"/></w:rPr></w:style>'
    '<w:style w:type="character" w:styleId="Strong"><w:name w:val="Strong"/><w:rPr><w:b/></w:rPr></w:style>'
    '<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:uiPriority w:val="99"/><w:semiHidden/>'
    '<w:unhideWhenUsed/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/>'
    '<w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>'
    '<w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/><w:tblPr>' + base.BORDERS + '</w:tblPr></w:style>'
    '<w:style w:type="table" w:styleId="BandedTest"><w:name w:val="BandedTest"/><w:basedOn w:val="TableNormal"/><w:tblPr><w:tblStyleRowBandSize w:val="1"/>'
    '<w:tblStyleColBandSize w:val="1"/>' + base.BORDERS + '</w:tblPr>'
    '<w:tblStylePr w:type="firstRow"><w:rPr><w:b/></w:rPr><w:tcPr><w:shd w:val="clear" w:color="auto" w:fill="D9E2F3"/></w:tcPr></w:tblStylePr>'
    '<w:tblStylePr w:type="firstCol"><w:rPr><w:b/></w:rPr></w:tblStylePr>'
    '<w:tblStylePr w:type="band1Horz"><w:tcPr><w:shd w:val="clear" w:color="auto" w:fill="F2F2F2"/></w:tcPr></w:tblStylePr>'
    '</w:style></w:styles>'
)
GRID_PR = f'<w:tblStyle w:val="TableGrid"/><w:tblW w:w="{{w}}" w:type="dxa"/>{base.LOOK}'


def tc(pr, content, w, wtype="dxa", span=1, vm=None):
    head = f'<w:tcW w:w="{w}" w:type="{wtype}"/>'
    if span > 1:
        head += f'<w:gridSpan w:val="{span}"/>'
    if vm:
        head += '<w:vMerge w:val="restart"/>' if vm == "restart" else "<w:vMerge/>"
    return f"<w:tc><w:tcPr>{head}{pr}</w:tcPr>{content}</w:tc>"


def p(text, ppr="", mark="", rpr=""):
    mark = f"<w:rPr>{mark}</w:rPr>" if mark else ""
    pr = f"<w:pPr>{ppr}{mark}</w:pPr>" if ppr or mark else ""
    rpr = f"<w:rPr>{rpr}</w:rPr>" if rpr else ""
    run = f'<w:r>{rpr}<w:t xml:space="preserve">{text}</w:t></w:r>' if text else ""
    return f"<w:p>{pr}{run}</w:p>"


def rows_xml(rows):
    return [f"<w:tr>{('<w:trPr>' + pr + '</w:trPr>') if pr else ''}{''.join(cells)}</w:tr>" for pr, cells in rows]


def edges(idx, sides=("top", "left", "bottom", "right")):
    every = ("top", "left", "bottom", "right")
    lines = "".join(f'<w:{s} w:val="single" w:sz="{4 + 2 * ((idx + every.index(s)) % 5)}" w:space="0" w:color="{idx + 1:02X}{every.index(s) + 1:02X}40"/>' for s in every if s in sides)
    return f"<w:tcBorders>{lines}</w:tcBorders>"


EXTRA = ['<w:noWrap/>', '<w:tcMar><w:top w:w="40" w:type="dxa"/><w:left w:w="60" w:type="dxa"/></w:tcMar>', '<w:textDirection w:val="btLr"/>', '<w:tcFitText/>', '<w:hideMark/>']


def edges3(widths=(1501, 2500, 3501), trpr=None):
    rows, idx = [], 0
    for r in range(3):
        cells = []
        for c in range(3):
            pr = edges(idx) + EXTRA[idx % 5] + ('<w:vAlign w:val="center"/>' if EXTRA[idx % 5] != '<w:hideMark/>' else "")
            cells.append(tc(pr, p(f"r{r + 1}c{c + 1}", '<w:jc w:val="center"/>' if idx % 2 else ""), widths[c]))
            idx += 1
        rows.append((trpr[r] if trpr else "", cells))
    return base.table(rows_xml(rows), widths, GRID_PR.format(w=sum(widths)))


def paras2():
    red, blue, green = ('<w:color w:val="%s"/>' % c for c in ("FF0000", "0000FF", "00B050"))
    a = p("a one", '<w:pStyle w:val="Heading1"/><w:jc w:val="center"/>', red, blue) + p("a two", '<w:jc w:val="right"/>', green, blue)
    b = p("b one", '<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr><w:spacing w:before="120" w:after="60"/><w:ind w:left="720"/>', "<w:i/>" + red, '<w:rStyle w:val="Strong"/>' + blue)
    c = p("", '<w:keepNext/><w:jc w:val="right"/>', "<w:b/>")
    d = p("d one", "", "", "<w:b/>") + p("d two", '<w:jc w:val="center"/>') + p("d three")
    return base.table(rows_xml([("", [tc("", a, 3000), tc("", b, 4000)]), ("", [tc("", c, 3000), tc("", d, 4000)])]), (3000, 4000), GRID_PR.format(w=7000))


def vm3():
    vm = [None, "restart", "continue", "continue", None]
    rows = []
    for r in range(5):
        cells = [tc("", p(f"r{r + 1}c{c + 1}" if not (c == 1 and vm[r] == "continue") else ""), (1500, 2500, 3500)[c], vm=vm[r] if c == 1 else None) for c in range(3)]
        rows.append(("", cells))
    return base.table(rows_xml(rows), (1500, 2500, 3500), GRID_PR.format(w=7500))


def skip():
    w = (1500, 2500, 3500)
    full = lambda r: ("", [tc(edges(3 * r + c, ("top",)), p(f"r{r + 1}c{c + 1}"), w[c]) for c in range(3)])
    rows = [full(0), ('<w:gridBefore w:val="1"/><w:wBefore w:w="1500" w:type="dxa"/>', [tc("", p("r2c2"), 2500), tc("", p("r2c3"), 3500)]),
            ('<w:gridAfter w:val="1"/><w:wAfter w:w="3500" w:type="dxa"/>', [tc("", p("r3c1"), 1500), tc("", p("r3c2"), 2500)]), full(3)]
    return base.table(rows_xml(rows), w, GRID_PR.format(w=7500))


def widths_as(tblw, kind, values):
    grid = (1500, 2500, 3500)
    rows = [("", [tc("", p(f"r{r + 1}c{c + 1}"), values[c], kind) for c in range(3)]) for r in range(3)]
    return base.table(rows_xml(rows), grid, f'<w:tblStyle w:val="TableGrid"/>{tblw}{base.LOOK}')


def banded():
    rows = [("", [tc("", p(f"r{r + 1}c{c + 1}"), (1500, 2500, 3500)[c]) for c in range(3)]) for r in range(4)]
    return base.table(rows_xml(rows), (1500, 2500, 3500), f'<w:tblStyle w:val="BandedTest"/><w:tblW w:w="7500" w:type="dxa"/>{base.LOOK}')


def nested():
    inner = base.table(rows_xml([("", [tc("", p(f"n{r + 1}{c + 1}"), (900, 1300)[c]) for c in range(2)]) for r in range(2)]), (900, 1300), GRID_PR.format(w=2200))
    rows = [("", [tc("", inner + p("after"), 3000), tc("", p("r1c2"), 4000)]), ("", [tc("", p("r2c1"), 3000), tc("", p("r2c2"), 4000)])]
    return base.table(rows_xml(rows), (3000, 4000), GRID_PR.format(w=7000))


def split_paras():
    many = lambda tag, n: "".join(p(f"{tag}{k + 1}", f'<w:ind w:left="{100 * (k + 1)}"/>') for k in range(n))
    exact = '<w:trHeight w:val="1001" w:hRule="exact"/>'
    rows = [("", [tc("", many("a", 2), 2000), tc("", many("b", 3), 2500), tc("", many("c", 5), 3000)]),
            (exact, [tc("", p("d"), 2000), tc("", p("e"), 2500), tc("", p("f"), 3000)]),
            ('<w:trHeight w:val="1003"/>', [tc("", p("g"), 2000), tc("", p("h"), 2500), tc("", p("i"), 3000)])]
    return base.table(rows_xml(rows), (2000, 2500, 3000), GRID_PR.format(w=7500))


def split_many():
    many = lambda n: "".join(p(f"{n}.{k + 1}") for k in range(n))
    return base.table(rows_xml([("", [tc("", many(n), 2500) for n in (4, 6, 7)])]), (2500, 2500, 2500), GRID_PR.format(w=7500))


INPUTS = {
    "split_many": split_many, "split_props": edges3, "split_marks": paras2,
    "split_pct": lambda: widths_as('<w:tblW w:w="5000" w:type="pct"/>', "pct", (1000, 1667, 2333)),
    "split_auto": lambda: widths_as('<w:tblW w:w="0" w:type="auto"/>', "auto", (0, 0, 0)),
    "edges3": edges3, "paras2": paras2, "vm3": vm3, "skip": skip, "banded": banded, "nested": nested, "split_paras": split_paras,
    "cells_pct": lambda: widths_as('<w:tblW w:w="5000" w:type="pct"/>', "pct", (1000, 1667, 2333)),
    "cells_auto": lambda: widths_as('<w:tblW w:w="0" w:type="auto"/>', "auto", (0, 0, 0)),
    "plain3": base.SEL_INPUTS["plain3"], "gs_mid": base.SEL_INPUTS["gs_mid"], "vm_mid": base.SEL_INPUTS["vm_mid"], "m2x2": base.SEL_INPUTS["m2x2"],
}
COMMANDS = {
    "ins_above": lambda s: s.InsertRowsAbove(1), "ins_below": lambda s: s.InsertRowsBelow(1), "ins_left": lambda s: s.InsertColumns(),
    "ins_right": lambda s: s.InsertColumnsRight(), "del_row": lambda s: s.Rows.Delete(), "del_col": lambda s: s.Columns.Delete(),
    "ins_above_2": lambda s: s.InsertRowsAbove(2), "ins_below_2": lambda s: s.InsertRowsBelow(2),
    "ins_above_sel": lambda s: s.InsertRowsAbove(), "ins_below_sel": lambda s: s.InsertRowsBelow(),
}
for _r in (1, 2, 3):
    for _c in (1, 2, 3, 4, 5):
        COMMANDS[f"split_{_r}x{_c}"] = lambda s, r=_r, c=_c: s.Cells.Split(r, c, False)
SIX = ["ins_above", "ins_below", "ins_left", "ins_right", "del_row", "del_col"]
ROWS = ["ins_above", "ins_below", "del_row"]


def cases():
    """(input, selection, command, track). A selection is (row, column) or (row, column, row, column), 0-based Word cell indices."""
    out = []
    grid = lambda n, m: [(r, c) for r in range(n) for c in range(m)]
    out += [("edges3", s, c, 0) for s in grid(3, 3) for c in SIX]
    out += [("edges3", s, c, 1) for s in ((1, 1), (2, 2)) for c in SIX]
    out += [("edges3", s, c, 0) for s in ((0, 0), (1, 1), (2, 2)) for c in ("split_1x3", "split_3x1", "split_2x2")]
    out += [("paras2", s, c, 0) for s in grid(2, 2) for c in SIX]
    out += [("paras2", (1, 1), c, 1) for c in SIX]
    out += [("vm3", (r, 0), c, t) for r in range(5) for c in ROWS for t in (0, 1)]
    out += [("vm3", (1, 1), c, t) for c in SIX for t in (0, 1)]
    out += [("skip", s, c, 0) for s in ((0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (2, 0), (2, 1), (3, 0), (3, 2)) for c in SIX]
    out += [("banded", s, c, 0) for s in ((0, 0), (1, 1), (3, 2)) for c in SIX + ["split_2x1"]]
    out += [("nested", s, c, 0) for s in grid(2, 2) for c in SIX]
    out += [("cells_pct", (1, c), k, 0) for c in range(3) for k in SIX]
    out += [("cells_auto", (1, c), k, 0) for c in range(3) for k in SIX]
    out += [("plain3", s, c, 0) for s in ((0, 0), (1, 1), (2, 2)) for c in ("ins_above_2", "ins_below_2")]
    out += [("plain3", s, c, 0) for s in ((0, 0, 1, 0), (1, 0, 2, 0)) for c in ("ins_above_sel", "ins_below_sel", "del_row")]
    out += [("plain3", s, c, 0) for s in ((0, 0, 0, 1), (0, 1, 0, 2)) for c in ("ins_left", "ins_right", "del_col")]
    out += [("gs_mid", s, c, 1) for s in ((0, 1), (0, 2), (1, 1), (1, 2)) for c in SIX]
    out += [("vm_mid", s, c, 1) for s in ((1, 1), (2, 0), (3, 1)) for c in SIX]
    out += [("m2x2", s, c, 1) for s in ((0, 1), (1, 1), (2, 0)) for c in SIX]
    out += [("split_paras", s, c, 0) for s in ((0, 0), (0, 1), (0, 2)) for c in ("split_1x2", "split_1x3", "split_2x1", "split_2x2", "split_3x1")]
    out += [("split_paras", s, c, 0) for s in ((1, 0), (2, 1)) for c in ("split_2x1", "split_3x1", "split_2x2")]
    out += [("gs_mid", s, c, 0) for s in ((0, 1), (0, 2), (2, 0)) for c in ("split_1x2", "split_1x3", "split_2x1")]
    out += [("vm_mid", (2, 0), c, 0) for c in ("split_1x2", "split_2x1")] + [("vm_mid", (0, 1), c, 0) for c in ("split_1x2", "split_2x1")]
    out += [("split_many", (0, n), c, 0) for n in range(3) for c in ("split_1x3", "split_1x4", "split_1x5")]
    out += [(name, (1, 1), c, 0) for name in ("split_pct", "split_auto") for c in ("split_1x3", "split_2x1")]
    out += [("split_props", s, c, 0) for s in ((0, 1), (0, 2)) for c in ("split_1x2", "split_2x2")]
    out += [("split_marks", s, c, 0) for s in ((0, 0), (0, 1), (1, 0)) for c in ("split_1x3", "split_2x2")]
    return out


def select(word, table, sel):
    cell = lambda r, c: table.Cell(r + 1, c + 1)
    if len(sel) == 2:
        cell(*sel).Select()
        word.Selection.Collapse(1)
        return
    first, last = cell(sel[0], sel[1]), cell(sel[2], sel[3])
    first.Select()
    word.Selection.SetRange(first.Range.Start, last.Range.End)


def main():
    work = os.path.abspath(sys.argv[1])
    only = sys.argv[2:]
    os.makedirs(work, exist_ok=True)
    base.STYLES = STYLES
    pythoncom.CoInitialize()
    before = base.word_pids()
    word = win32com.client.DispatchEx("Word.Application")
    mine = base.word_pids() - before
    pid = mine.pop() if len(mine) == 1 else None
    word.Visible = False
    word.DisplayAlerts = 0
    lines, seen = [], set()
    try:
        todo = [c for c in cases() if not only or c[0] in only]
        for name, sel, cmd, track in todo:
            source = os.path.join(work, f"fill_{name}.docx")
            if name not in seen:
                seen.add(name)
                base.synthetic(source, name, INPUTS[name]())
                doc = base.retry(word.Documents.Open, source, False, False, False)
                saved = os.path.join(work, f"fill_before_{name}.docx")
                base.retry(doc.SaveAs2, saved, 16)
                doc.Close(0)
                lines.append({"kind": "before", "input": name, "tbl": base.top_tables(saved)})
            doc = base.retry(word.Documents.Open, source, False, False, False)
            status, error = "ok", None
            try:
                doc.TrackRevisions = bool(track)
                table = doc.Tables(1)
                select(word, table.Tables(1) if name == "nested" else table, sel)
                COMMANDS[cmd](word.Selection)
            except Exception as exc:  # noqa: BLE001 - refusals are data
                status = "error"
                info = getattr(exc, "excepinfo", None)
                error = (info[2] if info and len(info) > 2 and info[2] else str(exc)).strip()
            target = os.path.join(work, f"fill_after_{name}_{'_'.join(map(str, sel))}_{cmd}_{track}.docx")
            base.retry(doc.SaveAs2, target, 16)
            doc.Close(0)
            lines.append({"kind": "case", "input": name, "sel": list(sel), "cmd": cmd, "track": track, "status": status, "error": error, "after": base.top_tables(target)})
    finally:
        try:
            word.Quit(0)
        except Exception:  # noqa: BLE001
            pass
        pythoncom.CoUninitialize()
        if pid and pid in base.word_pids():
            subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
        out = OUT if not only else os.path.join(work, "fill_" + "_".join(only) + ".jsonl")
        with open(out, "w", encoding="utf-8", newline="\n") as f:
            for line in lines:
                f.write(json.dumps(line, ensure_ascii=False) + "\n")
        bad = [f"{x['input']}{x['sel']}{x['cmd']}: {x['error']}" for x in lines if x.get("status") == "error"]
        print(len(lines), "lines to", out, "refused", len(bad), *bad[:20], sep="\n")


if __name__ == "__main__":
    main()
