# -*- coding: utf-8 -*-
"""Measure how Excel evaluates and draws conditional formats under crossed conditions (docs/office/excel-test-method.md,
docs/office/excel-cf-axes.md).

    python -I tests/excel-oracle/excel_cf.py docs/office/excel-cf.jsonl [case id prefix]

Every case carries its workbook as the exact parts this script writes (`parts`: the worksheet XML with its
conditionalFormatting blocks and x14 extension, and the styles with the differential formats). Excel opens that file; the
Rust replay (crates/workbook-parity/tests/excel_cf_axes.rs) builds the same parts, so both start from identical bytes. No
expected value is written here: every `excel` field is what this Excel showed or printed.

Axes:
- rule: cellIs operators (numbers, text, absolute and relative references), expression (relative, absolute, column- or
  row-fixed references, ROW, IS functions, a range function), top/bottom N and N %, above/below average with and without
  equality and standard deviations, duplicate/unique, text contains/not/begins/ends (wildcards, digits), blanks/errors,
  dates occurring (10 periods), 2- and 3-colour scales (min/max, number, percent, percentile, formula), data bars (axis
  auto/middle/none, solid/gradient, number/percentile bounds, hidden value, Excel 2007 bars without x14, right-to-left,
  minimum/maximum length) and icon sets (reverse, number/percentile/formula thresholds, `gte="0"`, hidden value, an
  Excel 2010 set).
- values: numbers with ties, negatives and zero, text (case variants, numeric text, a wildcard), a blank, an error and a
  boolean, in one 16-value list.
- applied range: one column from row 1 (`col`), one column from row 3 with other values above it (`col3`), a 4 x 4 block
  (`grid`), and two separate columns with other values between them (`multi`).
- priority and stopIfTrue: overlapping rules in one block and in two blocks, format rules against colour scales, data
  bars and icon sets.

Truth per cell of the observed block:
- Range.DisplayFormat: `fill` (Interior.Color, null when the pattern is none), `font` (Font.Color) and `bold`.
- Excel's PDF (ExportAsFixedFormat, gridlines printed) for the data bar, icon and priority families: `bar` (left and right
  edge as fractions of the cell box), `bar_color` (solid fill, or the saturated end of a gradient picture),
  `bar_gradient`, `axis` (fraction of the cell box), `icon` (`set/k`, k = 0 for the lowest icon, from the `calib` cases),
  `shown` (the value is printed). The cell boxes come from the printed gridlines.

Self-checks: the input cells read back as written (Value2); Excel loaded the expected number of rules; the rules Excel saved
equal the written ones (priority order, type, operator, formulas, thresholds, colours, the differential format each rule
points at; x14 attributes as a superset); the printed page has one gridline per column and row edge; each calibration set
shows as many distinct icon pictures as it has icons; axes that must change Excel's answer do (family_checks).

Excel runs in its own DispatchEx instance, invisible, and is quit in `finally`; the user's Excel is never touched. Needs
pywin32, Pillow and PyMuPDF.
"""
import datetime
import hashlib
import io
import json
import os
import re
import sys
import tempfile
import xml.etree.ElementTree as ET

import pymupdf
import pythoncom
import win32com.client as wc
from PIL import Image

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from excel_display import (  # noqa: E402
    DATA_BAR_EXT, X14, X14_EXT, XM, attr, b, cells_in, cell_xml, check_inputs, col, e, f, hexcolor, n, pos, s, write_xlsx,
)

M = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
MT = "{%s}" % M
X14T = "{%s}" % X14
XMT = "{%s}" % XM
ROOT = (f'<worksheet xmlns="{M}" xmlns:r="{R}" xmlns:x14="{X14}" xmlns:xm="{XM}" '
        f'xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006">')
COLS = '<cols><col min="1" max="6" width="11" customWidth="1"/></cols>'
PAGE = ('<printOptions gridLines="1"/><pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/>'
        '<pageSetup paperSize="9" orientation="portrait"/>')
# Printed area of every case: A1:F20 (constants in E1:E2, the sentinel in F20).
USED_ROWS, USED_COLS = 20, 6
CONSTANTS = {"E1": n(7), "E2": n(12), "F20": s("end")}

# Differential formats: A fill + font + bold, B fill + font, C font + bold without fill.
DXFS = ('<dxf><font><b/><color rgb="FF9C0006"/></font><fill><patternFill><bgColor rgb="FFFFC7CE"/></patternFill></fill></dxf>'
        '<dxf><font><color rgb="FF006100"/></font><fill><patternFill><bgColor rgb="FFC6EFCE"/></patternFill></fill></dxf>'
        '<dxf><font><b/><color rgb="FF0000FF"/></font></dxf>')

# ---------------------------------------------------------------- values and ranges

V = [n(5), n(10), n(10), s("abc"), None, n(-3), e("#N/A"), n(7.5), s("ABC"), b(True), n(0), n(20), s("10"), n(2.5), s("a*c"), n(-8)]
DISTRACT = [n(100), n(-100), s("abc"), n(10), n(1000), n(-7), n(3), n(30)]
DATES = [f("=TODAY()"), f("=TODAY()-1"), f("=TODAY()+1"), f("=TODAY()-6"), f("=TODAY()-7"), f("=TODAY()+7"),
         f("=EDATE(TODAY(),-1)"), f("=EDATE(TODAY(),1)"), s("x"), None, n(0)]


