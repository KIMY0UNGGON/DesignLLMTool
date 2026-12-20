# -*- coding: utf-8 -*-
"""Measure Excel's cell display, typed input, conditional formats, AutoFill and defined names under crossed conditions
(docs/office/excel-test-method.md, docs/office/excel-display-axes.md).

    python -I tests/excel-oracle/excel_display.py docs/office/excel-display.jsonl

Every case carries the workbook it starts from as the exact XML parts this script writes (`parts`: one worksheet per
sheet in `order`, `styles`, defined `names`, `date1904`). Excel opens that file; the Rust replay builds the same parts, so
both start from identical bytes. Each case also carries the product edit (`ops`, DesignLLMTool `Operation` JSON, one inner
list per change). No expected value is written here: every `excel` field is what this Excel showed or saved.

- display: number format (built-in id or custom code) x value (sign, size, text, boolean, error, dates near 1900-02-29,
  times over 24 h) x date system, in a wide column. Truth: Range.Text.
- input: typed text x the cell's existing format (General, Text, date, percent, #,##0.00) x date system. Truth: the
  saved cell type and value, its number format and quote prefix, and Range.Text after Range.Formula = text.
- cf: rule type x applied range (from row 1 or row 3) over numbers, text and a blank. Truth: the rule Excel saved
  (conditionalFormatting, x14 extLst, dxfs) and, for the replay of an evaluator, each cell's DisplayFormat fill and font.
- autofill: source (numbers, dates, text with numbers, Korean/English lists, formulas, booleans) x 1 or 2 source cells x
  fill type x direction. Truth: each destination cell's saved type, value and number format, Range.Formula and Range.Text.
- names: workbook vs sheet scope x relative references in names x edit (none, value, sheet rename, name delete).
  Truth: formula text (Range.Formula), saved type and value of every formula cell, and the defined names Excel saved.

Self-checks: the input cells read back as specified (Value2 kind and value); a custom format code survives Excel's save
unchanged; untouched probe cells keep their format; a CF rule is saved with the specified type, operator and formulas; the
defined names are saved as written before the edit; AutoFill's type argument changes the result (Series vs Copy on one
number) - pywin32 silently ignores named arguments, so every COM call here is positional.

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

M = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
NS = {"m": M}
MT = "{%s}" % M
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
X14 = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main"
XM = "http://schemas.microsoft.com/office/excel/2006/main"
ROOT = (f'<worksheet xmlns="{M}" xmlns:r="{R}" xmlns:x14="{X14}" xmlns:xm="{XM}" '
        f'xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006">')
WIDE = '<cols><col min="1" max="40" width="60" customWidth="1"/></cols>'
DATA_BAR_EXT = "{B025F937-C7B1-47D3-B67F-A62EFF666E3E}"
X14_EXT = "{78C0D931-6437-407d-A8EE-F0AAD7539E65}"
XL_FILL = {"default": 0, "copy": 1, "series": 2, "formats": 3, "values": 4, "days": 5, "weekdays": 6, "months": 7, "years": 8}


# ---------------------------------------------------------------- workbook parts

def n(v):
    return {"k": "n", "v": v}


def s(v):
    return {"k": "s", "v": v}


def b(v):
    return {"k": "b", "v": v}


def e(v):
    return {"k": "e", "v": v}


def f(v):
    return {"k": "f", "v": v}


def esc(text):
    return text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def attr(text):
    return esc(text).replace('"', "&quot;")


def num_text(v):
    return str(v) if isinstance(v, int) else repr(float(v))


def col(i):
    out = ""
    while i:
        i, r = divmod(i - 1, 26)
        out = chr(65 + r) + out
    return out


def pos(addr):
    m = re.fullmatch(r"([A-Z]+)(\d+)", addr)
    c = 0
    for ch in m.group(1):
        c = c * 26 + ord(ch) - 64
    return int(m.group(2)), c


def cells_in(rng):
    a, _, z = rng.partition(":")
    z = z or a
    (r1, c1), (r2, c2) = pos(a), pos(z)
    return [f"{col(c)}{r}" for r in range(r1, r2 + 1) for c in range(c1, c2 + 1)]


def styles_xml(formats, dxfs=""):
    """cellXfs for the formats in order ("#N" is built-in id N, anything else a custom code); index 0 is General."""
    custom, xfs, index, nxt = [], ['<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>'], {"#0": 0}, 164
    for fmt in formats:
        if fmt in index:
            continue
        if fmt.startswith("#") and fmt[1:].isdigit():
            fid = int(fmt[1:])
        else:
            custom.append(f'<numFmt numFmtId="{nxt}" formatCode="{attr(fmt)}"/>')
            fid, nxt = nxt, nxt + 1
        index[fmt] = len(xfs)
        xfs.append(f'<xf numFmtId="{fid}" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/>')
    num_fmts = f'<numFmts count="{len(custom)}">{"".join(custom)}</numFmts>' if custom else ""
    dxf_count = dxfs.count("<dxf>")
    xml = (f'<styleSheet xmlns="{M}">{num_fmts}<fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts>'
           '<fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills>'
           '<borders count="1"><border/></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>'
           f'<cellXfs count="{len(xfs)}">{"".join(xfs)}</cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles>'
           f'<dxfs count="{dxf_count}">{dxfs}</dxfs></styleSheet>')
    return xml, index


def cell_xml(addr, spec, style):
    st = f' s="{style}"' if style else ""
    if spec is None:
        return f'<c r="{addr}"{st}/>'
    k, v = spec["k"], spec["v"]
    if k == "n":
        return f'<c r="{addr}"{st}><v>{num_text(v)}</v></c>'
    if k == "s":
        return f'<c r="{addr}"{st} t="inlineStr"><is><t xml:space="preserve">{esc(v)}</t></is></c>'
    if k == "b":
        return f'<c r="{addr}"{st} t="b"><v>{int(v)}</v></c>'
    if k == "e":
        return f'<c r="{addr}"{st} t="e"><v>{esc(v)}</v></c>'
    if k == "f":
        return f'<c r="{addr}"{st}><f>{esc(v[1:])}</f></c>'
    raise ValueError(k)


def sheet_xml(cells, fmts, style_of, tail=""):
    """cells: addr -> spec (None = styled empty cell); fmts: addr -> format."""
    rows = {}
    for addr in set(cells) | set(fmts):
        r, c = pos(addr)
        rows.setdefault(r, []).append((c, cell_xml(addr, cells.get(addr), style_of[fmts[addr]] if addr in fmts else 0)))
    out = [ROOT, WIDE, "<sheetData>"]
    for r in sorted(rows):
        out.append(f'<row r="{r}">' + "".join(x for _, x in sorted(rows[r])) + "</row>")
    out.append("</sheetData>" + tail + "</worksheet>")
    return "".join(out)


def write_xlsx(path, case):
    order = case["order"]
    over = "".join(f'<Override PartName="/xl/worksheets/sheet{i}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>'
                   for i in range(1, len(order) + 1))
    ct = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
          '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>'
          '<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>'
          f'{over}<Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/></Types>')
    rels = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>')
    sheets = "".join(f'<sheet name="{attr(name)}" sheetId="{i}" r:id="rId{i}"/>' for i, name in enumerate(order, start=1))
    names = "".join(
        f'<definedName name="{attr(nm["name"])}"' + (f' localSheetId="{nm["scope"]}"' if nm["scope"] is not None else "") + f'>{esc(nm["text"])}</definedName>'
        for nm in case["names"])
    names = f"<definedNames>{names}</definedNames>" if names else ""
    pr = '<workbookPr date1904="1"/>' if case["date1904"] else ""
    wb = (f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="{M}" xmlns:r="{R}">{pr}<sheets>{sheets}</sheets>'
          f'{names}<calcPr calcId="191029" fullCalcOnLoad="1"/></workbook>')
    wbr = "".join(f'<Relationship Id="rId{i}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{i}.xml"/>'
                  for i in range(1, len(order) + 1))
    k = len(order) + 1
    wbr = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
           f'{wbr}<Relationship Id="rId{k}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>')
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", ct)
        z.writestr("_rels/.rels", rels)
        z.writestr("xl/workbook.xml", wb)
        z.writestr("xl/_rels/workbook.xml.rels", wbr)
        for i, name in enumerate(order, start=1):
            z.writestr(f"xl/worksheets/sheet{i}.xml", case["parts"]["sheets"][name])
        z.writestr("xl/styles.xml", case["parts"]["styles"])


def set_text(sheet_index, addr, text):
    return {"op": "set_text", "node_id": f"{sheet_index}!{addr}", "text": text}


def office(edit, sheet_index=1):
    return {"op": "edit_office_object", "object_id": str(sheet_index), "edit": edit}


# ---------------------------------------------------------------- display

VALUES = [
    n(1234.5678), n(-1234.5678), n(0), n(0.5), n(-0.5), n(1000000), n(1000000000000000), n(123456789012),
    n(0.00000015), n(-0.004), n(45293.520833333336), n(60), n(61), n(59), n(0.75), n(1.0416666666666667), n(-1),
    s("abc"), b(True), e("#N/A"),
]

DISPLAY_GROUPS = {
    "builtin": ["#0", "#1", "#2", "#3", "#4", "#5", "#6", "#7", "#8", "#9", "#10", "#11", "#12", "#13",
                "#37", "#38", "#39", "#40", "#41", "#42", "#43", "#44", "#48", "#49"],
    "builtin_dt": ["#14", "#15", "#16", "#17", "#18", "#19", "#20", "#21", "#22", "#27", "#28", "#29", "#30", "#31",
                   "#32", "#33", "#34", "#35", "#36", "#45", "#46", "#47", "#50", "#51", "#52", "#53", "#54", "#55",
                   "#56", "#57", "#58"],
    "number": ["0.000", "#,##0.0", "#,##0,", '#,##0.0,,"M"', "000000", "00-000", "0.0E+00", "##0.0E+0", "# ??/??",
               "# ?/8", "?/?", "0.0%", "?.??", "#.##", '0.00"%"', '"$"#,##0.00', "\\$#,##0_);(\\$#,##0)",
               "[$₩-412]#,##0", 'General" units"', "0.0_)"],
    "sections": ["#,##0.00;[Red]-#,##0.00", '#,##0;(#,##0);"zero"', "0;-0;;@", ";;;", "0;0;0", "0;0;0;",
                 '0;0;0;"MASKED"', "@@", '"pre "@" post"', '[>100]"big";[<0]"neg";0.0', "[Blue][>=1000]#,##0;[Red]0",
                 '[<=-1]"low";[>=1]"high";"mid"', "0;;", ";0;", "0.0;@", '_-* #,##0_-;-* #,##0_-;_-* "-"_-;_-@_-'],
    "date": ["yyyy-mm-dd hh:mm:ss", "yy/m/d", "d-mmm-yyyy", "ddd, mmm d", "dddd", "mmmm", "mmmmm",
             'yyyy"년" m"월" d"일"', "yyyy년 m월 d일 aaaa", "aaa", "[$-412]yyyy-mm-dd dddd", "[$-409]mmmm d, yyyy",
             'e"년"', "m/d", "yyyy-mm-dd;@"],
    "time": ["[h]:mm", "[mm]:ss", "[s]", "h:mm AM/PM", "AM/PM h:mm", "[$-412]AM/PM h:mm", "hh:mm:ss.000",
             "mm:ss.00", "[hh]:mm:ss", "h:mm:ss A/P", 'h "시" mm "분"'],
}


def display_cases():
    cases = []
    groups = [(g, False) for g in DISPLAY_GROUPS] + [("date", True), ("time", True), ("builtin_dt", True)]
    for group, d1904 in groups:
        formats = DISPLAY_GROUPS[group]
        styles, style_of = styles_xml(formats)
        cells, fmts, read = {}, {}, []
        for ci, fmt in enumerate(formats, start=1):
            for ri, value in enumerate(VALUES, start=1):
                addr = f"{col(ci)}{ri}"
                cells[addr] = value
                fmts[addr] = fmt
                read.append(addr)
        custom = {f"{col(ci)}1:{col(ci)}{len(VALUES)}": fmt for ci, fmt in enumerate(formats, start=1) if not fmt.startswith("#")}
        system = "1904" if d1904 else "1900"
        base = {"family": "display", "bugs": [76], "date1904": d1904, "order": ["Main"], "names": [],
                "axes": {"group": group, "date_system": int(system), "formats": formats},
                "cells": cells, "formats": fmts, "read": read}
        # Path file: the format is in the file. Path op: the product sets the custom codes with CellFormat.
        cases.append(dict(base, id=f"display/{group}/{system}/file",
                          parts={"sheets": {"Main": sheet_xml(cells, fmts, style_of)}, "styles": styles}, ops=[]))
        if custom:
            plain_fmts = {a: fm for a, fm in fmts.items() if fm.startswith("#")}
            ops = [office({"action": "cell_format", "range": rng, "number_format": code, "wrap_text": None}) for rng, code in custom.items()]
            # Excel's truth is the file path's: Excel opens the workbook with the formats already in it.
            cases.append(dict(base, id=f"display/{group}/{system}/op", same_as=f"display/{group}/{system}/file",
                              parts={"sheets": {"Main": sheet_xml(cells, plain_fmts, style_of)}, "styles": styles}, ops=[ops]))
    return cases


# ---------------------------------------------------------------- typed input

ENTRIES = ["1,234", "1,234.5", "1,23", "$1", "$1,234.50", "₩1,000", "50%", "-5%", "12.5%", "1/2", "0 1/2", "1 1/2",
           "2024-1-2", "2024/1/2", "1/2/2024", "2024.1.2", "1월 2일", "2024년 1월 2일", "Jan-2", "2-Jan", "Mar 2024",
           "12:30", "12:30:45", "1:30 PM", "오후 1:30", "25:30", "2024-1-2 12:30", "1e3", "1E-3", "001", "'abc", "'123",
           "123456789012345", "1234567890123456", "12345678901234567890", "0.1234567890123456", "TRUE", "false",
           "#N/A", "#DIV/0!", " 12", "12 ", "(123)", "-0", "+5", "1.5.2", "abc", "3-4", "1900-2-29", "1904-1-1"]

# Entries without a year: Excel reads them in the current year, so their truth holds only in the year they were measured.
YEAR_LESS = ["1/2", "1월 2일", "Jan-2", "2-Jan", "3-4"]

INPUT_FORMATS = {"general": "#0", "text": "#49", "date": "#14", "percent": "#9", "number2": "#4"}


def input_cases():
    cases = []
    combos = [(name, False) for name in INPUT_FORMATS] + [("general", True), ("date", True)]
    for name, d1904 in combos:
        fmt = INPUT_FORMATS[name]
        styles, style_of = styles_xml([fmt])
        cells, fmts = {}, {}
        for i, _ in enumerate(ENTRIES, start=1):
            cells[f"B{i}"] = None
            fmts[f"B{i}"] = fmt
            cells[f"C{i}"] = n(7)  # untouched probe with the same format
            fmts[f"C{i}"] = fmt
        system = "1904" if d1904 else "1900"
        part = sheet_xml(cells, fmts, style_of)
        entries = {f"B{i}": text for i, text in enumerate(ENTRIES, start=1)}
        base = {"family": "input", "bugs": [62, 70], "date1904": d1904, "order": ["Main"], "names": [],
                "axes": {"format": name, "date_system": int(system)}, "cells": cells, "formats": fmts,
                "parts": {"sheets": {"Main": part}, "styles": styles}, "entries": entries, "read": list(entries),
                "year_less": [a for a, text in entries.items() if text in YEAR_LESS]}
        # single: one change per entry; batch: every entry in one change (the product's batched path).
        cases.append(dict(base, id=f"input/{name}/{system}/single", ops=[[set_text(1, a, t)] for a, t in entries.items()]))
        cases.append(dict(base, id=f"input/{name}/{system}/batch", ops=[[set_text(1, a, t) for a, t in entries.items()]]))
    return cases


# ---------------------------------------------------------------- conditional formats

CF_A = [n(5), n(-3), n(0), n(12), s("abc"), None, n(7), n(12), n(100), n(-20)]
CF_B = [n(4), n(-1), n(1), n(20), n(0), n(0), n(7), n(3), n(50), n(-30)]
DXF = '<dxf><font><color rgb="FF9C0006"/></font><fill><patternFill><bgColor rgb="FFFFC7CE"/></patternFill></fill></dxf>'
DXF_RULE = {"fill": "#FFC7CE", "font_color": "#9C0006"}


def cf_rules():
    """(name, formula-bearing, main cfRule XML with {p} priority and {a} anchor, x14 ext or "", product rule kind)."""
    pt = lambda kind, value="": {"kind": kind, "value": value}
    guid = "{00000000-0000-0000-0000-0000000000A1}"
    bar_ext = f'<extLst><ext uri="{DATA_BAR_EXT}" xmlns:x14="{X14}"><x14:id>{guid}</x14:id></ext></extLst>'
    rules = [
        ("cellIs_gt5", True, '<cfRule type="cellIs" dxfId="0" priority="1" operator="greaterThan"><formula>5</formula></cfRule>', "",
         {"type": "cell_is", "operator": "greaterThan", "formulas": ["5"]}),
        ("cellIs_between", True, '<cfRule type="cellIs" dxfId="0" priority="1" operator="between"><formula>0</formula><formula>10</formula></cfRule>', "",
         {"type": "cell_is", "operator": "between", "formulas": ["0", "10"]}),
        ("cellIs_text", True, '<cfRule type="cellIs" dxfId="0" priority="1" operator="equal"><formula>"abc"</formula></cfRule>', "",
         {"type": "cell_is", "operator": "equal", "formulas": ['"abc"']}),
        ("cellIs_abs", True, '<cfRule type="cellIs" dxfId="0" priority="1" operator="lessThan"><formula>$C$1</formula></cfRule>', "",
         {"type": "cell_is", "operator": "lessThan", "formulas": ["$C$1"]}),
        ("cellIs_rel", True, '<cfRule type="cellIs" dxfId="0" priority="1" operator="greaterThan"><formula>{b}</formula></cfRule>', "",
         {"type": "cell_is", "operator": "greaterThan", "formulas": ["{b}"]}),
        ("expr_rel", True, '<cfRule type="expression" dxfId="0" priority="1"><formula>{a}&gt;{b}</formula></cfRule>', "",
         {"type": "expression", "formula": "{a}>{b}"}),
        ("expr_mixed", True, '<cfRule type="expression" dxfId="0" priority="1"><formula>${a}&gt;$B$1</formula></cfRule>', "",
         {"type": "expression", "formula": "${a}>$B$1"}),
        ("expr_row", True, '<cfRule type="expression" dxfId="0" priority="1"><formula>MOD(ROW(),2)=0</formula></cfRule>', "",
         {"type": "expression", "formula": "MOD(ROW(),2)=0"}),
        ("top3", False, '<cfRule type="top10" dxfId="0" priority="1" rank="3"/>', "", {"type": "top_bottom", "bottom": False, "percent": False, "rank": 3}),
        ("bottom2", False, '<cfRule type="top10" dxfId="0" priority="1" bottom="1" rank="2"/>', "", {"type": "top_bottom", "bottom": True, "percent": False, "rank": 2}),
        ("top20pct", False, '<cfRule type="top10" dxfId="0" priority="1" percent="1" rank="20"/>', "", {"type": "top_bottom", "bottom": False, "percent": True, "rank": 20}),
        ("above_avg", False, '<cfRule type="aboveAverage" dxfId="0" priority="1"/>', "", {"type": "above_average", "above": True, "equal_average": False, "std_dev": 0}),
        ("below_avg", False, '<cfRule type="aboveAverage" dxfId="0" priority="1" aboveAverage="0"/>', "", {"type": "above_average", "above": False, "equal_average": False, "std_dev": 0}),
        ("above_1sd", False, '<cfRule type="aboveAverage" dxfId="0" priority="1" stdDev="1"/>', "", {"type": "above_average", "above": True, "equal_average": False, "std_dev": 1}),
        ("duplicate", False, '<cfRule type="duplicateValues" dxfId="0" priority="1"/>', "", {"type": "duplicate", "unique": False}),
        ("unique", False, '<cfRule type="uniqueValues" dxfId="0" priority="1"/>', "", {"type": "duplicate", "unique": True}),
        ("contains_b", True, '<cfRule type="containsText" dxfId="0" priority="1" operator="containsText" text="b"><formula>NOT(ISERROR(SEARCH("b",{a})))</formula></cfRule>', "",
         {"type": "text", "operator": "containsText", "text": "b"}),
        ("begins_a", True, '<cfRule type="beginsWith" dxfId="0" priority="1" operator="beginsWith" text="a"><formula>LEFT({a},LEN("a"))="a"</formula></cfRule>', "",
         {"type": "text", "operator": "beginsWith", "text": "a"}),
        ("today", True, '<cfRule type="timePeriod" dxfId="0" priority="1" timePeriod="today"><formula>FLOOR({a},1)=TODAY()</formula></cfRule>', "",
         {"type": "time_period", "period": "today"}),
        ("scale2", False, '<cfRule type="colorScale" priority="1"><colorScale><cfvo type="min"/><cfvo type="max"/><color rgb="FFF8696B"/><color rgb="FF63BE7B"/></colorScale></cfRule>', "",
         {"type": "color_scale", "points": [pt("min"), pt("max")], "colors": ["#F8696B", "#63BE7B"]}),
        ("scale3", False, '<cfRule type="colorScale" priority="1"><colorScale><cfvo type="min"/><cfvo type="percentile" val="50"/><cfvo type="max"/><color rgb="FFF8696B"/><color rgb="FFFFEB84"/><color rgb="FF63BE7B"/></colorScale></cfRule>', "",
         {"type": "color_scale", "points": [pt("min"), pt("percentile", "50"), pt("max")], "colors": ["#F8696B", "#FFEB84", "#63BE7B"]}),
        ("bar", False, f'<cfRule type="dataBar" priority="1"><dataBar><cfvo type="min"/><cfvo type="max"/><color rgb="FF638EC6"/></dataBar>{bar_ext}</cfRule>',
         f'<x14:conditionalFormatting xmlns:xm="{XM}"><x14:cfRule type="dataBar" id="{guid}"><x14:dataBar minLength="0" maxLength="100" negativeBarColorSameAsPositive="1" axisPosition="none"><x14:cfvo type="min"/><x14:cfvo type="max"/></x14:dataBar></x14:cfRule><xm:sqref>{{sqref}}</xm:sqref></x14:conditionalFormatting>',
         {"type": "data_bar", "min": pt("min"), "max": pt("max"), "color": "#638EC6", "show_value": True,
          "options": {"gradient": True, "border_color": None, "axis": "none", "axis_color": None, "negative_fill_color": None, "negative_border_color": None}}),
        ("bar_negative_auto", False, f'<cfRule type="dataBar" priority="1"><dataBar><cfvo type="min"/><cfvo type="max"/><color rgb="FF638EC6"/></dataBar>{bar_ext}</cfRule>',
         f'<x14:conditionalFormatting xmlns:xm="{XM}"><x14:cfRule type="dataBar" id="{guid}"><x14:dataBar minLength="0" maxLength="100"><x14:cfvo type="min"/><x14:cfvo type="max"/><x14:negativeFillColor rgb="FFFF0000"/><x14:axisColor rgb="FF000000"/></x14:dataBar></x14:cfRule><xm:sqref>{{sqref}}</xm:sqref></x14:conditionalFormatting>',
         {"type": "data_bar", "min": pt("min"), "max": pt("max"), "color": "#638EC6", "show_value": True,
          "options": {"gradient": True, "border_color": None, "axis": "auto", "axis_color": "#000000", "negative_fill_color": "#FF0000", "negative_border_color": None}}),
        ("bar_negative_middle", False, f'<cfRule type="dataBar" priority="1"><dataBar><cfvo type="min"/><cfvo type="max"/><color rgb="FF638EC6"/></dataBar>{bar_ext}</cfRule>',
         f'<x14:conditionalFormatting xmlns:xm="{XM}"><x14:cfRule type="dataBar" id="{guid}"><x14:dataBar minLength="0" maxLength="100" border="1" gradient="0" axisPosition="middle"><x14:cfvo type="min"/><x14:cfvo type="max"/><x14:borderColor rgb="FF0070C0"/><x14:negativeFillColor rgb="FF00B050"/><x14:axisColor rgb="FF7030A0"/></x14:dataBar></x14:cfRule><xm:sqref>{{sqref}}</xm:sqref></x14:conditionalFormatting>',
         {"type": "data_bar", "min": pt("min"), "max": pt("max"), "color": "#638EC6", "show_value": True,
          "options": {"gradient": False, "border_color": "#0070C0", "axis": "middle", "axis_color": "#7030A0", "negative_fill_color": "#00B050", "negative_border_color": None}}),
        ("icons3", False, '<cfRule type="iconSet" priority="1"><iconSet reverse="1"><cfvo type="percent" val="0"/><cfvo type="percent" val="33"/><cfvo type="percent" val="67"/></iconSet></cfRule>', "",
         {"type": "icon_set", "set": "3TrafficLights1", "points": [pt("percent", "0"), pt("percent", "33"), pt("percent", "67")], "reverse": True, "show_value": True}),
        ("icons_stars", False, "",
         f'<x14:conditionalFormatting xmlns:xm="{XM}"><x14:cfRule type="iconSet" priority="1" id="{{00000000-0000-0000-0000-0000000000B2}}"><x14:iconSet iconSet="3Stars"><x14:cfvo type="percent"><xm:f>0</xm:f></x14:cfvo><x14:cfvo type="percent"><xm:f>33</xm:f></x14:cfvo><x14:cfvo type="percent"><xm:f>67</xm:f></x14:cfvo></x14:iconSet></x14:cfRule><xm:sqref>{{sqref}}</xm:sqref></x14:conditionalFormatting>',
         {"type": "icon_set", "set": "3Stars", "points": [pt("percent", "0"), pt("percent", "33"), pt("percent", "67")], "reverse": False, "show_value": True}),
    ]
    return rules


def fill_refs(text, first):
    return text.replace("{a}", f"A{first}").replace("{b}", f"B{first}")


def cf_cases():
    cases = []
    styles, _ = styles_xml([], DXF)
    cells = {f"A{i}": v for i, v in enumerate(CF_A, start=1) if v is not None}
    cells.update({f"B{i}": v for i, v in enumerate(CF_B, start=1)})
    cells["C1"] = n(1)
    plain = sheet_xml(cells, {}, {"#0": 0})
    for name, formula_bearing, main, x14, kind in cf_rules():
        for first in ([1, 3] if formula_bearing else [1]):
            sqref = f"A{first}:A10"
            main_xml = fill_refs(main, first)
            tail = f'<conditionalFormatting sqref="{sqref}">{main_xml}</conditionalFormatting>' if main_xml else ""
            if x14:
                tail += f'<extLst><ext uri="{X14_EXT}" xmlns:x14="{X14}"><x14:conditionalFormattings>{x14.replace("{sqref}", sqref)}</x14:conditionalFormattings></ext></extLst>'
            rule_kind = json.loads(fill_refs(json.dumps(kind), first))
            takes_format = kind["type"] not in ("color_scale", "data_bar", "icon_set")
            rule = {"priority": 1, "stop_if_true": False, "kind": rule_kind, **({"format": DXF_RULE} if takes_format else {})}
            cases.append({
                "id": f"cf/{name}/A{first}", "family": "cf", "bugs": [50] if name.startswith("bar") else [],
                "axes": {"rule": name, "range": sqref}, "date1904": False, "order": ["Main"], "names": [],
                "cells": cells, "formats": {}, "sqref": sqref, "spec_main": main_xml, "spec_x14": x14.replace("{sqref}", sqref),
                "parts": {"sheets": {"Main": sheet_xml(cells, {}, {"#0": 0}, tail)}, "styles": styles},
                "plain": plain, "read": cells_in(sqref),
                "ops": [[office({"action": "add_conditional_format", "range": sqref, "rule": rule})]],
            })
    return cases


# ---------------------------------------------------------------- AutoFill

FILL_SOURCES = {
    "num1": [n(1)], "num2": [n(1), n(3)], "dec2": [n(1.5), n(2)], "neg2": [n(10), n(7)],
    "date1": [(n(45322), "#14")], "date2": [(n(45322), "#14"), (n(45351), "#14")], "datetime1": [(n(45322.5), "#22")],
    "item1": [s("Item1")], "item2": [s("Item1"), s("Item3")], "q1": [s("Q1")], "1st": [s("1st")], "text": [s("Item")],
    "ko_day": [s("월")], "ko_dayname": [s("월요일")], "en_day": [s("Mon")], "en_dayname": [s("Monday")],
    "en_mon": [s("Jan")], "en_month": [s("January")], "ko_month": [s("1월")], "ko_gan": [s("갑")], "ko_ji": [s("자")],
    "en_day2": [s("Sun"), s("Tue")], "ko_month2": [s("1월"), s("3월")],
    "f_rel": [f("=A3*2")], "f_abs": [f("=$A$3+1")], "f_mixed": [f("=A$3+$A3")], "f_sum": [f("=SUM($A$3:A3)")],
    "bool": [b(True)], "mixed2": [n(1), s("a")],
}
FILL_KINDS = {"num1": ["copy", "series"], "num2": ["copy", "series"], "date1": ["series", "days", "weekdays", "months", "years", "formats"],
              "date2": ["series", "months"], "item1": ["series", "copy"], "f_rel": ["copy", "values"], "en_day": ["copy"]}
DIRECTIONS = {  # (source cells for 1 and 2 cells, destination)
    "down": (["C3", "C4"], "C3:C8"), "up": (["C8", "C7"], "C3:C8"),
    "right": (["C3", "D3"], "C3:H3"), "left": (["H3", "G3"], "C3:H3"),
}


def autofill_cases():
    cases = []
    data = {f"A{r}": n(10 * r) for r in range(1, 13)}
    for name, source in FILL_SOURCES.items():
        for kind in ["default"] + FILL_KINDS.get(name, []):
            for direction, (anchors, dest) in DIRECTIONS.items():
                if kind != "default" and direction not in ("down", "up"):
                    continue
                cells, fmts = dict(data), {}
                src_cells = anchors[:len(source)]
                for addr, spec in zip(src_cells, source):
                    spec, fmt = spec if isinstance(spec, tuple) else (spec, None)
                    cells[addr] = spec
                    if fmt:
                        fmts[addr] = fmt
                if direction in ("up", "left"):
                    src_cells = list(reversed(src_cells))
                src = f"{src_cells[0]}:{src_cells[-1]}" if len(src_cells) > 1 else src_cells[0]
                styles, style_of = styles_xml(sorted(set(fmts.values())))
                cases.append({
                    "id": f"autofill/{name}/{kind}/{direction}", "family": "autofill", "bugs": [],
                    "axes": {"source": name, "cells": len(source), "kind": kind, "direction": direction},
                    "date1904": False, "order": ["Main"], "names": [], "cells": cells, "formats": fmts,
                    "parts": {"sheets": {"Main": sheet_xml(cells, fmts, style_of)}, "styles": styles},
                    "fill": {"source": src, "destination": dest, "kind": kind}, "read": cells_in(dest),
                    "ops": [[office({"action": "auto_fill", "source": src, "destination": dest, "kind": kind})]],
                })
    return cases


# ---------------------------------------------------------------- defined names

NAMES = [
    {"name": "Rate", "scope": None, "text": "Main!$B$1"},
    {"name": "Rate", "scope": 1, "text": "Other!$B$1"},
    {"name": "Here", "scope": None, "text": "Main!$A1"},
    {"name": "Prev", "scope": None, "text": "Main!A1048576"},
    {"name": "Next", "scope": 0, "text": "Main!B1"},
    {"name": "Total", "scope": None, "text": "SUM(Main!$A$1:$A$5)"},
]


def names_cases():
    main = {f"A{r}": n(r) for r in range(1, 6)}
    main.update({"B1": n(100), "B2": n(200), "F2": n(55), "D1": f("=Rate"), "D2": f("=Other!Rate"), "D3": f("=Here"),
                 "D4": f("=Prev"), "E2": f("=Next"), "D5": f("=Total"), "D6": f("=Rate*Total"), "E6": f("=Here+Next")})
    other = {"B1": n(7), "B2": n(8), "D1": f("=Rate"), "D2": f("=Main!Next"), "D3": f("=Here"), "D4": f("=Total*Rate"),
             "D5": f("=Main!B1+Rate")}
    styles, style_of = styles_xml([])
    sheets = {"Main": sheet_xml(main, {}, style_of), "Other": sheet_xml(other, {}, style_of)}
    edits = {
        "none": ([], None),
        "value_main": ([[set_text(1, "B1", "150")]], ("value", "Main", "B1", "150")),
        "value_other": ([[set_text(2, "B1", "9")]], ("value", "Other", "B1", "9")),
        "rename_main": ([[{"op": "rename_page", "page_id": "1", "name": "Data 2"}]], ("rename", "Main", "Data 2")),
        "rename_other": ([[{"op": "rename_page", "page_id": "2", "name": "Other's"}]], ("rename", "Other", "Other's")),
        "delete_local": ([[office({"action": "delete_defined_name", "name": "Rate", "scope": 1}, 2)]], ("delete", "Rate", 1)),
        "delete_global": ([[office({"action": "delete_defined_name", "name": "Rate", "scope": None}, 1)]], ("delete", "Rate", None)),
    }
    cases = []
    for path in ("file", "op"):
        for edit, (ops, excel_edit) in edits.items():
            if path == "op" and edit not in ("none", "value_main", "rename_main"):
                continue
            # Path op: the names are not in the file; the product adds them (before the case's edit) with AddDefinedName.
            names_ops = [] if path == "file" else [[office({"action": "add_defined_name", "name": nm["name"], "scope": nm["scope"],
                                                          "refers_to": nm["text"], "hidden": False}, 1) for nm in NAMES]]
            # Excel's truth for path op is path file's: Excel opens the workbook with the names in it.
            same = {"same_as": f"names/file/{edit}"} if path == "op" else {}
            cases.append({
                **same, "id": f"names/{path}/{edit}", "family": "names", "bugs": [],
                "axes": {"path": path, "edit": edit}, "date1904": False, "order": ["Main", "Other"],
                "names": list(NAMES), "file_names": path == "file", "cells": {"Main": main, "Other": other}, "formats": {},
                "parts": {"sheets": sheets, "styles": styles}, "excel_edit": excel_edit,
                "read": [f"Main!{a}" for a, v in main.items() if v["k"] == "f"] + [f"Other!{a}" for a, v in other.items() if v["k"] == "f"],
                "ops": names_ops + ops,
            })
    return cases


# ---------------------------------------------------------------- reading what Excel saved

def read_saved(path):
    """Sheets by name -> {addr: {t, v, f?, fmt, quote}}, styles, defined names, raw sheet XML by name."""
    with zipfile.ZipFile(path) as z:
        files = z.namelist()
        strings = []
        if "xl/sharedStrings.xml" in files:
            # Plain and rich-text runs; phonetic text (rPh) is not part of the value.
            for si in ET.fromstring(z.read("xl/sharedStrings.xml")).findall("m:si", NS):
                parts = [si.find("m:t", NS)] + [r.find("m:t", NS) for r in si.findall("m:r", NS)]
                strings.append("".join((p.text or "") for p in parts if p is not None))
        styles_raw = z.read("xl/styles.xml").decode("utf-8")
        st = ET.fromstring(styles_raw)
        codes = {int(x.get("numFmtId")): x.get("formatCode") for x in st.iter(MT + "numFmt")}
        xfs = st.find("m:cellXfs", NS).findall("m:xf", NS)

        def fmt_of(sidx):
            xf = xfs[sidx]
            fid = int(xf.get("numFmtId", "0"))
            return (codes[fid] if fid in codes else f"#{fid}"), xf.get("quotePrefix") in ("1", "true")

        book = ET.fromstring(z.read("xl/workbook.xml"))
        rels = {r.get("Id"): r.get("Target") for r in ET.fromstring(z.read("xl/_rels/workbook.xml.rels"))}
        names = []
        dn = book.find("m:definedNames", NS)
        if dn is not None:
            for d in dn.findall("m:definedName", NS):
                if d.get("name", "").startswith("_xlnm"):
                    continue
                ls = d.get("localSheetId")
                names.append({"name": d.get("name"), "scope": int(ls) if ls is not None else None, "text": d.text})
        sheets, raw = {}, {}
        for sh in book.find("m:sheets", NS):
            target = rels[sh.get("{%s}id" % R)].lstrip("/")
            target = target if target.startswith("xl/") else "xl/" + target
            text = z.read(target).decode("utf-8")
            raw[sh.get("name")] = text
            out = {}
            for c in ET.fromstring(text).iter(MT + "c"):
                fe, ve = c.find("m:f", NS), c.find("m:v", NS)
                t = c.get("t", "n")
                v = ve.text if ve is not None else None
                if t == "s":
                    t, v = "str", strings[int(v)]
                elif t == "inlineStr":
                    t, v = "str", "".join(x.text or "" for x in c.iter(MT + "t"))
                fmt, quote = fmt_of(int(c.get("s", "0")))
                cell = {"t": t, "v": v, "fmt": fmt, "quote": quote}
                if fe is not None:
                    cell["f"] = fe.text
                out[c.get("r")] = cell
            sheets[sh.get("name")] = out
        return sheets, styles_raw, names, raw


def blank_cell():
    return {"t": "blank", "v": None, "fmt": "#0", "quote": False}


def hexcolor(value):
    v = int(value)
    return "#%02X%02X%02X" % (v & 0xFF, (v >> 8) & 0xFF, (v >> 16) & 0xFF)


# ---------------------------------------------------------------- Excel side

def check_inputs(ws, cells, label):
    for addr, spec in cells.items():
        if spec is None or spec["k"] == "f":
            continue
        got = ws.Range(addr).Value2
        k, v = spec["k"], spec["v"]
        ok = {"n": lambda: isinstance(got, float) and abs(got - v) <= 1e-9 * max(1, abs(v)),
              "s": lambda: got == v, "b": lambda: got is v,
              "e": lambda: isinstance(got, int) and got < 0}[k]()
        if not ok:
            raise AssertionError(f"{label}: Excel read {addr} as {got!r}, spec {spec}")


def measure_display(xl, wb, case, scratch):
    ws = wb.Worksheets("Main")
    check_inputs(ws, case["cells"], case["id"])
    texts = {addr: ws.Range(addr).Text for addr in case["read"]}
    saved, _, _, _ = save(wb, scratch)
    stored = {}
    for addr, fmt in case["formats"].items():
        got = saved["Main"].get(addr, blank_cell())["fmt"]
        # A custom code must survive up to escaping (Excel writes literal characters as \- or "..."), or become the
        # built-in id of the same code. Excel may write a built-in id's locale code out (ko-KR: ids 5-8, 41-44).
        loose = lambda code: code.replace("\\", "").replace('"', "")
        if not fmt.startswith("#") and got != fmt and loose(got) != loose(fmt) and not re.fullmatch(r"#\d+", got):
            raise AssertionError(f"{case['id']}: Excel saved the code {got!r} for {fmt!r} at {addr}")
        if stored.setdefault(fmt, got) != got:
            raise AssertionError(f"{case['id']}: Excel saved {fmt} as both {stored[fmt]!r} and {got!r}")
    return {"text": texts, "saved_formats": stored}


def measure_input(xl, wb, case, scratch):
    ws = wb.Worksheets("Main")
    check_inputs(ws, case["cells"], case["id"])
    texts = {}
    for addr, text in case["entries"].items():
        ws.Range(addr).Formula = text
        texts[addr] = ws.Range(addr).Text
    saved, _, _, _ = save(wb, scratch)
    sheet = saved["Main"]
    fmt = INPUT_FORMATS[case["axes"]["format"]]
    for addr in case["cells"]:
        if addr.startswith("C") and sheet.get(addr, blank_cell())["fmt"] != fmt:
            raise AssertionError(f"{case['id']}: probe {addr} saved {sheet.get(addr)} not format {fmt}")
    return {"cells": {addr: sheet.get(addr, blank_cell()) for addr in case["entries"]}, "text": texts}


def norm_main_rule(raw_sheet):
    """(type, operator, formulas) of each main-part cfRule, for the setup check."""
    out = []
    for cf in ET.fromstring(raw_sheet).findall("m:conditionalFormatting", NS):
        for r in cf.findall("m:cfRule", NS):
            out.append((cf.get("sqref"), r.get("type"), r.get("operator"), [x.text for x in r.findall("m:formula", NS)]))
    return out


def measure_cf(xl, wb, case, scratch):
    ws = wb.Worksheets("Main")
    check_inputs(ws, case["cells"], case["id"])
    if ws.Cells.FormatConditions.Count != 1:
        raise AssertionError(f"{case['id']}: Excel loaded {ws.Cells.FormatConditions.Count} rules")
    display = {}
    for addr in case["read"]:
        d = ws.Range(addr).DisplayFormat
        display[addr] = {"fill": hexcolor(d.Interior.Color) if d.Interior.Pattern != -4142 else None,
                         "font": hexcolor(d.Font.Color)}
    _, styles_raw, _, raw = save(wb, scratch)
    sheet = raw["Main"]
    spec = norm_main_rule(case["parts"]["sheets"]["Main"])
    got = norm_main_rule(sheet)
    if spec != got:
        raise AssertionError(f"{case['id']}: Excel saved {got}, spec {spec}")
    cf_xml = "".join(re.findall(r"<conditionalFormatting\b.*?</conditionalFormatting>", sheet, re.S))
    # The worksheet's own extLst: a data bar rule carries an extLst of its own inside conditionalFormatting.
    outside = re.sub(r"<conditionalFormatting\b.*?</conditionalFormatting>", "", sheet, flags=re.S)
    ext = re.search(r"<extLst>.*</extLst>", outside, re.S)
    dxfs = re.search(r"<dxfs\b[^>]*/>|<dxfs\b.*?</dxfs>", styles_raw, re.S)
    if case["spec_x14"] and (ext is None or "x14:conditionalFormatting" not in ext.group(0)):
        raise AssertionError(f"{case['id']}: Excel dropped the x14 part")
    return {"display": display, "cf_xml": cf_xml, "ext_xml": ext.group(0) if ext else "", "dxfs_xml": dxfs.group(0) if dxfs else ""}


def measure_autofill(xl, wb, case, scratch):
    ws = wb.Worksheets("Main")
    check_inputs(ws, case["cells"], case["id"])
    fill = case["fill"]
    ok = ws.Range(fill["source"]).AutoFill(ws.Range(fill["destination"]), XL_FILL[fill["kind"]])
    if not ok:
        raise AssertionError(f"{case['id']}: AutoFill returned {ok}")
    formulas, texts = {}, {}
    for addr in case["read"]:
        c = ws.Range(addr)
        formulas[addr] = c.Formula if c.HasFormula else None
        texts[addr] = c.Text
    saved, _, _, _ = save(wb, scratch)
    sheet = saved["Main"]
    for addr, spec in case["cells"].items():
        if addr.startswith("A") and sheet.get(addr, blank_cell())["v"] != num_text(spec["v"]):
            raise AssertionError(f"{case['id']}: data cell {addr} changed to {sheet.get(addr)}")
    return {"cells": {addr: sheet.get(addr, blank_cell()) for addr in case["read"]}, "formula": formulas, "text": texts}


def name_key(nm):
    return nm["name"].lower(), -1 if nm["scope"] is None else nm["scope"]


def measure_names(xl, wb, case, scratch):
    for name in case["order"]:
        check_inputs(wb.Worksheets(name), case["cells"][name], case["id"])
    saved, _, names, _ = save(wb, scratch)
    if sorted(names, key=name_key) != sorted(case["names"], key=name_key):
        raise AssertionError(f"{case['id']}: Excel saved names {names}, spec {case['names']}")
    order = list(case["order"])
    edit = case["excel_edit"]
    if edit:
        if edit[0] == "value":
            wb.Worksheets(edit[1]).Range(edit[2]).Formula = edit[3]
        elif edit[0] == "rename":
            wb.Worksheets(edit[1]).Name = edit[2]
            order[order.index(edit[1])] = edit[2]
        elif edit[0] == "delete":
            owner = wb.Worksheets(edit[2] + 1).Names if edit[2] is not None else wb.Names
            before = wb.Names.Count
            owner.Item(edit[1] if edit[2] is None else f"{case['order'][edit[2]]}!{edit[1]}").Delete()
            if wb.Names.Count != before - 1:
                raise AssertionError(f"{case['id']}: name delete removed {before - wb.Names.Count}")
    xl.CalculateFull()
    formulas = {}
    for ref in case["read"]:
        sheet, addr = ref.split("!")
        ws = wb.Worksheets(order[case["order"].index(sheet)])
        formulas[ref] = ws.Range(addr).Formula
    saved, _, names, _ = save(wb, scratch)
    cells = {}
    for ref in case["read"]:
        sheet, addr = ref.split("!")
        cells[ref] = saved[order[case["order"].index(sheet)]].get(addr, blank_cell())
    return {"cells": cells, "formula": formulas, "names": sorted(names, key=name_key), "order": order}


def save(wb, scratch):
    save.count += 1
    path = os.path.join(scratch, f"saved{save.count}.xlsx")
    wb.SaveAs(path, 51)
    return read_saved(path)


save.count = 0

MEASURE = {"display": measure_display, "input": measure_input, "cf": measure_cf, "autofill": measure_autofill, "names": measure_names}


def measure(xl, case, scratch):
    measure.count += 1
    path = os.path.join(scratch, f"case{measure.count}.xlsx")
    write_xlsx(path, case)
    wb = xl.Workbooks.Open(path)
    try:
        xl.CalculateFull()
        return MEASURE[case["family"]](xl, wb, case, scratch)
    finally:
        wb.Close(False)


measure.count = 0


def family_checks(cases):
    """An axis that should change Excel's answer must change it; otherwise the harness did not apply it."""
    by = {c["id"]: c for c in cases}
    copy = by["autofill/num1/copy/down"]["excel"]["cells"]
    series = by["autofill/num1/series/down"]["excel"]["cells"]
    if copy == series:
        raise AssertionError("AutoFill type had no effect: copy and series gave the same cells")
    months = by["autofill/date1/months/down"]["excel"]["cells"]
    days = by["autofill/date1/days/down"]["excel"]["cells"]
    if months == days:
        raise AssertionError("AutoFill type had no effect: months and days gave the same cells")
    a1 = by["cf/expr_rel/A1"]["excel"]["display"]
    a3 = by["cf/expr_rel/A3"]["excel"]["display"]
    if all(a1[k] == a3[k] for k in a3):
        print("note: expression rule anchored at A1 and A3 colour the same cells", flush=True)
    t1900 = by["display/date/1900/file"]["excel"]["text"]
    t1904 = by["display/date/1904/file"]["excel"]["text"]
    if t1900 == t1904:
        raise AssertionError("date system had no effect on date display")


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else "docs/office/excel-display.jsonl"
    only = sys.argv[2] if len(sys.argv) > 2 else None
    cases = display_cases() + input_cases() + cf_cases() + autofill_cases() + names_cases()
    if only:
        cases = [c for c in cases if c["id"].startswith(only)]
    ids = [c["id"] for c in cases]
    assert len(ids) == len(set(ids)), "duplicate case id"
    pythoncom.CoInitialize()
    xl = wc.DispatchEx("Excel.Application")
    try:
        xl.Visible = False
        xl.DisplayAlerts = False
        meta = {"meta": {"excel": xl.Version, "build": xl.Build, "language": xl.LanguageSettings.LanguageID(2),
                         "decimal": xl.DecimalSeparator, "measured": datetime.date.today().isoformat(), "year": datetime.date.today().year,
                         "generator": "tests/excel-oracle/excel_display.py", "cases": len(cases)}}
        lines = [json.dumps(meta, ensure_ascii=False)]
        with tempfile.TemporaryDirectory() as scratch:
            by_id = {c["id"]: c for c in cases}
            for i, case in enumerate(cases, start=1):
                try:
                    if "same_as" in case:
                        case["excel"] = by_id[case["same_as"]]["excel"]
                        continue
                    case["excel"] = measure(xl, case, scratch)
                except Exception:
                    print("failed case", case["id"], flush=True)
                    raise
                if i % 25 == 0:
                    print(f"{i}/{len(cases)}", flush=True)
        if not only:
            family_checks(cases)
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
