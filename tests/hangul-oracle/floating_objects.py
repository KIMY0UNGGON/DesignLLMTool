"""Hangul's placement of tables and pictures with 글자처럼 취급 off (HWPX hp:pos treatAsChar="0").

    python -I tests/hangul-oracle/floating_objects.py build PART WORK
    python -I tests/hangul-oracle/floating_objects.py measure PART WORK docs/office/hangul-floating-objects.jsonl
    python -I tests/hangul-oracle/floating_objects.py show docs/office/hangul-floating-objects.jsonl CASE

PART is one of A B C D E (see cases()). `build` writes WORK/<case>.hwpx and checks that each part parses; no Hangul.
`measure` builds, then opens each file once in a hidden Hangul instance (under the lock in DLT_HANGUL_LOCK), saves PDF,
and reads the PDF with PyMuPDF. The JSON lines of the other parts already in the output file are kept.

Input files: tests/hangul-oracle/shape/base.hwpx (a file Hangul saved). Only Contents/section0.xml body paragraphs,
header.xml borderFills (ids 3..8, one per table fill colour) and content.hpf (one picture item) change. The first
paragraph of the base (the secPr holder) is kept, so every case has the same first line.

Measured per case (all in HWPUNIT = 1/100 pt on the sheet, origin = paper top-left):
- lines: every text line on each page: text, x0, x1, top, bottom, base (baseline of the first glyph).
- fills: bounding box of the cell fills of each table, by fill colour (table n has fill FILLS[n]).
- pics: bounding box of every picture image, in document order.
The body starts at x = 8504 and y = 5668 (base page margins); see analysis in docs/office/hangul-floating-objects-model.md.
"""
import json
import math
import os
import re
import struct
import sys
import tempfile
import time
import xml.etree.ElementTree as ET
import zlib
import zipfile
from xml.sax.saxutils import escape

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
BASE = os.path.join(HERE, "shape", "base.hwpx")
LOCK = os.environ.get("DLT_HANGUL_LOCK") or os.path.join(tempfile.gettempdir(), "dlt-hangul.lock")
SHEET_W, SHEET_H = 59528, 84186
FILLS = ["#FF0000", "#00AA00", "#0000FF", "#FF00FF", "#00AAAA", "#AAAA00"]
FILL_BF0 = 3  # borderFill id of FILLS[0]; header borderFills 3..8
FLOW = ("가나다라마바사 아자차카타파하 거너더러머버서어저처커터퍼허 고노도로모보소오조초코토포호 "
        "구누두루무부수우주추쿠투푸후 그느드르므브스으즈츠크트프흐 기니디리미비시이지치키티피히 ")


# ---------------------------------------------------------------- case description

def T(**kw):
    """A table anchored with 자리 차지 (TOP_AND_BOTTOM) unless overridden."""
    o = dict(kind="table", rows=2, cols=2, w=20000, rh=5000, heights=None, wrap="TOP_AND_BOTTOM", flow="BOTH_SIDES",
             vrel="PARA", hrel="PARA", ha="LEFT", vo=0, ho=0, om=(0, 0, 0, 0), treat=0, fwt=1, ao=0,
             pb="CELL", rep=0, tag="T")
    o.update(kw)
    if o["heights"] is None:
        o["heights"] = [o["rh"]] * o["rows"]
    return o


def P(**kw):
    """A picture (PNG, 32 x 32 px, one colour) with the same placement fields as T."""
    o = dict(kind="pic", w=12000, h=8000, wrap="TOP_AND_BOTTOM", flow="BOTH_SIDES", vrel="PARA", hrel="PARA", ha="LEFT",
             vo=0, ho=0, om=(0, 0, 0, 0), treat=0, fwt=1, ao=0, tag="P")
    o.update(kw)
    return o


def para(*items):
    return list(items)


def text(s):
    return s


def case(cid, desc, paras):
    return {"id": cid, "desc": desc, "paras": paras}


def anchored(cid, desc, obj, before=True, after=True):
    """BEFORE line, one paragraph holding only the object, AFTER line."""
    ps = []
    if before:
        ps.append(para("BEFORE"))
    ps.append(para(obj))
    if after:
        ps.append(para("AFTER"))
    return case(cid, desc, ps)


def ref_empty(cid="A00"):
    """Reference: the same BEFORE / empty paragraph / AFTER with no object."""
    return case(cid, "reference, empty paragraph, no object", [para("BEFORE"), para(""), para("AFTER")])