def shape(name):
    """(cells, sqref, anchor row, observed block)."""
    cells = {}
    if name == "col":
        cells.update({f"A{i}": v for i, v in enumerate(V, start=1)})
        return cells, "A1:A16", 1, "A1:A16"
    if name == "col3":
        cells.update({f"A{i}": v for i, v in enumerate(V, start=3)})
        cells["A1"], cells["A2"] = DISTRACT[0], DISTRACT[1]
        return cells, "A3:A18", 3, "A1:A18"
    if name == "grid":
        for i, v in enumerate(V):
            cells[f"{col(i % 4 + 1)}{i // 4 + 1}"] = v
        return cells, "A1:D4", 1, "A1:D4"
    if name == "multi":
        cells.update({f"A{i}": v for i, v in enumerate(V[:8], start=1)})
        cells.update({f"C{i}": v for i, v in enumerate(V[8:], start=1)})
        cells.update({f"B{i}": v for i, v in enumerate(DISTRACT, start=1)})
        return cells, "A1:A8 C1:C8", 1, "A1:C8"
    if name == "dates":
        cells.update({f"A{i}": v for i, v in enumerate(DATES, start=1)})
        return cells, "A1:A11", 1, "A1:A11"
    raise ValueError(name)


def refs(text, row):
    return (text.replace("{$A}", f"$A{row}").replace("{A$}", "A$" + str(row)).replace("{A}", f"A{row}")
            .replace("{B}", f"B{row}"))


# ---------------------------------------------------------------- rules

def q(text):
    return attr(text)


def cell_is(op, *formulas, dxf=0):
    body = "".join(f"<formula>{q(x)}</formula>" for x in formulas)
    return f'<cfRule type="cellIs" dxfId="{dxf}" priority="{{p}}"{{stop}} operator="{op}">{body}</cfRule>'


def expr(formula, dxf=0):
    return f'<cfRule type="expression" dxfId="{dxf}" priority="{{p}}"{{stop}}><formula>{q(formula)}</formula></cfRule>'


def text_rule(kind, text, formula, dxf=0):
    # Excel spells the operator of notContainsText as notContains.
    op = "notContains" if kind == "notContainsText" else kind
    return (f'<cfRule type="{kind}" dxfId="{dxf}" priority="{{p}}"{{stop}} operator="{op}" text="{q(text)}">'
            f'<formula>{q(formula)}</formula></cfRule>')


def plain(kind, formula, dxf=0):
    return f'<cfRule type="{kind}" dxfId="{dxf}" priority="{{p}}"{{stop}}><formula>{q(formula)}</formula></cfRule>'


def top(rank, bottom=False, percent=False, dxf=0):
    extra = (' percent="1"' if percent else "") + (' bottom="1"' if bottom else "")
    return f'<cfRule type="top10" dxfId="{dxf}" priority="{{p}}"{{stop}}{extra} rank="{rank}"/>'


def average(above=True, equal=False, sd=0, dxf=0):
    extra = ("" if above else ' aboveAverage="0"') + (' equalAverage="1"' if equal else "") + (f' stdDev="{sd}"' if sd else "")
    return f'<cfRule type="aboveAverage" dxfId="{dxf}" priority="{{p}}"{{stop}}{extra}/>'


def dup(unique=False, dxf=0):
    return f'<cfRule type="{"uniqueValues" if unique else "duplicateValues"}" dxfId="{dxf}" priority="{{p}}"{{stop}}/>'


def period(name, formula, dxf=0):
    return f'<cfRule type="timePeriod" dxfId="{dxf}" priority="{{p}}"{{stop}} timePeriod="{name}"><formula>{q(formula)}</formula></cfRule>'


def cfvo(kind, val=None, gte=None):
    v = f' val="{q(val)}"' if val is not None else ""
    g = f' gte="{gte}"' if gte is not None else ""
    return f'<cfvo type="{kind}"{v}{g}/>'


def scale(points, colors):
    body = "".join(cfvo(*p) for p in points) + "".join(f'<color rgb="FF{c}"/>' for c in colors)
    return f'<cfRule type="colorScale" priority="{{p}}"><colorScale>{body}</colorScale></cfRule>'


def x14_cfvo(kind, val=None):
    if val is None:
        return f'<x14:cfvo type="{kind}"/>'
    return f'<x14:cfvo type="{kind}"><xm:f>{q(val)}</xm:f></x14:cfvo>'


class Bar:
    """A data bar: the main-part rule, and (unless `legacy`) the x14 rule linked by GUID."""

    count = 0

    def __init__(self, points=(("min",), ("max",)), color="638EC6", show_value=True, x14_points=None, legacy=False,
                 negative="FF0000", axis="000000", **attrs):
        Bar.count += 1
        self.guid = "{00000000-0000-0000-0000-%012X}" % Bar.count
        self.points, self.color, self.show_value, self.legacy = points, color, show_value, legacy
        self.x14_points = x14_points or points
        self.negative, self.axis, self.attrs = negative, axis, {"minLength": "0", "maxLength": "100", **attrs}

    def main(self):
        sv = "" if self.show_value else ' showValue="0"'
        # Lengths other than Excel 2010's 0-100 are also written on the main bar (Excel drops x14-only lengths).
        if (self.attrs["minLength"], self.attrs["maxLength"]) != ("0", "100") and not self.legacy:
            sv = f' minLength="{self.attrs["minLength"]}" maxLength="{self.attrs["maxLength"]}"' + sv
        body = "".join(cfvo(*p) for p in self.points) + f'<color rgb="FF{self.color}"/>'
        ext = "" if self.legacy else (f'<extLst><ext uri="{DATA_BAR_EXT}" xmlns:x14="{X14}"><x14:id>{self.guid}</x14:id></ext></extLst>')
        return f'<cfRule type="dataBar" priority="{{p}}"><dataBar{sv}>{body}</dataBar>{ext}</cfRule>'

    def x14(self, sqref):
        if self.legacy:
            return ""
        a = "".join(f' {k}="{v}"' for k, v in self.attrs.items())
        kids = "".join(x14_cfvo(*p) for p in self.x14_points)
        if self.negative:
            kids += f'<x14:negativeFillColor rgb="FF{self.negative}"/>'
        if self.axis:
            kids += f'<x14:axisColor rgb="FF{self.axis}"/>'
        return (f'<x14:conditionalFormatting xmlns:xm="{XM}"><x14:cfRule type="dataBar" id="{self.guid}"><x14:dataBar{a}>{kids}'
                f'</x14:dataBar></x14:cfRule><xm:sqref>{sqref}</xm:sqref></x14:conditionalFormatting>')


