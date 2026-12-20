# -*- coding: utf-8 -*-
"""Measure Excel's pivot tables for crossed test conditions (docs/office/excel-pivot-axes.md).

    python -I tests/excel-oracle/excel_pivot.py docs/office/excel-pivot.jsonl

Every expected value in the output file is what this Excel built, refreshed and saved; the Rust replay
(crates/formats/xlsx/src/audit_regression_tests/excel_pivot.rs) holds no hand-written expected value.

A case is a source workbook (`sheets`, `order`) and a list of neutral `steps`:
  create  {label, name, source {sheet, range} | {table}, dest {sheet, cell} | {new_sheet, cell}, spec}
  spec    {label, spec}                      replace the layout of an existing pivot (adds or removes fields)
  set     {sheet, cell, value}               a number, a text, a formula (leading =) or null (clear contents)
  insert_rows / delete_rows {sheet, row, count}   one-based sheet rows
  resize_table {name, range}
  format  {sheet, cell}                      red fill and bold (a manual cell format)
  refresh                                    refresh every pivot table (Excel: RefreshTable of each)
Family `create`: the replay builds the data and runs every step in the product. Family `excel`: Excel runs the first
`split` steps and saves that workbook as the replay's base (`excel.base`, base64 XLSX); the replay runs the rest.

The truth is read from the saved XLSX: every cell (type, value, formula), the number format of numeric pivot cells,
the cells with the red manual fill, and each pivot's name, sheet, location, fields, value fields and cache source.
The oracle checks its own setup: after each create or spec step it reads the pivot back through COM and asserts the
fields, functions, calculations and number formats are the ones the case asked for.

Excel runs in its own DispatchEx instance, invisible, DisplayAlerts off, and is quit in `finally`.
With DisplayAlerts off, a question Excel would ask (replace the cells under a growing pivot) takes its default answer.
"""
import base64
import datetime
import json
import os
import posixpath
import sys
import tempfile
import time
import zipfile
import xml.etree.ElementTree as ET

import pythoncom
import win32com.client as wc

M = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
NS = {"m": M}
R_ID = "{http://schemas.openxmlformats.org/officeDocument/2006/relationships}id"
PIVOT_REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/pivotTable"
RED = "FF0000"  # the manual fill, compared on its last six hex digits (with or without alpha)

FUNCTION = {"sum": -4157, "count": -4112, "average": -4106, "max": -4136, "min": -4139}
SUBTOTAL = {"sum": None, "count": "count", "average": "average", "max": "max", "min": "min"}
PERCENT_OF_TOTAL = 8
ROW, COLUMN, HIDDEN = 1, 2, 0
BUILTIN = {0: "General", 1: "0", 2: "0.00", 3: "#,##0", 4: "#,##0.00", 9: "0%", 10: "0.00%", 11: "0.00E+00"}
RPC_BUSY = -2147418111

DATA = [("지역", "제품", "매출", "수량"), ("서울", "A", 10, 1), ("서울", "B", 20, 2), ("부산", "A", 30, 3),
        ("부산", "B", 5, 4), ("서울", "A", 7, 5)]


def data_cells():
    return {f"{'ABCD'[c]}{r + 1}": v for r, row in enumerate(DATA) for c, v in enumerate(row)}


# ---------------------------------------------------------------- case generation

def val(field, function="sum", number_format=None, show_as=None):
    v = {"field": field, "function": function}
    if number_format:
        v["number_format"] = number_format
    if show_as:
        v["show_as"] = show_as
    return v


LAYOUTS = {
    "row1": {"rows": ["지역"], "columns": [], "values": [val("매출")]},
    "row2": {"rows": ["지역", "제품"], "columns": [], "values": [val("매출")]},
    "row1_col1": {"rows": ["지역"], "columns": ["제품"], "values": [val("매출")]},
    "row1_val2": {"rows": ["지역"], "columns": [], "values": [val("매출"), val("수량")]},
    "row1_col1_val2": {"rows": ["지역"], "columns": ["제품"], "values": [val("매출"), val("수량")]},
    "col1": {"rows": [], "columns": ["제품"], "values": [val("매출")]},
}

# Where the data and the pivot sit: (sheets, source sheet, destination)
PLACES = {
    "same": (["Main"], "Main", {"sheet": "Main", "cell": "G3"}),
    "other": (["Main", "Report"], "Main", {"sheet": "Report", "cell": "B3"}),
    "new": (["Main"], "Main", {"new_sheet": True, "cell": "A3"}),
}