def part_a():
    cs = [ref_empty()]
    cs.append(anchored("A01", "base: table, PARA LEFT, offset 0, no outMargin", T()))
    cs.append(anchored("A02", "no text before", T(), before=False))
    cs.append(anchored("A03", "no text after", T(), after=False))
    cs.append(anchored("A04", "anchor paragraph only", T(), before=False, after=False))
    cs.append(anchored("A05", "vertOffset 1000", T(vo=1000)))
    cs.append(anchored("A06", "vertOffset 3000", T(vo=3000)))
    cs.append(anchored("A07", "horzRelTo COLUMN, LEFT", T(hrel="COLUMN")))
    cs.append(anchored("A08", "horzRelTo PAGE, LEFT", T(hrel="PAGE")))
    cs.append(anchored("A09", "horzRelTo PAPER, LEFT", T(hrel="PAPER")))
    cs.append(anchored("A10", "horzRelTo PARA, CENTER", T(ha="CENTER")))
    cs.append(anchored("A11", "horzRelTo PARA, RIGHT", T(ha="RIGHT")))
    cs.append(anchored("A12", "horzRelTo COLUMN, CENTER", T(hrel="COLUMN", ha="CENTER")))
    cs.append(anchored("A13", "horzRelTo PAGE, CENTER", T(hrel="PAGE", ha="CENTER")))
    cs.append(anchored("A14", "horzRelTo PAPER, CENTER", T(hrel="PAPER", ha="CENTER")))
    cs.append(anchored("A15", "horzRelTo PARA, LEFT, horzOffset 5000", T(ho=5000)))
    cs.append(anchored("A16", "horzRelTo PAGE, LEFT, horzOffset 5000", T(hrel="PAGE", ho=5000)))
    cs.append(anchored("A17", "horzRelTo PAPER, LEFT, horzOffset 5000", T(hrel="PAPER", ho=5000)))
    cs.append(anchored("A18", "outMargin top 1000", T(om=(0, 0, 1000, 0))))
    cs.append(anchored("A19", "outMargin bottom 1000", T(om=(0, 0, 0, 1000))))
    cs.append(anchored("A20", "outMargin left 1000", T(om=(1000, 0, 0, 0))))
    cs.append(anchored("A21", "outMargin right 1000", T(om=(0, 1000, 0, 0))))
    cs.append(anchored("A22", "outMargin left 1000 + right 1000, CENTER", T(ha="CENTER", om=(1000, 1000, 0, 0))))
    cs.append(case("A23", "two tables in one paragraph", [para("BEFORE"), para(T(tag="T1"), T(tag="T2")), para("AFTER")]))
    cs.append(case("A24", "two tables in two paragraphs", [para("BEFORE"), para(T(tag="T1")), para(T(tag="T2")), para("AFTER")]))
    cs.append(case("A25", "text inside the object paragraph: IN-A, table, IN-B", [para("BEFORE"), para("IN-A ", T(), " IN-B"), para("AFTER")]))
    cs.append(anchored("A26", "table of one 1000 row", T(heights=[1000], rows=1)))
    cs.append(anchored("A27", "vertOffset 3000 with outMargin top 1000", T(vo=3000, om=(0, 0, 1000, 0))))
    for cid, vo in (("A28", 1500), ("A29", 1700), ("A30", 2000), ("A31", 2500), ("A32", 2900)):
        cs.append(anchored(cid, "table, vertOffset %d" % vo, T(vo=vo)))
    fill20 = [para("FILL %02d" % i) for i in range(1, 21)]
    cs.append(case("A33", "table vertOffset 2400 after 20 fill lines", fill20 + [para(T(vo=2400)), para("AFTER")]))
    cs.append(case("A34", "table vertOffset 2700 after 20 fill lines", fill20 + [para(T(vo=2700)), para("AFTER")]))
    cs.append(case("A35", "three tables in one paragraph", [para("BEFORE"), para(T(tag="T1"), T(tag="T2"), T(tag="T3")), para("AFTER")]))
    cs.append(case("A36", "table then text IN-B in the same paragraph", [para("BEFORE"), para(T(), " IN-B"), para("AFTER")]))
    cs.append(case("A37", "text IN-A then table in the same paragraph", [para("BEFORE"), para("IN-A ", T()), para("AFTER")]))
    cs.append(anchored("A38", "horzRelTo PARA, RIGHT, outMargin right 1000", T(ha="RIGHT", om=(0, 1000, 0, 0))))
    cs.append(anchored("A39", "horzRelTo PARA, RIGHT, outMargin left 1000", T(ha="RIGHT", om=(1000, 0, 0, 0))))
    cs.append(anchored("A40", "outMargin top 1000 + bottom 1000", T(om=(0, 0, 1000, 1000))))
    return cs


