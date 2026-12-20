# -*- coding: utf-8 -*-
"""Measure Excel's answers for the data tools under crossed conditions (docs/office/excel-test-method.md).

    python -I tests/excel-oracle/excel_data_tools.py docs/office/excel-data-tools.jsonl

Families (each case also carries the product operation in `ops`, the same edit written for DesignLLMTool):
- sort: value set x ascending/descending x header x Sort op variant (SortRange, SortRangeKeys, match case), plus
  two-key sorts. Truth: every cell of the range (type, value, formula, number format) after Range.Sort.
- dedup: value set (number formats, types, errors, blank vs empty string) x first-occurrence order x one/two key
  columns x header. Truth: the cells of the range after Range.RemoveDuplicates.
- filter: hidden-row mode (manual, AutoFilter without criteria, criteria on text/number columns, both) x path (state
  read from the file, or built with the product's filter ops). Truth: SUBTOTAL/AGGREGATE results (codes 1-11 and
  101-111, options 0-7, inside / adjacent / far columns, nested aggregates) and the hidden rows.
- text_to_columns: date token x delimiter x column date order, and split rules x delimiter x consecutive x qualifier.
  Truth: the split cells (type, value, number format).
- replace: find/replace pair x look in formulas/values x entire cell x match case over mixed cells, and a table header.
- unsupported: Excel options the product's edits cannot express (left-to-right sort, MatchByte);
  `ops` is null and the replay records them as unsupported.
  Truth: the cells (formula text, type, value) after Range.Replace; the table column name for the header case.

The oracle checks its own setup: each input cell is read back from a save before the edit and must have the kind the
case asked for; the filter's hidden rows must be those the mode asks for; the look-in option Replace uses is checked on a
canary workbook before each replace; Text to Columns keeps a Text-format canary column; a family whose results do not
depend on the axis that should change them fails the run.

Excel runs in its own DispatchEx instance, invisible, and is quit in `finally`; the user's Excel is never touched.
"""
import datetime
import json
import os
import re
import sys
import tempfile
import zipfile
import xml.etree.ElementTree as ET

import pythoncom
import win32com.client as wc

NS = {"m": "http://schemas.openxmlformats.org/spreadsheetml/2006/main"}
M = "{%s}" % NS["m"]
REL = "{http://schemas.openxmlformats.org/officeDocument/2006/relationships}id"
XL_VALUES, XL_FORMULAS = -4163, -4123
BUILTIN = {"General": 0, "0": 1, "0.00": 2, "#,##0": 3, "#,##0.00": 4, "0%": 9, "0.00%": 10, "0.00E+00": 11,
           "# ?/?": 12, "# ??/??": 13, "@": 49}


def n(v, fmt=None):
    return {"k": "n", "v": v, **({"fmt": fmt} if fmt else {})}


def s(v, fmt=None):
    return {"k": "s", "v": v, **({"fmt": fmt} if fmt else {})}


def t(v):  # text that Excel would otherwise convert: stored with the Text format
    return {"k": "s", "v": v, "fmt": "@"}


def b(v):
    return {"k": "b", "v": v}


def e(v):
    return {"k": "e", "v": v}


def f(v):
    return {"k": "f", "v": v}


ES = {"k": "es", "v": ""}
BLANK = None


def col(i):
    out = ""
    while i:
        i, r = divmod(i - 1, 26)
        out = chr(65 + r) + out
    return out


# ---------------------------------------------------------------- case generation

SORT_SETS = {
    "mixed": [n(2), t("10"), s("b"), s("B"), b(True), b(False), t("#DIV/0!"), f("=1/0"), e("#N/A"), BLANK, n(-1),
              t("2"), n(10), s("a"), ES],
    "errors": [f("=1/0"), e("#N/A"), t("#N/A"), f("=NA()"), n(1), BLANK, t("#REF!"), e("#DIV/0!"), s("x"), b(False)],
    "numtext": [n(2), t("2"), n(10), t("10"), t("1e1"), n(-1), t("-1"), t(" 2"), n(0.5), t("0.5"), s("A2"), s("a10")],
}


def sort_layout(values, header, groups):
    first = 2 if header else 1
    cells, ids = {}, []
    if header:
        cells.update({"A1": s("Group"), "B1": s("Value"), "C1": s("Id"), "D1": s("Same"), "E1": s("Next")})
    last = first + len(values) - 1
    for i, v in enumerate(values):
        r = first + i
        rid = f"R{i + 1:02d}"
        ids.append(rid)
        cells[f"A{r}"] = s(groups[i % len(groups)])
        if v is not None:
            cells[f"B{r}"] = v
        cells[f"C{r}"] = s(rid)
        cells[f"D{r}"] = f(f'=C{r}&"+"')
        cells[f"E{r}"] = f(f"=C{r + 1}")
    cells["H1"] = n(777)
    cells["H2"] = f(f'=COUNTIF(B{first}:B{last},">0")')
    return cells, f"A1:E{last}", first, last, ids