# Source edits, each followed by a refresh. Rows are one-based sheet rows.
EDITS = {
    "value": [{"op": "set", "sheet": "Main", "cell": "C3", "value": 25}],
    "new_item": [{"op": "set", "sheet": "Main", "cell": "A2", "value": "대구"}],
    "append_row": [{"op": "set", "sheet": "Main", "cell": c, "value": v} for c, v in (("A7", "대구"), ("B7", "C"), ("C7", 8), ("D7", 6))],
    "insert_row": [{"op": "insert_rows", "sheet": "Main", "row": 4, "count": 1}] +
                  [{"op": "set", "sheet": "Main", "cell": c, "value": v} for c, v in (("A4", "대구"), ("B4", "C"), ("C4", 8), ("D4", 6))],
    "delete_row": [{"op": "delete_rows", "sheet": "Main", "row": 3, "count": 1}],
    "clear": [{"op": "set", "sheet": "Main", "cell": "C3", "value": None}],
    "text_in_number": [{"op": "set", "sheet": "Main", "cell": "C3", "value": "x"}],
}


def spec_of(layout, **change):
    spec = json.loads(json.dumps(LAYOUTS[layout]))
    spec.update(change)
    return spec


def create(label, source, dest, spec, name=None):
    return {"op": "create", "label": label, "name": name if name is not None else label.upper(), "source": source,
            "dest": dest, "spec": spec}


def case(case_id, bugs, axes, sheets, steps, split=0, table=None):
    c = {"id": case_id, "family": "excel" if split else "create", "bugs": bugs, "axes": axes, "sheets": sheets,
         "order": list(sheets), "steps": steps, "split": split}
    if table:
        c["table"] = table
    return c


def sheets_for(names, extra=None):
    out = {n: {} for n in names}
    out[names[0]] = data_cells()
    for sheet, cells in (extra or {}).items():
        out.setdefault(sheet, {}).update(cells)
    return out