def part_a_pic():
    cs = [ref_empty("P00")]
    cs.append(anchored("P01", "base: picture 12000x8000, PARA LEFT, offset 0", P()))
    cs.append(anchored("P02", "no text before", P(), before=False))
    cs.append(anchored("P03", "no text after", P(), after=False))
    cs.append(anchored("P04", "anchor paragraph only", P(), before=False, after=False))
    cs.append(anchored("P05", "vertOffset 1000", P(vo=1000)))
    cs.append(anchored("P06", "vertOffset 3000", P(vo=3000)))
    cs.append(anchored("P07", "horzRelTo COLUMN, LEFT", P(hrel="COLUMN")))
    cs.append(anchored("P08", "horzRelTo PAGE, LEFT", P(hrel="PAGE")))
    cs.append(anchored("P09", "horzRelTo PAPER, LEFT", P(hrel="PAPER")))
    cs.append(anchored("P10", "horzRelTo PARA, CENTER", P(ha="CENTER")))
    cs.append(anchored("P11", "horzRelTo PARA, RIGHT", P(ha="RIGHT")))
    cs.append(anchored("P12", "horzRelTo COLUMN, CENTER", P(hrel="COLUMN", ha="CENTER")))
    cs.append(anchored("P13", "horzRelTo PAGE, CENTER", P(hrel="PAGE", ha="CENTER")))
    cs.append(anchored("P14", "horzRelTo PAPER, CENTER", P(hrel="PAPER", ha="CENTER")))
    cs.append(anchored("P15", "horzRelTo PARA, LEFT, horzOffset 5000", P(ho=5000)))
    cs.append(anchored("P16", "horzRelTo PAGE, LEFT, horzOffset 5000", P(hrel="PAGE", ho=5000)))
    cs.append(anchored("P17", "horzRelTo PAPER, LEFT, horzOffset 5000", P(hrel="PAPER", ho=5000)))
    cs.append(anchored("P18", "outMargin top 1000", P(om=(0, 0, 1000, 0))))
    cs.append(anchored("P19", "outMargin bottom 1000", P(om=(0, 0, 0, 1000))))
    cs.append(anchored("P20", "outMargin left 1000", P(om=(1000, 0, 0, 0))))
    cs.append(anchored("P21", "outMargin right 1000", P(om=(0, 1000, 0, 0))))
    cs.append(anchored("P22", "outMargin left 1000 + right 1000, CENTER", P(ha="CENTER", om=(1000, 1000, 0, 0))))
    cs.append(case("P23", "two pictures in one paragraph", [para("BEFORE"), para(P(tag="P1"), P(tag="P2")), para("AFTER")]))
    cs.append(case("P24", "two pictures in two paragraphs", [para("BEFORE"), para(P(tag="P1")), para(P(tag="P2")), para("AFTER")]))
    cs.append(case("P25", "text inside the object paragraph: IN-A, picture, IN-B", [para("BEFORE"), para("IN-A ", P(), " IN-B"), para("AFTER")]))
    cs.append(anchored("P26", "picture 12000x400 (shorter than a line)", P(h=400)))
    cs.append(anchored("P27", "vertOffset 3000 with outMargin top 1000", P(vo=3000, om=(0, 0, 1000, 0))))
    for cid, vo in (("P28", 1500), ("P29", 1700), ("P30", 2000), ("P31", 2500)):
        cs.append(anchored(cid, "picture 12000x8000, vertOffset %d" % vo, P(vo=vo)))
    cs.append(anchored("P32", "picture 12000x400, vertOffset 3000", P(h=400, vo=3000)))
    cs.append(anchored("P33", "picture 12000x400, vertOffset 1000", P(h=400, vo=1000)))
    for cid, vo in (("P34", 2600), ("P35", 2700), ("P36", 2800), ("P37", 2900)):
        cs.append(anchored(cid, "picture 12000x8000, vertOffset %d" % vo, P(vo=vo)))
    cs.append(anchored("P38", "picture 12000x20000, vertOffset 3000", P(h=20000, vo=3000)))
    cs.append(anchored("P39", "picture 12000x4000, vertOffset 3000", P(h=4000, vo=3000)))
    fill20 = [para("FILL %02d" % i) for i in range(1, 21)]
    cs.append(case("P40", "picture vertOffset 2400 after 20 fill lines", fill20 + [para(P(vo=2400)), para("AFTER")]))
    cs.append(case("P41", "picture vertOffset 2700 after 20 fill lines", fill20 + [para(P(vo=2700)), para("AFTER")]))
    cs.append(anchored("P42", "horzRelTo PARA, RIGHT, outMargin right 1000", P(ha="RIGHT", om=(0, 1000, 0, 0))))
    cs.append(case("P43", "three pictures in one paragraph", [para("BEFORE"), para(P(tag="P1"), P(tag="P2"), P(tag="P3")), para("AFTER")]))
    cs.append(case("P44", "picture then text IN-B in the same paragraph", [para("BEFORE"), para(P(), " IN-B"), para("AFTER")]))
    for cid, vo in (("P45", 2520), ("P46", 2540), ("P47", 2560), ("P48", 2580), ("P49", 2590), ("P50", 2599), ("P51", 2601)):
        cs.append(anchored(cid, "picture 12000x8000, vertOffset %d" % vo, P(vo=vo)))
    return cs


