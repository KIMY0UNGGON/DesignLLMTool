# -*- coding: utf-8 -*-
"""Measure Excel's answers for sheet structure and reference edits over crossed conditions (docs/office/excel-sheets-axes.md).

    python -I tests/excel-oracle/excel_sheets.py docs/office/excel-sheets.jsonl

Families (every expected value in the output is what this Excel saved; the Rust replay holds none):
- sheets: move every sheet to every other position, delete, insert (then type into the new sheet), rename, hide
  x 3-D references whose end points and inner sheets move, defined names, references from other sheets, and a chart
  whose series read other sheets (bugs 80, 81, 82).
- rows: insert/delete rows and columns before, inside, at the edges of and after the referenced ranges x relative,
  absolute, mixed, range, whole column/row, other-sheet and defined-name references.
- rows_table: the same edits through an Excel table with a calculated column and structured references.
- copy: Range.Copy to other places, a tile and past the sheet edge x relative, absolute, mixed, other-sheet and name
  references; paste values as the value of the copied cells.
- table: rename a header by typing or by Replace x structured references, a calculated column, a defined name, a text
  literal and a plain reference to the header; rename the table; copy on a sheet with a table (bugs 40, 41, 42).

Each case is built twice in Excel's view: the workbook is first saved before the edit and read back, and the run stops
unless Excel saved exactly the cells, names, tables and chart series the case specifies (a harness check). After the
edit the sheet order and states are checked against the operation the case names, then everything Excel saved is
recorded: sheet order and states, every cell's formula text, type and value, defined names, tables and chart series
formulas with their caches. The pre-edit snapshot is recorded too, so the replay can also build chart caches from it.

Excel runs in its own DispatchEx instance, invisible, and is quit in `finally`; the user's Excel is never touched and the
clipboard is not used (Range.Copy with a destination). Needs pywin32.
"""
import datetime
import json
import os
import sys
import tempfile
import zipfile
import xml.etree.ElementTree as ET

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from excel_axes import put  # noqa: E402

import pythoncom  # noqa: E402
import win32com.client as wc  # noqa: E402

M = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
C = "http://schemas.openxmlformats.org/drawingml/2006/chart"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
PR = "http://schemas.openxmlformats.org/package/2006/relationships"


def q(tag, ns=M):
    return "{%s}%s" % (ns, tag)


# ---------------------------------------------------------------- case generation

SHEET_ORDER = ["Pre", "Start", "O'Brien", "End", "Check"]


def sheet_book():
    sheets = {
        "Pre": {"A1": 1000, "A2": 500},
        "Start": {"A1": 10, "A2": 1, "B1": "='O''Brien'!A1*2"},
        "O'Brien": {"A1": 20, "A2": 2},
        "End": {"A1": 30, "A2": 3, "B1": "=Check!A1"},
        "Check": {
            "A1": "=SUM(Start:End!A1)",
            "A2": "=SUM('O''Brien:End'!A1)",
            "A3": "=SUM('Start:O''Brien'!A1)",
            "A4": "=Start!A1",
            "A5": "='O''Brien'!A1",
            "A6": "=End!A1",
            "A7": "=Pre!A1",
            "A8": "=SUM(Start:End!A1:A2)",
            "A9": "=SUM(Tot3D)",
            "A10": "=MidCell",
            "A11": "=COUNT(Start:End!A1)",
            "A12": "=SUM(Pre:Start!A2)",
        },
    }
    names = {"Tot3D": "Start:End!$A$1", "MidCell": "'O''Brien'!$A$1"}
    charts = [{"sheet": "Check", "series": ["'O''Brien'!$A$1:$A$2", "Start!$A$1:$A$2"]}]
    return sheets, names, charts