def sort_cases():
    cases = []
    for name, values in SORT_SETS.items():
        for header in (True, False):
            for desc in (False, True):
                for variant in ("sort_range", "keys", "keys_case"):
                    cells, rng, first, last, ids = sort_layout(values, header, ["x"])
                    if variant == "sort_range":
                        op = {"action": "sort_range", "range": rng, "key_column": 2, "descending": desc, "header": header}
                    else:
                        op = {"action": "sort_range_keys", "range": rng, "keys": [{"column": 2, "descending": desc}],
                              "header": header, "match_case": variant == "keys_case"}
                    cases.append({
                        "id": f"sort/{name}/{'header' if header else 'noheader'}/{'desc' if desc else 'asc'}/{variant}",
                        "family": "sort", "bugs": [79],
                        "axes": {"set": name, "header": header, "descending": desc, "op": variant},
                        "cells": cells, "read": cells_in(rng) + ["H1", "H2"], "outside": ["H1"], "ids": ids,
                        "excel_op": {"range": rng, "keys": [["B", desc]], "header": header,
                                     "match_case": variant == "keys_case"},
                        "ops": [[op]],
                    })
        # two keys: Group (x / X / y) then Value
        for desc1 in (False, True):
            for desc2 in (False, True):
                for match_case in (False, True):
                    cells, rng, first, last, ids = sort_layout(values, True, ["x", "X", "y"])
                    op = {"action": "sort_range_keys", "range": rng,
                          "keys": [{"column": 1, "descending": desc1}, {"column": 2, "descending": desc2}],
                          "header": True, "match_case": match_case}
                    tag = f"{'desc' if desc1 else 'asc'}-{'desc' if desc2 else 'asc'}"
                    cases.append({
                        "id": f"sort/{name}/two_keys/{tag}/{'case' if match_case else 'nocase'}",
                        "family": "sort", "bugs": [79],
                        "axes": {"set": name, "header": True, "keys": tag, "match_case": match_case},
                        "cells": cells, "read": cells_in(rng) + ["H1", "H2"], "outside": ["H1"], "ids": ids,
                        "excel_op": {"range": rng, "keys": [["A", desc1], ["B", desc2]], "header": True,
                                     "match_case": match_case},
                        "ops": [[op]],
                    })
    return cases


DEDUP_SETS = {
    "dates": [n(45292, "yyyy-mm-dd"), n(45292, "0"), t("2024-01-01"), n(45292.5, "yyyy-mm-dd"), n(45292.5, "0.0"),
              n(45292), n(45292, "yyyy-mm-dd"), n(45293, "yyyy-mm-dd")],
    "decimals": [n(1.234, "0.0"), n(1.23, "0.0"), t("1.2"), n(1.2), n(1.2, "0.00"), n(1.25, "0.0"), n(1.234, "0.0")],
    "types": [n(1), t("1"), b(True), t("TRUE"), n(0), BLANK, ES, s("a"), s("A"), f("=1/0"), e("#DIV/0!"),
              t("#DIV/0!"), f('=""'), n(1), BLANK],
}


def dedup_cases():
    cases = []
    seconds = ["x", "X", "y"]
    for name, base in DEDUP_SETS.items():
        for order in ("forward", "reverse"):
            values = list(base) if order == "forward" else list(reversed(base))
            for columns in ([1], [1, 2]):
                for header in (True, False):
                    first = 2 if header else 1
                    cells, ids = {}, []
                    if header:
                        cells.update({"A1": s("Key"), "B1": s("Key2"), "C1": s("Id"), "D1": s("Same")})
                    rows = [(v, s(seconds[i % 3])) for i, v in enumerate(values)]
                    # control rows: equal on column A, clearly different on column B
                    rows += [(n(777), s("ctl1")), (n(777), s("ctl2"))]
                    for i, (a, k2) in enumerate(rows):
                        r = first + i
                        rid = f"R{i + 1:02d}"
                        ids.append(rid)
                        if a is not None:
                            cells[f"A{r}"] = a
                        cells[f"B{r}"] = k2
                        cells[f"C{r}"] = s(rid)
                        cells[f"D{r}"] = f(f'=C{r}&"+"')
                    last = first + len(rows) - 1
                    rng = f"A1:D{last}"
                    cells["F1"] = f(f"=COUNTA(C1:C{last})")
                    cells["H1"] = s("keep")
                    cases.append({
                        "id": f"dedup/{name}/{order}/{'cols' + ''.join(map(str, columns))}/{'header' if header else 'noheader'}",
                        "family": "dedup", "bugs": [78],
                        "axes": {"set": name, "order": order, "columns": columns, "header": header},
                        "cells": cells, "read": cells_in(rng) + ["F1", "H1"], "outside": ["H1"], "ids": ids,
                        "excel_op": {"range": rng, "columns": columns, "header": header},
                        "ops": [[{"action": "remove_duplicates", "range": rng, "columns": columns, "header": header}]],
                    })
    return cases


