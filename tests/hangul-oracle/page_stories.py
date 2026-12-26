# -*- coding: utf-8 -*-
"""Measure where Hancom Hangul draws headers, footers, page numbers, footnotes and endnotes (docs/office/hangul-page-stories-model.md).

    python -I tests/hangul-oracle/page_stories.py inputs WORK [id-prefix]
    python -I tests/hangul-oracle/page_stories.py measure WORK OUT.jsonl [id-prefix]

`inputs` writes one HWPX file for each case of the matrix (WORK/<id>.hwpx, "/" in ids becomes "_"). `measure` opens each one in a
hidden Hangul instance of its own, saves it as PDF, and records the page count and every drawn text line (x, baseline, size, text,
in pt from the page's top left) and line of each page. It also saves the document as HWP 5 (WORK/hwp/<id>.hwp) and, for the cases
marked `hwp`, opens that file again and checks that Hangul draws the same pages. Needs pywin32 and PyMuPDF.
"""
import json
import os
import sys
import time
import zipfile
from xml.sax.saxutils import escape

HERE = os.path.dirname(os.path.abspath(__file__))

NS = ('xmlns:ha="http://www.hancom.co.kr/hwpml/2011/app" xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph" '
      'xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section" xmlns:hc="http://www.hancom.co.kr/hwpml/2011/core" '
      'xmlns:hh="http://www.hancom.co.kr/hwpml/2011/head"')
XML = '<?xml version="1.0" encoding="UTF-8" standalone="yes" ?>'
LANGS = ["HANGUL", "LATIN", "HANJA", "JAPANESE", "OTHER", "SYMBOL", "USER"]
# Every margin differs, so that a measured distance names its margin (HWPUNIT, 1/100 pt).
PAGE = {"width": 59528, "height": 84186, "left": 8504, "right": 7504, "top": 5000, "bottom": 3000, "header": 4000, "footer": 3600}

# ---------------------------------------------------------------- header.xml

# charPr: (height, hangul face index, bold, script)
CHARS = [(1000, 0, 0, ""), (900, 0, 0, ""), (2000, 0, 0, ""), (1400, 1, 0, ""), (800, 1, 0, "")]
# paraPr: (align, line type, line value, prev, next, left, indent)
PARAS = [("JUSTIFY", "PERCENT", 160, 0, 0, 0, 0), ("JUSTIFY", "PERCENT", 130, 0, 0, 0, 0), ("CENTER", "PERCENT", 160, 0, 0, 0, 0),
         ("RIGHT", "PERCENT", 160, 0, 0, 0, 0), ("JUSTIFY", "PERCENT", 160, 500, 300, 0, 0), ("JUSTIFY", "PERCENT", 100, 0, 0, 0, 0),
         ("JUSTIFY", "FIXED", 1800, 0, 0, 0, 0), ("JUSTIFY", "PERCENT", 130, 0, 0, 1000, -1000), ("JUSTIFY", "PERCENT", 160, 0, 0, 0, 0),
         ("JUSTIFY", "PERCENT", 160, 0, 0, 2000, 1000), ("JUSTIFY", "PERCENT", 160, 0, 0, 2000, 0)]
# The shape that breaks Korean text at spaces only.
KEEP_WORDS = 8