def part_b():
    """Object that does not fit in the rest of the page. FILL lines leave about 120 pt on the page."""
    fill = [para("FILL %02d" % i) for i in range(1, 39)]
    def with_fill(cid, desc, obj, after=True):
        ps = list(fill) + [para(obj)]
        if after:
            ps.append(para("AFTER"))
        return case(cid, desc, ps)
    rows20 = dict(rows=20, cols=2, rh=5000)
    cs = [
        case("B00", "reference: fill and AFTER only", list(fill) + [para("AFTER")]),
        with_fill("B01", "table 8 rows (40000), pageBreak CELL", T(rows=8, rh=5000, pb="CELL")),
        with_fill("B02", "table 8 rows, pageBreak TABLE", T(rows=8, rh=5000, pb="TABLE")),
        with_fill("B03", "table 8 rows, pageBreak NONE", T(rows=8, rh=5000, pb="NONE")),
        with_fill("B04", "table 20 rows (100000, > page), CELL, repeatHeader 1", T(rep=1, **rows20)),
        with_fill("B05", "table 20 rows, CELL, repeatHeader 0", T(rep=0, **rows20)),
        with_fill("B06", "table 20 rows, TABLE", T(pb="TABLE", **rows20)),
        with_fill("B07", "table 20 rows, NONE", T(pb="NONE", **rows20)),
        with_fill("B08", "one row 80000 (> page), CELL", T(rows=2, heights=[80000, 5000], pb="CELL")),
        with_fill("B09", "one row 80000 (> page), TABLE", T(rows=2, heights=[80000, 5000], pb="TABLE")),
        with_fill("B10", "one row 80000 (> page), NONE", T(rows=2, heights=[80000, 5000], pb="NONE")),
        with_fill("B11", "table 8 rows, flowWithText 0", T(rows=8, rh=5000, fwt=0)),
        with_fill("B12", "table 8 rows, allowOverlap 1", T(rows=8, rh=5000, ao=1)),
        with_fill("B13", "table 8 rows, flowWithText 0, allowOverlap 1", T(rows=8, rh=5000, fwt=0, ao=1)),
        with_fill("B14", "picture 20000x40000 (does not fit)", P(w=20000, h=40000)),
        with_fill("B15", "picture 20000x90000 (> page)", P(w=20000, h=90000)),
        with_fill("B16", "picture 20000x40000, flowWithText 0", P(w=20000, h=40000, fwt=0)),
        with_fill("B17", "table 20 rows, CELL, repeatHeader 1, row 0 cells header=1", T(rep=1, hdr=True, **rows20)),
        with_fill("B18", "table 20 rows, TABLE, repeatHeader 1, row 0 cells header=1", T(rep=1, hdr=True, pb="TABLE", **rows20)),
        case("B19", "table 8 rows, one page, allowOverlap 1 (flowWithText 1)", [para("BEFORE"), para(T(rows=8, rh=5000, ao=1)), para("AFTER")]),
        case("B20", "table 8 rows, one page, flowWithText 0", [para("BEFORE"), para(T(rows=8, rh=5000, fwt=0)), para("AFTER")]),
        case("B21", "table 8 rows, one page, allowOverlap 1, flowWithText 0", [para("BEFORE"), para(T(rows=8, rh=5000, ao=1, fwt=0)), para("AFTER")]),
        case("B22", "table 8 rows, one page, default", [para("BEFORE"), para(T(rows=8, rh=5000)), para("AFTER")]),
    ]
    return cs