def create_cases():
    cases = []
    src = {"sheet": "Main", "range": "A1:D6"}
    # A. layout x place
    for layout in LAYOUTS:
        for place, (names, _, dest) in PLACES.items():
            cases.append(case(f"create/layout/{layout}/{place}", [67, 38], {"layout": layout, "place": place},
                              sheets_for(names), [create("p1", src, dest, spec_of(layout))]))
    # B. function x layout
    for function in ("count", "average", "max", "min"):
        for layout in ("row1", "row1_col1_val2"):
            spec = spec_of(layout)
            for v in spec["values"]:
                v["function"] = function
            cases.append(case(f"create/function/{function}/{layout}", [], {"function": function, "layout": layout},
                              sheets_for(["Main"]), [create("p1", src, PLACES["same"][2], spec)]))
    # C. number format x layout (the format sits on the last value field)
    formats = {"fixed2": ("0.00", None), "thousands": ("#,##0", None), "percent_total": ("0.00%", "percent_of_total"),
               "custom_unit": ('0.0"개"', None)}
    for fname, (code, show) in formats.items():
        for layout in ("row1", "row1_col1", "row1_val2"):
            spec = spec_of(layout)
            spec["values"][-1]["number_format"] = code
            if show:
                spec["values"][-1]["show_as"] = show
            cases.append(case(f"create/format/{fname}/{layout}", [65], {"format": code, "show_as": show, "layout": layout},
                              sheets_for(["Main"]), [create("p1", src, PLACES["same"][2], spec)]))
    # D. source edit x layout x place, then refresh
    for edit, steps in EDITS.items():
        for layout in ("row1", "row1_col1", "row1_val2"):
            for place in ("same", "other"):
                names, _, dest = PLACES[place]
                cases.append(case(f"create/edit/{edit}/{layout}/{place}", [39, 54, 68], {"edit": edit, "layout": layout, "place": place},
                                  sheets_for(names), [create("p1", src, dest, spec_of(layout))] + steps + [{"op": "refresh"}]))
    # E. placement: occupied cells at creation, growth over occupied cells, a second pivot
    g3 = PLACES["same"][2]
    for where, cell in (("inside", "H5"), ("below", "G7"), ("right", "I4")):
        cases.append(case(f"create/place/occupied_{where}", [39, 54], {"occupied": cell},
                          sheets_for(["Main"], {"Main": {cell: "keep"}}), [create("p1", src, g3, spec_of("row1"))]))
    for what, value in (("text", "keep"), ("formula", "=1+1"), ("empty_text_formula", '=""')):
        cases.append(case(f"create/place/growth_below/{what}", [39, 54], {"growth": "row", "blocker": value},
                          sheets_for(["Main"], {"Main": {"G7": value}}),
                          [create("p1", src, g3, spec_of("row1"))] + EDITS["new_item"] + [{"op": "refresh"}]))
    # row1_col1 at G3 spans G3:J7 (two products and the grand total column); a new product adds a column at K.
    cases.append(case("create/place/growth_right/text", [39], {"growth": "column", "blocker": "keep"},
                      sheets_for(["Main"], {"Main": {"K5": "keep"}}),
                      [create("p1", src, g3, spec_of("row1_col1")), {"op": "set", "sheet": "Main", "cell": "B2", "value": "C"},
                       {"op": "refresh"}]))
    for where, cell in (("overlap", "H4"), ("clear_below", "G10")):
        cases.append(case(f"create/place/second_same_sheet/{where}", [38], {"second": cell},
                          sheets_for(["Main"]),
                          [create("p1", src, g3, spec_of("row1")), create("p2", src, {"sheet": "Main", "cell": cell}, spec_of("row1"))]))
    cases.append(case("create/place/second_other_sheet/same_address", [38], {"second": "Report2!B3"},
                      sheets_for(["Main", "Report", "Report2"]),
                      [create("p1", src, {"sheet": "Report", "cell": "B3"}, spec_of("row1")),
                       create("p2", src, {"sheet": "Report2", "cell": "B3"}, spec_of("row1"))]))
    cases.append(case("create/place/second_new_sheet/same_address", [38], {"second": "new sheet A3"},
                      sheets_for(["Main"]),
                      [create("p1", src, PLACES["new"][2], spec_of("row1")), create("p2", src, PLACES["new"][2], spec_of("row1"))]))
    # p1 G3:H6 grows two rows to G3:H8 and would meet p2 at G8.
    cases.append(case("create/place/growth_into_pivot", [38, 39], {"growth": "into another pivot"},
                      sheets_for(["Main"]),
                      [create("p1", src, g3, spec_of("row1")), create("p2", src, {"sheet": "Main", "cell": "G8"}, spec_of("row1")),
                       {"op": "set", "sheet": "Main", "cell": "A2", "value": "대구"},
                       {"op": "set", "sheet": "Main", "cell": "A3", "value": "광주"}, {"op": "refresh"}]))
    cases.append(case("create/place/unnamed", [], {"name": "default"}, sheets_for(["Main"]),
                      [create("p1", src, g3, spec_of("row1"), name="")]))
    # F. dependent formulas (the pivot row1 at G3 has its grand total at H6; on Report!B3 at C6)
    for place in ("same", "other"):
        names, _, dest = PLACES[place]
        sheet = dest["sheet"]
        anchor = "$G$3" if place == "same" else "$B$3"
        total = "H6" if place == "same" else "C6"
        first, second = ("H4", "H5") if place == "same" else ("C4", "C5")
        col = "K" if place == "same" else "F"
        formulas = {f"{col}1": f"={total}*2", f"{col}2": f'=GETPIVOTDATA("매출",{anchor})',
                    f"{col}3": f'=GETPIVOTDATA("매출",{anchor},"지역","서울")', f"{col}4": f"=SUM({first}:{second})",
                    f"{col}5": f'=GETPIVOTDATA("합계 : 매출",{anchor},"지역","부산")'}
        for edit in ("none", "value", "new_item"):
            steps = [create("p1", src, dest, spec_of("row1"))] + [{"op": "set", "sheet": sheet, "cell": a, "value": f} for a, f in formulas.items()]
            if edit != "none":
                steps += EDITS[edit] + [{"op": "refresh"}]
            cases.append(case(f"create/dependent/{edit}/{place}", [55], {"edit": edit, "place": place},
                              sheets_for(names), steps))
    # G. manual format on a product-made pivot (row1 at G3: G4 is the first item label, H5 the second value)
    for cell in ("G4", "H5"):
        for edit in ("value", "new_item"):
            cases.append(case(f"create/manual/{cell}/{edit}", [66], {"cell": cell, "edit": edit}, sheets_for(["Main"]),
                              [create("p1", src, g3, spec_of("row1")), {"op": "format", "sheet": "Main", "cell": cell}] +
                              EDITS[edit] + [{"op": "refresh"}]))
    return cases