def header_xml(sections, begin=None, styles=(), base=(0, 0)):
    info = ('<hh:typeInfo familyType="FCAT_GOTHIC" weight="6" proportion="4" contrast="0" strokeVariation="1" armStyle="1" '
            'letterform="1" midline="1" xHeight="1"/>')
    fonts = "".join('<hh:font id="%d" face="%s" type="TTF" isEmbedded="0">%s</hh:font>' % (i, f, info) for i, f in enumerate(["함초롬바탕", "함초롬돋움"]))
    faces = "".join('<hh:fontface lang="%s" fontCnt="2">%s</hh:fontface>' % (l, fonts) for l in LANGS)

    def fill(i, line):
        sides = "".join('<hh:%sBorder type="%s" width="0.12 mm" color="#000000"/>' % (s, line) for s in ("left", "right", "top", "bottom"))
        return ('<hh:borderFill id="%d" threeD="0" shadow="0" centerLine="NONE" breakCellSeparateLine="0"><hh:slash type="NONE" Crooked="0" isCounter="0"/>'
                '<hh:backSlash type="NONE" Crooked="0" isCounter="0"/>%s<hh:diagonal type="SOLID" width="0.1 mm" color="#000000"/></hh:borderFill>' % (i, sides))

    def seven(tag, v):
        return "<hh:%s %s/>" % (tag, " ".join('%s="%s"' % (l.lower(), v) for l in LANGS))

    chars = "".join(
        '<hh:charPr id="%d" height="%d" textColor="#000000" shadeColor="none" useFontSpace="0" useKerning="0" symMark="NONE" borderFillIDRef="1">%s%s%s%s%s%s'
        '<hh:underline type="NONE" shape="SOLID" color="#000000"/><hh:strikeout shape="NONE" color="#000000"/><hh:outline type="NONE"/>'
        '<hh:shadow type="NONE" color="#C0C0C0" offsetX="10" offsetY="10"/></hh:charPr>'
        % (i, h, seven("fontRef", f), seven("ratio", 100), seven("spacing", 0), seven("relSz", 100), seven("offset", 0), "<hh:bold/>" if b else "")
        for i, (h, f, b, _) in enumerate(CHARS))

    def para(i, p):
        align, kind, value, prev, nxt, left, indent = p
        margin = ('<hh:margin><hc:intent value="%d" unit="HWPUNIT"/><hc:left value="%d" unit="HWPUNIT"/><hc:right value="0" unit="HWPUNIT"/>'
                  '<hc:prev value="%d" unit="HWPUNIT"/><hc:next value="%d" unit="HWPUNIT"/></hh:margin><hh:lineSpacing type="%s" value="%d" unit="HWPUNIT"/>'
                  % (indent, left, prev, nxt, kind, value))
        return ('<hh:paraPr id="%d" tabPrIDRef="0" condense="0" fontLineHeight="0" snapToGrid="1" suppressLineNumbers="0" checked="0" textDir="LTR">'
                '<hh:align horizontal="%s" vertical="BASELINE"/><hh:heading type="NONE" idRef="0" level="0"/><hh:breakSetting breakLatinWord="KEEP_WORD" '
                'breakNonLatinWord="%s" widowOrphan="0" keepWithNext="0" keepLines="0" pageBreakBefore="0" lineWrap="BREAK"/><hh:autoSpacing eAsianEng="0" eAsianNum="0"/>'
                '<hp:switch><hp:case hp:required-namespace="http://www.hancom.co.kr/hwpml/2016/HwpUnitChar">%s</hp:case><hp:default>%s</hp:default></hp:switch>'
                '<hh:border borderFillIDRef="1" offsetLeft="0" offsetRight="0" offsetTop="0" offsetBottom="0" connect="0" ignoreMargin="0"/></hh:paraPr>'
                % (i, align, "BREAK_WORD" if i == KEEP_WORDS else "KEEP_WORD", margin, margin))

    paras = "".join(para(i, p) for i, p in enumerate(PARAS))
    names = [("PARA", "바탕글", "Normal", base[0], base[1])] + [tuple(s) for s in styles]
    style = "".join('<hh:style id="%d" type="%s" name="%s" engName="%s" paraPrIDRef="%d" charPrIDRef="%d" nextStyleIDRef="%d" langID="1042" lockForm="0"/>'
                    % (i, k, n, e, p, c, i if k == "PARA" else 0) for i, (k, n, e, p, c) in enumerate(names))
    begin = dict({"page": 1, "footnote": 1, "endnote": 1}, **(begin or {}))
    return (XML + '<hh:head %s version="1.5" secCnt="%d"><hh:beginNum page="%d" footnote="%d" endnote="%d" pic="1" tbl="1" equation="1"/><hh:refList>'
            '<hh:fontfaces itemCnt="7">%s</hh:fontfaces><hh:borderFills itemCnt="2">%s%s</hh:borderFills><hh:charProperties itemCnt="%d">%s</hh:charProperties>'
            '<hh:tabProperties itemCnt="1"><hh:tabPr id="0" autoTabLeft="0" autoTabRight="0"/></hh:tabProperties><hh:paraProperties itemCnt="%d">%s</hh:paraProperties>'
            '<hh:styles itemCnt="%d">%s</hh:styles></hh:refList><hh:compatibleDocument targetProgram="HWP201X"><hh:layoutCompatibility/></hh:compatibleDocument>'
            '<hh:docOption><hh:linkinfo path="" pageInherit="0" footnoteInherit="0"/></hh:docOption><hh:trackchageConfig flags="56"/></hh:head>'
            % (NS, sections, begin["page"], begin["footnote"], begin["endnote"], faces, fill(1, "NONE"), fill(2, "SOLID"),
               len(CHARS), chars, len(PARAS), paras, len(names), style))


# ---------------------------------------------------------------- section XML

def t(text):
    return "<hp:t>%s</hp:t>" % escape(text)


def p(*runs, para=0, char=0, pb=0, style=0):
    """A paragraph: each run is a string (text) or XML in a tuple ("xml", ...)."""
    body = "".join(t(r) if isinstance(r, str) else r[1] for r in runs)
    return ('<hp:p id="0" paraPrIDRef="%d" styleIDRef="%d" pageBreak="%d" columnBreak="0" merged="0"><hp:run charPrIDRef="%d">%s</hp:run></hp:p>'
            % (para, style, pb, char, body))


def sub(paras, valign="TOP", width=0, height=0):
    return ('<hp:subList id="" textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="%s" linkListIDRef="0" linkListNextIDRef="0" textWidth="%d" '
            'textHeight="%d" hasTextRef="0" hasNumRef="0">%s</hp:subList>' % (valign, width, height, "".join(paras)))


def ctrl(xml):
    return ("xml", "<hp:ctrl>%s</hp:ctrl>" % xml)


_serial = [0]


def serial():
    _serial[0] += 1
    return _serial[0]


def edge(kind, paras, apply="BOTH", valign=None, page=PAGE):
    valign = valign or ("TOP" if kind == "header" else "BOTTOM")
    if isinstance(paras, str):
        paras = [p(paras)]
    return ctrl('<hp:%s id="%d" applyPageType="%s">%s</hp:%s>' % (kind, serial(), apply, sub(paras, valign, page["width"] - page["left"] - page["right"], page[kind]), kind))


def fmt(kind="DIGIT", user="", prefix="", suffix=")", sup=0):
    return '<hp:autoNumFormat type="%s" userChar="%s" prefixChar="%s" suffixChar="%s" supscript="%d"/>' % (kind, user, prefix, suffix, sup)


def auto(num_type, num=1, **f):
    if num_type in ("PAGE", "TOTAL_PAGE"):
        f = dict({"suffix": ""}, **f)
    return ctrl('<hp:autoNum num="%d" numType="%s">%s</hp:autoNum>' % (num, num_type, fmt(**f)))


def page_num(pos, kind="DIGIT", side="-"):
    return ctrl('<hp:pageNum pos="%s" formatType="%s" sideChar="%s"/>' % (pos, kind, side))


def new_num(num_type, num):
    return ctrl('<hp:newNum num="%d" numType="%s"/>' % (num, num_type))


def hiding(**flags):
    names = ["hideHeader", "hideFooter", "hideMasterPage", "hideBorder", "hideFill", "hidePageNum"]
    return ctrl("<hp:pageHiding %s/>" % " ".join('%s="%d"' % (n, flags.get(n, 0)) for n in names))