def sheet_cases():
    cases = []

    def case(cid, axes, ops):
        sheets, names, charts = sheet_book()
        cases.append({"id": f"sheets/{cid}", "family": "sheets", "bugs": [80, 81, 82], "axes": axes,
                      "sheets": sheets, "order": list(SHEET_ORDER), "names": names, "tables": [], "charts": charts,
                      "ops": ops})

    for sheet in SHEET_ORDER:
        for to in range(len(SHEET_ORDER)):
            if to == SHEET_ORDER.index(sheet):
                continue
            case(f"move/{sheet}/{to}", {"op": "move", "sheet": sheet, "to": to}, [{"op": "move_sheet", "sheet": sheet, "to": to}])
    for sheet in SHEET_ORDER:
        case(f"delete/{sheet}", {"op": "delete", "sheet": sheet}, [{"op": "delete_sheet", "sheet": sheet}])
    for at in range(len(SHEET_ORDER) + 1):
        case(f"insert/{at}", {"op": "insert", "at": at},
             [{"op": "insert_sheet", "name": "New", "at": at},
              {"op": "set", "sheet": "New", "cell": "A1", "text": "100"},
              {"op": "set", "sheet": "New", "cell": "A2", "text": "7"}])
    renames = {"Pre": "1st", "Start": "Begin", "O'Brien": "Mid Sheet", "End": "Fin'al", "Check": "Report"}
    for sheet, name in renames.items():
        case(f"rename/{sheet}", {"op": "rename", "sheet": sheet, "name": name}, [{"op": "rename_sheet", "sheet": sheet, "name": name}])
    for sheet in SHEET_ORDER:
        case(f"hide/{sheet}", {"op": "hide", "sheet": sheet}, [{"op": "hide_sheet", "sheet": sheet}])
    return cases


def rows_book():
    main = {"B2": 1, "B3": 2, "B4": 3, "B5": 4, "B6": 5, "C2": 10, "C3": 20, "C4": 30, "C5": 40, "C6": 50, "A10": 7,
            "H1": "=B3", "H2": "=$B$3", "H3": "=B$3", "H4": "=$B3", "H5": "=SUM(B2:B6)", "H6": "=SUM(B:B)",
            "H7": "=SUM(3:3)", "H8": "=SUM(B2:C6)", "H9": "=SUM(Data)", "H10": "=One", "H11": "=COUNT(B2:B6)",
            "H12": "=SUM(B4:B5)"}
    other = {"A1": "=Main!B3", "A2": "=SUM(Main!B2:B6)", "A3": "=Main!$B$6", "A4": "=SUM(Main!B:B)", "A5": "=SUM(Data)",
             "A6": "=SUM(Main!2:3)", "A7": "=One", "B1": 4}
    return {"Main": main, "Other": other}, {"Data": "Main!$B$2:$B$6", "One": "Main!$B$4"}


def rows_cases():
    cases = []

    def case(cid, axes, op):
        sheets, names = rows_book()
        cases.append({"id": f"rows/{cid}", "family": "rows", "bugs": [], "axes": axes, "sheets": sheets,
                      "order": ["Main", "Other"], "names": names, "tables": [], "charts": [], "ops": [op]})

    for row, count in [(1, 1), (2, 1), (3, 1), (6, 1), (7, 1), (30, 1), (3, 2)]:
        case(f"insert_rows/{row}x{count}", {"op": "insert_rows", "row": row, "count": count, "sheet": "Main"},
             {"op": "insert_rows", "sheet": "Main", "row": row, "count": count})
    for row, count in [(1, 1), (2, 1), (3, 1), (6, 1), (7, 1), (2, 5), (4, 2)]:
        case(f"delete_rows/{row}x{count}", {"op": "delete_rows", "row": row, "count": count, "sheet": "Main"},
             {"op": "delete_rows", "sheet": "Main", "row": row, "count": count})
    for column in ["A", "B", "C", "D", "H", "I"]:
        case(f"insert_columns/{column}", {"op": "insert_columns", "column": column, "sheet": "Main"},
             {"op": "insert_columns", "sheet": "Main", "column": column, "count": 1})
    for column in ["A", "B", "C", "D"]:
        case(f"delete_columns/{column}", {"op": "delete_columns", "column": column, "sheet": "Main"},
             {"op": "delete_columns", "sheet": "Main", "column": column, "count": 1})
    case("other_insert_rows/1", {"op": "insert_rows", "row": 1, "count": 1, "sheet": "Other"},
         {"op": "insert_rows", "sheet": "Other", "row": 1, "count": 1})
    case("other_delete_rows/1", {"op": "delete_rows", "row": 1, "count": 1, "sheet": "Other"},
         {"op": "delete_rows", "sheet": "Other", "row": 1, "count": 1})
    return cases


CALC_XML = "Table1[[#This Row],[Sales]]*2"
CALC_COM = "[@Sales]*2"