def excel_cases():
    """Pivots that Excel made, saved, and the product then edits."""
    cases = []

    def source(kind, sheet="Main"):
        return {"table": "SalesAudit"} if kind == "table" else {"sheet": sheet, "range": "A1:D6"}

    table = {"sheet": "Main", "range": "A1:D6", "name": "SalesAudit"}
    edits = {
        "value": EDITS["value"],
        "reorder": [{"op": "set", "sheet": "Main", "cell": "A2", "value": "가"}],
        "insert_row": EDITS["insert_row"],
        "delete_row": EDITS["delete_row"],
        "append_row": EDITS["append_row"],
    }
    # 1. source kind x place x edit
    for kind in ("range", "table"):
        for place in ("same", "other"):
            names, _, dest = PLACES[place]
            for edit, steps in edits.items():
                steps = list(steps)
                if edit == "append_row" and kind == "table":
                    steps.append({"op": "resize_table", "name": "SalesAudit", "range": "A1:D7"})
                cases.append(case(f"excel/edit/{kind}/{place}/{edit}", [68, 54], {"source": kind, "place": place, "edit": edit},
                                  sheets_for(names), [create("p1", source(kind), dest, spec_of("row1"))] + steps + [{"op": "refresh"}],
                                  split=1, table=table if kind == "table" else None))
    # 2. value number format of an Excel-made pivot x edit
    for kind in ("range", "table"):
        for fname, code, show in (("fixed2", "0.00", None), ("percent_total", "0.00%", "percent_of_total")):
            for edit in ("value", "reorder"):
                spec = spec_of("row1")
                spec["values"][0]["number_format"] = code
                if show:
                    spec["values"][0]["show_as"] = show
                cases.append(case(f"excel/format/{kind}/{fname}/{edit}", [65], {"source": kind, "format": code, "edit": edit},
                                  sheets_for(["Main"]), [create("p1", source(kind), PLACES["same"][2], spec)] + edits[edit] + [{"op": "refresh"}],
                                  split=1, table=table if kind == "table" else None))
    # 3. manual cell format on an Excel-made pivot x edit
    for kind in ("range", "table"):
        for cell in ("G4", "H5"):
            for edit in ("value", "reorder"):
                cases.append(case(f"excel/manual/{kind}/{cell}/{edit}", [66], {"source": kind, "cell": cell, "edit": edit},
                                  sheets_for(["Main"]),
                                  [create("p1", source(kind), PLACES["same"][2], spec_of("row1")), {"op": "format", "sheet": "Main", "cell": cell}] +
                                  edits[edit] + [{"op": "refresh"}], split=2, table=table if kind == "table" else None))
    # 4. a second value field added to an Excel-made pivot
    for kind in ("range", "table"):
        for layout in ("row1", "row1_col1"):
            wider = spec_of(layout)
            wider["values"].append(val("수량"))
            cases.append(case(f"excel/second_value/{kind}/{layout}", [67], {"source": kind, "layout": layout},
                              sheets_for(["Main"]),
                              [create("p1", source(kind), PLACES["same"][2], spec_of(layout)), {"op": "spec", "label": "p1", "spec": wider}],
                              split=1, table=table if kind == "table" else None))
    return cases


# ---------------------------------------------------------------- Excel side

def R(fn, tries=100):
    for _ in range(tries):
        try:
            return fn()
        except pythoncom.com_error as e:
            if e.args and e.args[0] == RPC_BUSY:
                time.sleep(0.2)
                continue
            raise
    raise RuntimeError("Excel stayed busy")


def com_message(e):
    try:
        return str(e.args[2][2])
    except Exception:
        return str(e)


def put(ws, addr, value):
    cell = ws.Range(addr)
    if value is None:
        cell.ClearContents()
    elif isinstance(value, str) and value.startswith("="):
        cell.Formula = value
    elif isinstance(value, str):
        cell.Value = value
        if cell.Value != value:
            raise ValueError(f"Excel did not keep {addr}={value!r} as text")
    else:
        cell.Value = value