def icons(set_name, points, reverse=False, show_value=True):
    a = (f' iconSet="{set_name}"' if set_name != "3TrafficLights1" else "") + (' reverse="1"' if reverse else "") + ("" if show_value else ' showValue="0"')
    return f'<cfRule type="iconSet" priority="{{p}}"><iconSet{a}>{"".join(cfvo(*p) for p in points)}</iconSet></cfRule>'


class X14Icons:
    """An Excel 2010 icon set (3Stars, 3Triangles, 5Boxes), written only in the x14 part."""

    count = 0

    def __init__(self, set_name, points):
        X14Icons.count += 1
        self.guid = "{00000000-0000-0000-0001-%012X}" % X14Icons.count
        self.set_name, self.points = set_name, points

    def x14(self, sqref, priority):
        kids = "".join(x14_cfvo(*p) for p in self.points)
        return (f'<x14:conditionalFormatting xmlns:xm="{XM}"><x14:cfRule type="iconSet" priority="{priority}" id="{self.guid}">'
                f'<x14:iconSet iconSet="{self.set_name}">{kids}</x14:iconSet></x14:cfRule><xm:sqref>{sqref}</xm:sqref></x14:conditionalFormatting>')


PCT3 = [("percent", "0"), ("percent", "33"), ("percent", "67")]
RED, YELLOW, GREEN = "F8696B", "FFEB84", "63BE7B"

FORMAT_RULES = {
    # cellIs
    "cell_gt7": cell_is("greaterThan", "7"),
    "cell_lt5": cell_is("lessThan", "5"),
    "cell_between": cell_is("between", "5", "10"),
    "cell_notbetween": cell_is("notBetween", "5", "10"),
    "cell_eq10": cell_is("equal", "10"),
    "cell_ne10": cell_is("notEqual", "10"),
    "cell_eq_text": cell_is("equal", '"abc"'),
    "cell_ge_text": cell_is("greaterThanOrEqual", '"b"'),
    "cell_le_abs": cell_is("lessThanOrEqual", "$E$1"),
    "cell_gt_rel": cell_is("greaterThan", "{B}"),
    # expression
    "expr_rel": expr("{A}>6"),
    "expr_abs": expr("$A$1>4"),
    "expr_colfix": expr("{$A}>$E$1"),
    "expr_rowfix": expr("{A$}>6"),
    "expr_row": expr("MOD(ROW(),2)=0"),
    "expr_iserror": expr("ISERROR({A})"),
    "expr_isblank": expr("ISBLANK({A})"),
    "expr_istext": expr("ISTEXT({A})"),
    "expr_and": expr("AND(ISNUMBER({A}),{A}<10)"),
    "expr_range": expr("{A}>AVERAGE($A$1:$D$18)"),
    # top/bottom
    "top3": top(3),
    "bottom2": top(2, bottom=True),
    "top25pct": top(25, percent=True),
    "bottom10pct": top(10, bottom=True, percent=True),
    "top1": top(1),
    # average
    "avg_above": average(),
    "avg_below": average(above=False),
    "avg_above_eq": average(equal=True),
    "avg_below_eq": average(above=False, equal=True),
    "avg_sd1_above": average(sd=1),
    "avg_sd1_below": average(above=False, sd=1),
    "avg_sd2_above": average(sd=2),
    # duplicates
    "duplicate": dup(),
    "unique": dup(unique=True),
    # text
    "text_contains_b": text_rule("containsText", "b", 'NOT(ISERROR(SEARCH("b",{A})))'),
    "text_not_contains_b": text_rule("notContainsText", "b", 'ISERROR(SEARCH("b",{A}))'),
    "text_begins_a": text_rule("beginsWith", "a", 'LEFT({A},LEN("a"))="a"'),
    "text_ends_c": text_rule("endsWith", "c", 'RIGHT({A},LEN("c"))="c"'),
    "text_contains_1": text_rule("containsText", "1", 'NOT(ISERROR(SEARCH("1",{A})))'),
    "text_contains_wild": text_rule("containsText", "a*c", 'NOT(ISERROR(SEARCH("a*c",{A})))'),
    # blanks and errors
    "blanks": plain("containsBlanks", "LEN(TRIM({A}))=0"),
    "no_blanks": plain("notContainsBlanks", "LEN(TRIM({A}))>0"),
    "errors": plain("containsErrors", "ISERROR({A})"),
    "no_errors": plain("notContainsErrors", "NOT(ISERROR({A}))"),
}