def part_c():
    cs = [
        anchored("C01", "picture, vertRelTo PAGE, offset 0", P(vrel="PAGE", vo=0)),
        anchored("C02", "picture, vertRelTo PAGE, offset 10000", P(vrel="PAGE", vo=10000)),
        anchored("C03", "picture, vertRelTo PAPER, offset 0", P(vrel="PAPER", vo=0)),
        anchored("C04", "picture, vertRelTo PAPER, offset 10000", P(vrel="PAPER", vo=10000)),
        anchored("C05", "table, vertRelTo PAGE, offset 10000", T(vrel="PAGE", vo=10000)),
        anchored("C06", "table, vertRelTo PAPER, offset 10000", T(vrel="PAPER", vo=10000)),
        case("C07", "picture vertRelTo PAGE 10000 with flowing text before and after",
             [para("FLOW 1 " + FLOW + FLOW), para("FLOW 2 " + FLOW + FLOW), para(P(vrel="PAGE", vo=10000)),
              para("FLOW 3 " + FLOW + FLOW), para("AFTER")]),
        case("C08", "picture vertRelTo PAGE offset 0, anchored after 20 fill lines",
             [para("FILL %02d" % i) for i in range(1, 21)] + [para(P(vrel="PAGE", vo=0)), para("AFTER")]),
        case("C09", "picture vertRelTo PARA offset 0, anchored after 20 fill lines (reference for C08)",
             [para("FILL %02d" % i) for i in range(1, 21)] + [para(P(vrel="PARA", vo=0)), para("AFTER")]),
        anchored("C10", "picture, vertRelTo PAPER, offset 0, horzRelTo PAPER, LEFT", P(vrel="PAPER", hrel="PAPER")),
    ]
    return cs


def part_d():
    flow = lambda k: para("FLOW %d " % k + FLOW + FLOW)
    base = [flow(1), para(""), flow(2)]
    def mk(cid, desc, obj):
        return case(cid, desc, [flow(1), para(obj), flow(2)])
    return [
        case("D00", "reference: text, empty paragraph, text", base),
        mk("D01", "picture IN_FRONT_OF_TEXT, PARA", P(wrap="IN_FRONT_OF_TEXT")),
        mk("D02", "picture BEHIND_TEXT, PARA", P(wrap="BEHIND_TEXT")),
        mk("D03", "table IN_FRONT_OF_TEXT, PARA", T(wrap="IN_FRONT_OF_TEXT")),
        mk("D04", "table BEHIND_TEXT, PARA", T(wrap="BEHIND_TEXT")),
        mk("D05", "picture IN_FRONT_OF_TEXT, vertRelTo PAGE 20000", P(wrap="IN_FRONT_OF_TEXT", vrel="PAGE", vo=20000)),
        mk("D06", "picture IN_FRONT_OF_TEXT, horzRelTo PAPER 20000", P(wrap="IN_FRONT_OF_TEXT", hrel="PAPER", ho=20000)),
        mk("D07", "picture IN_FRONT_OF_TEXT, PARA vertOffset 3000", P(wrap="IN_FRONT_OF_TEXT", vo=3000)),
    ]


def part_e():
    flow = lambda k: para("FLOW %d " % k + FLOW + FLOW + FLOW)
    def mk(cid, desc, obj):
        return case(cid, desc, [flow(1), para(obj), flow(2), para("AFTER")])
    return [
        case("E00", "reference: text, empty paragraph, text", [flow(1), para(""), flow(2), para("AFTER")]),
        mk("E01", "picture SQUARE, PARA LEFT, BOTH_SIDES", P(wrap="SQUARE")),
        mk("E02", "picture SQUARE, outMargin left 1000 + right 1000", P(wrap="SQUARE", om=(1000, 1000, 0, 0))),
        mk("E03", "picture SQUARE, LEFT_ONLY", P(wrap="SQUARE", flow="LEFT_ONLY")),
        mk("E04", "picture SQUARE, RIGHT_ONLY", P(wrap="SQUARE", flow="RIGHT_ONLY")),
        mk("E05", "table SQUARE, PARA LEFT", T(wrap="SQUARE")),
        mk("E06", "picture SQUARE, CENTER", P(wrap="SQUARE", ha="CENTER")),
        mk("E07", "picture SQUARE, RIGHT", P(wrap="SQUARE", ha="RIGHT")),
        mk("E08", "picture SQUARE, LARGEST_ONLY", P(wrap="SQUARE", flow="LARGEST_ONLY")),
        mk("E09", "picture SQUARE, PARA LEFT, vertOffset 3000", P(wrap="SQUARE", vo=3000)),
    ]


PARTS = {"A": part_a() + part_a_pic(), "B": part_b(), "C": part_c(), "D": part_d(), "E": part_e()}


def cases(part):
    return PARTS[part]


# ---------------------------------------------------------------- XML

def pos_xml(o):
    return ('<hp:pos treatAsChar="%d" affectLSpacing="0" flowWithText="%d" allowOverlap="%d" holdAnchorAndSO="0" '
            'vertRelTo="%s" horzRelTo="%s" vertAlign="TOP" horzAlign="%s" vertOffset="%d" horzOffset="%d"/>'
            % (o["treat"], o["fwt"], o["ao"], o["vrel"], o["hrel"], o["ha"], o["vo"], o["ho"]))