def all_pivots(wb):
    out = []
    for ws in wb.Worksheets:
        for i in range(1, ws.PivotTables().Count + 1):
            out.append(ws.PivotTables(i))
    return out


def find_pivot(wb, name):
    for pt in all_pivots(wb):
        if pt.Name == name:
            return pt
    raise KeyError(name)


def check_layout(pt, spec, where):
    """The oracle's self-check: the pivot Excel holds is the one the case asked for."""
    values_field = pt.DataPivotField.Name  # the Σ values field that Excel adds for two or more value fields
    rows = [pt.RowFields(i).SourceName for i in range(1, pt.RowFields.Count + 1) if pt.RowFields(i).Name != values_field]
    cols = [pt.ColumnFields(i).SourceName for i in range(1, pt.ColumnFields.Count + 1) if pt.ColumnFields(i).Name != values_field]
    datas = [pt.DataFields(i) for i in range(1, pt.DataFields.Count + 1)]
    want_cols = list(spec.get("columns", []))
    assert rows == spec["rows"], f"{where}: rows {rows} != {spec['rows']}"
    assert cols == want_cols, f"{where}: columns {cols} != {want_cols}"
    assert len(datas) == len(spec["values"]), f"{where}: {len(datas)} value fields"
    for df, v in zip(datas, spec["values"]):
        assert df.SourceName == v["field"], f"{where}: value field {df.SourceName} != {v['field']}"
        assert df.Function == FUNCTION[v["function"]], f"{where}: function {df.Function} for {v}"
        want_calc = PERCENT_OF_TOTAL if v.get("show_as") == "percent_of_total" else -4143  # xlNoAdditionalCalculation
        assert df.Calculation == want_calc, f"{where}: calculation {df.Calculation} for {v}"
        if v.get("number_format"):
            assert df.NumberFormat == v["number_format"], f"{where}: number format {df.NumberFormat!r} for {v}"


def apply_spec(pt, spec, fresh):
    if not fresh:
        values_field = pt.DataPivotField.Name
        for i in range(pt.RowFields.Count, 0, -1):
            f = pt.RowFields(i)
            if f.SourceName not in spec["rows"] and f.Name != values_field:
                f.Orientation = HIDDEN
        for i in range(pt.ColumnFields.Count, 0, -1):
            f = pt.ColumnFields(i)
            if f.SourceName not in spec.get("columns", []) and f.Name != values_field:
                f.Orientation = HIDDEN
    for i, name in enumerate(spec["rows"], start=1):
        f = pt.PivotFields(name)
        f.Orientation = ROW
        f.Position = i
    for i, name in enumerate(spec.get("columns", []), start=1):
        f = pt.PivotFields(name)
        f.Orientation = COLUMN
        f.Position = i
    have = []
    for i in range(1, pt.DataFields.Count + 1):
        df = pt.DataFields(i)
        have.append((df.SourceName, df.Function))
    for v in spec["values"]:
        if (v["field"], FUNCTION[v["function"]]) in have:
            continue
        df = pt.AddDataField(pt.PivotFields(v["field"]))
        df.Function = FUNCTION[v["function"]]
        if v.get("show_as") == "percent_of_total":
            df.Calculation = PERCENT_OF_TOTAL
        if v.get("number_format"):
            df.NumberFormat = v["number_format"]