def filter_formulas():
    out = []
    for code in list(range(1, 12)) + list(range(101, 112)):
        out += [f"=SUBTOTAL({code},B2:B7)", f"=SUBTOTAL({code},C2:C7)"]
    out += ["=SUBTOTAL(9,E2:E7)", "=SUBTOTAL(109,E2:E7)", "=SUBTOTAL(9,B2:B7,C2:C7)", "=SUBTOTAL(109,B2:C7)"]
    for fn in range(1, 12):
        for opt in (0, 1, 4, 5):
            out.append(f"=AGGREGATE({fn},{opt},B2:B7)")
    for opt in range(8):
        out.append(f"=AGGREGATE(9,{opt},C2:C7)")
    out += ["=SUBTOTAL(9,B2:B10)", "=SUBTOTAL(109,B2:B10)", "=SUBTOTAL(9,B10)", "=SUBTOTAL(9,B9)",
            "=AGGREGATE(9,0,B2:B10)", "=AGGREGATE(9,4,B2:B10)", "=AGGREGATE(9,5,B2:B10)", "=AGGREGATE(9,0,B10)",
            "=AGGREGATE(9,4,B9:B10)", "=IF(SUBTOTAL(9,B2:B10)>200,1,0)", "=SUBTOTAL(9,B2:B7)+SUBTOTAL(109,C2:C7)"]
    return out


FILTER_MODES = {
    # name: (autofilter on, criteria [(column 0-based, kind)], manual hidden rows)
    "none": (False, [], []),
    "manual": (False, [], [3, 6]),
    "af_only": (True, [], []),
    "af_manual": (True, [], [3, 6]),
    "filter_text": (True, [(0, "keep")], []),
    "filter_number": (True, [(1, "gt25")], []),
    "filter_two_columns": (True, [(0, "keep"), (1, "gt25")], []),
    "filter_manual": (True, [(0, "keep")], [4]),
}


def filter_cases():
    base = {"A1": s("Group"), "B1": s("Amount"), "C1": s("Adj"), "E1": s("Far")}
    for r in range(2, 8):
        base[f"A{r}"] = s("Keep" if r % 2 == 0 else "Drop")
        base[f"B{r}"] = n((r - 1) * 10)
        base[f"C{r}"] = n(r - 1)
        base[f"E{r}"] = n((r - 1) * 100)
    base["B9"] = f("=SUBTOTAL(9,B2:B7)")
    base["B10"] = f("=AGGREGATE(9,4,B2:B7)")
    formulas = filter_formulas()
    cells = dict(base)
    read = []
    for i, formula in enumerate(formulas):
        addr = f"H{12 + i}"
        cells[addr] = f(formula)
        read.append(addr)
    read += ["B9", "B10"]
    cases = []
    for mode, (af, criteria, manual) in FILTER_MODES.items():
        for path in ("file", "ops"):
            if path == "ops" and mode == "none":
                continue
            ops = []
            if af:
                ops.append({"action": "set_auto_filter", "range": "A1:B7", "enabled": True})
            for column, kind in criteria:
                crit = ({"kind": "values", "values": ["Keep"], "blanks": False} if kind == "keep" else
                        {"kind": "custom", "first": {"operator": "greater_than", "value": "25"}})
                ops.append({"action": "apply_filter", "range": "A1:B7", "column": column, "criteria": crit})
            for r in manual:
                ops.append({"action": "set_rows_hidden", "row": r - 1, "count": 1, "hidden": True})
            cases.append({
                "id": f"filter/{mode}/{path}", "family": "filter", "bugs": [87, 88, 89, 90],
                "axes": {"mode": mode, "path": path, "autofilter": af, "criteria": [k for _, k in criteria],
                         "manual": manual},
                "cells": dict(cells), "read": list(read), "outside": ["E2", "E7"],
                "excel_op": {"autofilter": af, "criteria": criteria, "manual": manual},
                "ops": [ops] if path == "ops" else [],
            })
    return cases


TTC_FORMATS = {"general": 1, "text": 2, "mdy": 3, "dmy": 4, "ymd": 5, "myd": 6, "dym": 7, "ydm": 8}
DATE_TOKENS = ["2026/5", "5/2026", "13/5/2026", "5/13/2026", "2026/5/13", "2026/13/5", "26/5/13", "5/13",
               "2024/2/29", "29/2/2024", "2026-05-13", "13.5.2026"]