def table_main():
    main = {"A1": "Item", "B1": "Sales", "C1": "Double"}
    for i, (item, sales) in enumerate([("a", 10), ("b", 20), ("c", 30), ("d", 40)], start=2):
        main[f"A{i}"] = item
        main[f"B{i}"] = sales
        main[f"C{i}"] = "=" + CALC_XML
    return main


TABLE = {"sheet": "Main", "name": "Table1", "ref": "A1:C5", "calc": {"Double": {"xml": CALC_XML, "com": CALC_COM}}}


def rows_table_cases():
    cases = []

    def case(cid, axes, op):
        main = table_main()
        main.update({"E1": "=SUM(Table1[Sales])", "E2": "=Table1[[#Headers],[Sales]]", "E3": "=COUNTA(Table1[Item])",
                     "E4": "=SUM(B2:B5)", "E5": "=SUM(Table1[Double])"})
        other = {"A1": "=SUM(Table1[Sales])", "A2": "=ROWS(Table1[])", "A3": "=SUM(Main!B2:B5)"}
        cases.append({"id": f"rows_table/{cid}", "family": "rows_table", "bugs": [], "axes": axes,
                      "sheets": {"Main": main, "Other": other}, "order": ["Main", "Other"], "names": {},
                      "tables": [dict(TABLE)], "charts": [], "ops": [op]})

    for row in [1, 2, 3, 5, 6]:
        case(f"insert_rows/{row}", {"op": "insert_rows", "row": row}, {"op": "insert_rows", "sheet": "Main", "row": row, "count": 1})
    for row in [3, 5, 6]:
        case(f"delete_rows/{row}", {"op": "delete_rows", "row": row}, {"op": "delete_rows", "sheet": "Main", "row": row, "count": 1})
    for column in ["A", "B", "D"]:
        case(f"insert_columns/{column}", {"op": "insert_columns", "column": column},
             {"op": "insert_columns", "sheet": "Main", "column": column, "count": 1})
    for column in ["B", "D"]:
        case(f"delete_columns/{column}", {"op": "delete_columns", "column": column},
             {"op": "delete_columns", "sheet": "Main", "column": column, "count": 1})
    return cases


def copy_cases():
    cases = []
    main = {"B2": 1, "B3": 2, "B4": 3, "B5": 4, "B6": 5, "C2": 10, "C3": 20, "C4": 30, "C5": 40, "C6": 50,
            "E2": "=B2*2", "F2": "=$B$2+B3", "G2": "=B$2+$B3", "H2": "=Other!A1+B2", "I2": "=SUM(B2:B6)",
            "J2": "=SUM(Data)", "K2": "=Other!$A$1*2", "F8": 999, "E4": 888}
    other = {"A1": 100, "A2": 200, "B1": "=Main!E2"}
    shapes = [
        ("row_down", "E2:K2", "E4", "all"), ("row_down_right", "E2:K2", "F8", "all"), ("row_up", "E2:K2", "E1", "all"),
        ("single_off_left", "E2", "A2", "all"), ("mixed_off_left", "G2", "A3", "all"), ("single_tile", "E2", "E4:E6", "all"),
        ("pair_tile", "E2:F2", "E10:H11", "all"), ("other_sheet_down", "H2", "H20", "all"),
        ("row_down_values", "E2:K2", "E4", "values"), ("single_off_left_values", "E2", "A2", "values"),
    ]
    for name, src, dst, mode in shapes:
        cases.append({"id": f"copy/{name}", "family": "copy", "bugs": [], "axes": {"from": src, "to": dst, "mode": mode},
                      "sheets": {"Main": dict(main), "Other": dict(other)}, "order": ["Main", "Other"],
                      "names": {"Data": "Main!$B$2:$B$6"}, "tables": [], "charts": [],
                      "ops": [{"op": "copy", "sheet": "Main", "from": src, "to": dst, "mode": mode}]})
    return cases