def do_step(xl, wb, step, names):
    op = step["op"]
    if op == "create":
        s = step["source"]
        data = s["table"] if "table" in s else wb.Worksheets(s["sheet"]).Range(s["range"])
        d = step["dest"]
        if d.get("new_sheet"):
            # 삽입 > 피벗 테이블 > 새 워크시트 inserts the sheet before the active sheet, the one holding the selected data.
            before = wb.Worksheets(s.get("sheet") or "Main")
            before.Activate()
            target = wb.Sheets.Add(Before=before).Range(d["cell"])
        else:
            target = wb.Worksheets(d["sheet"]).Range(d["cell"])
        pc = wb.PivotCaches().Create(1, data, 6)
        pt = pc.CreatePivotTable(target, step["name"] or None, True, 6)
        names[step["label"]] = pt.Name
        apply_spec(pt, step["spec"], True)
        check_layout(pt, step["spec"], step["label"])
        want_source = s["table"] if "table" in s else None
        if want_source:
            assert pt.SourceData == want_source, f"source {pt.SourceData}"
    elif op == "spec":
        pt = find_pivot(wb, names[step["label"]])
        apply_spec(pt, step["spec"], False)
        check_layout(pt, step["spec"], step["label"])
    elif op == "set":
        put(wb.Worksheets(step["sheet"]), step["cell"], step["value"])
    elif op in ("insert_rows", "delete_rows"):
        rows = wb.Worksheets(step["sheet"]).Rows(f"{step['row']}:{step['row'] + step['count'] - 1}")
        rows.Insert() if op == "insert_rows" else rows.Delete()
    elif op == "resize_table":
        for ws in wb.Worksheets:
            for i in range(1, ws.ListObjects.Count + 1):
                lo = ws.ListObjects(i)
                if lo.Name == step["name"]:
                    lo.Resize(ws.Range(step["range"]))
                    assert lo.Range.Address.replace("$", "") == step["range"], lo.Range.Address
                    return "ok"
        raise KeyError(step["name"])
    elif op == "format":
        cell = wb.Worksheets(step["sheet"]).Range(step["cell"])
        cell.Interior.Color = 255  # BGR: red
        cell.Font.Bold = True
    elif op == "refresh":
        errors = []
        for pt in all_pivots(wb):
            try:
                pt.RefreshTable()
            except pythoncom.com_error as e:
                errors.append(f"{pt.Name}: {com_message(e)}")
        if errors:
            raise RuntimeError("; ".join(errors))
    else:
        raise ValueError(op)
    return "ok"


def build(xl, c):
    wb = xl.Workbooks.Add()
    names = c["order"]
    while wb.Worksheets.Count < len(names):
        wb.Worksheets.Add(After=wb.Worksheets(wb.Worksheets.Count))
    while wb.Worksheets.Count > len(names):
        wb.Worksheets(wb.Worksheets.Count).Delete()
    for i, name in enumerate(names, start=1):
        wb.Worksheets(i).Name = name
    for name, cells in c["sheets"].items():
        ws = wb.Worksheets(name)
        for addr, value in cells.items():
            put(ws, addr, value)
    if c.get("table"):
        t = c["table"]
        ws = wb.Worksheets(t["sheet"])
        lo = ws.ListObjects.Add(1, ws.Range(t["range"]), None, 1)
        lo.Name = t["name"]
    return wb


# ---------------------------------------------------------------- saved-file reading (mirrored in excel_pivot.rs)

def part_path(base, target):
    if target.startswith("/"):
        return target.lstrip("/")
    return posixpath.normpath(posixpath.join(posixpath.dirname(base), target))


def rels(z, part):
    rp = posixpath.join(posixpath.dirname(part), "_rels", posixpath.basename(part) + ".rels")
    if rp not in z.namelist():
        return {}
    return {r.get("Id"): (r.get("Type"), part_path(part, r.get("Target"))) for r in ET.fromstring(z.read(rp))}


def a1(addr):
    letters = "".join(ch for ch in addr if ch.isalpha())
    col = 0
    for ch in letters:
        col = col * 26 + ord(ch) - 64
    return int(addr[len(letters):]), col


def inside(ref, addr):
    a, b = (ref.split(":") + [ref])[:2]
    (r1, c1), (r2, c2), (r, c) = a1(a), a1(b), a1(addr)
    return r1 <= r <= r2 and c1 <= c <= c2


