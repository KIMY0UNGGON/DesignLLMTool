# -*- coding: utf-8 -*-
"""Measure Excel's printing (PDF) and chart answers over crossed conditions (docs/office/excel-print-axes.md).

    python -I tests/excel-oracle/excel_print.py docs/office/excel-print.jsonl [case-id prefix]

Families (every expected value in the output is what this Excel saved or printed; the Rust replay holds none):
- print: page setup (paper x orientation x zoom or fit-to-pages), one or several print areas, manual breaks, print titles,
  gridlines and headings, hidden rows and columns, number formats that hide or replace text, objects (chart, text box,
  picture, shape) printed, not printed or hidden, and long text that overflows into its neighbours. Excel exports the
  workbook as PDF; per page the cell markers, the probe strings and the image placements are recorded.
- chart: chart type x series count x axis options (manual scale, number format, axis titles) x secondary axis, then an edit
  (unrelated cell, change of the data range, title, type, an added series, deleting the source sheet) or a chart inserted
  from a range. The chart XML Excel saved after the edit is recorded as facts, and its PDF as in the print family.

Cells carry markers `R001C01` (row, column) generated from `grid`, so the replay builds the same sheet without storing them.
The input of each case is checked before anything is measured: the workbook Excel saved must hold exactly the cells, formats,
alignment, page setup, print areas and titles, breaks, hidden rows and columns, object print flags and chart settings the case
specifies, otherwise the run stops (a harness check). Chart cases of one input open the same saved input file, so every edit
starts from identical bytes. The column widths and row heights Excel saved, its drawing parts and its chart parts are recorded
as the replay's input; Excel's blank styles and theme parts are recorded once in the meta line.

PDF text is read with PyMuPDF. Markers are matched in the text without whitespace and removed before probes are counted.
A probe that starts or ends with a digit, '.' or ',' is counted per whitespace-separated token and may not continue a number
(page_facts); any other probe is counted in the text without whitespace. The words Excel printed besides the markers become
extra probes, so text the product leaves out is found without naming it in advance. Each page also records its size in
points.

Excel runs in its own DispatchEx instance, invisible, and is quit in `finally`; the user's Excel is never touched.
Needs pywin32, Pillow and PyMuPDF.
"""
import base64
import datetime
import json
import os
import re
import sys
import tempfile
import zipfile
import xml.etree.ElementTree as ET

import pythoncom
import pymupdf
import win32com.client as wc
from PIL import Image

M = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
C = "http://schemas.openxmlformats.org/drawingml/2006/chart"
A = "http://schemas.openxmlformats.org/drawingml/2006/main"
XDR = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
MARKER = re.compile(r"R\d{3}C\d{2}")
MARGINS = {"left": 0.7, "right": 0.7, "top": 0.75, "bottom": 0.75, "header": 0.3, "footer": 0.3}


def q(tag, ns=M):
    return "{%s}%s" % (ns, tag)


def col_letters(n):
    out = ""
    while n:
        n, r = divmod(n - 1, 26)
        out = chr(65 + r) + out
    return out


def col_number(letters):
    n = 0
    for ch in letters:
        n = n * 26 + ord(ch) - 64
    return n


def marker(r, c):
    return f"R{r:03d}C{c:02d}"


# ---------------------------------------------------------------- case generation

def base(cid, bugs, axes, rows=90, cols=14, sheet="Main"):
    return {"id": cid, "family": "print", "bugs": bugs, "axes": axes, "order": [sheet],
            "grid": {sheet: [rows, cols]}, "sheets": {sheet: {}}, "formats": {}, "align": {},
            "widths": {sheet: {f"A:{col_letters(cols)}": 10}}, "hide_rows": {}, "hide_cols": {},
            "setup": {sheet: setup()}, "objects": {}, "probes": []}


def setup(paper=9, orientation="portrait", zoom=100, fit=None, area=None, title_rows=None, title_cols=None,
          gridlines=False, headings=False, row_breaks=(), col_breaks=()):
    return {"paper": paper, "orientation": orientation, "zoom": zoom, "fit": fit, "area": area, "title_rows": title_rows,
            "title_cols": title_cols, "gridlines": gridlines, "headings": headings, "row_breaks": list(row_breaks),
            "col_breaks": list(col_breaks)}


SCALES = {"zoom100": {"zoom": 100}, "zoom70": {"zoom": 70}, "fit1x0": {"zoom": None, "fit": [1, 0]},
          "fit1x1": {"zoom": None, "fit": [1, 1]}, "fit2x0": {"zoom": None, "fit": [2, 0]}}


def page_cases():
    cases = []
    for paper, pname in ((9, "A4"), (1, "Letter")):
        for orientation in ("portrait", "landscape"):
            for scale, opts in SCALES.items():
                c = base(f"print/page/{pname}/{orientation}/{scale}", [53], {"paper": pname, "orientation": orientation, "scale": scale})
                c["setup"]["Main"] = setup(paper=paper, orientation=orientation, **opts)
                cases.append(c)
    return cases


def area_cases():
    cases = []
    areas = {"single": "$B$3:$F$40", "two": "$A$1:$C$10,$E$20:$H$30", "two_reversed": "$E$20:$H$30,$A$1:$C$10",
             "rows_apart": "$A$1:$B$5,$A$8:$B$12", "three": "$A$1:$C$10,$E$20:$H$30,$J$50:$L$60", "whole": "$A$1:$N$90",
             "overlap": "$A$1:$C$10,$B$5:$D$20", "beyond_used": "$M$85:$P$95"}
    for name, area in areas.items():
        for scale in ("zoom100", "fit1x1"):
            c = base(f"print/area/{name}/{scale}", [60], {"area": name, "scale": scale})
            c["setup"]["Main"] = setup(area=area, **SCALES[scale])
            cases.append(c)
    c = base("print/area/two/landscape_hidden_row", [60], {"area": "two", "hidden": "row 25"})
    c["setup"]["Main"] = setup(orientation="landscape", area="$A$1:$C$10,$E$20:$H$30")
    c["hide_rows"]["Main"] = ["25:25"]
    cases.append(c)
    return cases


def break_cases():
    cases = []
    breaks = {"row31": ([31], []), "colE": ([], [5]), "both": ([31], [5]), "rows_many": ([21, 41, 61], []),
              "row_beyond": ([200], []), "row2": ([2], [])}
    for name, (rows, cols) in breaks.items():
        for scale in ("zoom100", "fit1x0"):
            c = base(f"print/breaks/{name}/{scale}", [53], {"breaks": name, "scale": scale})
            c["setup"]["Main"] = setup(row_breaks=rows, col_breaks=cols, **SCALES[scale])
            cases.append(c)
    c = base("print/breaks/row31/in_area", [53, 60], {"breaks": "row31", "area": "A1:H50"})
    c["setup"]["Main"] = setup(row_breaks=[31], area="$A$1:$H$50")
    cases.append(c)
    c = base("print/breaks/row31/two_areas", [53, 60], {"breaks": "row31", "area": "two"})
    c["setup"]["Main"] = setup(row_breaks=[31], area="$A$1:$C$40,$E$20:$H$60")
    cases.append(c)
    return cases