def table_cases():
    cases = []

    def case(cid, axes, ops, bugs=(40, 41, 42)):
        main = table_main()
        main.update({"E1": "=SUM(Table1[Sales])", "E2": "=Table1[[#Headers],[Sales]]", "E3": "=SUM(Table1[[#All],[Sales]])",
                     "E4": "=COUNTA(Table1[#Headers])", "E5": '="Sales"', "E6": "=B1", "E7": "=SUM(INDEX(Tab,0,2))",
                     "E8": "=SUM(Table1[Double])", "E9": '=SUMIF(Table1[Item],"b",Table1[Sales])'})
        other = {"A1": "=SUM(Table1[Sales])", "A2": "=Table1[[#Headers],[Sales]]", "A3": "=MAX(Table1[[Sales]:[Double]])"}
        cases.append({"id": f"table/{cid}", "family": "table", "bugs": list(bugs), "axes": axes,
                      "sheets": {"Main": main, "Other": other}, "order": ["Main", "Other"],
                      "names": {"Tab": "Table1[]"}, "tables": [dict(TABLE)], "charts": [], "ops": ops})

    for text in ["Revenue", "Net Sales", "Rev'd", "Q[1]", "Item", "SALES", "2024"]:
        case(f"type/B1/{text}", {"op": "type_header", "cell": "B1", "text": text},
             [{"op": "set", "sheet": "Main", "cell": "B1", "text": text}])
    case("type/C1/Twice", {"op": "type_header", "cell": "C1", "text": "Twice"}, [{"op": "set", "sheet": "Main", "cell": "C1", "text": "Twice"}])
    case("type/A1/Name", {"op": "type_header", "cell": "A1", "text": "Name"}, [{"op": "set", "sheet": "Main", "cell": "A1", "text": "Name"}])
    for find, repl, whole in [("Sales", "Revenue", True), ("Sales", "Rev'd", True), ("ale", "ALE", False)]:
        case(f"replace/{find}/{repl}/{'whole' if whole else 'part'}", {"op": "replace", "find": find, "replace": repl, "whole": whole},
             [{"op": "replace", "sheet": "Main", "find": find, "replace": repl, "whole": whole}])
    case("rename_table/Sales2024", {"op": "rename_table", "new": "Sales2024"},
         [{"op": "rename_table", "name": "Table1", "new": "Sales2024"}], bugs=())
    case("copy/E1/G1", {"op": "copy", "from": "E1:E9", "to": "G1"},
         [{"op": "copy", "sheet": "Main", "from": "E1:E9", "to": "G1", "mode": "all"}], bugs=())
    return cases


# ---------------------------------------------------------------- Excel side

def body_cells(table):
    """The data cells of each calculated column: Excel sets them through the table, not one by one."""
    first, last = table["ref"].split(":")
    col0 = ord(first[0]) - 64
    r1, r2 = int(first[1:]), int(last[1:])
    return col0, r1, r2


def calc_addresses(case):
    out = set()
    for table in case["tables"]:
        col0, r1, r2 = body_cells(table)
        headers = [case["sheets"][table["sheet"]][f"{chr(64 + col0 + i)}{r1}"] for i in range(len(table_columns(table)))]
        for name in table["calc"]:
            col = chr(64 + col0 + headers.index(name))
            out.update(f"{table['sheet']}!{col}{r}" for r in range(r1 + 1, r2 + 1))
    return out


def table_columns(table):
    first, last = table["ref"].split(":")
    return [chr(c) for c in range(ord(first[0]), ord(last[0]) + 1)]


def build(xl, case):
    wb = xl.Workbooks.Add()
    names = case["order"]
    while wb.Worksheets.Count < len(names):
        wb.Worksheets.Add(After=wb.Worksheets(wb.Worksheets.Count))
    for i, name in enumerate(names, start=1):
        wb.Worksheets(i).Name = name
    skip = calc_addresses(case)
    # Values first, so formulas that read them are entered over a complete sheet; names before formulas that use them.
    for name in names:
        for addr, value in case["sheets"][name].items():
            if not (isinstance(value, str) and value.startswith("=")):
                put(wb.Worksheets(name), addr, value)
    for table in case["tables"]:
        ws = wb.Worksheets(table["sheet"])
        lo = ws.ListObjects.Add(1, ws.Range(table["ref"]), None, 1)
        lo.Name = table["name"]
        for col_name, formula in table["calc"].items():
            lo.ListColumns(col_name).DataBodyRange.Formula = "=" + formula["com"]
    for name, refers in case["names"].items():
        wb.Names.Add(name, "=" + refers)
    for name in names:
        for addr, value in case["sheets"][name].items():
            if isinstance(value, str) and value.startswith("=") and f"{name}!{addr}" not in skip:
                put(wb.Worksheets(name), addr, value)
    for chart in case["charts"]:
        ch = wb.Worksheets(chart["sheet"]).ChartObjects().Add(300, 10, 320, 200).Chart
        ch.ChartType = 51
        for f in chart["series"]:
            s = ch.SeriesCollection().NewSeries()
            s.Values = "=" + f
    return wb