PERIODS = {
    "today": "FLOOR({A},1)=TODAY()",
    "yesterday": "FLOOR({A},1)=TODAY()-1",
    "tomorrow": "FLOOR({A},1)=TODAY()+1",
    "last7Days": "AND(TODAY()-FLOOR({A},1)<=6,FLOOR({A},1)<=TODAY())",
    "thisWeek": "AND(TODAY()-ROUNDDOWN({A},0)<=WEEKDAY(TODAY())-1,ROUNDDOWN({A},0)-TODAY()<=7-WEEKDAY(TODAY()))",
    "lastWeek": "AND(TODAY()-ROUNDDOWN({A},0)>=(WEEKDAY(TODAY())),TODAY()-ROUNDDOWN({A},0)<(WEEKDAY(TODAY())+7))",
    "nextWeek": "AND(ROUNDDOWN({A},0)-TODAY()>(7-WEEKDAY(TODAY())),ROUNDDOWN({A},0)-TODAY()<(15-WEEKDAY(TODAY())))",
    "thisMonth": "AND(MONTH({A})=MONTH(TODAY()),YEAR({A})=YEAR(TODAY()))",
    "lastMonth": "AND(MONTH({A})=MONTH(EDATE(TODAY(),0-1)),YEAR({A})=YEAR(EDATE(TODAY(),0-1)))",
    "nextMonth": "AND(MONTH({A})=MONTH(EDATE(TODAY(),0+1)),YEAR({A})=YEAR(EDATE(TODAY(),0+1)))",
}

SCALES = {
    "scale2_minmax": scale([("min",), ("max",)], [RED, GREEN]),
    "scale3_pctl50": scale([("min",), ("percentile", "50"), ("max",)], [RED, YELLOW, GREEN]),
    "scale2_num": scale([("num", "0"), ("num", "10")], [RED, GREEN]),
    "scale3_percent": scale([("percent", "10"), ("percent", "50"), ("percent", "90")], [RED, YELLOW, GREEN]),
    "scale2_pctl": scale([("percentile", "25"), ("percentile", "75")], ["FFFFFF", "5A8AC6"]),
    "scale2_formula": scale([("formula", "$E$1"), ("formula", "$E$2")], [RED, GREEN]),
}


def bars():
    return {
        "bar_auto": Bar(x14_points=[("autoMin",), ("autoMax",)]),
        "bar_solid": Bar(gradient="0"),
        "bar_middle": Bar(gradient="0", negative="00B050", axis="7030A0", axisPosition="middle"),
        "bar_noaxis": Bar(gradient="0", negative=None, axis=None, negativeBarColorSameAsPositive="1", axisPosition="none"),
        "bar_num": Bar(points=[("num", "0"), ("num", "10")], gradient="0"),
        "bar_pctl": Bar(points=[("percentile", "10"), ("percentile", "90")], gradient="0"),
        "bar_hidden": Bar(show_value=False, gradient="0"),
        "bar_2007": Bar(legacy=True),
        "bar_rtl": Bar(gradient="0", direction="rightToLeft"),
        "bar_length": Bar(gradient="0", minLength="20", maxLength="80"),
    }


ICONS = {
    "icon_traffic": icons("3TrafficLights1", PCT3),
    "icon_arrows_reverse": icons("3Arrows", PCT3, reverse=True),
    "icon_rating_num": icons("4Rating", [("percent", "0"), ("num", "0"), ("num", "5"), ("num", "10")]),
    "icon_5arrows_pctl": icons("5Arrows", [("percentile", "0"), ("percentile", "20"), ("percentile", "40"), ("percentile", "60"), ("percentile", "80")]),
    "icon_symbols_hidden": icons("3Symbols", PCT3, show_value=False),
    "icon_flags_gt": icons("3Flags", [("percent", "0"), ("num", "5", "0"), ("num", "10", "0")]),
    "icon_quarters_formula": icons("5Quarters", [("percent", "0"), ("formula", "$E$1"), ("formula", "$E$2"), ("num", "15"), ("num", "18")]),
}
ICON_SET_OF = {"icon_traffic": "3TrafficLights1", "icon_arrows_reverse": "3Arrows", "icon_rating_num": "4Rating",
               "icon_5arrows_pctl": "5Arrows", "icon_symbols_hidden": "3Symbols", "icon_flags_gt": "3Flags",
               "icon_quarters_formula": "5Quarters", "icon_stars": "3Stars"}
MAIN_SETS = ["3Arrows", "3ArrowsGray", "3Flags", "3TrafficLights1", "3TrafficLights2", "3Signs", "3Symbols", "3Symbols2",
             "4Arrows", "4ArrowsGray", "4RedToBlack", "4Rating", "4TrafficLights", "5Arrows", "5ArrowsGray", "5Rating", "5Quarters"]
X14_SETS = ["3Stars", "3Triangles", "5Boxes"]


# ---------------------------------------------------------------- cases

def styles():
    return (f'<styleSheet xmlns="{M}"><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts>'
            '<fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills>'
            '<borders count="1"><border/></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>'
            '<cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/></cellXfs>'
            '<cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles>'
            f'<dxfs count="3">{DXFS}</dxfs></styleSheet>')


def sheet(cells, blocks, x14=""):
    """blocks: [(sqref, [rule XML with {p} and {stop} filled])]."""
    rows = {}
    for addr, spec in cells.items():
        if spec is None:
            continue
        r, c = pos(addr)
        rows.setdefault(r, []).append((c, cell_xml(addr, spec, 0)))
    out = [ROOT, COLS, "<sheetData>"]
    for r in sorted(rows):
        out.append(f'<row r="{r}">' + "".join(x for _, x in sorted(rows[r])) + "</row>")
    out.append("</sheetData>")
    for sqref, rules in blocks:
        if rules:
            out.append(f'<conditionalFormatting sqref="{sqref}">{"".join(rules)}</conditionalFormatting>')
    out.append(PAGE)
    if x14:
        out.append(f'<extLst><ext uri="{X14_EXT}" xmlns:x14="{X14}"><x14:conditionalFormattings>{x14}</x14:conditionalFormattings></ext></extLst>')
    out.append("</worksheet>")
    return "".join(out)