def title_cases():
    cases = []
    for name, rows, cols in (("rows", "$1:$2", None), ("cols", None, "$A:$A"), ("both", "$1:$2", "$A:$A")):
        for area_name, area in (("none", None), ("C10:N90", "$C$10:$N$90")):
            c = base(f"print/titles/{name}/{area_name}", [53], {"titles": name, "area": area_name})
            c["setup"]["Main"] = setup(title_rows=rows, title_cols=cols, area=area)
            cases.append(c)
    c = base("print/titles/rows/fit1x0", [53], {"titles": "rows", "scale": "fit1x0"})
    c["setup"]["Main"] = setup(title_rows="$1:$2", **SCALES["fit1x0"])
    cases.append(c)
    c = base("print/titles/rows/hidden_title_row", [53], {"titles": "rows", "hidden": "row 2"})
    c["setup"]["Main"] = setup(title_rows="$1:$2")
    c["hide_rows"]["Main"] = ["2:2"]
    cases.append(c)
    return cases


def gridline_cases():
    cases = []
    for name, grid, heads in (("gridlines", True, False), ("headings", False, True), ("both", True, True)):
        for scale in ("zoom100", "fit1x1"):
            c = base(f"print/sheet_options/{name}/{scale}", [], {"options": name, "scale": scale}, rows=40, cols=8)
            c["setup"]["Main"] = setup(gridlines=grid, headings=heads, **SCALES[scale])
            cases.append(c)
    return cases


def hidden_cases():
    cases = []
    variants = {"rows5_8": (["5:8"], []), "colC": ([], ["C:C"]), "rows40_50": (["40:50"], []),
                "rows_and_cols": (["5:8", "40:50"], ["C:C", "J:K"]), "all_rows_of_page": (["1:45"], [])}
    for name, (rows, cols) in variants.items():
        c = base(f"print/hidden/{name}", [], {"hidden": name})
        c["hide_rows"]["Main"] = rows
        c["hide_cols"]["Main"] = cols
        cases.append(c)
    c = base("print/hidden/colC/in_area", [60], {"hidden": "colC", "area": "A1:F20"})
    c["hide_cols"]["Main"] = ["C:C"]
    c["setup"]["Main"] = setup(area="$A$1:$F$20")
    cases.append(c)
    return cases


FORMAT_CELLS = [
    # (cell, value, format): raw values carry unique text so the probes find them; formats are Excel format codes.
    ("B2", "HTXA", ";;;"),
    ("B3", "HTXB", "0;0;0;"),
    ("B4", "HTXC", "0;0;0"),
    ("B5", "HTXD", '0;0;0;"RPLD"'),
    ("B6", "HTXE", '"PFXE"@'),
    ("B7", "HTXF", '0;0;0;@"SFXF"'),
    ("B8", "HTXG", "@@"),
    ("B9", "HTXH", ";;;@"),
    ("B10", 928374651, ";;;"),
    ("B11", 12345, '0;0;0;"RPLK"'),
    ("B12", 0, "0;0;;@"),
    ("B13", '="HTX"&"M"', ";;;"),
    ("B14", '="HTX"&"N"', '0;0;0;"RPLN"'),
    ("B15", '="HTX"&"O"', "0;0;0;"),
    ("B16", 4567.25, '0.0;0.0;"ZRO";"TXP"'),
    ("B17", "HTXQ", '0.0;0.0;"ZRO";"TXP"'),
    ("B18", "HTXR", '0;0;0;"RPLR"@'),
    ("B19", 31.5, '#,##0.00"UNT"'),
]


def format_cases():
    cases = []
    for name, opts in (("plain", {}), ("fit1x1_area", {"zoom": None, "fit": [1, 1], "area": "$A$1:$D$20"}),
                       ("title_row", {"title_rows": "$2:$2"})):
        rows = 20 if name != "title_row" else 70
        c = base(f"print/formats/{name}", [76], {"formats": name}, rows=rows, cols=1)
        c["grid"] = {"Main": [rows, 1]}
        c["widths"] = {"Main": {"A:A": 10, "B:B": 24}}
        c["sheets"]["Main"] = {cell: v for cell, v, _ in FORMAT_CELLS}
        c["formats"]["Main"] = {cell: f for cell, _, f in FORMAT_CELLS}
        c["setup"]["Main"] = setup(**opts)
        c["probes"] = sorted({"HTX" + ch for ch in "ABCDEFGHMNOQR"} | {"RPLD", "PFXE", "SFXF", "RPLK", "RPLN", "ZRO", "TXP",
                                                                         "RPLR", "UNT", "928374651", "12345", "4567"})
        cases.append(c)
    return cases


def object_case(cid, bugs, axes, objects, opts=None, rows=60, cols=8):
    c = base(cid, bugs, axes, rows=rows, cols=cols)
    c["objects"]["Main"] = objects
    if opts:
        c["setup"]["Main"] = setup(**opts)
    c["probes"] = sorted({o["text"] for o in objects if o.get("text")})
    return c


def obj(kind, text, at, print_=True, visible=True, size=(160, 90)):
    return {"kind": kind, "text": text, "at": at, "print": print_, "visible": visible, "size": list(size)}


def object_cases():
    cases = []
    kinds = {"chart": "CHTX", "textbox": "TBXX", "picture": None, "shape": "SHPX"}
    for kind, text in kinds.items():
        for printed in (True, False):
            tag = "ON" if printed else "OFF"
            o = obj(kind, f"{text}{tag}" if text else None, "B5", print_=printed)
            cases.append(object_case(f"print/objects/{kind}/{tag.lower()}", [77], {"kind": kind, "print": printed}, [o]))
        if kind != "picture":
            o = obj(kind, f"{text}HID", "B5", visible=False)
        else:
            o = obj(kind, None, "B5", visible=False)
        cases.append(object_case(f"print/objects/{kind}/hidden", [77], {"kind": kind, "visible": False}, [o]))
    every = [obj("chart", "CHTXON", "B3"), obj("textbox", "TBXXON", "B12"), obj("picture", None, "E3"), obj("shape", "SHPXON", "E12"),
             obj("chart", "CHTXOFF", "B22", print_=False), obj("textbox", "TBXXOFF", "B31", print_=False),
             obj("picture", None, "E22", print_=False), obj("shape", "SHPXOFF", "E31", print_=False)]
    cases.append(object_case("print/objects/mixed", [77], {"kind": "all", "print": "both"}, every))
    cases.append(object_case("print/objects/outside_area", [77, 60], {"kind": "textbox+chart", "area": "A1:F20"},
                             [obj("textbox", "TBXXON", "B40"), obj("chart", "CHTXON", "B4")], opts={"area": "$A$1:$F$20"}))
    cases.append(object_case("print/objects/across_page", [77, 53], {"kind": "textbox+chart", "at": "page boundary"},
                             [obj("textbox", "TBXXON", "B44", size=(160, 60)), obj("chart", "CHTXON", "D40", size=(200, 160))]))
    cases.append(object_case("print/objects/beyond_cells", [77], {"kind": "chart+textbox", "at": "right of the cells"},
                             [obj("chart", "CHTXON", "K3"), obj("textbox", "TBXXON", "K20")]))
    c = object_case("print/objects/only_objects", [77], {"kind": "chart+textbox", "cells": "none"},
                    [obj("chart", "CHTXON", "B3"), obj("textbox", "TBXXON", "B20")])
    c["grid"] = {}
    c["widths"] = {}
    cases.append(c)
    return cases