def om_xml(o):
    l, r, t, b = o["om"]
    return '<hp:outMargin left="%d" right="%d" top="%d" bottom="%d"/>' % (l, r, t, b)


class Ids:
    def __init__(self):
        self.n = 100000000
        self.z = 0

    def next(self):
        self.n += 1
        return self.n

    def zorder(self):
        self.z += 1
        return self.z


def table_xml(o, bf, ids):
    R, C = o["rows"], o["cols"]
    heights = o["heights"]
    W = o["w"]
    H = sum(heights)
    cw = W // C
    rows = []
    for r in range(R):
        cells = []
        for c in range(C):
            label = "%s R%dC%d" % (o["tag"], r, c)
            hdr = "1" if (o.get("hdr") and r == 0) else "0"
            cells.append(
                '<hp:tc name="" header="%s" hasMargin="0" protect="0" editable="0" dirty="0" borderFillIDRef="%d">'
                '<hp:subList id="" textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="TOP" linkListIDRef="0" '
                'linkListNextIDRef="0" textWidth="0" textHeight="0" hasTextRef="0" hasNumRef="0">'
                '<hp:p id="0" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0">'
                '<hp:run charPrIDRef="0"><hp:t>%s</hp:t></hp:run></hp:p></hp:subList>'
                '<hp:cellAddr colAddr="%d" rowAddr="%d"/><hp:cellSpan colSpan="1" rowSpan="1"/>'
                '<hp:cellSz width="%d" height="%d"/><hp:cellMargin left="141" right="141" top="141" bottom="141"/></hp:tc>'
                % (hdr, bf, escape(label), c, r, cw, heights[r]))
        rows.append("<hp:tr>" + "".join(cells) + "</hp:tr>")
    return ('<hp:tbl id="%d" zOrder="%d" numberingType="NONE" textWrap="%s" textFlow="%s" lock="0" dropcapstyle="None" '
            'pageBreak="%s" repeatHeader="%d" rowCnt="%d" colCnt="%d" cellSpacing="0" borderFillIDRef="%d" noAdjust="0">'
            '<hp:sz width="%d" widthRelTo="ABSOLUTE" height="%d" heightRelTo="ABSOLUTE" protect="0"/>%s%s'
            '<hp:inMargin left="0" right="0" top="0" bottom="0"/>%s</hp:tbl>'
            % (ids.next(), ids.zorder(), o["wrap"], o["flow"], o["pb"], o["rep"], R, C, bf, W, H, pos_xml(o), om_xml(o),
               "".join(rows)))