def fill_rule(template, p, stop=False):
    return template.replace("{p}", str(p)).replace("{stop}", ' stopIfTrue="1"' if stop else "")


def make_case(cid, family, axes, cells, blocks, x14, observe, pdf, bugs=(), expected_rules=None, **extra):
    all_cells = dict(cells)
    all_cells.update(CONSTANTS)
    count = expected_rules if expected_rules is not None else sum(len(r) for _, r in blocks)
    return {"id": cid, "family": family, "bugs": list(bugs), "axes": axes, "order": ["Main"], "names": [], "date1904": False,
            "cells": all_cells, "rules": count, "read": observe, "pdf": pdf,
            "parts": {"sheets": {"Main": sheet(all_cells, blocks, x14)}, "styles": styles()}, **extra}


def format_cases():
    cases = []
    for name, template in FORMAT_RULES.items():
        for shp in ["col", "col3", "grid", "multi"]:
            cells, sqref, row, block = shape(shp)
            rule = fill_rule(refs(template, row), 1)
            cases.append(make_case(f"format/{name}/{shp}", "format", {"rule": name, "range": shp}, cells, [(sqref, [rule])], "",
                                   cells_in_list(block), False))
    for name, formula in PERIODS.items():
        cells, sqref, row, block = shape("dates")
        rule = fill_rule(period(name, refs(formula, row)), 1)
        cases.append(make_case(f"period/{name}/dates", "period", {"rule": name, "range": "dates"}, cells, [(sqref, [rule])], "",
                               cells_in_list(block), False))
    return cases


def cells_in_list(block):
    out = []
    for part in block.split():
        out += cells_in(part)
    return out


def visual_cases():
    cases = []
    for name, template in SCALES.items():
        for shp in ["col", "grid", "multi"]:
            cells, sqref, row, block = shape(shp)
            cases.append(make_case(f"scale/{name}/{shp}", "scale", {"rule": name, "range": shp}, cells,
                                   [(sqref, [fill_rule(template, 1)])], "", cells_in_list(block), False))
    for shp in ["col", "grid", "multi"]:
        for name, bar in bars().items():
            cells, sqref, row, block = shape(shp)
            cases.append(make_case(f"bar/{name}/{shp}", "bar", {"rule": name, "range": shp}, cells,
                                   [(sqref, [fill_rule(bar.main(), 1)])], bar.x14(sqref), cells_in_list(block), True, bugs=[50]))
        for name, template in ICONS.items():
            cells, sqref, row, block = shape(shp)
            cases.append(make_case(f"icon/{name}/{shp}", "icon", {"rule": name, "range": shp, "set": ICON_SET_OF[name]}, cells,
                                   [(sqref, [fill_rule(template, 1)])], "", cells_in_list(block), True))
        cells, sqref, row, block = shape(shp)
        stars = X14Icons("3Stars", [("percent", "0"), ("percent", "33"), ("percent", "67")])
        cases.append(make_case(f"icon/icon_stars/{shp}", "icon", {"rule": "icon_stars", "range": shp, "set": "3Stars"}, cells,
                               [], stars.x14(sqref, 1), cells_in_list(block), True, expected_rules=1))
    return cases


def calib_cases():
    """Each icon k of a set on the value k + 0.5 with number thresholds 0, 1, ...: the picture Excel prints for icon k."""
    cases = []
    for name in MAIN_SETS + X14_SETS:
        k = int(name[0])
        cells = {f"A{i + 1}": n(i + 0.5) for i in range(k)}
        points = [("num", str(i)) for i in range(k)]
        sqref = f"A1:A{k}"
        if name in X14_SETS:
            blocks, x14, count = [], X14Icons(name, points).x14(sqref, 1), 1
        else:
            blocks, x14, count = [(sqref, [fill_rule(icons(name, points), 1)])], "", None
        cases.append(make_case(f"calib/{name}", "calib", {"set": name}, cells, blocks, x14, [f"A{i + 1}" for i in range(k)], True,
                               expected_rules=count, set=name, icons=k))
    return cases