def column_number(letters):
    n = 0
    for ch in letters:
        n = n * 26 + ord(ch) - 64
    return n


def column_letters(n):
    out = ""
    while n:
        n, r = divmod(n - 1, 26)
        out = chr(65 + r) + out
    return out


def apply_op(wb, op):
    if op["op"] == "move_sheet":
        ws = wb.Worksheets(op["sheet"])
        rest = [wb.Worksheets(i).Name for i in range(1, wb.Worksheets.Count + 1) if wb.Worksheets(i).Name != op["sheet"]]
        if op["to"] < len(rest):
            ws.Move(wb.Worksheets(rest[op["to"]]))
        else:
            # Move(After=...) by keyword or with Missing reaches Excel without Before and moves the sheet to a new workbook.
            ws.Move(pythoncom.Empty, wb.Worksheets(rest[-1]))
    elif op["op"] == "delete_sheet":
        wb.Worksheets(op["sheet"]).Delete()
    elif op["op"] == "insert_sheet":
        count = wb.Worksheets.Count
        ws = wb.Worksheets.Add(wb.Worksheets(op["at"] + 1)) if op["at"] < count else wb.Worksheets.Add(pythoncom.Empty, wb.Worksheets(count))
        ws.Name = op["name"]
    elif op["op"] == "rename_sheet":
        wb.Worksheets(op["sheet"]).Name = op["name"]
    elif op["op"] == "hide_sheet":
        wb.Worksheets(op["sheet"]).Visible = 0
    elif op["op"] == "set":
        wb.Worksheets(op["sheet"]).Range(op["cell"]).Formula = op["text"]
    elif op["op"] in ("insert_rows", "delete_rows"):
        rows = wb.Worksheets(op["sheet"]).Rows(f"{op['row']}:{op['row'] + op['count'] - 1}")
        rows.Insert() if op["op"] == "insert_rows" else rows.Delete()
    elif op["op"] in ("insert_columns", "delete_columns"):
        first = column_number(op["column"])
        cols = wb.Worksheets(op["sheet"]).Columns(f"{op['column']}:{column_letters(first + op['count'] - 1)}")
        cols.Insert() if op["op"] == "insert_columns" else cols.Delete()
    elif op["op"] == "copy":
        ws = wb.Worksheets(op["sheet"])
        src = ws.Range(op["from"])
        if op["mode"] == "all":
            src.Copy(ws.Range(op["to"]))
        elif op["mode"] == "values":
            # Paste values without the clipboard. Range.Resize(r, c) through late binding is read as Resize then Item(r, c),
            # a single cell, so the destination address is computed here.
            anchor = ws.Range(op["to"].split(":")[0])
            last = f"{column_letters(anchor.Column + src.Columns.Count - 1)}{anchor.Row + src.Rows.Count - 1}"
            dst = ws.Range(f"{op['to'].split(':')[0]}:{last}")
            dst.Value = src.Value
            if dst.Count != src.Count:
                raise AssertionError("paste-values destination has a different size")
        else:
            raise ValueError(op["mode"])
    elif op["op"] == "replace":
        ws = wb.Worksheets(op["sheet"])
        # What, Replacement, LookAt (1 whole, 2 part), SearchOrder (1 rows), MatchCase
        ws.Cells.Replace(op["find"], op["replace"], 1 if op["whole"] else 2, 1, False)
    elif op["op"] == "rename_table":
        for i in range(1, wb.Worksheets.Count + 1):
            for lo in wb.Worksheets(i).ListObjects:
                if lo.Name == op["name"]:
                    lo.Name = op["new"]
    else:
        raise ValueError(op["op"])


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
        out.append((r.get("Id"), r.get("Type").rsplit("/", 1)[-1], full))
    return out