LONG = {"left": "LONGLEFTTEXTRUNSINTOEMPTYNEIGHBOURSXX", "blocked": "LONGBLOCKEDBYFILLEDNEIGHBOURXX",
        "right": "LONGRIGHTALIGNEDRUNSLEFTWARDSXX", "center": "LONGCENTEREDRUNSBOTHWAYSXX",
        "edge": "LONGCROSSESTHEPAGEEDGEINTONEXTXX", "wrap": "WRAPPEDTEXT FILLS SEVERAL LINES OF ONE CELL",
        "lastcol": "LONGFROMTHELASTUSEDCOLUMNXX"}


def overflow_cases():
    cases = []
    for name, opts in (("zoom100", {}), ("fit1x0", {"zoom": None, "fit": [1, 0]}), ("landscape", {"orientation": "landscape"}),
                       ("colbreak_E", {"col_breaks": [5]})):
        c = base(f"print/overflow/{name}", [53], {"scale": name}, rows=30, cols=12)
        cells = {"A3": LONG["left"], "A5": LONG["blocked"], "B5": "FILLB", "H7": LONG["right"], "D9": LONG["center"],
                 "D11": LONG["edge"], "C13": LONG["wrap"], "L15": LONG["lastcol"], "C17": 123456789012}
        # The long text cells replace their markers; the neighbours they overflow into are emptied.
        empty = ["B3", "C3", "D3", "E3", "F3", "C5", "D5", "E5", "F5", "E7", "F7", "G7", "B9", "C9", "E9", "F9", "G9", "E11", "F11",
                 "G11", "H11", "I11", "M15"]
        c["sheets"]["Main"] = cells
        c["blank"] = {"Main": empty}
        c["align"]["Main"] = {"H7": "right", "D9": "center", "C13": "wrap"}
        c["widths"]["Main"] = {"A:L": 10}
        c["setup"]["Main"] = setup(**opts)
        c["probes"] = sorted(set(LONG.values()) | {"WRAPPEDTEXT", "FILLB"})
        cases.append(c)
    return cases


# ---------------------------------------------------------------- chart cases

DATA = {"A1": "Month", "B1": "Vol", "C1": "Rate", "D1": "Extra", "E1": "Fourth"}
for _i, (_m, _b, _c, _d, _e) in enumerate(zip(["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul"],
                                              [12.7, 27.3, 41.9, 33.1, 22.6, 18.4, 36.2],
                                              [2.13, 4.71, 3.38, 1.96, 2.57, 4.04, 3.11],
                                              [8.6, 10.4, 12.2, 14.8, 9.7, 11.3, 13.9],
                                              [5.5, 7.25, 6.75, 8.5, 9.25, 4.75, 6.25]), start=2):
    DATA.update({f"A{_i}": _m, f"B{_i}": _b, f"C{_i}": _c, f"D{_i}": _d, f"E{_i}": _e})

# name -> (Excel chart type, source columns, per-series overrides [(index, type, secondary)], bugs)
CHARTS = {
    "col1": (51, "A:B", [], [64]),
    "col2": (51, "A:C", [], [64]),
    "col3": (51, "A:D", [], [64]),
    "bar2": (57, "A:C", [], [64]),
    "line2": (4, "A:C", [], [64]),
    "pie1": (5, "A:B", [], []),
    "scatter2": (-4169, "B:D", [], []),
    "combo2": (51, "A:C", [(2, 4, False)], [75]),
    "combo3": (51, "A:D", [(2, 4, False)], [75]),
    "combo2_secondary": (51, "A:C", [(2, 4, True)], [74, 75]),
    "col2_secondary": (51, "A:C", [(2, 51, True)], [74]),
}
CHART_AT = "A10:G28"
TYPE_NAMES = {51: "column_clustered", 57: "bar_clustered", 4: "line", 5: "pie", -4169: "scatter", 1: "area"}


def chart_spec(name, axes):
    xl_type, cols, overrides, bugs = CHARTS[name]
    c0, c1 = cols.split(":")
    spec = {"type": xl_type, "source": f"${c0}$1:${c1}$7", "series": overrides, "title": "CHTMAIN", "at": CHART_AT}
    if axes == "manual" and xl_type != 5:
        spec["axes"] = {"val": {"min": 0, "max": 60, "major": 15, "format": "0.0", "title": "AXVT"}, "cat": {"title": "AXCT"}}
        if any(sec for _, _, sec in overrides):
            spec["axes"]["val2"] = {"min": 0, "max": 6, "major": 1.5, "format": "0.00", "title": "AXST"}
    return spec, bugs


def shift(col, n):
    return col_letters(col_number(col) + n)


def chart_cases():
    cases, inputs = [], {}

    def add(cid, bugs, axes, input_key, spec, sheets, order, chart_sheet, op):
        inputs[input_key] = {"sheets": sheets, "order": order, "chart": spec, "chart_sheet": chart_sheet}
        cases.append({"id": cid, "family": "chart", "bugs": bugs, "axes": axes, "input": input_key, "op": op})

    for name, (xl_type, cols, overrides, _) in CHARTS.items():
        for axes in ("auto", "manual"):
            if xl_type == 5 and axes == "manual":
                continue
            spec, bugs = chart_spec(name, axes)
            key = f"same/{name}/{axes}"
            c0, c1 = cols.split(":")
            edits = [("touch", {"op": "touch", "sheet": "Data", "cell": "G1", "text": "TOUCH"}),
                     ("extend_cols", {"op": "set_data", "range": f"{c0}1:{shift(c1, 1)}7"}),
                     ("extend_rows", {"op": "set_data", "range": f"{c0}1:{c1}8"}),
                     ("shrink_rows", {"op": "set_data", "range": f"{c0}1:{c1}5"})]
            if col_number(c1) - col_number(c0) >= 2 and xl_type != 5:
                edits.append(("shrink_cols", {"op": "set_data", "range": f"{c0}1:{shift(c1, -1)}7"}))
            if axes == "manual" or xl_type == 5:
                nxt = shift(c1, 1)
                # The categories (x values) are given: the product's series always carry them, Excel's new series would not.
                x = "Data!$B$2:$B$7" if xl_type == -4169 else "Data!$A$2:$A$7"
                series = {"name": f"Data!${nxt}$1", "values": f"Data!${nxt}$2:${nxt}$7", "x": x}
                edits += [("edit_title", {"op": "edit_title", "title": "CHTEDIT"}),
                          ("change_type", {"op": "change_type", "type": 4}),
                          ("add_series", {"op": "add_series", "series": series})]
            for edit, op in edits:
                extra = [64] if edit in ("extend_cols", "extend_rows", "shrink_rows", "shrink_cols") and axes == "manual" else []
                extra += [75] if edit in ("extend_cols", "add_series") and overrides else []
                extra += [56] if axes == "manual" else []
                add(f"chart/{name}/{axes}/{edit}", sorted(set(bugs + extra)), {"chart": name, "axes": axes, "edit": edit},
                    key, spec, {"Data": dict(DATA)}, ["Data"], "Data", op)
    for name in ("col2", "line2", "combo2_secondary", "scatter2"):
        for axes in ("auto", "manual"):
            spec, bugs = chart_spec(name, axes)
            spec = dict(spec, at="A3:G21", data_sheet="Data")
            for cells in ("cells", "no_cells"):
                if cells == "no_cells" and axes == "manual":
                    continue
                report = {"A1": "RPTHEAD"} if cells == "cells" else {}
                key = f"other/{name}/{axes}/{cells}"
                cols = CHARTS[name][1].split(":")
                ops = [("touch", {"op": "touch", "sheet": "Data", "cell": "G1", "text": "TOUCH"}),
                       ("delete_source", {"op": "delete_sheet", "sheet": "Data"})]
                if cells == "cells":
                    ops.append(("set_data", {"op": "set_data", "range": f"Data!{cols[0]}1:{shift(cols[1], 1)}7"}))
                for edit, op in ops:
                    add(f"chart/other/{name}/{axes}/{cells}/{edit}", sorted(set(bugs + ([82] if edit == "delete_source" else []))),
                        {"chart": name, "axes": axes, "placement": "other sheet", "report": cells, "edit": edit},
                        key, spec, {"Data": dict(DATA), "Report": report}, ["Data", "Report"], "Report", op)
    for xl_type, cols in ((51, "A:C"), (57, "A:C"), (4, "A:C"), (5, "A:B"), (-4169, "B:D"), (1, "A:C")):
        tname = TYPE_NAMES[xl_type]
        key = "insert/base"
        c0, c1 = cols.split(":")
        add(f"chart/insert/{tname}", [], {"edit": "insert", "type": tname}, key, None, {"Data": dict(DATA)}, ["Data"], "Data",
            {"op": "insert", "range": f"{c0}1:{c1}7", "at": CHART_AT, "type": xl_type})
    return cases, inputs