DELIMS = {"comma": ",", "semicolon": ";", "space": " ", "other": "|"}
SPLIT_TEMPLATES = ["a{d}b{d}c", "a{d}{d}b", '"a{d}b"{d}c', "z{d}'x{d}y'", "001{d}1e3{d}-5", "5-{d}1.5{d}TRUE",
                   "{d}lead", "trail{d}", "x {d} y"]


def split_spec(delim, consecutive, qualifier):
    spec = {"kind": "delimited", "tab": False, "semicolon": delim == "semicolon", "comma": delim == "comma",
            "space": delim == "space", "consecutive": consecutive}
    if delim == "other":
        spec["other"] = "|"
    if qualifier is not None:
        spec["qualifier"] = qualifier
    return spec


def ttc_cases():
    cases = []
    for delim, ch in DELIMS.items():
        for fmt in TTC_FORMATS:
            cells = {f"A{i}": s(tok + ch + "001") for i, tok in enumerate(DATE_TOKENS, start=1)}
            cells["H1"] = s("keep")
            last = len(DATE_TOKENS)
            columns = [fmt, "text"]
            cases.append({
                "id": f"ttc/date/{delim}/{fmt}", "family": "ttc", "bugs": [49],
                "axes": {"part": "date", "delimiter": delim, "format": fmt},
                "cells": cells, "read": cells_in(f"A1:D{last}") + ["H1"], "outside": ["H1"],
                "excel_op": {"range": f"A1:A{last}", "delimiter": delim, "consecutive": False, "qualifier": None,
                             "fields": [TTC_FORMATS[c] for c in columns], "canary": "B"},
                "ops": [[{"action": "text_to_columns", "range": f"A1:A{last}",
                          "split": split_spec(delim, False, None), "columns": columns}]],
            })
        for consecutive in (False, True):
            for qualifier in ('"', "'", None):
                cells = {f"A{i}": s(tpl.format(d=ch)) for i, tpl in enumerate(SPLIT_TEMPLATES, start=1)}
                cells["H1"] = s("keep")
                last = len(SPLIT_TEMPLATES)
                qname = {'"': "dq", "'": "sq", None: "none"}[qualifier]
                cases.append({
                    "id": f"ttc/split/{delim}/{'consecutive' if consecutive else 'single'}/{qname}",
                    "family": "ttc", "bugs": [49],
                    "axes": {"part": "split", "delimiter": delim, "consecutive": consecutive, "qualifier": qname},
                    "cells": cells, "read": cells_in(f"A1:E{last}") + ["H1"], "outside": ["H1"],
                    "excel_op": {"range": f"A1:A{last}", "delimiter": delim, "consecutive": consecutive,
                                 "qualifier": qualifier, "fields": [1, 1, 1, 1, 1], "canary": None},
                    "ops": [[{"action": "text_to_columns", "range": f"A1:A{last}",
                              "split": split_spec(delim, consecutive, qualifier), "columns": []}]],
                })
    return cases


REPLACE_CELLS = [s("old"), s("Old value"), s("OLD"), f('=A1&" text"'), f('="old"&"x"'), n(0.5, "0%"),
                 n(1234, "#,##0"), s("bold"), b(True), t("001"), n(123), f("=SUM(A11,1)"), s("old"), e("#N/A")]
REPLACE_PAIRS = [("old", "new"), ("old", "old"), ("OLD", "x"), ("50%", "Z"), ("1,234", "X"), ("1", "9"), ("TRUE", "no"),
                 ("#N/A", "err")]