def priority_cases():
    cells, sqref, row, block = shape("col")
    observe = cells_in_list(block)
    solid = lambda color="638EC6": Bar(gradient="0", color=color)
    gt5 = cell_is("greaterThan", "5")
    gt0_b = cell_is("greaterThan", "0", dxf=1)
    lt15_b = cell_is("lessThan", "15", dxf=1)
    s2, s3 = SCALES["scale2_minmax"], SCALES["scale3_pctl50"]
    specs = []
    specs.append(("merge", [(sqref, [fill_rule(gt5, 1), fill_rule(gt0_b, 2)])], ""))
    specs.append(("stop", [(sqref, [fill_rule(gt5, 1, True), fill_rule(gt0_b, 2)])], ""))
    specs.append(("stop_lower", [(sqref, [fill_rule(gt0_b, 1), fill_rule(gt5, 2, True)])], ""))
    specs.append(("partial", [(sqref, [fill_rule(cell_is("greaterThan", "5", dxf=2), 1), fill_rule(gt0_b, 2)])], ""))
    specs.append(("scale_first", [(sqref, [fill_rule(s2, 1), fill_rule(gt5, 2)])], ""))
    specs.append(("fill_first", [(sqref, [fill_rule(gt5, 1), fill_rule(s2, 2)])], ""))
    specs.append(("stop_scale", [(sqref, [fill_rule(cell_is("greaterThan", "5", dxf=2), 1, True), fill_rule(s2, 2)])], ""))
    bar = solid()
    specs.append(("stop_bar", [(sqref, [fill_rule(gt5, 1, True), fill_rule(bar.main(), 2)])], bar.x14(sqref)))
    specs.append(("stop_icon", [(sqref, [fill_rule(gt5, 1, True), fill_rule(icons("3Arrows", PCT3), 2)])], ""))
    bar = solid()
    specs.append(("bar_scale", [(sqref, [fill_rule(bar.main(), 1), fill_rule(s2, 2)])], bar.x14(sqref)))
    b1, b2 = solid(), solid("FF555A")
    specs.append(("two_bars", [(sqref, [fill_rule(b1.main(), 1), fill_rule(b2.main(), 2)])], b1.x14(sqref) + b2.x14(sqref)))
    specs.append(("two_icons", [(sqref, [fill_rule(icons("3Arrows", PCT3), 1), fill_rule(icons("3Flags", PCT3), 2)])], ""))
    specs.append(("overlap", [(sqref, [fill_rule(gt5, 2)]), ("A5:A12", [fill_rule(lt15_b, 1)])], ""))
    specs.append(("overlap_stop", [(sqref, [fill_rule(gt5, 2)]), ("A5:A12", [fill_rule(lt15_b, 1, True)])], ""))
    specs.append(("two_scales", [(sqref, [fill_rule(s2, 2)]), ("A1:A8", [fill_rule(s3, 1)])], ""))
    specs.append(("top_bottom", [(sqref, [fill_rule(top(3), 1), fill_rule(top(3, bottom=True, dxf=1), 2)])], ""))
    return [make_case(f"priority/{name}/col", "priority", {"rule": name, "range": "col"}, cells, blocks, x14, observe, True)
            for name, blocks, x14 in specs]


# ---------------------------------------------------------------- reading what Excel saved

def canon(el):
    """Tag, sorted attributes, text and children of an element, as text."""
    tag = el.tag.split("}")[-1]
    attrs = ",".join(f"{k.split('}')[-1]}={v}" for k, v in sorted(el.attrib.items()))
    text = (el.text or "").strip()
    return f"{tag}[{attrs}]{text}(" + "".join(canon(c) for c in el) + ")"


def dxf_list(styles_xml):
    out = []
    root = ET.fromstring(styles_xml)
    dxfs = root.find(MT + "dxfs")
    for d in (list(dxfs) if dxfs is not None else []):
        font = d.find(MT + "font")
        color = font.find(MT + "color") if font is not None else None
        bold = font is not None and font.find(MT + "b") is not None
        bg = d.find(f"{MT}fill/{MT}patternFill/{MT}bgColor")
        out.append(f"font={color.get('rgb') if color is not None else None},bold={bold},fill={bg.get('rgb') if bg is not None else None}")
    return out


def rule_list(sheet_xml, styles_xml):
    """Every rule in priority order: (sqref, canonical rule). Main rules lose `priority`, `dxfId` (replaced by the format it
    points at) and the x14 link; x14 rules lose `priority` and `id`."""
    root = ET.fromstring(sheet_xml)
    dxfs = dxf_list(styles_xml)
    rules = []
    for cf in root.findall(MT + "conditionalFormatting"):
        for r in cf.findall(MT + "cfRule"):
            a = dict(r.attrib)
            p = int(a.pop("priority"))
            if "dxfId" in a:
                a["dxf"] = dxfs[int(a.pop("dxfId"))]
            kids = [c for c in r if c.tag != MT + "extLst"]
            rules.append((p, cf.get("sqref"), "main:" + ",".join(f"{k}={v}" for k, v in sorted(a.items())) + "".join(canon(c) for c in kids)))
    x14 = []
    for cf in root.iter(X14T + "conditionalFormatting"):
        sq = cf.find(XMT + "sqref").text
        for r in cf.findall(X14T + "cfRule"):
            body = [c for c in r]
            x14.append((r.get("type"), r.get("priority"), sq, body))
            if r.get("priority") is not None:
                rules.append((int(r.get("priority")), sq, "x14:" + r.get("type") + "".join(canon(c) for c in body)))
    rules.sort(key=lambda t: t[0])
    return [(sq, text) for _, sq, text in rules], x14


def x14_attrs(entries):
    """(type, sqref, attributes and children of the rule body) per x14 rule."""
    out = []
    for kind, _, sq, body in entries:
        for el in body:
            out.append((kind, sq, el.tag.split("}")[-1], dict(el.attrib), [canon(c) for c in el]))
    return out


def check_saved(case, saved_sheet, saved_styles):
    spec_rules, spec_x14 = rule_list(case["parts"]["sheets"]["Main"], case["parts"]["styles"])
    got_rules, got_x14 = rule_list(saved_sheet, saved_styles)
    if spec_rules != got_rules:
        raise AssertionError(f"{case['id']}: Excel saved rules\n{got_rules}\nspec\n{spec_rules}")
    want, got = x14_attrs(spec_x14), x14_attrs(got_x14)
    if len(want) != len(got):
        raise AssertionError(f"{case['id']}: Excel saved {len(got)} x14 rules, spec {len(want)}")
    for w, g in zip(want, got):
        if w[:3] != g[:3] or any(g[3].get(k) != v for k, v in w[3].items()) or not all(c in g[4] for c in w[4]):
            raise AssertionError(f"{case['id']}: Excel saved x14 {g}, spec {w}")