def note(which, paras, number=1, para=1, char=1, sup=0, **f):
    """A footnote or endnote: the first paragraph starts with the automatic number and a space, as Hangul makes it."""
    element, num_type = ("footNote", "FOOTNOTE") if which == "foot" else ("endNote", "ENDNOTE")
    if isinstance(paras, str):
        paras = [paras]
    lines = [p(auto(num_type, number, sup=sup, **f), " " + paras[0], para=para, char=char)] + [p(x, para=para, char=char) for x in paras[1:]]
    return ("xml", '<hp:ctrl><hp:%s number="%d" suffixChar="41" instId="%d">%s</hp:%s></hp:ctrl>' % (element, number, 3000 + serial(), sub(lines), element))


def note_pr(length="-1", line="SOLID", width="0.12 mm", between=283, below=567, above=850, numbering="CONTINUOUS", new=1, place="EACH_COLUMN", beneath=0, **f):
    return (fmt(**f) + '<hp:noteLine length="%s" type="%s" width="%s" color="#000000"/><hp:noteSpacing betweenNotes="%d" belowLine="%d" aboveLine="%d"/>'
            '<hp:numbering type="%s" newNum="%d"/><hp:placement place="%s" beneathText="%d"/>' % (length, line, width, between, below, above, numbering, new, place, beneath))


def sec_pr(page=PAGE, foot=None, end=None, start=0, starts_on="BOTH", hide=(), columns=1, gap=1134):
    foot = dict(foot or {})
    end = dict({"length": "14692344", "between": 0, "place": "END_OF_DOCUMENT"}, **(end or {}))
    vis = {k: int(k in hide) for k in ("hideFirstHeader", "hideFirstFooter", "hideFirstMasterPage", "hideFirstPageNum", "hideFirstEmptyLine")}
    borders = "".join('<hp:pageBorderFill type="%s" borderFillIDRef="1" textBorder="PAPER" headerInside="0" footerInside="0" fillArea="PAPER">'
                      '<hp:offset left="1417" right="1417" top="1417" bottom="1417"/></hp:pageBorderFill>' % k for k in ("BOTH", "EVEN", "ODD"))
    return ("xml", '<hp:secPr id="" textDirection="HORIZONTAL" spaceColumns="1134" tabStop="8000" tabStopVal="4000" tabStopUnit="HWPUNIT" outlineShapeIDRef="0" '
            'memoShapeIDRef="0" textVerticalWidthHead="0" masterPageCnt="0"><hp:grid lineGrid="0" charGrid="0" wonggojiFormat="0"/>'
            '<hp:startNum pageStartsOn="%s" page="%d" pic="0" tbl="0" equation="0"/><hp:visibility hideFirstHeader="%d" hideFirstFooter="%d" hideFirstMasterPage="%d" '
            'border="SHOW_ALL" fill="SHOW_ALL" hideFirstPageNum="%d" hideFirstEmptyLine="%d" showLineNumber="0"/>'
            '<hp:lineNumberShape restartType="0" countBy="0" distance="0" startNumber="0"/><hp:pagePr landscape="WIDELY" width="%d" height="%d" gutterType="LEFT_ONLY">'
            '<hp:margin header="%d" footer="%d" gutter="0" left="%d" right="%d" top="%d" bottom="%d"/></hp:pagePr><hp:footNotePr>%s</hp:footNotePr>'
            '<hp:endNotePr>%s</hp:endNotePr>%s</hp:secPr><hp:ctrl><hp:colPr id="" type="NEWSPAPER" layout="LEFT" colCount="%d" sameSz="1" sameGap="%d"/></hp:ctrl>'
            % (starts_on, start, vis["hideFirstHeader"], vis["hideFirstFooter"], vis["hideFirstMasterPage"], vis["hideFirstPageNum"], vis["hideFirstEmptyLine"],
               page["width"], page["height"], page["header"], page["footer"], page["left"], page["right"], page["top"], page["bottom"],
               note_pr(**foot), note_pr(**end), borders, columns, gap if columns > 1 else 0))


def section(paras):
    return XML + "<hs:sec %s>%s</hs:sec>" % (NS, "".join(paras))


FILL = "가나다라 마바사 아자차카"


def lines(n, at=None, first=(), start=0, para=0, char=0, pb=()):
    """`n` one-line paragraphs "Pnn ...". `at` maps a paragraph to the controls after its text; `first` go in front of the first one's text."""
    out = []
    for i in range(start, start + n):
        lead = list(first) if i == start else []
        tail = (at or {}).get(i, ())
        out.append(p(*lead, "P%02d %s" % (i, FILL), *(tail if isinstance(tail, (list, tuple)) and not (tail and tail[0] == "xml") else [tail]), para=para, char=char, pb=int(i in pb)))
    return out


def paged(n, first, at=None):
    """`n` pages, two paragraphs each: page k starts with paragraph 2(k - 1)."""
    return lines(2 * n, at=at, first=first, pb={2 * k for k in range(1, n)})


LONG = " ".join(["각주가 여러 줄에 걸치는 긴 내용을 이어서 적는다"] * 40)