def replace_cases():
    cases = []
    last = len(REPLACE_CELLS)
    base = {f"A{i}": v for i, v in enumerate(REPLACE_CELLS, start=1)}
    base["H1"] = s("old")
    base["H2"] = f("=A1")
    for find, repl in REPLACE_PAIRS:
        for look_in in ("formulas", "values"):
            for whole in (False, True):
                for match_case in (False, True):
                    options = {"match_case": match_case, "entire_cell": whole, "look_in": look_in, "search": "by_rows"}
                    cases.append({
                        "id": f"replace/{find}>{repl}/{look_in}/{'whole' if whole else 'part'}/{'case' if match_case else 'nocase'}",
                        "family": "replace", "bugs": [23, 24],
                        "axes": {"find": find, "replace": repl, "look_in": look_in, "entire_cell": whole,
                                 "match_case": match_case},
                        "cells": dict(base), "read": [f"A{i}" for i in range(1, last + 1)] + ["H1", "H2"],
                        "outside": ["H1"],
                        "excel_op": {"range": f"A1:A{last}", "find": find, "replace": repl, "look_in": look_in,
                                     "whole": whole, "match_case": match_case},
                        "ops": [[{"action": "replace_text", "range": f"A1:A{last}", "find": find, "replace": repl,
                                  "options": options}]],
                    })
    # bug 40: a table header; the table and the structured formula are made first, then replaced
    for look_in in ("formulas", "values"):
        for whole in (False, True):
            options = {"match_case": False, "entire_cell": whole, "look_in": look_in, "search": "by_rows"}
            cells = {"A1": s("Sales"), "B1": s("Qty"), "A2": n(10), "B2": n(1), "A3": n(20), "B3": n(2)}
            cases.append({
                "id": f"replace/table_header/{look_in}/{'whole' if whole else 'part'}",
                "family": "replace_table", "bugs": [40],
                "axes": {"find": "Sales", "replace": "Revenue", "look_in": look_in, "entire_cell": whole},
                "cells": cells, "read": ["A1", "B1", "A2", "D1"], "outside": [],
                "excel_op": {"range": "A1:B3", "find": "Sales", "replace": "Revenue", "look_in": look_in,
                             "whole": whole, "match_case": False, "table": "A1:B3", "formula": "=SUM(Table1[Sales])"},
                "ops": [[{"action": "create_table", "range": "A1:B3", "name": "Table1", "header": True}],
                        [{"set_text": "D1", "text": "=SUM(Table1[Sales])"}],
                        [{"action": "replace_text", "range": "A1:B3", "find": "Sales", "replace": "Revenue",
                          "options": options}]],
            })
    return cases


def unsupported_cases():
    """Excel options the product's edits cannot express. Excel's answer is kept; the replay records the case as unsupported."""
    cases = []
    cells = {"A1": n(3), "B1": n(1), "C1": n(2), "A2": s("c"), "B2": s("a"), "C2": s("b"), "H1": n(777)}
    cases.append({
        "id": "sort/unsupported/left_to_right", "family": "sort", "bugs": [],
        "axes": {"option": "Orientation = xlLeftToRight"},
        "cells": cells, "read": cells_in("A1:C2") + ["H1"], "outside": ["H1"], "ids": [],
        "excel_op": {"range": "A1:C2", "keys": [["1", False]], "header": False, "match_case": False, "orientation": 2},
        "ops": None,
    })
    # DataOption = xlSortTextAsNumbers is left out: in a trial run Excel's order did not change with it, so the
    # measurement could not show the option was applied (see docs/office/excel-data-tools-axes.md).
    cells = {"A1": s("\uff21\uff22"), "A2": s("AB"), "A3": s("ab"), "H1": s("AB")}
    cases.append({
        "id": "replace/unsupported/match_byte", "family": "replace", "bugs": [],
        "axes": {"option": "MatchByte = True (전자/반자 구분)"},
        "cells": cells, "read": ["A1", "A2", "A3", "H1"], "outside": ["H1"],
        "excel_op": {"range": "A1:A3", "find": "AB", "replace": "x", "look_in": "formulas", "whole": False,
                     "match_case": False, "match_byte": True},
        "ops": None,
    })
    return cases


def cells_in(rng):
    a, _, z = rng.partition(":")
    z = z or a
    def pos(x):
        m = re.match(r"([A-Z]+)(\d+)", x)
        c = 0
        for ch in m.group(1):
            c = c * 26 + ord(ch) - 64
        return int(m.group(2)), c
    (r1, c1), (r2, c2) = pos(a), pos(z)
    return [f"{col(c)}{r}" for r in range(r1, r2 + 1) for c in range(c1, c2 + 1)]


# ---------------------------------------------------------------- Excel side

def put(ws, addr, spec, scratch_cell):
    cell = ws.Range(addr)
    if spec.get("fmt"):
        cell.NumberFormat = spec["fmt"]
    k, v = spec["k"], spec["v"]
    if k == "n":
        cell.Value = v
    elif k == "s":
        cell.Value = v
        if cell.Value != v:
            raise ValueError(f"Excel did not keep {addr}={v!r} as text")
    elif k == "b":
        cell.Value = bool(v)
    elif k == "e":
        cell.Formula = v
        if cell.HasFormula:
            raise ValueError(f"{addr}: error constant became a formula")
    elif k == "f":
        cell.Formula = v
    elif k == "es":
        scratch_cell.Formula = '=""'
        scratch_cell.Copy()
        cell.PasteSpecial(-4163)
        ws.Application.CutCopyMode = False
        scratch_cell.Clear()
    else:
        raise ValueError(k)