# ---------------------------------------------------------------- Excel side: building

def put(ws, addr, value):
    cell = ws.Range(addr)
    if isinstance(value, str) and value.startswith("="):
        cell.Formula = value
    elif isinstance(value, str):
        cell.Value = value
        if cell.Value != value:
            raise ValueError(f"Excel did not keep {addr}={value!r} as text")
    else:
        cell.Value = value


def grid_cells(case, sheet):
    rows, cols = case.get("grid", {}).get(sheet, [0, 0])
    blank = set(case.get("blank", {}).get(sheet, []))
    out = {}
    for r in range(1, rows + 1):
        for c in range(1, cols + 1):
            a = f"{col_letters(c)}{r}"
            if a not in blank:
                out[a] = marker(r, c)
    out.update(case["sheets"].get(sheet, {}))
    return out


def new_book(xl, order):
    wb = xl.Workbooks.Add()
    while wb.Worksheets.Count < len(order):
        wb.Worksheets.Add(pythoncom.Empty, wb.Worksheets(wb.Worksheets.Count))
    for i, name in enumerate(order, start=1):
        wb.Worksheets(i).Name = name
    return wb


ALIGN = {"right": -4152, "center": -4108}


def build_print(xl, case, picture):
    wb = new_book(xl, case["order"])
    for name in case["order"]:
        ws = wb.Worksheets(name)
        rows, cols = case.get("grid", {}).get(name, [0, 0])
        if rows and cols:
            # One block write for the markers, then the case's own cells and blanks.
            block = [[marker(r, c) for c in range(1, cols + 1)] for r in range(1, rows + 1)]
            ws.Range(ws.Cells(1, 1), ws.Cells(rows, cols)).Value = block
            for a in case.get("blank", {}).get(name, []):
                ws.Range(a).ClearContents()
        for addr, value in case["sheets"].get(name, {}).items():
            put(ws, addr, value)
        for spec, width in case["widths"].get(name, {}).items():
            ws.Columns(spec).ColumnWidth = width
        for addr, fmt in case["formats"].get(name, {}).items():
            ws.Range(addr).NumberFormat = fmt
            if ws.Range(addr).NumberFormat != fmt:
                raise AssertionError(f"{case['id']}: Excel changed the format of {addr} to {ws.Range(addr).NumberFormat!r}")
        for addr, how in case["align"].get(name, {}).items():
            if how == "wrap":
                ws.Range(addr).WrapText = True
            else:
                ws.Range(addr).HorizontalAlignment = ALIGN[how]
        for spec in case["hide_rows"].get(name, []):
            ws.Rows(spec).Hidden = True
        for spec in case["hide_cols"].get(name, []):
            ws.Columns(spec).Hidden = True
        for o in case["objects"].get(name, []):
            add_object(ws, o, picture)
        apply_setup(xl, ws, case["setup"][name])
    return wb


def add_object(ws, o, picture):
    at = ws.Range(o["at"])
    left, top = at.Left, at.Top
    w, h = o["size"]
    if o["kind"] == "chart":
        co = ws.ChartObjects().Add(left, top, w, h)
        co.Chart.SetSourceData(ws.Range("A1:B3"))
        co.Chart.ChartType = 51
        co.Chart.HasTitle = True
        co.Chart.ChartTitle.Text = o["text"]
        shape = ws.Shapes(co.Name)
    elif o["kind"] == "textbox":
        shape = ws.Shapes.AddTextbox(1, left, top, w, h)
        shape.TextFrame2.TextRange.Text = o["text"]
    elif o["kind"] == "shape":
        shape = ws.Shapes.AddShape(1, left, top, w, h)
        shape.TextFrame2.TextRange.Text = o["text"]
    elif o["kind"] == "picture":
        shape = ws.Shapes.AddPicture(picture, False, True, left, top, w, h)
    else:
        raise ValueError(o["kind"])
    if not o["print"]:
        shape.DrawingObject.PrintObject = False
    if not o["visible"]:
        shape.Visible = 0


def apply_setup(xl, ws, s):
    for r in s["row_breaks"]:
        ws.HPageBreaks.Add(ws.Range(f"A{r}"))
    for c in s["col_breaks"]:
        ws.VPageBreaks.Add(ws.Range(f"{col_letters(c)}1"))
    xl.PrintCommunication = False
    try:
        pg = ws.PageSetup
        pg.PaperSize = s["paper"]
        pg.Orientation = 1 if s["orientation"] == "portrait" else 2
        for side, inches in MARGINS.items():
            setattr(pg, side.capitalize() + "Margin", xl.InchesToPoints(inches))
        if s["fit"]:
            pg.Zoom = False
            pg.FitToPagesWide = s["fit"][0] if s["fit"][0] else False
            pg.FitToPagesTall = s["fit"][1] if s["fit"][1] else False
        else:
            pg.Zoom = s["zoom"]
        pg.PrintArea = s["area"] or ""
        pg.PrintTitleRows = s["title_rows"] or ""
        pg.PrintTitleColumns = s["title_cols"] or ""
        pg.PrintGridlines = s["gridlines"]
        pg.PrintHeadings = s["headings"]
    finally:
        xl.PrintCommunication = True


# ---------------------------------------------------------------- reading what Excel saved

def rels(z, owner):
    d, f = owner.rsplit("/", 1)
    path = f"{d}/_rels/{f}.rels"
    if path not in z.namelist():
        return []
    out = []
    for r in ET.fromstring(z.read(path)):
        target = r.get("Target")
        if r.get("TargetMode") == "External":
            continue
        if target.startswith("/"):
            full = target.lstrip("/")
        else:
            parts = d.split("/")
            for seg in target.split("/"):
                if seg == "..":
                    parts.pop()
                elif seg != ".":
                    parts.append(seg)
            full = "/".join(parts)
        out.append((r.get("Id"), r.get("Type").rsplit("/", 1)[-1], full, target))
    return out