def read_saved(path, order, labels):
    """Observation of a saved workbook, keyed the way the replay keys the product's file."""
    with zipfile.ZipFile(path) as z:
        strings = []
        if "xl/sharedStrings.xml" in z.namelist():
            for si in ET.fromstring(z.read("xl/sharedStrings.xml")).findall("m:si", NS):
                strings.append("".join(t.text or "" for t in si.iter(f"{{{M}}}t")))
        styles = ET.fromstring(z.read("xl/styles.xml"))
        custom = {int(n.get("numFmtId")): n.get("formatCode") for n in styles.iter(f"{{{M}}}numFmt")}

        def code(fid):
            fid = int(fid or 0)
            return custom.get(fid) or BUILTIN.get(fid) or f"builtin:{fid}"

        fills = []
        for f in styles.find("m:fills", NS):
            fg = f.find("m:patternFill/m:fgColor", NS)
            fills.append(fg.get("rgb") if fg is not None else None)
        fonts = []
        for f in styles.find("m:fonts", NS):
            b = f.find("m:b", NS)
            fonts.append(b is not None and b.get("val", "1") not in ("0", "false"))
        xfs = list(styles.find("m:cellXfs", NS))

        book = ET.fromstring(z.read("xl/workbook.xml"))
        brels = rels(z, "xl/workbook.xml")
        caches = {}
        pc_list = book.find("m:pivotCaches", NS)
        for pc in (pc_list if pc_list is not None else []):
            caches[pc.get("cacheId")] = brels[pc.get(R_ID)][1]
        sheets = []
        for s in book.find("m:sheets", NS):
            sheets.append((s.get("name"), brels[s.get(R_ID)][1]))
        # Pivot tables first: a sheet that is not one of the case's sheets is named after the label of its pivot.
        pivots, alias = {}, {}
        by_name = {v: k for k, v in labels.items()}
        for name, part in sheets:
            for rid, (typ, target) in rels(z, part).items():
                if typ != PIVOT_REL:
                    continue
                root = ET.fromstring(z.read(target))
                loc = root.find("m:location", NS)
                pname = root.get("name")
                label = by_name.get(pname, "?" + pname)
                cache = ET.fromstring(z.read(caches[root.get("cacheId")]))
                fields = [f.get("name") for f in cache.find("m:cacheFields", NS)]
                ws_src = cache.find("m:cacheSource/m:worksheetSource", NS)
                field_name = lambda x: "Σ" if int(x) == -2 else fields[int(x)]
                rf, cf, df = root.find("m:rowFields", NS), root.find("m:colFields", NS), root.find("m:dataFields", NS)
                pivots[label] = {
                    "name": pname, "sheet": name, "ref": loc.get("ref"),
                    "first": [int(loc.get(k, "0")) for k in ("firstHeaderRow", "firstDataRow", "firstDataCol")],
                    "rows": [field_name(f.get("x")) for f in rf] if rf is not None else [],
                    "cols": [field_name(f.get("x")) for f in cf] if cf is not None else [],
                    "data": [{"name": d.get("name"), "field": fields[int(d.get("fld"))], "subtotal": d.get("subtotal", "sum"),
                              "show": d.get("showDataAs", "normal"), "fmt": code(d.get("numFmtId")) if d.get("numFmtId") else None}
                             for d in df] if df is not None else [],
                    "source": {k: ws_src.get(k) for k in ("sheet", "ref", "name") if ws_src.get(k) is not None},
                }
                if name not in order:
                    alias[name] = "@" + label
        cells, formats, manual = {}, {}, {}
        for name, part in sheets:
            key = alias.get(name, name)
            refs = [p["ref"] for p in pivots.values() if p["sheet"] == name]
            root = ET.fromstring(z.read(part))
            for c in root.iter(f"{{{M}}}c"):
                addr = c.get("r")
                f, v = c.find("m:f", NS), c.find("m:v", NS)
                t = c.get("t", "n")
                value = v.text if v is not None else None
                if t == "s":
                    t, value = "str", strings[int(value)]
                elif t == "inlineStr":
                    t, value = "str", "".join(x.text or "" for x in c.iter(f"{{{M}}}t"))
                xf = xfs[int(c.get("s", "0"))]
                if (fills[int(xf.get("fillId", "0"))] or "")[-6:].upper() == RED:
                    manual[f"{key}!{addr}"] = fonts[int(xf.get("fontId", "0"))]
                if f is None and value is None:
                    continue
                cell = {"t": t, "v": value}
                if f is not None:
                    cell["f"] = f.text or ""
                cells[f"{key}!{addr}"] = cell
                if t == "n" and value is not None and any(inside(r, addr) for r in refs):
                    formats[f"{key}!{addr}"] = code(xf.get("numFmtId"))
        for p in pivots.values():
            p["sheet"] = alias.get(p["sheet"], p["sheet"])
        new_sheets = {alias[n]: {"name": n, "index": i} for i, (n, _) in enumerate(sheets) if n in alias}
        return {"cells": cells, "formats": formats, "manual": manual, "pivots": pivots, "new_sheets": new_sheets}