def read_package(path):
    """Saved cells of the first sheet: addr -> {t, v, fmt}; hidden rows; autoFilter XML; table column names."""
    with zipfile.ZipFile(path) as z:
        strings = []
        if "xl/sharedStrings.xml" in z.namelist():
            for si in ET.fromstring(z.read("xl/sharedStrings.xml")).findall("m:si", NS):
                strings.append("".join(x.text or "" for x in si.iter(M + "t")))
        styles = ET.fromstring(z.read("xl/styles.xml"))
        codes = {}
        nf = styles.find("m:numFmts", NS)
        if nf is not None:
            for x in nf:
                codes[int(x.get("numFmtId"))] = x.get("formatCode")
        xfs = [int(x.get("numFmtId", "0")) for x in styles.find("m:cellXfs", NS)]
        book = ET.fromstring(z.read("xl/workbook.xml"))
        rels = {r.get("Id"): r.get("Target") for r in ET.fromstring(z.read("xl/_rels/workbook.xml.rels"))}
        first = book.find("m:sheets", NS)[0]
        target = rels[first.get(REL)].lstrip("/")
        target = target if target.startswith("xl/") else "xl/" + target
        raw = z.read(target).decode("utf-8")
        root = ET.fromstring(raw)
        cells = {}
        for c in root.iter(M + "c"):
            fe, ve = c.find("m:f", NS), c.find("m:v", NS)
            ty = c.get("t", "n")
            value = ve.text if ve is not None else None
            if ty == "s":
                ty, value = "str", strings[int(value)]
            elif ty == "inlineStr":
                ty, value = "str", "".join(x.text or "" for x in c.iter(M + "t"))
            if fe is None and ve is None and ty != "str":
                ty = "blank"
            fid = xfs[int(c.get("s", "0"))]
            cells[c.get("r")] = {"t": ty, "v": value, "fmt": fmt_name(fid, codes)}
        hidden = [int(r.get("r")) for r in root.iter(M + "row") if r.get("hidden") in ("1", "true")]
        # Either an empty element or one with children; a lazy "up to the first />" stops inside <filter .../>.
        m = re.search(r"<autoFilter\b[^>]*/>|<autoFilter\b[^>]*[^/]>.*?</autoFilter>", raw, re.S)
        autofilter = re.sub(r'\s+xr:uid="[^"]*"', "", m.group(0)) if m else None
        tables = []
        for name in sorted(z.namelist()):
            if name.startswith("xl/tables/table") and name.endswith(".xml"):
                troot = ET.fromstring(z.read(name))
                tables.append([tc.get("name") for tc in troot.iter(M + "tableColumn")])
        return cells, hidden, autofilter, tables


def fmt_name(fid, codes):
    if fid in codes:
        code = codes[fid]
        return f"#{BUILTIN[code]}" if code in BUILTIN else code
    return f"#{fid}"


def check_input(case, cells):
    """Every input cell must be stored with the kind the case asked for."""
    want = {"n": "n", "s": "str", "b": "b", "e": "e", "es": "str"}
    for addr, spec in case["cells"].items():
        got = cells.get(addr, {"t": "blank", "v": None})
        if spec["k"] == "f":
            continue
        if got["t"] != want[spec["k"]]:
            raise AssertionError(f"{case['id']} {addr}: asked {spec}, saved {got}")
        if spec["k"] in ("s", "es") and got["v"] != spec["v"]:
            raise AssertionError(f"{case['id']} {addr}: asked {spec}, saved {got}")
        if spec["k"] == "n" and abs(float(got["v"]) - spec["v"]) > 1e-12:
            raise AssertionError(f"{case['id']} {addr}: asked {spec}, saved {got}")
        if spec["k"] == "b" and got["v"] != ("1" if spec["v"] else "0"):
            raise AssertionError(f"{case['id']} {addr}: asked {spec}, saved {got}")


def set_look_in(canary, look_in, whole, match_case):
    """Find's options persist; set them on the canary book, then prove which look-in is active.

    Positional on purpose: pywin32 silently dropped the named LookIn argument (harness finding). The canary A1 holds
    ="ab"&"cd": "abcd" is found only when looking in values, '"&"' only when looking in formulas.
    """
    ws = canary.Worksheets(1)
    li = XL_VALUES if look_in == "values" else XL_FORMULAS
    # Replace passes its own LookAt and MatchCase; the probe needs part-of-cell, case-insensitive matching.
    ws.Cells.Find("zzzz", ws.Range("A1"), li, 2, 1, 1, False)
    in_values = ws.Cells.Find("abcd") is not None
    in_formulas = ws.Cells.Find('"&"') is not None
    if (in_values, in_formulas) != (look_in == "values", look_in == "formulas"):
        raise AssertionError(f"Find look-in is values={in_values} formulas={in_formulas}, case wants {look_in}")