def sheet_parts(z):
    book = ET.fromstring(z.read("xl/workbook.xml"))
    targets = {rid: full for rid, _, full, _ in rels(z, "xl/workbook.xml")}
    return [(s.get("name"), targets[s.get(q("id", R))]) for s in book.find(q("sheets"))], book


def read_saved(path):
    """What the checks and the replay need from a workbook Excel saved."""
    with zipfile.ZipFile(path) as z:
        strings = []
        if "xl/sharedStrings.xml" in z.namelist():
            for si in ET.fromstring(z.read("xl/sharedStrings.xml")).findall(q("si")):
                strings.append("".join(t.text or "" for t in si.iter(q("t"))))
        styles = ET.fromstring(z.read("xl/styles.xml"))
        fmts = {int(n.get("numFmtId")): n.get("formatCode") for n in styles.iter(q("numFmt"))}
        xfs = list(styles.find(q("cellXfs")))
        sheets, book = sheet_parts(z)
        out = {"order": [n for n, _ in sheets], "sheets": {}, "names": {}}
        for dn in book.iter(q("definedName")):
            out["names"][(dn.get("name"), dn.get("localSheetId"))] = dn.text
        for index, (name, part) in enumerate(sheets):
            root = ET.fromstring(z.read(part))
            s = {"cells": {}, "formats": {}, "align": {}, "cols": [], "rows": {}, "drawing": None}
            for c in root.iter(q("c")):
                f, v = c.find(q("f")), c.find(q("v"))
                t = c.get("t", "n")
                value = v.text if v is not None else None
                if t == "s":
                    value = strings[int(value)]
                elif t == "inlineStr":
                    value = "".join(x.text or "" for x in c.iter(q("t")))
                if f is not None:
                    value = "=" + (f.text or "")
                if value is not None:
                    s["cells"][c.get("r")] = value
                xf = xfs[int(c.get("s", "0"))]
                fid = int(xf.get("numFmtId", "0"))
                if fid:
                    s["formats"][c.get("r")] = fmts.get(fid, f"#builtin{fid}")
                al = xf.find(q("alignment"))
                if al is not None and (al.get("horizontal") or al.get("wrapText")):
                    s["align"][c.get("r")] = "wrap" if al.get("wrapText") == "1" else al.get("horizontal")
            cols = root.find(q("cols"))
            if cols is not None:
                s["cols"] = [{k: col.get(k) for k in ("min", "max", "width", "hidden", "customWidth") if col.get(k) is not None}
                             for col in cols]
            for row in root.iter(q("row")):
                attrs = {k: row.get(k) for k in ("ht", "customHeight", "hidden") if row.get(k) is not None}
                if attrs:
                    s["rows"][row.get("r")] = attrs
            fmt = root.find(q("sheetFormatPr"))
            s["default_row_height"] = fmt.get("defaultRowHeight") if fmt is not None else None
            pr = root.find(q("sheetPr"))
            psp = pr.find(q("pageSetUpPr")) if pr is not None else None
            s["fit_to_page"] = psp is not None and psp.get("fitToPage") == "1"
            ps = root.find(q("pageSetup"))
            s["page_setup"] = {k: ps.get(k) for k in ("paperSize", "orientation", "scale", "fitToWidth", "fitToHeight")} if ps is not None else {}
            po = root.find(q("printOptions"))
            s["print_options"] = {k: po.get(k) for k in ("gridLines", "headings")} if po is not None else {}
            pm = root.find(q("pageMargins"))
            s["margins"] = {k: float(pm.get(k)) for k in MARGINS} if pm is not None else {}
            for key, tag in (("row_breaks", "rowBreaks"), ("col_breaks", "colBreaks")):
                el = root.find(q(tag))
                s[key] = [int(b.get("id")) for b in el.findall(q("brk"))] if el is not None else []
            for rid, kind, full, _ in rels(z, part):
                if kind == "drawing":
                    s["drawing"] = drawing_record(z, full)
            s["index"] = index
            out["sheets"][name] = s
        return out


def drawing_record(z, part):
    rec = {"xml": z.read(part).decode("utf-8"), "rels": [], "parts": {}}
    for rid, kind, full, target in rels(z, part):
        rec["rels"].append([rid, kind, target])
        if kind == "chart":
            rec["parts"][target] = {"xml": z.read(full).decode("utf-8")}
        elif kind == "image":
            rec["parts"][target] = {"b64": base64.b64encode(z.read(full)).decode("ascii")}
        else:
            raise AssertionError(f"unexpected drawing relationship {kind}")
    return rec


def anchors(drawing_xml):
    root = ET.fromstring(drawing_xml)
    out = []
    for anchor in root:
        kind = None
        for tag, name in ((q("graphicFrame", XDR), "chart"), (q("pic", XDR), "picture"), (q("sp", XDR), "shape")):
            el = anchor.find(tag)
            if el is not None:
                kind = name
                break
        if kind == "shape":
            nv = el.find(q("nvSpPr", XDR)).find(q("cNvSpPr", XDR))
            kind = "textbox" if nv.get("txBox") == "1" else "shape"
        cnv = next(anchor.iter(q("cNvPr", XDR)))
        cd = anchor.find(q("clientData", XDR))
        out.append({"kind": kind, "print": cd.get("fPrintsWithSheet") != "0", "visible": cnv.get("hidden") != "1",
                    "text": "".join(t.text or "" for t in anchor.iter(q("t", A))) or None})
    return out


