# -*- coding: utf-8 -*-
"""Measure Excel's answers for crossed test conditions (docs/office/excel-test-method.md).

    python -I tests/excel-oracle/excel_axes.py docs/office/excel-axes.jsonl

The cases are generated here from condition axes, so the Rust replay never holds a hand-written expected value:
every expected value in the output file is what this Excel computed and saved.

- formula: date system x date input path x boundary dates x coupon/date functions, and text x input path x
  character/byte functions. Excel saves the workbook; the formula cells' saved type and value are the truth.
- validation: rule x entry position x value (x date system for the date rule). The truth is Validation.Value after
  the value is typed into the cell, and the formula1/formula2 text Excel saved (a check that the rule was set as meant).
- move: move shape x reference kind. Excel cuts and pastes on Main; the saved formula text, type and value of every
  referencing cell and of the moved cells are the truth.

Excel runs in its own DispatchEx instance, invisible, and is quit in `finally`; the user's Excel is never touched.
Needs pywin32. Python: python -I.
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
REL = "{http://schemas.openxmlformats.org/officeDocument/2006/relationships}id"
TOUCH = "Z1"

DV_TYPE = {"whole": 1, "decimal": 2, "list": 3, "date": 4, "time": 5, "textLength": 6, "custom": 7}
DV_OPERATOR = {
    "between": 1, "notBetween": 2, "equal": 3, "notEqual": 4,
    "greaterThan": 5, "lessThan": 6, "greaterThanOrEqual": 7, "lessThanOrEqual": 8,
}


# ---------------------------------------------------------------- case generation

def serial(day, date1904):
    base = datetime.date(1904, 1, 1) if date1904 else datetime.date(1899, 12, 30)
    return (day - base).days


def date_cases():
    settle = [datetime.date(2024, 2, 28), datetime.date(2024, 2, 29), datetime.date(2024, 3, 1)]
    mature = [datetime.date(2027, 8, 31), datetime.date(2027, 2, 28)]
    formulas = [
        "COUPDAYS(A1,A2,2,1)", "COUPDAYS(A1,A2,1,1)", "COUPDAYS(A1,A2,4,1)", "COUPDAYS(A1,A2,2,0)",
        "COUPDAYBS(A1,A2,2,1)", "COUPDAYSNC(A1,A2,2,1)", "COUPNCD(A1,A2,2,1)", "COUPPCD(A1,A2,2,1)",
        "YEARFRAC(A1,A2,0)", "YEARFRAC(A1,A2,1)", "PRICEDISC(A1,A2,0.05,100,0)", "PRICEDISC(A1,A2,0.05,100,1)",
        "YEAR(A1)", "DAY(A1)", "EOMONTH(A1,0)", "A2-A1",
    ]
    cases = []
    for date1904 in (False, True):
        for path in ("date_fn", "serial"):
            for s in settle:
                for m in mature:
                    def put(day):
                        if path == "date_fn":
                            return f"=DATE({day.year},{day.month},{day.day})"
                        return serial(day, date1904)
                    cells = {"A1": put(s), "A2": put(m)}
                    read = []
                    for i, f in enumerate(formulas, start=1):
                        cells[f"C{i}"] = "=" + f
                        read.append(f"Main!C{i}")
                    cases.append({
                        "id": f"date/{'1904' if date1904 else '1900'}/{path}/{s.isoformat()}/{m.isoformat()}",
                        "family": "formula", "bugs": [72, 73],
                        "axes": {"date_system": 1904 if date1904 else 1900, "input": path,
                                 "settlement": s.isoformat(), "maturity": m.isoformat()},
                        "date1904": date1904, "sheets": {"Main": cells}, "read": read,
                    })
    return cases


def text_cases():
    strings = ["ABC", "한글A", "가", "漢字B", "ＡＢ", "A😃B", "😃"]
    templates = ["LEN({s})", "LENB({s})", "FIND({c},{s})", "FINDB({c},{s})", "SEARCH({c},{s})", "SEARCHB({c},{s})",
                 "LEFTB({s},3)", "MIDB({s},2,2)"]
    cases = []
    for path in ("literal", "cell"):
        cells, read, row = {}, [], 1
        for i, text in enumerate(strings, start=1):
            cells[f"A{i}"] = text
            quoted = '"' + text + '"'
            s = quoted if path == "literal" else f"A{i}"
            c = '"' + text[-1] + '"'
            for t in templates:
                cells[f"C{row}"] = "=" + t.format(s=s, c=c)
                read.append(f"Main!C{row}")
                row += 1
        cases.append({
            "id": f"text/{path}", "family": "formula", "bugs": [93, 94],
            "axes": {"input": path, "strings": strings},
            "date1904": False, "sheets": {"Main": cells}, "read": read,
        })
    return cases


def validation_cases():
    # (name, bugs, rule, preset cells, positions, entries)
    rules = [
        ("whole_relative", [83], {"sqref": "B1:B3", "type": "whole", "operator": "lessThanOrEqual", "formula1": "H1"},
         {"H1": 10, "H2": 3, "H3": 7}, ["B1", "B2", "B3"], ["8", "2"]),
        ("custom_relative", [83], {"sqref": "D1:D3", "type": "custom", "formula1": "D1<5"},
         {}, ["D1", "D2", "D3"], ["9", "2"]),
        ("custom_absolute", [84], {"sqref": "C1:C3", "type": "custom", "formula1": "$C$1<5"},
         {"C1": 1}, ["C1", "C2", "C3"], ["9", "4"]),
        ("custom_countif", [84], {"sqref": "E1:E3", "type": "custom", "formula1": "COUNTIF($E$1:$E$3,E1)=1"},
         {"E1": 1, "E2": 2}, ["E1", "E2", "E3"], ["1", "2", "3"]),
        ("decimal_mixed", [83], {"sqref": "B1:C2", "type": "decimal", "operator": "lessThanOrEqual", "formula1": "H$1"},
         {"H1": 10, "I1": 3}, ["B1", "C1", "B2", "C2"], ["5"]),
        ("text_length", [93], {"sqref": "I1:I3", "type": "textLength", "operator": "lessThanOrEqual", "formula1": "3"},
         {}, ["I1", "I2"], ["ABC", "ABCD", "A😃B", "한글A"]),
    ]
    cases = []
    for name, bugs, rule, preset, positions, entries in rules:
        for cell in positions:
            for entry in entries:
                cases.append(validation_case(f"validation/{name}/{cell}/{entry}", bugs, rule, preset, cell, entry, False))
    date_rule = {"sqref": "J1:J3", "type": "date", "operator": "between",
                 "formula1": "DATE(2024,2,29)", "formula2": "DATE(2024,3,1)"}
    for date1904 in (False, True):
        for cell in ("J1", "J3"):
            for entry in ("2024-02-28", "2024-02-29", "2024-02-30", "2024-03-01", "2023-02-29"):
                system = "1904" if date1904 else "1900"
                cases.append(validation_case(f"validation/date/{system}/{cell}/{entry}", [86], date_rule, {}, cell, entry, date1904))
    return cases


def validation_case(case_id, bugs, rule, preset, cell, entry, date1904):
    return {
        "id": case_id, "family": "validation", "bugs": bugs,
        "axes": {"rule": rule["type"], "sqref": rule["sqref"], "cell": cell, "entry": entry,
                 "date_system": 1904 if date1904 else 1900},
        "date1904": date1904, "sheets": {"Main": dict(preset)},
        "validation": dict(rule), "entry": {"cell": cell, "text": entry}, "read": [],
    }


def move_cases():
    main = {"C1": 9, "C2": 5, "C3": 6, "E2": 4, "E3": 8,
            "G1": "=C3", "G2": "=SUM(C2:C3)", "G3": "=C1", "G4": "=$C$3"}
    links = {"A1": "=Main!C1", "A2": "=Main!C2", "A3": "=Main!C3", "A4": "=SUM(Main!C1:C2)", "A5": "=SUM(Main!C1:C3)",
             "A6": "=Main!$C$3", "A7": "=SUM(Main!E2:E3)", "A8": "=Main!E3", "A9": "=Main!C5", "A10": "=SUM(Main!C3:C5)"}
    read = [f"Links!A{i}" for i in range(1, 11)] + [f"Main!G{i}" for i in range(1, 5)] + \
           [f"Main!{c}" for c in ("C1", "C2", "C3", "C4", "C5", "E2", "E3")]
    shapes = [
        ("single_onto_filled", "C1", "C3"), ("single_up_onto_filled", "C3", "C1"), ("single_onto_empty", "C1", "C5"),
        ("range_overlap_down", "C1:C2", "C2:C3"), ("range_disjoint_onto_filled", "C1:C2", "E2:E3"),
        ("range_partly_onto_filled", "C1:C2", "C3:C4"),
    ]
    return [{
        "id": f"move/{name}", "family": "move", "bugs": [71],
        "axes": {"shape": name, "from": src, "to": dst},
        "date1904": False, "sheets": {"Main": dict(main), "Links": dict(links)},
        "move": {"from": src, "to": dst}, "read": read,
    } for name, src, dst in shapes]


# ---------------------------------------------------------------- Excel side

def put(ws, addr, value):
    cell = ws.Range(addr)
    if isinstance(value, str) and value.startswith("="):
        cell.Formula = value
    elif isinstance(value, str):
        cell.Value = value
        if not isinstance(cell.Value, str) or cell.Value != value:
            raise ValueError(f"Excel did not keep {addr}={value!r} as text")
    else:
        cell.Value = value


def build(xl, case):
    wb = xl.Workbooks.Add()
    if case["date1904"]:
        wb.Date1904 = True
    names = list(case["sheets"])
    while wb.Worksheets.Count < len(names):
        wb.Worksheets.Add(After=wb.Worksheets(wb.Worksheets.Count))
    for i, name in enumerate(names, start=1):
        wb.Worksheets(i).Name = name
    for name, cells in case["sheets"].items():
        ws = wb.Worksheets(name)
        for addr, value in cells.items():
            put(ws, addr, value)
    if case["family"] == "formula":
        wb.Worksheets(names[0]).Range(TOUCH).Value = 17
    return wb


def saved_cells(path, sheet_names):
    with zipfile.ZipFile(path) as z:
        strings = []
        if "xl/sharedStrings.xml" in z.namelist():
            for si in ET.fromstring(z.read("xl/sharedStrings.xml")).findall("m:si", NS):
                strings.append("".join(t.text or "" for t in si.iter("{%s}t" % NS["m"])))
        book = ET.fromstring(z.read("xl/workbook.xml"))
        rels = {r.get("Id"): r.get("Target") for r in ET.fromstring(z.read("xl/_rels/workbook.xml.rels"))}
        out = {}
        for sheet in book.find("m:sheets", NS):
            name = sheet.get("name")
            if name not in sheet_names:
                continue
            target = rels[sheet.get(REL)].lstrip("/")
            target = target if target.startswith("xl/") else "xl/" + target
            root = ET.fromstring(z.read(target))
            for c in root.iter("{%s}c" % NS["m"]):
                f, v = c.find("m:f", NS), c.find("m:v", NS)
                t = c.get("t", "n")
                value = v.text if v is not None else None
                if t == "s":
                    t, value = "str", strings[int(value)]
                elif t == "inlineStr":
                    t, value = "str", "".join(x.text or "" for x in c.iter("{%s}t" % NS["m"]))
                cell = {"t": t, "v": value}
                if f is not None:
                    cell["f"] = f.text
                    if f.get("t") == "shared" and not f.text:
                        cell["shared"] = True
                out[f"{name}!{c.get('r')}"] = cell
            dv = root.find("m:dataValidations", NS)
            if dv is not None:
                out[f"{name}!#validation"] = [
                    {"formula1": (d.findtext("m:formula1", None, NS)), "formula2": d.findtext("m:formula2", None, NS)}
                    for d in dv.findall("m:dataValidation", NS)
                ]
        return out


def measure(xl, case, scratch):
    wb = build(xl, case)
    try:
        main = wb.Worksheets(list(case["sheets"])[0])
        result = {}
        if case["family"] == "validation":
            rule = case["validation"]
            main.Activate()
            first = rule["sqref"].split(":")[0]
            main.Range(first).Select()  # relative references in Formula1 are read from the active cell
            main.Range(rule["sqref"]).Validation.Delete()
            dv = main.Range(rule["sqref"]).Validation
            # Positional: pywin32 named arguments without Operator are refused for custom rules.
            args = [DV_TYPE[rule["type"]], 1, DV_OPERATOR[rule.get("operator", "between")], "=" + rule["formula1"]]
            if rule.get("formula2"):
                args.append("=" + rule["formula2"])
            dv.Add(*args)
            dv.IgnoreBlank = True
            dv.ShowError = True
            entry = case["entry"]
            main.Range(entry["cell"]).Formula = entry["text"]
            result["accepted"] = bool(main.Range(entry["cell"]).Validation.Value)
        elif case["family"] == "move":
            main.Range(case["move"]["from"]).Cut(main.Range(case["move"]["to"]))
        xl.CalculateFull()
        path = os.path.join(scratch, "case.xlsx")
        if os.path.exists(path):
            os.remove(path)
        wb.SaveAs(path, 51)
        cells = saved_cells(path, list(case["sheets"]))
        if case["family"] == "validation":
            saved = cells.get(f"{list(case['sheets'])[0]}!#validation") or [{}]
            result["saved_rule"] = saved[0]
        else:
            result["cells"] = {addr: cells.get(addr, {"t": "blank", "v": None}) for addr in case["read"]}
        return result
    finally:
        wb.Close(False)


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else "docs/office/excel-axes.jsonl"
    cases = date_cases() + text_cases() + validation_cases() + move_cases()
    ids = [c["id"] for c in cases]
    assert len(ids) == len(set(ids)), "duplicate case id"
    pythoncom.CoInitialize()
    xl = wc.DispatchEx("Excel.Application")
    try:
        xl.Visible = False
        xl.DisplayAlerts = False
        meta = {"meta": {"excel": xl.Version, "build": xl.Build, "language": xl.LanguageSettings.LanguageID(2),
                         "decimal": xl.DecimalSeparator, "measured": datetime.date.today().isoformat(),
                         "generator": "tests/excel-oracle/excel_axes.py", "cases": len(cases)}}
        lines = [json.dumps(meta, ensure_ascii=False)]
        with tempfile.TemporaryDirectory() as scratch:
            for i, case in enumerate(cases, start=1):
                try:
                    case["order"] = list(case["sheets"])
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