def apply_excel(xl, wb, ws, case, canary):
    op = case["excel_op"]
    fam = case["family"]
    if fam == "sort":
        sort = ws.Sort
        sort.SortFields.Clear()
        first = 2 if op["header"] else 1
        last = int(re.search(r"(\d+)$", op["range"]).group(1))
        for column, desc in op["keys"]:
            if op.get("orientation") == 2:  # left to right: the key is a row of the range
                key = ws.Range(op["range"]).Rows(int(column))
            else:
                key = ws.Range(f"{column}{first}:{column}{last}")
            sort.SortFields.Add(Key=key, SortOn=0, Order=2 if desc else 1, DataOption=op.get("data_option", 0))
        sort.SetRange(ws.Range(op["range"]))
        sort.Header = 1 if op["header"] else 2
        sort.MatchCase = op["match_case"]
        sort.Orientation = op.get("orientation", 1)
        sort.SortMethod = 1
        sort.Apply()
    elif fam == "dedup":
        cols = op["columns"]
        arg = cols[0] if len(cols) == 1 else wc.VARIANT(pythoncom.VT_ARRAY | pythoncom.VT_VARIANT, cols)
        ws.Range(op["range"]).RemoveDuplicates(arg, 1 if op["header"] else 2)
    elif fam == "filter":
        if op["autofilter"]:
            ws.Range("A1:B7").AutoFilter()
            if ws.AutoFilter is None:
                raise AssertionError("AutoFilter was not turned on")
        for column, kind in op["criteria"]:
            if kind == "keep":
                ws.Range("A1:B7").AutoFilter(column + 1, "Keep")
            else:
                ws.Range("A1:B7").AutoFilter(column + 1, ">25")
        for r in op["manual"]:
            ws.Rows(r).Hidden = True
    elif fam == "ttc":
        d = op["delimiter"]
        q = {'"': 1, "'": 2, None: -4142}[op["qualifier"]]
        fields = tuple((i + 1, code) for i, code in enumerate(op["fields"]))
        # Positional on purpose: with named arguments and no OtherChar, Excel ignored FieldInfo (harness finding).
        ws.Range(op["range"]).TextToColumns(ws.Range(op["range"].split(":")[0]), 1, q, op["consecutive"], False,
                                            d == "semicolon", d == "comma", d == "space", d == "other", "|", fields)
    elif fam in ("replace", "replace_table"):
        if fam == "replace_table":
            lo = ws.ListObjects.Add(SourceType=1, Source=ws.Range(op["table"]), XlListObjectHasHeaders=1)
            lo.Name = "Table1"
            ws.Range("D1").Formula = op["formula"]
        set_look_in(canary, op["look_in"], op["whole"], op["match_case"])
        ws.Range(op["range"]).Replace(op["find"], op["replace"], 1 if op["whole"] else 2, 1, op["match_case"],
                                      op.get("match_byte", False))
    else:
        raise ValueError(fam)


def check_after(case, ws, cells, hidden, autofilter):
    fam, op = case["family"], case["excel_op"]
    if fam == "sort":
        got = sorted(cells.get(f"C{r}", {}).get("v") or "" for r in range(1, 40) if (cells.get(f"C{r}", {}).get("v") or "").startswith("R"))
        if got != sorted(case["ids"]):
            raise AssertionError(f"{case['id']}: sort is not a permutation of the rows: {got}")
    elif fam == "dedup":
        kept = [cells[a]["v"] for a in cells if a.startswith("C") and (cells[a]["v"] or "").startswith("R")]
        ctl = [case["ids"][-2], case["ids"][-1]]
        both = all(x in kept for x in ctl)
        if op["columns"] == [1, 2] and not both:
            raise AssertionError(f"{case['id']}: control rows differ on column B but one was removed: kept {kept}")
        if op["columns"] == [1] and both:
            raise AssertionError(f"{case['id']}: control rows equal on column A both kept: {kept}")
    elif fam == "filter":
        want = set(op["manual"])
        for r in range(2, 8):
            group, amount = ("Keep" if r % 2 == 0 else "Drop"), (r - 1) * 10
            for column, kind in op["criteria"]:
                if (kind == "keep" and group != "Keep") or (kind == "gt25" and not amount > 25):
                    want.add(r)
        if op["autofilter"] != (autofilter is not None):
            raise AssertionError(f"{case['id']}: AutoFilter saved {autofilter!r}")
        if autofilter is not None:
            # The element is replayed into the product's file: it must be whole and carry one column per criterion.
            node = ET.fromstring(autofilter.replace("<autoFilter", f'<autoFilter xmlns="{NS["m"]}"', 1))
            if len(node.findall("m:filterColumn", NS)) != len(op["criteria"]):
                raise AssertionError(f"{case['id']}: AutoFilter element {autofilter!r} does not hold the criteria")
        if set(hidden) != want:
            raise AssertionError(f"{case['id']}: hidden rows {hidden}, mode asks {sorted(want)}")
    elif fam == "ttc" and op["canary"]:
        last = int(re.search(r"(\d+)$", op["range"]).group(1))
        for r in range(1, last + 1):
            c = cells.get(f"{op['canary']}{r}")
            if c != {"t": "str", "v": "001", "fmt": "#49"}:
                raise AssertionError(f"{case['id']}: Text canary {op['canary']}{r} is {c}; FieldInfo was not applied")