def check_print_setup(case, saved):
    """The harness check: Excel saved the workbook the case specifies."""
    problems = []
    if saved["order"] != case["order"]:
        problems.append(f"order {saved['order']}")
    for name in case["order"]:
        s = saved["sheets"][name]
        want = grid_cells(case, name)
        for addr, value in want.items():
            got = s["cells"].get(addr)
            if isinstance(value, (int, float)):
                if got is None or abs(float(got) - value) > 1e-9:
                    problems.append(f"{name}!{addr} {got!r} != {value!r}")
            elif got != value:
                problems.append(f"{name}!{addr} {got!r} != {value!r}")
        extra = set(s["cells"]) - set(want)
        if extra:
            problems.append(f"{name} extra cells {sorted(extra)[:5]}")
        if s["formats"] != case["formats"].get(name, {}):
            problems.append(f"{name} formats {s['formats']}")
        if s["align"] != case["align"].get(name, {}):
            problems.append(f"{name} align {s['align']}")
        st = case["setup"][name]
        ps = s["page_setup"]
        if int(ps.get("paperSize") or 1) != st["paper"]:
            problems.append(f"paper {ps}")
        if (ps.get("orientation") or "portrait") != st["orientation"]:
            problems.append(f"orientation {ps}")
        if st["fit"]:
            if not s["fit_to_page"] or int(ps.get("fitToWidth") or 1) != st["fit"][0] or int(ps.get("fitToHeight") or 1) != st["fit"][1]:
                problems.append(f"fit {s['fit_to_page']} {ps}")
        elif s["fit_to_page"] or int(ps.get("scale") or 100) != st["zoom"]:
            problems.append(f"zoom {s['fit_to_page']} {ps}")
        if s["margins"] != MARGINS:
            problems.append(f"margins {s['margins']}")
        if (s["print_options"].get("gridLines") == "1") != st["gridlines"] or (s["print_options"].get("headings") == "1") != st["headings"]:
            problems.append(f"print options {s['print_options']}")
        if s["row_breaks"] != [r - 1 for r in st["row_breaks"]] or s["col_breaks"] != [c - 1 for c in st["col_breaks"]]:
            problems.append(f"breaks {s['row_breaks']} {s['col_breaks']}")
        local = str(s["index"])
        area = saved["names"].get(("_xlnm.Print_Area", local))
        if area != print_area_name(name, st["area"]):
            problems.append(f"print area {area!r}")
        titles = saved["names"].get(("_xlnm.Print_Titles", local))
        if titles != print_titles_name(name, st["title_rows"], st["title_cols"]):
            problems.append(f"print titles {titles!r}")
        hidden_rows = sorted(int(r) for r, a in s["rows"].items() if a.get("hidden") == "1")
        want_rows = sorted(r for spec in case["hide_rows"].get(name, []) for r in span(spec))
        if hidden_rows != want_rows:
            problems.append(f"hidden rows {hidden_rows}")
        hidden_cols = sorted(c for col in s["cols"] if col.get("hidden") == "1" for c in range(int(col["min"]), int(col["max"]) + 1))
        want_cols = sorted(col_number(c) for spec in case["hide_cols"].get(name, []) for c in letters_span(spec))
        if hidden_cols != want_cols:
            problems.append(f"hidden columns {hidden_cols}")
        objects = case["objects"].get(name, [])
        got = anchors(s["drawing"]["xml"]) if s["drawing"] else []
        want_objects = [{"kind": o["kind"], "print": o["print"], "visible": o["visible"], "text": o.get("text") if o["kind"] in ("textbox", "shape") else None}
                        for o in objects]
        got_objects = [dict(g, text=g["text"] if g["kind"] in ("textbox", "shape") else None) for g in got]
        if got_objects != want_objects:
            problems.append(f"objects {got_objects}")
    if problems:
        raise AssertionError(f"{case['id']}: Excel did not save the specified workbook: " + "; ".join(problems))


def span(spec):
    a, b = spec.split(":")
    return range(int(a), int(b) + 1)


def letters_span(spec):
    a, b = spec.split(":")
    return [col_letters(n) for n in range(col_number(a), col_number(b) + 1)]


def quoted(name):
    return f"'{name}'" if re.search(r"[^A-Za-z0-9_]", name) else name


def print_area_name(sheet, area):
    if not area:
        return None
    return ",".join(f"{quoted(sheet)}!{part}" for part in area.split(","))


def print_titles_name(sheet, rows, cols):
    parts = [f"{quoted(sheet)}!{p}" for p in (cols, rows) if p]
    return ",".join(parts) or None


# ---------------------------------------------------------------- PDF facts

def pdf_facts(path, probes):
    doc = pymupdf.open(path)
    pages, words = [], set()
    try:
        texts = [page.get_text() for page in doc]
        for text in texts:
            for w in text.split():
                rest = MARKER.sub(" ", w).split()
                words.update(x for x in rest if x)
        probe_list = sorted(set(probes) | words)
        for page, text in zip(doc, texts):
            facts = page_facts(text, probe_list, len(page.get_image_info()))
            facts["size"] = [round(page.rect.width), round(page.rect.height)]
            pages.append(facts)
    finally:
        doc.close()
    return {"pages": pages, "words": sorted(words - set(probes))}


NUMERIC = set("0123456789.,")


def count_probe(token, probe):
    """Non-overlapping occurrences of probe in token. A probe that starts (ends) with a digit, '.' or ',' must not continue a
    number on that side, so 0 is not found in 10 and 50 not in 5.50."""
    n, i = 0, 0
    while True:
        j = token.find(probe, i)
        if j < 0:
            return n
        k = j + len(probe)
        before = probe[0] in NUMERIC and j > 0 and token[j - 1] in NUMERIC
        after = probe[-1] in NUMERIC and k < len(token) and token[k] in NUMERIC
        if before or after:
            i = j + 1
        else:
            n, i = n + 1, k


def page_facts(text, probe_list, images):
    """Markers are matched in the text without whitespace. A probe that starts or ends with a digit, '.' or ',' is counted per
    whitespace-separated token (count_probe), so the order in which text runs are written does not join two numbers into
    one; any other probe is counted in the text without whitespace, so vertical text written glyph by glyph still matches.
    Markers are replaced by U+0001 before probes are counted."""
    hay = re.sub(r"\s+", "", text)
    found = sorted(set(MARKER.findall(hay)))
    rest = MARKER.sub("\u0001", hay)
    tokens = [MARKER.sub("\u0001", t) for t in text.split()]
    counts = {}
    for p in probe_list:
        if p[0] in NUMERIC or p[-1] in NUMERIC:
            n = sum(count_probe(t, p) for t in tokens)
        else:
            n = rest.count(p)
        if n:
            counts[p] = n
    return {"markers": compress(found), "probes": counts, "images": images}


def compress(markers):
    cols = {}
    for m in markers:
        r, c = int(m[1:4]), int(m[5:7])
        cols.setdefault(col_letters(c), []).append(r)
    out = {}
    for c in sorted(cols, key=col_number):
        rows = sorted(cols[c])
        ranges = []
        for r in rows:
            if ranges and r == ranges[-1][1] + 1:
                ranges[-1][1] = r
            else:
                ranges.append([r, r])
        out[c] = ranges
    return out


def export_pdf(wb, path):
    if os.path.exists(path):
        os.remove(path)
    wb.ExportAsFixedFormat(0, path)


def save(wb, path):
    if os.path.exists(path):
        os.remove(path)
    wb.SaveAs(path, 51)


# ---------------------------------------------------------------- chart facts

def chart_text(el):
    if el is None:
        return None
    tx = el.find(q("tx", C))
    if tx is not None:
        ref = tx.find(q("strRef", C))
        if ref is not None:
            return "=" + (ref.findtext(q("f", C)) or "")
        rich = tx.find(q("rich", C))
        if rich is not None:
            return "".join(t.text or "" for t in rich.iter(q("t", A)))
        v = tx.findtext(q("v", C))
        if v is not None:
            return v
    return "(auto)"


def ref_of(el):
    if el is None:
        return None
    for kind in ("numRef", "strRef", "multiLvlStrRef"):
        ref = el.find(q(kind, C))
        if ref is not None:
            return ref.findtext(q("f", C))
    for kind in ("numLit", "strLit"):
        if el.find(q(kind, C)) is not None:
            return "(literal)"
    return None


def cache_of(el):
    if el is None:
        return None
    for kind, cache in (("numRef", "numCache"), ("strRef", "strCache"), ("numLit", None), ("strLit", None)):
        ref = el.find(q(kind, C))
        if ref is None:
            continue
        data = ref if cache is None else ref.find(q(cache, C))
        if data is None:
            return None
        count = data.find(q("ptCount", C))
        pts = sorted((int(p.get("idx")), p.findtext(q("v", C))) for p in data.findall(q("pt", C)))
        return [int(count.get("val")) if count is not None else None, [[i, v] for i, v in pts]]
    return None


def val(el, tag):
    if el is None:
        return None
    x = el.find(q(tag, C))
    return x.get("val") if x is not None else None