def cases():
    out = []

    def add(cid, *sections, begin=None, styles=(), base=(0, 0), hwp=False):
        out.append({"id": cid, "sections": [section(s) for s in sections], "begin": begin, "styles": styles, "base": base, "hwp": hwp})

    H, F = (lambda text, **k: edge("header", text, **k)), (lambda text, **k: edge("footer", text, **k))
    S = sec_pr

    # ---- A. headers and footers
    add("hf/basic", paged(3, [S(), H("머리말 글"), F("꼬리말 글")]), hwp=True)
    for v in ("TOP", "CENTER", "BOTTOM"):
        add("hf/valign/" + v.lower(), paged(1, [S(), H("머리말 글", valign=v), F("꼬리말 글", valign=v)]))
    two = lambda n: [p("줄 %d" % i) for i in range(1, n + 1)]
    for n in (2, 3, 6):
        add("hf/lines/%d" % n, paged(2, [S(), edge("header", two(n)), edge("footer", two(n))]), hwp=n == 6)
    add("hf/para", paged(1, [S(), edge("header", [p("가운데", para=2), p("오른쪽", para=3, char=1)]), edge("footer", [p("앞뒤 간격", para=4), p("큰 글", char=2)])]), hwp=True)
    add("hf/oddeven", paged(4, [S(), H("홀수 머리말", apply="ODD"), H("짝수 머리말", apply="EVEN"), F("짝수만", apply="EVEN")]), hwp=True)
    add("hf/both-then-even", paged(4, [S(), H("양쪽 머리말"), H("짝수 머리말", apply="EVEN")]))
    add("hf/even-then-both", paged(4, [S(), H("짝수 머리말", apply="EVEN"), H("양쪽 머리말")]))
    add("hf/change-page-top", paged(4, [S(), H("첫째")], at={4: H("둘째")}))
    add("hf/change-page-mid", paged(4, [S(), H("첫째"), F("꼬리 첫째")], at={5: ("xml", H("둘째")[1] + F("꼬리 둘째")[1])}), hwp=True)
    add("hf/two-on-page", paged(3, [S()], at={0: H("첫째"), 1: H("둘째")}))
    add("hf/starts-later", paged(3, [S()], at={3: H("둘째 쪽부터")}))
    add("hf/both-replaced-by-odd", paged(4, [S(), H("양쪽")], at={3: H("홀수", apply="ODD")}))
    add("hf/hide-first", paged(3, [S(hide=("hideFirstHeader", "hideFirstFooter")), H("머리말 글"), F("꼬리말 글")]), hwp=True)
    add("hf/hiding", paged(4, [S(), H("머리말 글"), F("꼬리말 글")], at={3: hiding(hideHeader=1), 4: hiding(hideFooter=1)}), hwp=True)
    add("hf/sections/inherit", paged(2, [S(), H("앞 구역 머리말"), F("앞 구역 꼬리말")]), lines(3, first=[S()], start=50, pb={51}))
    add("hf/sections/own", paged(2, [S(), H("앞 구역 머리말"), F("앞 구역 꼬리말")]), lines(3, first=[S(), H("뒤 구역 머리말")], start=50, pb={51}), hwp=True)
    add("hf/sections/odd-over-both", paged(2, [S(), H("앞 구역 머리말")]), lines(3, first=[S(), H("뒤 구역 홀수", apply="ODD")], start=50, pb={51}))
    add("hf/fields", paged(3, [S(), edge("header", [p("쪽 ", auto("PAGE"), " / ", auto("TOTAL_PAGE"), para=3)]), edge("footer", [p("- ", auto("PAGE", kind="ROMAN_SMALL"), " -", para=2)])]), hwp=True)
    none = dict(PAGE, header=0, footer=0)
    add("hf/no-room", paged(2, [S(page=none), H("머리말 글", page=none), F("꼬리말 글", page=none)]))
    cell = lambda c, w, text: ('<hp:tc name="" header="0" hasMargin="0" protect="0" editable="0" dirty="0" borderFillIDRef="2">%s<hp:cellAddr colAddr="%d" rowAddr="0"/>'
                               '<hp:cellSpan colSpan="1" rowSpan="1"/><hp:cellSz width="%d" height="1800"/><hp:cellMargin left="510" right="510" top="141" bottom="141"/></hp:tc>' % (sub([p(text)], "CENTER"), c, w))
    table = lambda texts: ("xml", '<hp:tbl id="%d" zOrder="0" numberingType="TABLE" textWrap="TOP_AND_BOTTOM" textFlow="BOTH_SIDES" lock="0" dropcapstyle="None" pageBreak="CELL" '
                           'repeatHeader="0" rowCnt="1" colCnt="%d" cellSpacing="0" borderFillIDRef="2" noAdjust="0"><hp:sz width="%d" widthRelTo="ABSOLUTE" height="1800" heightRelTo="ABSOLUTE" protect="0"/>'
                           '<hp:pos treatAsChar="1" affectLSpacing="0" flowWithText="1" allowOverlap="0" holdAnchorAndSO="0" vertRelTo="PARA" horzRelTo="COLUMN" vertAlign="TOP" horzAlign="LEFT" vertOffset="0" horzOffset="0"/>'
                           '<hp:outMargin left="0" right="0" top="0" bottom="0"/><hp:inMargin left="510" right="510" top="141" bottom="141"/><hp:tr>%s</hp:tr></hp:tbl>'
                           % (900 + serial(), len(texts), 20000 * len(texts), "".join(cell(i, 20000, x) for i, x in enumerate(texts))))
    add("hf/table", paged(2, [S(), edge("header", [p(table(["표 왼쪽", "표 오른쪽"]))]), F("꼬리말 글")]), hwp=True)

    # ---- B. page numbers
    for pos in ("TOP_LEFT", "TOP_CENTER", "TOP_RIGHT", "BOTTOM_LEFT", "BOTTOM_CENTER", "BOTTOM_RIGHT", "OUTSIDE_TOP", "OUTSIDE_BOTTOM", "INSIDE_TOP", "INSIDE_BOTTOM", "NONE"):
        add("pn/pos/" + pos.lower(), paged(2, [S(), page_num(pos)]), hwp=pos in ("TOP_RIGHT", "OUTSIDE_BOTTOM"))
    for kind in ("CIRCLED_DIGIT", "ROMAN_CAPITAL", "ROMAN_SMALL", "LATIN_CAPITAL", "LATIN_SMALL", "CIRCLED_LATIN_CAPITAL", "CIRCLED_LATIN_SMALL", "HANGUL_SYLLABLE",
                 "CIRCLED_HANGUL_SYLLABLE", "HANGUL_JAMO", "CIRCLED_HANGUL_JAMO", "HANGUL_PHONETIC", "IDEOGRAPH", "CIRCLED_IDEOGRAPH", "DECAGON_CIRCLE", "DECAGON_CIRCLE_HANJA"):
        add("pn/format/" + kind.lower(), paged(3, [S(), page_num("BOTTOM_CENTER", kind, "")], at={2: new_num("PAGE", 12), 4: new_num("PAGE", 28)}), hwp=kind in ("ROMAN_CAPITAL", "HANGUL_SYLLABLE"))
    add("pn/style", paged(2, [S(), page_num("BOTTOM_CENTER")]), styles=[("CHAR", "쪽 번호", "Page Number", 0, 3)], hwp=True)
    add("pn/style-top", paged(2, [S(), page_num("TOP_LEFT")]), styles=[("CHAR", "쪽 번호", "Page Number", 0, 3)])
    add("pn/no-room", paged(1, [S(page=none), page_num("BOTTOM_CENTER")]))
    add("pn/no-room-top", paged(1, [S(page=none), page_num("TOP_CENTER")]))
    add("pn/begin", paged(2, [S(), page_num("BOTTOM_CENTER")]), begin={"page": 7})
    add("pn/section-start", paged(2, [S(), page_num("BOTTOM_CENTER")]), lines(3, first=[S(start=11), page_num("TOP_RIGHT")], start=50, pb={51}), hwp=True)
    add("pn/section-inherit", paged(2, [S(), page_num("BOTTOM_CENTER")]), lines(3, first=[S()], start=50, pb={51}))
    add("pn/new-num-mid", paged(4, [S(), page_num("BOTTOM_CENTER")], at={5: new_num("PAGE", 21)}), hwp=True)
    add("pn/starts-later", paged(3, [S()], at={3: page_num("BOTTOM_CENTER")}))
    add("pn/changes", paged(4, [S(), page_num("BOTTOM_CENTER")], at={5: page_num("TOP_LEFT", "ROMAN_SMALL", "")}))
    add("pn/hide-first", paged(3, [S(hide=("hideFirstPageNum",)), page_num("BOTTOM_CENTER")]), hwp=True)
    add("pn/hiding", paged(3, [S(), page_num("BOTTOM_CENTER")], at={3: hiding(hidePageNum=1)}), hwp=True)
    add("pn/with-footer", paged(2, [S(), F("꼬리말 글"), page_num("BOTTOM_CENTER")]))
    add("pn/starts-odd", paged(2, [S(), page_num("BOTTOM_CENTER")]), lines(1, first=[S(starts_on="EVEN"), page_num("BOTTOM_CENTER")], start=50))
    add("pn/parity-by-number", paged(3, [S(), page_num("OUTSIDE_BOTTOM"), H("홀수 머리말", apply="ODD")]), begin={"page": 2})

    # ---- C. footnotes
    N = lambda text="각주 내용", **k: note("foot", text, **k)
    add("fn/one", lines(3, first=[S()], at={1: N()}), hwp=True)
    add("fn/plain10", lines(3, first=[S()], at={1: N(para=0, char=0)}))
    add("fn/two", lines(4, first=[S()], at={1: N(), 2: N("둘째 각주", number=2)}), hwp=True)
    add("fn/two-paras", lines(4, first=[S()], at={1: N(["첫 문단", "둘째 문단"]), 2: N("둘째 각주", number=2)}))
    add("fn/para-spacing", lines(4, first=[S()], at={1: N("간격 문단", para=4), 2: N("둘째 간격", number=2, para=4)}))
    add("fn/line100", lines(3, first=[S()], at={1: N(["한 줄", "두 줄"], para=5)}))
    add("fn/fixed18", lines(3, first=[S()], at={1: N(["한 줄", "두 줄"], para=6)}))
    add("fn/hanging", lines(3, first=[S()], at={1: N(LONG[:260], para=7)}))
    add("fn/big", lines(3, first=[S()], at={1: N("큰 각주", para=0, char=2)}))
    add("fn/spacing", lines(4, first=[S(foot={"above": 2000, "below": 1500, "between": 1200})], at={1: N(), 2: N("둘째 각주", number=2)}), hwp=True)
    for name, k in {"none": {"line": "NONE"}, "len0": {"length": "0"}, "len100": {"length": "10000"}, "len-2": {"length": "-2"}, "len-3": {"length": "-3"}, "len-4": {"length": "-4"},
                    "full": {"length": "14692344"}, "thick": {"width": "1.0 mm"}, "dash": {"line": "DASH"}, "double": {"line": "DOUBLE_SLIM", "width": "1.0 mm"}}.items():
        add("fn/rule/" + name, lines(3, first=[S(foot=k)], at={1: N()}), hwp=name in ("len100", "none"))
    for name, k in {"roman": {"kind": "ROMAN_SMALL", "prefix": "(", "suffix": ")"}, "sup": {"sup": 1}, "circled": {"kind": "CIRCLED_DIGIT", "suffix": ""}, "plain": {"suffix": ""},
                    "symbol": {"kind": "USER_CHAR", "user": "*", "suffix": ""}}.items():
        add("fn/number/" + name, lines(4, first=[S(foot=k)], at={1: N(**k), 2: N("둘째 각주", number=2, **k)}), hwp=name in ("roman", "sup"))
    add("fn/numbering/page", paged(3, [S(foot={"numbering": "ON_PAGE"})], at={0: N(), 1: N("둘째", number=2), 2: N("셋째", number=3), 5: N("넷째", number=4)}), hwp=True)
    add("fn/numbering/section", paged(1, [S()], at={0: N(), 1: N("둘째", number=2)}), lines(2, first=[S(foot={"numbering": "ON_SECTION"})], start=50, at={50: N("셋째", number=3)}))
    add("fn/numbering/continuous", paged(1, [S()], at={0: N(), 1: N("둘째", number=2)}), lines(2, first=[S()], start=50, at={50: N("셋째", number=3)}))
    add("fn/numbering/start", paged(1, [S(foot={"new": 5, "numbering": "ON_SECTION"})], at={0: N(number=5)}))
    add("fn/numbering/begin", paged(1, [S()], at={0: N(number=4)}), begin={"footnote": 4})
    add("fn/numbering/new", lines(3, first=[S()], at={0: N(), 1: ("xml", new_num("FOOTNOTE", 9)[1] + N("아홉째", number=9)[1])}))
    add("fn/beneath", lines(3, first=[S(foot={"beneath": 1})], at={1: N()}), hwp=True)
    add("fn/with-footer", lines(3, first=[S(), F("꼬리말 글"), page_num("BOTTOM_CENTER")], at={1: N()}))
    add("fn/mid-text", [p(S(), "P00 앞 글", N(), " 뒤 글 이어짐"), p("P01 끝")], hwp=True)
    add("fn/two-in-line", [p(S(), "P00 앞", N(), " 가운데", N("둘째 각주", number=2), " 뒤"), p("P01 끝")])
    # The page fit: a note on paragraph n of a page of 43 lines.
    for n in (33, 36, 37, 38, 39, 40, 41, 42):
        add("fn/fit/%d" % n, lines(60, first=[S()], at={n: N()}), hwp=n == 40)
    add("fn/fit/early", lines(60, first=[S()], at={2: N()}), hwp=True)
    for above in (700, 900, 1000, 1100, 1200, 1400, 1600):
        add("fn/fit/above%d" % above, lines(50, first=[S(foot={"above": above})], at={2: N()}))
    for size, para in (("line160", 0), ("line100", 5)):
        add("fn/fit/note-" + size, lines(50, first=[S()], at={2: N(["가", "나", "다"], para=para)}))
    add("fn/many", lines(60, first=[S()], at={i: N("각주 %d 내용" % i, number=i // 10 + 1, para=0, char=0) for i in range(0, 60, 10)}), hwp=True)
    # Notes that do not fit whole.
    add("fn/split/top", lines(50, first=[S()], at={2: N(LONG + " " + LONG + " " + LONG)}), hwp=True)
    add("fn/split/bottom", lines(60, first=[S()], at={38: N(LONG)}), hwp=True)
    add("fn/split/last-line", lines(60, first=[S()], at={42: N(LONG[:400])}))
    add("fn/split/then-next", lines(60, first=[S()], at={36: N(LONG[:700]), 37: N("둘째 각주", number=2), 45: N("셋째 각주", number=3)}), hwp=True)
    add("fn/split/two", lines(60, first=[S()], at={30: N(LONG[:500]), 31: N(LONG[:700], number=2)}))
    add("fn/split/at-end", lines(20, first=[S()], at={19: N(LONG * 3)}))
    long_para = " ".join(["본문 문단이 여러 줄에 걸친다"] * 110)
    add("fn/in-long-para", [p(S(), "P00 " + long_para, N(), " " + long_para, N("둘째 각주", number=2), " 끝"), p("P01 끝")])
    for place in ("EACH_COLUMN", "MERGED_COLUMN", "RIGHT_MOST_COLUMN"):
        add("fn/columns/" + place.lower(), lines(90, first=[S(columns=2, foot={"place": place})], at={3: N(), 50: N("둘째 각주", number=2)}))
    add("fn/in-table", [p(S(), "P00 앞"), p(("xml", table(["셀 글", "둘째 셀"])[1].replace("<hp:t>셀 글</hp:t>", "<hp:t>셀 글</hp:t>" + N()[1]))), p("P01 뒤")])

    # ---- D. endnotes
    E = lambda text="미주 내용", **k: note("end", text, **k)
    add("en/one", lines(3, first=[S()], at={1: E()}), hwp=True)
    add("en/three", lines(5, first=[S()], at={1: E(), 2: E("둘째 미주", number=2), 3: E(["셋째 미주", "그 둘째 문단"], number=3)}), hwp=True)
    add("en/spacing", lines(4, first=[S(end={"above": 2000, "below": 1500, "between": 1200, "length": "-1"})], at={1: E(), 2: E("둘째 미주", number=2)}), hwp=True)
    add("en/number", lines(4, first=[S(end={"kind": "ROMAN_CAPITAL", "suffix": "."})], at={1: E(kind="ROMAN_CAPITAL", suffix="."), 2: E("둘째 미주", number=2, kind="ROMAN_CAPITAL", suffix=".")}))
    add("en/sections/document", paged(1, [S()], at={0: E()}), lines(3, first=[S()], start=50, at={50: E("둘째 미주", number=2)}), hwp=True)
    sect = {"place": "END_OF_SECTION"}
    add("en/sections/section", paged(1, [S(end=sect)], at={0: E()}), lines(3, first=[S(end=sect)], start=50, at={50: E("둘째 미주", number=2)}), hwp=True)
    add("en/sections/restart", paged(1, [S(end=sect)], at={0: E()}), lines(3, first=[S(end=dict(sect, numbering="ON_SECTION"))], start=50, at={50: E("둘째 미주", number=2)}))
    for n in (37, 38, 39, 40, 41, 42, 43):
        add("en/fit/%d" % n, lines(n, first=[S()], at={2: E(), 3: E("둘째 미주", number=2)}))
    add("en/long", lines(10, first=[S()], at={2: E(LONG * 3), 3: E("둘째 미주", number=2)}), hwp=True)
    add("en/with-footnote", lines(4, first=[S()], at={1: E(), 2: N()}), hwp=True)
    add("en/rule-none", lines(3, first=[S(end={"line": "NONE"})], at={1: E()}))
    add("en/last-para-spacing", lines(3, first=[S()], para=4, at={1: E(para=4)}))

    # ---- X. what the cases above left open
    add("x/pn/base-style", paged(1, [S(), page_num("BOTTOM_CENTER")]), base=(0, 3))
    add("x/pn/style20", paged(1, [S(), page_num("BOTTOM_CENTER")]), styles=[("CHAR", "쪽 번호", "Page Number", 0, 2)])
    add("x/pn/style20-top", paged(1, [S(), page_num("TOP_CENTER")]), styles=[("CHAR", "쪽 번호", "Page Number", 0, 2)])
    add("x/pn/syllables", paged(4, [S(), page_num("BOTTOM_CENTER", "HANGUL_SYLLABLE", "")], at={0: new_num("PAGE", 29), 2: new_num("PAGE", 57), 4: new_num("PAGE", 85), 6: new_num("PAGE", 141)}))
    add("x/pn/latin-big", paged(2, [S(), page_num("BOTTOM_CENTER", "LATIN_CAPITAL", "")], at={0: new_num("PAGE", 26), 2: new_num("PAGE", 53)}))
    add("x/pn/hide-second", paged(1, [S(), H("머리말 글"), page_num("BOTTOM_CENTER")]), lines(3, first=[S(hide=("hideFirstHeader", "hideFirstPageNum"))], start=50, pb={51}))
    add("x/fn/full-page", lines(60, first=[S()], at={2: N(["첫 줄", "둘째 줄"]), 40: N("둘째 각주", number=2)}), hwp=True)
    add("x/fn/late-two", lines(60, first=[S()], at={41: N(), 42: N("둘째 각주", number=2), 50: N("셋째 각주", number=3)}), hwp=True)
    add("x/fn/late-after-split", lines(60, first=[S()], at={2: N(LONG + " " + LONG), 3: N("둘째 각주", number=2)}))
    add("x/fn/one-column", lines(90, first=[S(columns=2)], at={3: N(["하나", "둘", "셋"])}))
    add("x/fn/second-column", lines(90, first=[S(columns=2)], at={50: N(["하나", "둘", "셋"])}))
    add("x/fn/big-ref", [p(S(), "P00 큰 글", N(), char=2), p("P01 끝")])
    add("x/fn/beneath-full", lines(60, first=[S(foot={"beneath": 1})], at={2: N(), 45: N("둘째 각주", number=2)}))
    add("x/fn/start-continuous", lines(3, first=[S(foot={"new": 5})], at={0: N(number=5)}))
    add("x/fn/none-above", lines(60, first=[S(foot={"line": "NONE"})], at={2: N(["가", "나", "다"], para=0)}))
    add("x/en/foot-on-first", lines(60, first=[S()], at={1: E(), 2: N()}))
    add("x/en/foot-other-section", paged(1, [S(end=sect)], at={0: E(), 1: N()}), lines(3, first=[S(end=sect)], start=50))
    add("x/en/with-header", lines(41, first=[S(), H("머리말 글"), page_num("BOTTOM_CENTER")], at={2: E(LONG)}), lines(2, first=[S()], start=50))
    add("x/en/columns", lines(20, first=[S(columns=2)], at={2: E(LONG)}))
    # Where a line of Korean text may break: the prefixes move every pair of characters of the text to the end of a line.
    mixed = "나abc다12라3.5마(바)사,아.자-차·카%타/파“하”漢字너!더?러:머;버「서」어①저…처 커 a가 1나 "
    for name, shape in (("letters", 0), ("words", KEEP_WORDS)):
        add("wrap/" + name, [p(*(([S()] if k == 0 else []) + ["가" * (k + 20) + mixed + mixed]), para=shape) for k in range(24)], hwp=True)
    # The left margin and the indent of body paragraphs.
    add("para/left", [p(*(([S()] if k == 0 else []) + [LONG[:200]]), para=shape) for k, shape in enumerate((0, 7, 9, 10, 0))], hwp=True)
    ids = [c["id"] for c in out]
    assert len(ids) == len(set(ids)), "duplicate id"
    return out


# ---------------------------------------------------------------- package

VERSION = (XML + '<hv:HCFVersion xmlns:hv="http://www.hancom.co.kr/hwpml/2011/version" tagetApplication="WORDPROCESSOR" major="5" minor="1" micro="1" buildNumber="0" os="1" '
           'xmlVersion="1.5" application="DesignLLMTool" appVersion="0.1.9"/>')
CONTAINER = (XML + '<ocf:container xmlns:ocf="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:hpf="http://www.hancom.co.kr/schema/2011/hpf"><ocf:rootfiles>'
             '<ocf:rootfile full-path="Contents/content.hpf" media-type="application/hwpml-package+xml"/></ocf:rootfiles></ocf:container>')
MANIFEST = XML + '<odf:manifest xmlns:odf="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0"/>'
SETTINGS = (XML + '<ha:HWPApplicationSetting xmlns:ha="http://www.hancom.co.kr/hwpml/2011/app" xmlns:config="urn:oasis:names:tc:opendocument:xmlns:config:1.0">'
            '<ha:CaretPosition listIDRef="0" paraIDRef="0" pos="0"/></ha:HWPApplicationSetting>')


def content_hpf(n):
    items = "".join('<opf:item id="section%d" href="Contents/section%d.xml" media-type="application/xml"/>' % (i, i) for i in range(n))
    refs = "".join('<opf:itemref idref="section%d" linear="yes"/>' % i for i in range(n))
    return (XML + '<opf:package %s xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf/" version="" unique-identifier="" id=""><opf:metadata><opf:title/>'
            '<opf:language>ko</opf:language></opf:metadata><opf:manifest><opf:item id="header" href="Contents/header.xml" media-type="application/xml"/>%s'
            '<opf:item id="settings" href="settings.xml" media-type="application/xml"/></opf:manifest><opf:spine><opf:itemref idref="header" linear="yes"/>%s</opf:spine></opf:package>' % (NS, items, refs))


def write_case(case, path):
    parts = [("version.xml", VERSION), ("META-INF/container.xml", CONTAINER), ("META-INF/manifest.xml", MANIFEST), ("Contents/content.hpf", content_hpf(len(case["sections"]))),
             ("Contents/header.xml", header_xml(len(case["sections"]), case["begin"], case["styles"], case["base"]))]
    parts += [("Contents/section%d.xml" % i, s) for i, s in enumerate(case["sections"])] + [("settings.xml", SETTINGS)]
    stamp = (2026, 1, 1, 0, 0, 0)
    with zipfile.ZipFile(path, "w") as z:
        z.writestr(zipfile.ZipInfo("mimetype", stamp), "application/hwp+zip", zipfile.ZIP_STORED)
        for name, text in parts:
            z.writestr(zipfile.ZipInfo(name, stamp), text, zipfile.ZIP_DEFLATED)


def file_of(work, cid, ext):
    return os.path.join(work, cid.replace("/", "_") + ext)


# ---------------------------------------------------------------- PDF reading

def read_pdf(path):
    """Each page: its text lines [x, baseline, size, text, right] and its drawn lines [x0, y0, x1, y1, width], in pt.

    Hangul draws in 600 dpi dots and scales the sheet to a page box of whole points, so the scale is undone here."""
    import math
    import pymupdf
    pages = []
    with pymupdf.open(path) as doc:
        for page in doc:
            kx, ky = (math.ceil(PAGE[side] / 12) * 0.12 / box for side, box in (("width", page.rect.width), ("height", page.rect.height)))
            chars = []
            for block in page.get_text("rawdict")["blocks"]:
                for line in block.get("lines", ()):
                    for span in line["spans"]:
                        for c in span["chars"]:
                            chars.append((round(c["origin"][1] * ky, 2), c["origin"][0] * kx, span["size"] * ky, c["c"], c["bbox"][2] * kx))
            # One text line for each baseline (within 0.3 pt); a gap of more than 2 em starts another one.
            chars.sort()
            rows = []
            for c in chars:
                if rows and abs(rows[-1][0][0] - c[0]) < 0.3:
                    rows[-1].append(c)
                else:
                    rows.append([c])
            texts = []
            for row in rows:
                row.sort(key=lambda c: c[1])
                part = [row[0]]
                for c in row[1:]:
                    if c[1] - part[-1][4] > 2 * c[2]:
                        texts.append(part)
                        part = []
                    part.append(c)
                texts.append(part)
            out = []
            for part in texts:
                text = "".join(c[3] for c in part)
                if not text.strip():
                    continue
                if len(text) > 40:
                    text = text[:16] + "~" + text[-8:]
                out.append([round(part[0][1], 2), part[0][0], round(part[0][2], 2), text, round(part[-1][4], 2)])
            rules = []
            for d in page.get_drawings():
                r = d["rect"]
                if d.get("fill") == (1.0, 1.0, 1.0) or r.width > 500 and r.height > 700:
                    continue
                rules.append([round(r.x0 * kx, 2), round(r.y0 * ky, 2), round(r.x1 * kx, 2), round(r.y1 * ky, 2), round(d.get("width") or 0, 2)])
            pages.append({"texts": out, "rules": rules[:12]})
    return pages


def measure(work, out, prefix):
    sys.path.insert(0, HERE)
    from hangul_axes import Hangul
    todo = [c for c in cases() if c["id"].startswith(prefix or "")]
    old = {}
    if prefix and os.path.exists(out):
        with open(out, encoding="utf-8") as f:
            old = {r["id"]: r for r in (json.loads(l) for l in f if l.strip()) if "id" in r}
    os.makedirs(os.path.join(work, "hwp"), exist_ok=True)
    h = Hangul()
    version = h.hwp.Version
    results = dict(old)
    try:
        for k, case in enumerate(todo, 1):
            cid = case["id"]
            record = {"id": cid, "hwp": case["hwp"]}
            h.deadline = time.time() + 90
            try:
                pdf = file_of(work, cid, ".pdf")
                hwp = file_of(os.path.join(work, "hwp"), cid, ".hwp")
                for path in (pdf, hwp):
                    if os.path.exists(path):
                        os.remove(path)
                h.open(file_of(work, cid, ".hwpx"))
                record["count"] = h.hwp.PageCount
                if not h.hwp.SaveAs(os.path.abspath(pdf), "PDF", ""):
                    raise RuntimeError("no PDF")
                record["pages"] = read_pdf(pdf)
                h.open(file_of(work, cid, ".hwpx"))
                if not h.hwp.SaveAs(os.path.abspath(hwp), "HWP", ""):
                    raise RuntimeError("no HWP")
                if case["hwp"]:
                    h.open(hwp)
                    again = file_of(os.path.join(work, "hwp"), cid, ".pdf")
                    if os.path.exists(again):
                        os.remove(again)
                    h.hwp.SaveAs(os.path.abspath(again), "PDF", "")
                    record["hwp_same"] = read_pdf(again) == record["pages"]
            except Exception as e:
                record["error"] = str(e)[:300]
                if h.killed:
                    h = Hangul()
            h.deadline = None
            results[cid] = record
            if k % 20 == 0:
                print(k, len(todo), flush=True)
    finally:
        h.close()
    order = [c["id"] for c in cases()]
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps({"meta": {"hangul": version, "page": PAGE, "generator": "tests/hangul-oracle/page_stories.py", "cases": len(results)}}, ensure_ascii=False) + "\n")
        for cid in order:
            if cid in results:
                f.write(json.dumps(results[cid], ensure_ascii=False, separators=(",", ":")) + "\n")
    bad = [r["id"] + ": " + r["error"] for r in results.values() if "error" in r]
    print(len(results), "cases,", len(bad), "errors", bad[:5], "hwp differs:", [r["id"] for r in results.values() if r.get("hwp_same") is False])


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    command, work = sys.argv[1], sys.argv[2]
    if command == "inputs":
        os.makedirs(work, exist_ok=True)
        prefix = sys.argv[3] if len(sys.argv) > 3 else ""
        n = 0
        for case in cases():
            if case["id"].startswith(prefix):
                write_case(case, file_of(work, case["id"], ".hwpx"))
                n += 1
        print(n, "inputs ->", work)
    elif command == "measure":
        measure(work, sys.argv[3], sys.argv[4] if len(sys.argv) > 4 else None)
    else:
        raise SystemExit("unknown command " + command)


if __name__ == "__main__":
    main()