def measure(xl, c, scratch):
    wb = build(xl, c)
    labels, outcomes, result = {}, [], {}
    try:
        for i, step in enumerate(c["steps"]):
            if c["split"] and i == c["split"]:
                base = os.path.join(scratch, "base.xlsx")
                if os.path.exists(base):
                    os.remove(base)
                wb.SaveAs(base, 51)
                with open(base, "rb") as f:
                    result["base"] = base64.b64encode(f.read()).decode("ascii")
                result["base_labels"] = dict(labels)
            try:
                outcomes.append(do_step(xl, wb, step, labels))
            except (pythoncom.com_error, RuntimeError) as e:
                # Only Excel's own refusals (with its exception text) are results; a failed COM call of this script is not.
                if isinstance(e, pythoncom.com_error) and not (len(e.args) > 2 and e.args[2] and e.args[2][1] == "Microsoft Excel"):
                    raise
                outcomes.append("error: " + (com_message(e) if isinstance(e, pythoncom.com_error) else str(e)))
            if i < (c["split"] or 0) and outcomes[-1] != "ok":
                raise RuntimeError(f"{c['id']}: base step {i} failed: {outcomes[-1]}")
        xl.CalculateFull()
        path = os.path.join(scratch, "case.xlsx")
        if os.path.exists(path):
            os.remove(path)
        wb.SaveAs(path, 51)
        result.update(read_saved(path, c["order"], labels))
        result["steps"] = outcomes
        result["labels"] = labels
        # Self-check: every pivot Excel reports through COM is in the saved file, and nothing else is.
        com = sorted(pt.Name for pt in all_pivots(wb))
        saved = sorted(p["name"] for p in result["pivots"].values())
        assert com == saved, f"{c['id']}: COM pivots {com}, saved {saved}"
        assert all(not k.startswith("?") for k in result["pivots"]), f"{c['id']}: unlabelled pivot {list(result['pivots'])}"
        if c["split"]:
            base_obs = read_base(result["base"], c["order"], result["base_labels"], scratch)
            for label, step in ((s["label"], s) for s in c["steps"][:c["split"]] if s["op"] == "create"):
                p = base_obs["pivots"][label]
                if "table" in step["source"]:
                    assert p["source"] == {"name": step["source"]["table"]}, f"{c['id']}: base source {p['source']}"
                else:
                    assert p["source"] == {"sheet": step["source"]["sheet"], "ref": step["source"]["range"]}, f"{c['id']}: base source {p['source']}"
                assert [x for x in p["cols"] if x != "Σ"] == step["spec"]["columns"] and p["rows"] == step["spec"]["rows"]
                for d, v in zip(p["data"], step["spec"]["values"]):
                    assert d["field"] == v["field"] and d["subtotal"] == (SUBTOTAL[v["function"]] or "sum")
                    assert d["fmt"] == v.get("number_format"), f"{c['id']}: base value format {d['fmt']}"
        return result
    finally:
        wb.Close(False)


def read_base(b64, order, labels, scratch):
    path = os.path.join(scratch, "base_check.xlsx")
    with open(path, "wb") as f:
        f.write(base64.b64decode(b64))
    return read_saved(path, order, labels)


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else "docs/office/excel-pivot.jsonl"
    only = sys.argv[2] if len(sys.argv) > 2 else None
    cases = create_cases() + excel_cases()
    ids = [c["id"] for c in cases]
    assert len(ids) == len(set(ids)), "duplicate case id"
    if only:
        cases = [c for c in cases if only in c["id"]]
    pythoncom.CoInitialize()
    xl = wc.DispatchEx("Excel.Application")
    try:
        xl.Visible = False
        xl.DisplayAlerts = False
        meta = {"meta": {"excel": xl.Version, "build": xl.Build, "language": xl.LanguageSettings.LanguageID(2),
                         "decimal": xl.DecimalSeparator, "measured": datetime.date.today().isoformat(),
                         "generator": "tests/excel-oracle/excel_pivot.py", "cases": len(cases),
                         "display_alerts": False}}
        lines = [json.dumps(meta, ensure_ascii=False)]
        with tempfile.TemporaryDirectory() as scratch:
            for i, c in enumerate(cases, start=1):
                try:
                    c["excel"] = measure(xl, c, scratch)
                except Exception:
                    print("failed case", c["id"], flush=True)
                    raise
                lines.append(json.dumps(c, ensure_ascii=False))
                if i % 10 == 0:
                    print(f"{i}/{len(cases)}", flush=True)
    finally:
        xl.Quit()
        del xl
        pythoncom.CoUninitialize()
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines) + "\n")
    print(f"{len(cases)} cases -> {out}")


if __name__ == "__main__":
    main()