def chart_facts(xml):
    root = ET.fromstring(xml)
    chart = root.find(q("chart", C))
    plot = chart.find(q("plotArea", C))
    axis_tags = ("catAx", "valAx", "dateAx", "serAx")
    axes_el = [el for el in plot if el.tag in [q(t, C) for t in axis_tags]]
    ids = [val(el, "axId") for el in axes_el]
    groups, series = [], []
    for el in plot:
        local = el.tag.split("}")[1]
        if not local.endswith("Chart"):
            continue
        gi = len(groups)
        groups.append({"type": local, "dir": val(el, "barDir"), "grouping": val(el, "grouping"),
                       "axes": [ids.index(a.get("val")) if a.get("val") in ids else None for a in el.findall(q("axId", C))]})
        for ser in el.findall(q("ser", C)):
            s = {"group": gi, "idx": val(ser, "idx"), "order": val(ser, "order"), "tx": None}
            tx = ser.find(q("tx", C))
            if tx is not None:
                s["tx"] = ("=" + tx.find(q("strRef", C)).findtext(q("f", C))) if tx.find(q("strRef", C)) is not None else tx.findtext(q("v", C))
            for field, tag in (("cat", "cat"), ("val", "val"), ("x", "xVal"), ("y", "yVal")):
                part = ser.find(q(tag, C))
                s[field] = ref_of(part)
                s[field + "_cache"] = cache_of(part)
            series.append(s)
    axes = []
    for el in axes_el:
        scaling = el.find(q("scaling", C))
        fmt = el.find(q("numFmt", C))
        axes.append({"kind": el.tag.split("}")[1], "pos": val(el, "axPos"), "delete": val(el, "delete") == "1",
                     "cross": ids.index(val(el, "crossAx")) if val(el, "crossAx") in ids else None,
                     "orientation": val(scaling, "orientation"), "min": val(scaling, "min"), "max": val(scaling, "max"),
                     "major": val(el, "majorUnit"), "fmt": fmt.get("formatCode") if fmt is not None else None,
                     "linked": fmt.get("sourceLinked") if fmt is not None else None,
                     "title": chart_text(el.find(q("title", C)))})
    legend = chart.find(q("legend", C))
    return {"title": chart_text(chart.find(q("title", C))), "auto_title_deleted": val(chart, "autoTitleDeleted"),
            "legend": val(legend, "legendPos") if legend is not None else None, "groups": groups, "series": series, "axes": axes}


def saved_charts(path):
    out = {}
    with zipfile.ZipFile(path) as z:
        sheets, _ = sheet_parts(z)
        for name, part in sheets:
            charts = []
            for _, kind, full, _ in rels(z, part):
                if kind != "drawing":
                    continue
                by_id = {rid: f for rid, k, f, _ in rels(z, full) if k == "chart"}
                for frame in ET.fromstring(z.read(full)).iter(q("chart", C)):
                    charts.append(chart_facts(z.read(by_id[frame.get(q("id", R))])))
            if charts:
                out[name] = charts
    return out


# ---------------------------------------------------------------- Excel side: charts

def build_chart_input(xl, spec_input):
    wb = new_book(xl, spec_input["order"])
    for name in spec_input["order"]:
        for addr, value in spec_input["sheets"][name].items():
            put(wb.Worksheets(name), addr, value)
    spec = spec_input["chart"]
    if spec:
        ws = wb.Worksheets(spec_input["chart_sheet"])
        data = wb.Worksheets(spec.get("data_sheet", spec_input["chart_sheet"]))
        at = ws.Range(spec["at"])
        co = ws.ChartObjects().Add(at.Left, at.Top, at.Width, at.Height)
        ch = co.Chart
        # The type first as well: a chart on another sheet otherwise reads the scatter source as three column series.
        ch.ChartType = spec["type"]
        ch.SetSourceData(data.Range(spec["source"]))
        ch.ChartType = spec["type"]
        for index, xl_type, secondary in spec["series"]:
            s = ch.SeriesCollection(index)
            s.ChartType = xl_type
            if secondary:
                s.AxisGroup = 2
        ch.HasTitle = True
        ch.ChartTitle.Text = spec["title"]
        for key, (kind, group) in (("val", (2, 1)), ("cat", (1, 1)), ("val2", (2, 2))):
            opts = spec.get("axes", {}).get(key)
            if not opts:
                continue
            ax = ch.Axes(kind, group)
            if "min" in opts:
                ax.MinimumScale = opts["min"]
                ax.MaximumScale = opts["max"]
                ax.MajorUnit = opts["major"]
                ax.TickLabels.NumberFormat = opts["format"]
            ax.HasTitle = True
            ax.AxisTitle.Text = opts["title"]
    return wb


def check_chart_input(key, spec_input, saved, charts):
    problems = []
    for name in spec_input["order"]:
        cells = saved["sheets"][name]["cells"]
        for addr, value in spec_input["sheets"][name].items():
            got = cells.get(addr)
            if isinstance(value, (int, float)):
                if got is None or abs(float(got) - value) > 1e-9:
                    problems.append(f"{name}!{addr} {got!r}")
            elif got != value:
                problems.append(f"{name}!{addr} {got!r}")
        if set(cells) != set(spec_input["sheets"][name]):
            problems.append(f"{name} cells {sorted(set(cells) ^ set(spec_input['sheets'][name]))}")
    spec = spec_input["chart"]
    if spec:
        got = charts.get(spec_input["chart_sheet"], [])
        if len(got) != 1:
            problems.append(f"charts {len(got)}")
        else:
            f = got[0]
            if f["title"] != spec["title"]:
                problems.append(f"title {f['title']!r}")
            data = spec.get("data_sheet", spec_input["chart_sheet"])
            c0, c1 = [x.strip("$")[0] for x in spec["source"].split(":")]
            want_series = 1 if spec["type"] == 5 else col_number(c1) - col_number(c0)
            if len(f["series"]) != want_series:
                problems.append(f"series {len(f['series'])} != {want_series}")
            for s in f["series"]:
                for field in ("val", "y"):
                    if s[field] and not s[field].startswith(f"{data}!"):
                        problems.append(f"series ref {s[field]}")
            # Series are listed by plot group; their position in the chart is `order`.
            overrides = {i - 1: t for i, t, _ in spec["series"]}
            secondary = [i - 1 for i, _, sec in spec["series"] if sec]
            primary_axes = f["groups"][0]["axes"]
            for s in f["series"]:
                i = int(s["order"])
                t = f["groups"][s["group"]]["type"]
                want = {51: "barChart", 57: "barChart", 4: "lineChart", 5: "pieChart", -4169: "scatterChart"}[overrides.get(i, spec["type"])]
                if t != want:
                    problems.append(f"series {i} type {t}")
                on_secondary = f["groups"][s["group"]]["axes"] != primary_axes
                if on_secondary != (i in secondary):
                    problems.append(f"series {i} secondary {on_secondary}")
            for key_axis, opts in spec.get("axes", {}).items():
                want_kinds = {"val": ("valAx",), "cat": ("catAx", "dateAx", "valAx"), "val2": ("valAx",)}[key_axis]
                group_axes = f["groups"][0]["axes"] if key_axis != "val2" else next(g["axes"] for g in f["groups"] if g["axes"] != primary_axes)
                axes = [f["axes"][i] for i in group_axes]
                if spec["type"] == -4169:
                    axis = axes[1] if key_axis != "cat" else axes[0]
                else:
                    axis = next(a for a in axes if a["kind"] in want_kinds and (a["kind"] == "valAx") == (key_axis != "cat"))
                if axis["title"] != opts["title"]:
                    problems.append(f"{key_axis} title {axis['title']!r}")
                if "min" in opts:
                    if (float(axis["min"]), float(axis["max"]), float(axis["major"])) != (opts["min"], opts["max"], opts["major"]) or axis["fmt"] != opts["format"]:
                        problems.append(f"{key_axis} scale {axis}")
    if problems:
        raise AssertionError(f"input {key}: Excel did not save the specified chart workbook: " + "; ".join(problems))