def pic_xml(o, ids):
    w, h = o["w"], o["h"]
    pid = ids.next()
    return ('<hp:pic id="%d" zOrder="%d" numberingType="PICTURE" textWrap="%s" textFlow="%s" lock="0" dropcapstyle="None" '
            'href="" groupLevel="0" instid="%d" reverse="0">'
            '<hp:offset x="0" y="0"/><hp:orgSz width="%d" height="%d"/><hp:curSz width="0" height="0"/>'
            '<hp:flip horizontal="0" vertical="0"/><hp:rotationInfo angle="0" centerX="%d" centerY="%d" rotateimage="1"/>'
            '<hp:renderingInfo><hc:transMatrix e1="1" e2="0" e3="0" e4="0" e5="1" e6="0"/>'
            '<hc:scaMatrix e1="1" e2="0" e3="0" e4="0" e5="1" e6="0"/>'
            '<hc:rotMatrix e1="1" e2="0" e3="0" e4="0" e5="1" e6="0"/></hp:renderingInfo>'
            '<hp:imgRect><hc:pt0 x="0" y="0"/><hc:pt1 x="%d" y="0"/><hc:pt2 x="%d" y="%d"/><hc:pt3 x="0" y="%d"/></hp:imgRect>'
            '<hp:imgClip left="0" right="32" top="0" bottom="32"/><hp:inMargin left="0" right="0" top="0" bottom="0"/>'
            '<hp:imgDim dimwidth="32" dimheight="32"/>'
            '<hc:img binaryItemIDRef="image1" bright="0" contrast="0" effect="REAL_PIC" alpha="0"/><hp:effects/>'
            '<hp:sz width="%d" widthRelTo="ABSOLUTE" height="%d" heightRelTo="ABSOLUTE" protect="0"/>%s%s</hp:pic>'
            % (pid, ids.zorder(), o["wrap"], o["flow"], pid, w, h, w // 2, h // 2, w, w, h, h, w, h, pos_xml(o), om_xml(o)))


def obj_xml(o, ids, tables):
    if o["kind"] == "table":
        k = len(tables)
        tables.append(k)
        return table_xml(o, FILL_BF0 + k, ids)
    return pic_xml(o, ids)


def para_xml(items, pid, ids, tables):
    runs = []
    for it in items:
        if isinstance(it, str):
            runs.append('<hp:run charPrIDRef="0"><hp:t>%s</hp:t></hp:run>' % escape(it))
        else:
            runs.append('<hp:run charPrIDRef="0">%s</hp:run>' % obj_xml(it, ids, tables))
    if not runs:
        runs.append('<hp:run charPrIDRef="0"><hp:t></hp:t></hp:run>')
    return ('<hp:p id="%d" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0">%s</hp:p>'
            % (pid, "".join(runs)))


def png_bytes(w=32, h=32, rgb=(90, 140, 200)):
    raw = b"".join(b"\x00" + bytes(rgb) * w for _ in range(h))

    def chunk(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


def border_fills_xml():
    out = []
    for k, color in enumerate(FILLS):
        out.append('<hh:borderFill id="%d" threeD="0" shadow="0" centerLine="NONE" breakCellSeparateLine="0">'
                   '<hh:slash type="NONE" Crooked="0" isCounter="0"/><hh:backSlash type="NONE" Crooked="0" isCounter="0"/>'
                   '<hh:leftBorder type="SOLID" width="0.12 mm" color="#000000"/>'
                   '<hh:rightBorder type="SOLID" width="0.12 mm" color="#000000"/>'
                   '<hh:topBorder type="SOLID" width="0.12 mm" color="#000000"/>'
                   '<hh:bottomBorder type="SOLID" width="0.12 mm" color="#000000"/>'
                   '<hh:diagonal type="SOLID" width="0.1 mm" color="#000000"/>'
                   '<hc:fillBrush><hc:winBrush faceColor="%s" hatchColor="#999999" alpha="0"/></hc:fillBrush>'
                   '</hh:borderFill>' % (FILL_BF0 + k, color))
    return "".join(out)


def build_case(c, path):
    with zipfile.ZipFile(BASE) as z:
        header = z.read("Contents/header.xml").decode("utf8")
        section = z.read("Contents/section0.xml").decode("utf8")
        hpf = z.read("Contents/content.hpf").decode("utf8")
        items = [(i, z.read(i.filename)) for i in z.infolist()]
    end_first = section.index("</hp:p>") + len("</hp:p>")
    lead = section[:end_first]
    assert section.rstrip().endswith("</hs:sec>")
    ids = Ids()
    tables = []
    body = []
    pid = 1000
    for items_ in c["paras"]:
        pid += 1
        body.append(para_xml(items_, pid, ids, tables))
    section = lead + "".join(body) + "</hs:sec>"
    header = re.sub(r'<hh:borderFills itemCnt="2">', '<hh:borderFills itemCnt="%d">' % (2 + len(FILLS)), header, count=1)
    assert '</hh:borderFills>' in header
    header = header.replace("</hh:borderFills>", border_fills_xml() + "</hh:borderFills>", 1)
    assert "</opf:manifest>" in hpf
    hpf = hpf.replace("</opf:manifest>", '<opf:item id="image1" href="BinData/image1.png" media-type="image/png" isEmbeded="1"/></opf:manifest>', 1)
    hpf = re.sub(r'(name="creator" content="text">)[^<]*(</opf:meta>)', r"\1oracle\2", hpf)
    with zipfile.ZipFile(path, "w") as out:
        for info, data in items:
            if info.filename == "Contents/header.xml":
                data = header.encode("utf8")
            elif info.filename == "Contents/section0.xml":
                data = section.encode("utf8")
            elif info.filename == "Contents/content.hpf":
                data = hpf.encode("utf8")
            out.writestr(info.filename, data, compress_type=info.compress_type)
        out.writestr("BinData/image1.png", png_bytes(), compress_type=zipfile.ZIP_DEFLATED)
    with zipfile.ZipFile(path) as z:
        ET.fromstring(z.read("Contents/header.xml"))
        ET.fromstring(z.read("Contents/section0.xml"))
        ET.fromstring(z.read("Contents/content.hpf"))
    return {"tables": len(tables)}


def build(part, work):
    os.makedirs(work, exist_ok=True)
    made = []
    for c in cases(part):
        path = os.path.join(work, "%s.hwpx" % c["id"])
        info = build_case(c, path)
        made.append((c["id"], path, info))
    return made


# ---------------------------------------------------------------- Hangul

def acquire_lock(timeout=2400):
    end = time.time() + timeout
    while True:
        try:
            os.mkdir(LOCK)
            with open(os.path.join(LOCK, "owner.txt"), "w", encoding="utf-8") as f:
                f.write("floating_objects pid %d %s\n" % (os.getpid(), time.ctime()))
            return
        except FileExistsError:
            if time.time() > end:
                raise RuntimeError("Hangul lock held")
            time.sleep(20)


def release_lock():
    try:
        if os.path.exists(os.path.join(LOCK, "owner.txt")):
            os.remove(os.path.join(LOCK, "owner.txt"))
        os.rmdir(LOCK)
    except OSError:
        pass


# ---------------------------------------------------------------- PDF

def read_pdf(path):
    """Per page: text lines, cell-fill boxes by colour, picture boxes. Units HWPUNIT on the sheet."""
    import pymupdf
    pages = []
    with pymupdf.open(path) as doc:
        for pno, page in enumerate(doc):
            sx = (math.ceil(SHEET_W / 12) * 0.12) / page.rect.width
            sy = (math.ceil(SHEET_H / 12) * 0.12) / page.rect.height

            def X(v):
                return round(v * sx * 100)

            def Y(v):
                return round(v * sy * 100)
            lines = []
            for block in page.get_text("rawdict")["blocks"]:
                for line in block.get("lines", ()):
                    chars = [c for s in line["spans"] for c in s["chars"]]
                    if not chars:
                        continue
                    x0, y0, x1, y1 = line["bbox"]
                    lines.append({"t": "".join(c["c"] for c in chars).strip(), "x0": X(x0), "x1": X(x1),
                                  "top": Y(y0), "bottom": Y(y1), "base": Y(line["spans"][0]["origin"][1])})
            fills = {}
            for d in page.get_drawings():
                f = d.get("fill")
                if not f:
                    continue
                key = "#%02X%02X%02X" % tuple(round(c * 255) for c in f[:3])
                if key not in FILLS:
                    continue
                r = d["rect"]
                if key in fills:
                    a = fills[key]
                    fills[key] = [min(a[0], r.x0), min(a[1], r.y0), max(a[2], r.x1), max(a[3], r.y1)]
                else:
                    fills[key] = [r.x0, r.y0, r.x1, r.y1]
            fills = {k: {"x0": X(v[0]), "y0": Y(v[1]), "x1": X(v[2]), "y1": Y(v[3])} for k, v in fills.items()}
            pics = [{"x0": X(im["bbox"][0]), "y0": Y(im["bbox"][1]), "x1": X(im["bbox"][2]), "y1": Y(im["bbox"][3])}
                    for im in page.get_image_info()]
            pages.append({"page": pno + 1, "lines": lines, "fills": fills, "pics": pics})
    return pages


def measure(part, work, out_path):
    from hangul_axes import Hangul
    made = build(part, work)
    results = []
    acquire_lock()
    h = None
    try:
        h = Hangul()
        for cid, path, info in made:
            pdf = os.path.join(work, "%s.pdf" % cid)
            if os.path.exists(pdf):
                os.remove(pdf)
            h.deadline = time.time() + 600
            h.open(path)
            if not h.hwp.SaveAs(os.path.abspath(pdf), "PDF", ""):
                raise RuntimeError("Hangul did not save PDF for %s" % cid)
            h.deadline = None
            results.append({"part": part, "case": cid, "pages": read_pdf(pdf)})
    finally:
        if h is not None:
            h.deadline = None
            h.close()
        release_lock()
    desc = {c["id"]: c["desc"] for c in cases(part)}
    objs = {}
    for c in cases(part):
        objs[c["id"]] = []
        for p in c["paras"]:
            for it in p:
                if not isinstance(it, str):
                    o = dict(it)
                    o.pop("tag", None)
                    objs[c["id"]].append(o)
    keep = []
    if os.path.exists(out_path):
        with open(out_path, encoding="utf-8") as f:
            keep = [json.loads(l) for l in f if l.strip() and json.loads(l)["part"] != part]
    with open(out_path, "w", encoding="utf-8") as f:
        for r in keep:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")
        for r in results:
            r["desc"] = desc[r["case"]]
            r["objects"] = objs[r["case"]]
            f.write(json.dumps(r, ensure_ascii=False) + "\n")
    return len(results)


def show(path, cid):
    with open(path, encoding="utf-8") as f:
        for line in f:
            r = json.loads(line)
            if r["case"] == cid:
                for pg in r["pages"]:
                    print("page", pg["page"], "fills", pg["fills"], "pics", pg["pics"])
                    for l in pg["lines"]:
                        print("  ", l)


def main(argv):
    if argv[1] == "build":
        for cid, path, info in build(argv[2], argv[3]):
            print(cid, info)
    elif argv[1] == "measure":
        print("measured", measure(argv[2], argv[3], argv[4]))
    elif argv[1] == "show":
        show(argv[2], argv[3])
    else:
        raise SystemExit(__doc__)


if __name__ == "__main__":
    main(sys.argv)