# ---------------------------------------------------------------- the printed page

def clusters(values, gap=1.5):
    out = []
    for v in sorted(values):
        if out and v - out[-1][-1] < gap:
            out[-1].append(v)
        else:
            out.append([v])
    return [sum(c) / len(c) for c in out]


def pixel_hash(data):
    return hashlib.sha1(Image.open(io.BytesIO(data)).convert("RGBA").tobytes()).hexdigest()[:16]


def hex_rgb(rgb):
    return "#%02X%02X%02X" % tuple(int(round(x)) for x in rgb[:3])


def page_facts(path, read, case_id):
    """Per observed cell: bar edges, bar colour and kind, axis, icon picture hash and printed text."""
    doc = pymupdf.open(path)
    try:
        if len(doc) != 1:
            raise AssertionError(f"{case_id}: Excel printed {len(doc)} pages")
        page = doc[0]
        drawings = page.get_drawings()
        xs, ys, strokes, fills = [], [], [], []
        for d in drawings:
            color = d.get("color")
            for item in d["items"]:
                if item[0] == "l" and d["type"] in ("s", "fs"):
                    p1, p2 = item[1], item[2]
                    strokes.append((p1, p2, color))
                    black = color is not None and max(color) < 0.01
                    if black and abs(p1.x - p2.x) < 0.01 and abs(p2.y - p1.y) >= 12:
                        xs.append(p1.x)
                    if black and abs(p1.y - p2.y) < 0.01 and abs(p2.x - p1.x) >= 12:
                        ys.append(p1.y)
            if d["type"] == "f" and d.get("fill") is not None:
                fills.append((d["rect"], d["fill"]))
        xs, ys = clusters(xs), clusters(ys)
        if len(xs) != USED_COLS + 1 or len(ys) != USED_ROWS + 1:
            raise AssertionError(f"{case_id}: gridlines give {len(xs) - 1} columns and {len(ys) - 1} rows")

        def cell_of(x, y):
            c = next((i for i in range(USED_COLS) if xs[i] <= x < xs[i + 1]), None)
            r = next((i for i in range(USED_ROWS) if ys[i] <= y < ys[i + 1]), None)
            return None if c is None or r is None else f"{col(c + 1)}{r + 1}"

        def box(addr):
            r, c = pos(addr)
            return xs[c - 1], ys[r - 1], xs[c], ys[r]

        facts = {a: {"shown": False} for a in read}
        bars = {}
        for rect, rgb in fills:
            addr = cell_of((rect.x0 + rect.x1) / 2, (rect.y0 + rect.y1) / 2)
            if addr not in facts or max(rgb) < 0.01:
                continue
            l, t, r, bt = box(addr)
            # A bar is shorter than the cell (a fill is not) and taller than half of it (a dash of the axis is not).
            if 0.5 * (bt - t) < rect.height < 0.85 * (bt - t) and rect.width > 0.2:
                bars.setdefault(addr, []).append((rect.x0, rect.x1, hex_rgb([x * 255 for x in rgb]), False))
        for blk in page.get_text("dict", flags=pymupdf.TEXT_PRESERVE_IMAGES)["blocks"]:
            x0, y0, x1, y1 = blk["bbox"]
            addr = cell_of((x0 + x1) / 2, (y0 + y1) / 2)
            if blk["type"] == 1:
                if addr not in facts:
                    continue
                im = Image.open(io.BytesIO(blk["image"])).convert("RGB")
                if im.size == (24, 24) and abs((x1 - x0) - 12) < 1:
                    facts[addr]["icon_hash"] = pixel_hash(blk["image"])
                else:
                    w, h = im.size
                    ends = [im.getpixel((0, h // 2)), im.getpixel((w - 1, h // 2))]
                    end = max(ends, key=lambda p: sum(255 - c for c in p))
                    bars.setdefault(addr, []).append((x0, x1, hex_rgb(end), True))
            else:
                for line in blk.get("lines", []):
                    for span in line["spans"]:
                        if not span["text"].strip():
                            continue
                        sx0, sy0, sx1, sy1 = span["bbox"]
                        a = cell_of((sx0 + sx1) / 2, (sy0 + sy1) / 2)
                        if a in facts:
                            facts[a]["shown"] = True
        for addr, parts in bars.items():
            l, t, r, bt = box(addr)
            w = r - l
            facts[addr]["bar"] = [round((min(p[0] for p in parts) - l) / w, 3), round((max(p[1] for p in parts) - l) / w, 3)]
            facts[addr]["bar_color"] = parts[0][2]
            facts[addr]["bar_gradient"] = parts[0][3]
        for p1, p2, color in strokes:
            if abs(p1.x - p2.x) > 0.01:
                continue
            addr = cell_of(p1.x, (p1.y + p2.y) / 2)
            if addr not in facts:
                continue
            l, t, r, bt = box(addr)
            if abs(p2.y - p1.y) < 0.5 * (bt - t) and l + 0.5 < p1.x < r - 0.5:
                facts[addr].setdefault("axis_x", []).append(p1.x)
        for addr, fact in facts.items():
            if "axis_x" in fact:
                l, t, r, bt = box(addr)
                xs_ = fact.pop("axis_x")
                fact["axis"] = round((sum(xs_) / len(xs_) - l) / (r - l), 3)
        return facts
    finally:
        doc.close()


# ---------------------------------------------------------------- Excel side

def read_parts(path):
    import zipfile
    with zipfile.ZipFile(path) as z:
        return z.read("xl/worksheets/sheet1.xml").decode("utf-8"), z.read("xl/styles.xml").decode("utf-8")


def measure(xl, case, scratch, n_case):
    path = os.path.join(scratch, f"case{n_case}.xlsx")
    write_xlsx(path, case)
    wb = xl.Workbooks.Open(path)
    try:
        xl.CalculateFull()
        ws = wb.Worksheets(1)
        check_inputs(ws, {k: v for k, v in case["cells"].items() if v is not None}, case["id"])
        loaded = ws.Cells.FormatConditions.Count
        if loaded != case["rules"]:
            raise AssertionError(f"{case['id']}: Excel loaded {loaded} rules, spec {case['rules']}")
        cells = {}
        for addr in case["read"]:
            d = ws.Range(addr).DisplayFormat
            cells[addr] = {"fill": hexcolor(d.Interior.Color) if d.Interior.Pattern != -4142 else None,
                           "font": hexcolor(d.Font.Color), "bold": bool(d.Font.Bold)}
        if case["pdf"]:
            pdf = os.path.join(scratch, f"case{n_case}.pdf")
            wb.ExportAsFixedFormat(0, pdf)
            for addr, fact in page_facts(pdf, case["read"], case["id"]).items():
                cells[addr].update(fact)
        saved = os.path.join(scratch, f"saved{n_case}.xlsx")
        wb.SaveAs(saved, 51)
    finally:
        wb.Close(False)
    check_saved(case, *read_parts(saved))
    return {"cells": cells}


def name_icons(cases):
    """Replaces each printed icon picture by `set/k` from the calibration cases of the rule's set."""
    calib = {}
    for case in cases:
        if case["family"] != "calib":
            continue
        hashes = [case["excel"]["cells"][a].get("icon_hash") for a in case["read"]]
        if None in hashes or len(set(hashes)) != case["icons"]:
            raise AssertionError(f"{case['id']}: calibration printed {hashes}")
        calib[case["set"]] = {h: f"{case['set']}/{k}" for k, h in enumerate(hashes)}
    for case in cases:
        sets = [case["axes"]["set"]] if "set" in case["axes"] else []
        if case["id"] == "priority/stop_icon/col":
            sets = ["3Arrows"]
        if case["id"] == "priority/two_icons/col":
            sets = ["3Arrows", "3Flags"]
        for fact in case["excel"]["cells"].values():
            h = fact.pop("icon_hash", None)
            if h is None:
                continue
            names = [calib[st][h] for st in sets if h in calib.get(st, {})]
            fact["icon"] = names[0] if names else f"unknown:{h}"


def family_checks(cases):
    """An axis that should change Excel's answer must change it; otherwise the harness did not apply it."""
    by = {c["id"]: c["excel"]["cells"] for c in cases}

    def differ(a, b, what):
        if by[a] == by[b]:
            raise AssertionError(f"{what} had no effect: {a} and {b} gave the same cells")

    differ("priority/overlap/col", "priority/overlap_stop/col", "stopIfTrue")
    differ("format/expr_rel/col", "format/expr_abs/col", "reference kind")
    differ("bar/bar_auto/col", "bar/bar_noaxis/col", "data bar axis")
    differ("bar/bar_solid/col", "bar/bar_2007/col", "x14 data bar")
    differ("icon/icon_traffic/col", "icon/icon_symbols_hidden/col", "icon set")
    differ("format/top3/col", "format/bottom2/col", "top/bottom")
    a = [by["format/expr_rel/col"][f"A{i}"]["fill"] for i in range(1, 17)]
    b = [by["format/expr_rel/col3"][f"A{i}"]["fill"] for i in range(3, 19)]
    if a != b:
        print("note: expr_rel on col and col3 differ on the same values", flush=True)


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else "docs/office/excel-cf.jsonl"
    only = sys.argv[2] if len(sys.argv) > 2 else None
    cases = calib_cases() + format_cases() + visual_cases() + priority_cases()
    if only:
        cases = [c for c in cases if c["id"].startswith(only) or c["family"] == "calib"]
    ids = [c["id"] for c in cases]
    assert len(ids) == len(set(ids)), "duplicate case id"
    pythoncom.CoInitialize()
    xl = wc.DispatchEx("Excel.Application")
    try:
        xl.Visible = False
        xl.DisplayAlerts = False
        meta = {"meta": {"excel": xl.Version, "build": xl.Build, "language": xl.LanguageSettings.LanguageID(2),
                         "measured": datetime.date.today().isoformat(), "generator": "tests/excel-oracle/excel_cf.py",
                         "cases": len(cases), "used": [USED_ROWS, USED_COLS]}}
        with tempfile.TemporaryDirectory() as scratch:
            for i, case in enumerate(cases, start=1):
                try:
                    case["excel"] = measure(xl, case, scratch, i)
                except Exception as err:
                    print("failed case", case["id"], flush=True)
                    if not os.environ.get("CF_SURVEY"):
                        raise
                    print(err, flush=True)
                    case["excel"] = {"cells": {}}
                if i % 25 == 0:
                    print(f"{i}/{len(cases)}", flush=True)
        name_icons(cases)
    finally:
        xl.Quit()
        del xl
        pythoncom.CoUninitialize()
    lines = [json.dumps(meta, ensure_ascii=False)] + [json.dumps(c, ensure_ascii=False) for c in cases]
    with open(out, "w", encoding="utf-8", newline="\n") as fh:
        fh.write("\n".join(lines) + "\n")
    print(f"{len(cases)} cases -> {out}")
    # After writing, so a failed check does not discard the measurement; the file must not be used when this fails.
    if not only:
        family_checks(cases)


if __name__ == "__main__":
    main()