def apply_chart_op(wb, spec_input, op):
    sheet = spec_input["chart_sheet"]
    ws = wb.Worksheets(sheet)
    kind = op["op"]
    if kind == "touch":
        wb.Worksheets(op["sheet"]).Range(op["cell"]).Value = op["text"]
        return
    if kind == "delete_sheet":
        wb.Worksheets(op["sheet"]).Delete()
        return
    if kind == "insert":
        # AddChart2 with the default style is what Insert > Chart does; ChartObjects().Add keeps pre-2013 defaults.
        at = ws.Range(op["at"])
        ch = ws.Shapes.AddChart2(-1, op["type"], at.Left, at.Top, at.Width, at.Height, True).Chart
        ch.SetSourceData(ws.Range(op["range"]))
        ch.ChartType = op["type"]
        return
    ch = ws.ChartObjects(1).Chart
    if kind == "set_data":
        rng = op["range"]
        target = wb.Worksheets(rng.split("!")[0]).Range(rng.split("!")[1]) if "!" in rng else ws.Range(rng)
        ch.SetSourceData(target)
    elif kind == "edit_title":
        ch.ChartTitle.Text = op["title"]
    elif kind == "change_type":
        ch.ChartType = op["type"]
    elif kind == "add_series":
        s = ch.SeriesCollection().NewSeries()
        s.Name = "=" + op["series"]["name"]
        s.Values = "=" + op["series"]["values"]
        if op["series"].get("x"):
            s.XValues = "=" + op["series"]["x"]
    else:
        raise ValueError(kind)


# ---------------------------------------------------------------- main

def blank_parts(xl, scratch):
    wb = xl.Workbooks.Add()
    try:
        path = os.path.join(scratch, "blank.xlsx")
        save(wb, path)
    finally:
        wb.Close(False)
    with zipfile.ZipFile(path) as z:
        return {"styles": z.read("xl/styles.xml").decode("utf-8"), "theme": z.read("xl/theme/theme1.xml").decode("utf-8")}


def measure_print(xl, case, scratch, picture):
    wb = build_print(xl, case, picture)
    try:
        path, pdf = os.path.join(scratch, "case.xlsx"), os.path.join(scratch, "case.pdf")
        save(wb, path)
        saved = read_saved(path)
        check_print_setup(case, saved)
        export_pdf(wb, pdf)
    finally:
        wb.Close(False)
    inputs = {}
    for name in case["order"]:
        s = saved["sheets"][name]
        inputs[name] = {"cols": s["cols"], "rows": s["rows"], "default_row_height": s["default_row_height"], "drawing": s["drawing"]}
    return {"input": inputs, "pdf": pdf_facts(pdf, case["probes"])}


def chart_probe_list(spec_input):
    out = {"CHTMAIN", "CHTEDIT", "AXVT", "AXCT", "AXST", "TOUCH", "RPTHEAD"}
    for name in spec_input["order"]:
        out.update(v for v in spec_input["sheets"][name].values() if isinstance(v, str))
    return sorted(out)


def measure_chart_input(xl, key, spec_input, scratch):
    wb = build_chart_input(xl, spec_input)
    path = os.path.join(scratch, f"input_{abs(hash(key))}.xlsx")
    try:
        save(wb, path)
    finally:
        wb.Close(False)
    saved = read_saved(path)
    check_chart_input(key, spec_input, saved, saved_charts(path))
    record = {"drawings": {name: s["drawing"] for name, s in saved["sheets"].items() if s["drawing"]},
              "default_row_height": {name: s["default_row_height"] for name, s in saved["sheets"].items()}}
    return path, record


def measure_chart(xl, case, spec_input, input_path, scratch):
    wb = xl.Workbooks.Open(input_path)
    try:
        result = {}
        try:
            apply_chart_op(wb, spec_input, case["op"])
        except pythoncom.com_error as e:
            result["error"] = str(e.excepinfo[2] if e.excepinfo else e)
            return result
        path, pdf = os.path.join(scratch, "after.xlsx"), os.path.join(scratch, "after.pdf")
        save(wb, path)
        result["charts"] = saved_charts(path)
        export_pdf(wb, pdf)
        result["pdf"] = pdf_facts(pdf, chart_probe_list(spec_input))
        return result
    finally:
        wb.Close(False)


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else "docs/office/excel-print.jsonl"
    only = sys.argv[2] if len(sys.argv) > 2 else None
    print_cases = page_cases() + area_cases() + break_cases() + title_cases() + gridline_cases() + hidden_cases() + \
        format_cases() + object_cases() + overflow_cases()
    charts, inputs = chart_cases()
    cases = print_cases + charts
    if only:
        cases = [c for c in cases if c["id"].startswith(only)]
    ids = [c["id"] for c in cases]
    assert len(ids) == len(set(ids)), "duplicate case id"
    used_inputs = sorted({c["input"] for c in cases if c["family"] == "chart"})
    pythoncom.CoInitialize()
    xl = wc.DispatchEx("Excel.Application")
    try:
        xl.Visible = False
        xl.DisplayAlerts = False
        xl.ScreenUpdating = False
        with tempfile.TemporaryDirectory() as scratch:
            picture = os.path.join(scratch, "picture.png")
            Image.new("RGB", (40, 30), (200, 60, 30)).save(picture)
            meta = {"meta": {"excel": xl.Version, "build": xl.Build, "language": xl.LanguageSettings.LanguageID(2),
                             "decimal": xl.DecimalSeparator, "measured": datetime.date.today().isoformat(),
                             "generator": "tests/excel-oracle/excel_print.py", "cases": len(cases),
                             "blank": blank_parts(xl, scratch), "inputs": {}}}
            input_paths = {}
            for key in used_inputs:
                path, record = measure_chart_input(xl, key, inputs[key], scratch)
                input_paths[key] = path
                meta["meta"]["inputs"][key] = dict(inputs[key], excel=record)
            lines = []
            for i, case in enumerate(cases, start=1):
                try:
                    if case["family"] == "print":
                        case["excel"] = measure_print(xl, case, scratch, picture)
                    else:
                        case["excel"] = measure_chart(xl, case, inputs[case["input"]], input_paths[case["input"]], scratch)
                except Exception:
                    print("failed case", case["id"], flush=True)
                    raise
                lines.append(json.dumps(case, ensure_ascii=False))
                if i % 20 == 0:
                    print(f"{i}/{len(cases)}", flush=True)
            lines.insert(0, json.dumps(meta, ensure_ascii=False))
    finally:
        xl.Quit()
        del xl
        pythoncom.CoUninitialize()
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines) + "\n")
    print(f"{len(cases)} cases -> {out}")


if __name__ == "__main__":
    main()