def measure(xl, case, scratch, canary):
    wb = xl.Workbooks.Add()
    try:
        ws = wb.Worksheets(1)
        ws.Name = "Main"
        for addr, spec in case["cells"].items():
            put(ws, addr, spec, ws.Range("AZ999"))
        pre = os.path.join(scratch, "pre.xlsx")
        post = os.path.join(scratch, "post.xlsx")
        for p in (pre, post):
            if os.path.exists(p):
                os.remove(p)
        wb.SaveAs(pre, 51)
        before, _, _, _ = read_package(pre)
        check_input(case, before)
        apply_excel(xl, wb, ws, case, canary)
        xl.CalculateFull()
        formulas = {}
        for addr in case["read"]:
            c = ws.Range(addr)
            if c.HasFormula:
                formulas[addr] = c.Formula[1:]
        wb.SaveAs(post, 51)
        after, hidden, autofilter, tables = read_package(post)
        check_after(case, ws, after, hidden, autofilter)
        out = {}
        for addr in case["read"]:
            cell = dict(after.get(addr, {"t": "blank", "v": None, "fmt": "#0"}))
            if addr in formulas:
                cell["f"] = formulas[addr]
            out[addr] = cell
        result = {"input": {a: before[a]["fmt"] for a in case["cells"] if a in before}, "cells": out, "hidden": hidden}
        if case["family"] == "filter":
            result["autofilter"] = autofilter
        if case["family"] == "replace_table":
            result["tables"] = tables
        return result
    finally:
        wb.Close(False)


def family_checks(cases):
    """A family whose results ignore the axis that should change them points at the harness, not the product."""
    by_fmt = {}
    for c in cases:
        if c["family"] == "ttc" and c["axes"]["part"] == "date":
            key = c["axes"]["delimiter"]
            by_fmt.setdefault(key, set()).add(json.dumps({a: v for a, v in c["excel"]["cells"].items() if a.startswith("A")},
                                                         sort_keys=True))
    for delim, results in by_fmt.items():
        if len(results) < 4:
            raise AssertionError(f"ttc/date/{delim}: only {len(results)} distinct results over 8 date orders")
    orders = {}
    for c in cases:
        if c["family"] == "sort" and "op" in c["axes"]:
            key = (c["axes"]["set"], c["axes"]["header"], c["axes"]["op"])
            orders.setdefault(key, set()).add(json.dumps(c["excel"]["cells"], sort_keys=True))
    for key, results in orders.items():
        if len(results) != 2:
            raise AssertionError(f"sort {key}: ascending and descending gave {len(results)} distinct results")


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else "docs/office/excel-data-tools.jsonl"
    cases = sort_cases() + dedup_cases() + filter_cases() + ttc_cases() + replace_cases() + unsupported_cases()
    cases = [c for c in cases if len(sys.argv) < 3 or c["id"].startswith(sys.argv[2])]  # optional id prefix, for debugging only
    ids = [c["id"] for c in cases]
    assert len(ids) == len(set(ids)), "duplicate case id"
    pythoncom.CoInitialize()
    xl = wc.DispatchEx("Excel.Application")
    try:
        xl.Visible = False
        xl.DisplayAlerts = False
        meta = {"meta": {"excel": xl.Version, "build": xl.Build, "language": xl.LanguageSettings.LanguageID(2),
                         "decimal": xl.DecimalSeparator, "measured": datetime.date.today().isoformat(),
                         "generator": "tests/excel-oracle/excel_data_tools.py", "cases": len(cases)}}
        canary = xl.Workbooks.Add()
        canary.Worksheets(1).Range("A1").Formula = '="ab"&"cd"'
        lines = [None]
        with tempfile.TemporaryDirectory() as scratch:
            for i, case in enumerate(cases, start=1):
                try:
                    case["excel"] = measure(xl, case, scratch, canary)
                except Exception:
                    print("failed case", case["id"], flush=True)
                    raise
                if i % 25 == 0:
                    print(f"{i}/{len(cases)}", flush=True)
        canary.Close(False)
        family_checks(cases)
        lines[0] = json.dumps(meta, ensure_ascii=False)
        lines += [json.dumps(c, ensure_ascii=False) for c in cases]
    finally:
        xl.Quit()
        del xl
        pythoncom.CoUninitialize()
    with open(out, "w", encoding="utf-8", newline="\n") as fh:
        fh.write("\n".join(lines) + "\n")
    print(f"{len(cases)} cases -> {out}")


if __name__ == "__main__":
    main()