def snapshot(path, wb):
    """Everything compared, as Excel saved it. Shared-formula children also carry the formula COM reports for them."""
    with zipfile.ZipFile(path) as z:
        strings = []
        if "xl/sharedStrings.xml" in z.namelist():
            for si in ET.fromstring(z.read("xl/sharedStrings.xml")).findall(q("si")):
                strings.append("".join(t.text or "" for t in si.iter(q("t"))))
        book = ET.fromstring(z.read("xl/workbook.xml"))
        book_rels = {rid: target for rid, _, target in rels(z, "xl/workbook.xml")}
        out = {"order": [], "states": {}, "cells": {}, "names": {}, "tables": {}, "charts": {}}
        for dn in book.iter(q("definedName")):
            key = dn.get("name") + (f"@{dn.get('localSheetId')}" if dn.get("localSheetId") is not None else "")
            if not dn.get("name").startswith("_xlnm."):
                out["names"][key] = dn.text
        for sheet in book.find(q("sheets")):
            name = sheet.get("name")
            out["order"].append(name)
            out["states"][name] = sheet.get("state", "visible")
            part = book_rels[sheet.get(q("id", R))]
            root = ET.fromstring(z.read(part))
            for c in root.iter(q("c")):
                f, v = c.find(q("f")), c.find(q("v"))
                t = c.get("t", "n")
                value = v.text if v is not None else None
                if t == "s":
                    t, value = "str", strings[int(value)]
                elif t == "inlineStr":
                    t, value = "str", "".join(x.text or "" for x in c.iter(q("t")))
                if f is None and value is None:
                    continue
                cell = {"t": t, "v": value}
                addr = f"{name}!{c.get('r')}"
                if f is not None:
                    cell["f"] = f.text or ""
                    if f.get("t") == "shared" and not f.text:
                        cell["shared"] = True
                        cell["cf"] = wb.Worksheets(name).Range(c.get("r")).Formula[1:]
                    if f.get("t") == "array":
                        cell["array"] = f.get("ref")
                out["cells"][addr] = cell
            for _, kind, target in rels(z, part):
                if kind == "table":
                    t = ET.fromstring(z.read(target))
                    cols = t.find(q("tableColumns"))
                    out["tables"][t.get("displayName")] = {
                        "sheet": name, "ref": t.get("ref"),
                        "columns": [col.get("name") for col in cols],
                        "calc": {col.get("name"): col.findtext(q("calculatedColumnFormula")) for col in cols
                                 if col.find(q("calculatedColumnFormula")) is not None},
                    }
                elif kind == "drawing":
                    series = []
                    for _, ckind, chart in rels(z, target):
                        if ckind != "chart":
                            continue
                        root_c = ET.fromstring(z.read(chart))
                        for ser in root_c.iter(q("ser", C)):
                            val = ser.find(q("val", C))
                            ref = val.find(q("numRef", C)) if val is not None else None
                            entry = {"f": None, "cache": None}
                            if ref is not None:
                                entry["f"] = ref.findtext(q("f", C))
                                cache = ref.find(q("numCache", C))
                                if cache is not None:
                                    pts = sorted((int(p.get("idx")), p.findtext(q("v", C))) for p in cache.findall(q("pt", C)))
                                    count = cache.find(q("ptCount", C))
                                    entry["cache"] = {"count": int(count.get("val")) if count is not None else None,
                                                      "pts": [[i, x] for i, x in pts]}
                            elif val is not None and val.find(q("numLit", C)) is not None:
                                lit = val.find(q("numLit", C))
                                entry["literal"] = [[int(p.get("idx")), p.findtext(q("v", C))] for p in lit.findall(q("pt", C))]
                            series.append(entry)
                    out["charts"][name] = series
        return out


def same_number(a, b):
    try:
        return abs(float(a) - float(b)) <= 1e-10 * max(abs(float(a)), abs(float(b)), 1.0)
    except (TypeError, ValueError):
        return False


def check_setup(case, before):
    """The harness check: Excel saved exactly the workbook the case specifies, so its answers are about this input."""
    problems = []
    if before["order"] != case["order"]:
        problems.append(f"order {before['order']}")
    for name, cells in case["sheets"].items():
        for addr, value in cells.items():
            got = before["cells"].get(f"{name}!{addr}")
            if got is None:
                problems.append(f"{name}!{addr} missing")
            elif isinstance(value, str) and value.startswith("="):
                if got.get("f") != value[1:]:
                    problems.append(f"{name}!{addr} formula {got.get('f')!r} != {value[1:]!r}")
            elif isinstance(value, str):
                if got["t"] != "str" or got["v"] != value:
                    problems.append(f"{name}!{addr} text {got}")
            elif got["t"] != "n" or not same_number(got["v"], value):
                problems.append(f"{name}!{addr} number {got}")
    if before["names"] != case["names"]:
        problems.append(f"names {before['names']}")
    for table in case["tables"]:
        got = before["tables"].get(table["name"])
        headers = [case["sheets"][table["sheet"]][f"{c}{table['ref'].split(':')[0][1:]}"] for c in table_columns(table)]
        want = {"sheet": table["sheet"], "ref": table["ref"], "columns": headers,
                "calc": {k: v["xml"] for k, v in table["calc"].items()}}
        if got != want:
            problems.append(f"table {got} != {want}")
    for chart in case["charts"]:
        got = [s["f"] for s in before["charts"].get(chart["sheet"], [])]
        if got != chart["series"]:
            problems.append(f"chart {got}")
    if problems:
        raise AssertionError(f"{case['id']}: Excel did not save the specified workbook: " + "; ".join(problems))


def expected_layout(case):
    order = list(case["order"])
    states = {n: "visible" for n in order}
    for op in case["ops"]:
        if op["op"] == "move_sheet":
            order.remove(op["sheet"])
            order.insert(op["to"], op["sheet"])
        elif op["op"] == "delete_sheet":
            order.remove(op["sheet"])
            del states[op["sheet"]]
        elif op["op"] == "insert_sheet":
            order.insert(op["at"], op["name"])
            states[op["name"]] = "visible"
        elif op["op"] == "rename_sheet":
            order[order.index(op["sheet"])] = op["name"]
            states[op["name"]] = states.pop(op["sheet"])
        elif op["op"] == "hide_sheet":
            states[op["sheet"]] = "hidden"
    return order, states


def measure(xl, case, scratch):
    wb = build(xl, case)
    try:
        xl.CalculateFull()
        path = os.path.join(scratch, "before.xlsx")
        if os.path.exists(path):
            os.remove(path)
        wb.SaveAs(path, 51)
        before = snapshot(path, wb)
        check_setup(case, before)
        result = {"before": before}
        try:
            for op in case["ops"]:
                apply_op(wb, op)
        except pythoncom.com_error as e:
            result["error"] = str(e.excepinfo[2] if e.excepinfo else e)
            return result
        xl.CalculateFull()
        path = os.path.join(scratch, "after.xlsx")
        if os.path.exists(path):
            os.remove(path)
        wb.SaveAs(path, 51)
        after = snapshot(path, wb)
        order, states = expected_layout(case)
        if after["order"] != order or after["states"] != states:
            raise AssertionError(f"{case['id']}: Excel applied a different sheet operation: {after['order']} {after['states']}")
        result["after"] = after
        return result
    finally:
        wb.Close(False)


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else "docs/office/excel-sheets.jsonl"
    only = sys.argv[2] if len(sys.argv) > 2 else None
    cases = sheet_cases() + rows_cases() + rows_table_cases() + copy_cases() + table_cases()
    if only:
        cases = [c for c in cases if c["id"].startswith(only)]
    ids = [c["id"] for c in cases]
    assert len(ids) == len(set(ids)), "duplicate case id"
    pythoncom.CoInitialize()
    xl = wc.DispatchEx("Excel.Application")
    try:
        xl.Visible = False
        xl.DisplayAlerts = False
        xl.ScreenUpdating = False
        meta = {"meta": {"excel": xl.Version, "build": xl.Build, "language": xl.LanguageSettings.LanguageID(2),
                         "decimal": xl.DecimalSeparator, "measured": datetime.date.today().isoformat(),
                         "generator": "tests/excel-oracle/excel_sheets.py", "cases": len(cases)}}
        lines = [json.dumps(meta, ensure_ascii=False)]
        with tempfile.TemporaryDirectory() as scratch:
            for i, case in enumerate(cases, start=1):
                case["date1904"] = False
                try:
                    case["excel"] = measure(xl, case, scratch)
                except Exception:
                    print("failed case", case["id"], flush=True)
                    raise
                lines.append(json.dumps(case, ensure_ascii=False))
                if i % 20 == 0:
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
