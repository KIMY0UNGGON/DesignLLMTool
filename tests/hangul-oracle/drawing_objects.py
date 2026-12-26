"""Hangul's drawing objects in HWPX: rect, ellipse, line, group (container), text box (drawText), caption.

    python -I tests/hangul-oracle/drawing_objects.py build WORK
    DLT_HANGUL_LOCK=<lock dir> python -I tests/hangul-oracle/drawing_objects.py measure WORK docs/office/hangul-drawing-objects.jsonl
    python -I tests/hangul-oracle/drawing_objects.py show docs/office/hangul-drawing-objects.jsonl CASE

`build` writes WORK/<case>.hwpx (no Hangul). `measure` opens each file once in a hidden Hangul instance (under the lock
in DLT_HANGUL_LOCK), saves PDF, reads the vector drawings and text lines with PyMuPDF, and keeps the COM probe result of
the first case. Input: tests/hangul-oracle/shape/base.hwpx (a file Hangul saved). Only the body paragraphs, header.xml
borderFills (ids 3..) and content.hpf (one picture item) change, as in floating_objects.py.

Units: HWPUNIT (1/100 pt). Floating objects are anchored to the PAPER origin (vertRelTo/horzRelTo PAPER, flowWithText 0,
allowOverlap 1), so an object's box is known before measuring. Inline objects (treatAsChar 1) sit in a paragraph between
"BEFORE" and "AFTER". Element shapes are copied from sample HWPX files saved by Hangul in tests/hangul-oracle shape notes
(see docs/office/hangul-drawing-objects-model.md, section 1).
"""
import json
import math
import os
import re
import sys
import time
import xml.etree.ElementTree as ET
import zipfile
from xml.sax.saxutils import escape

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import floating_objects as fo  # noqa: E402  (lock, PNG, base file, Ids)

BASE = fo.BASE
SLOTS = [(3000, 8000), (33000, 8000), (3000, 30000), (33000, 30000), (3000, 52000), (33000, 52000)]
ZERO_MATRIX = '<hc:transMatrix e1="1" e2="0" e3="0" e4="0" e5="1" e6="0"/>'
FILL_NONE = '<hc:fillBrush><hc:winBrush faceColor="none" hatchColor="#999999" alpha="0"/></hc:fillBrush>'
TEXT = "가나다라마바사 아자차카타파하 거너더러머버서어저처커터퍼허 고노도로모보소오조초코토포호"


def S(**kw):
    """One drawing object. kind: rect | ellipse | line | group | textbox. Fields are documented inline."""
    o = dict(kind="rect", w=10000, h=6000, slot=0, ho=None, vo=None, tac=0, lw=33, style="SOLID", color="#000000",
             fill="none", head="NORMAL", tail="NORMAL", flipH=0, flipV=0, angle=0, wrap="IN_FRONT_OF_TEXT",
             margin=283, va="CENTER", text=None, cap=None, cap_w=8504, cap_gap=850, children=None, scale=1.0,
             tag="O")
    o.update(kw)
    if o["ho"] is None:
        o["ho"], o["vo"] = SLOTS[o["slot"]]
    return o


def case(cid, desc, paras):
    return {"id": cid, "desc": desc, "paras": paras}


def anchored(cid, desc, obj):
    return case(cid, desc, [["BEFORE"], [obj], ["AFTER"]])


def inline(cid, desc, obj):
    o = dict(obj, tac=1)
    return case(cid, desc, [["BEFORE"], ["IN-A ", o, " IN-B"], ["AFTER"]])


# ---------------------------------------------------------------- XML

def fill_xml(o):
    f = o["fill"]
    if f is None or f == "none":
        return FILL_NONE
    if isinstance(f, str) and f.startswith("#"):
        return '<hc:fillBrush><hc:winBrush faceColor="%s" hatchColor="#999999" alpha="0"/></hc:fillBrush>' % f
    if f[0] == "grad":
        _, kind, c1, c2 = f
        return ('<hc:fillBrush><hc:gradation type="%s" angle="0" centerX="0" centerY="0" step="255" colorNum="2" '
                'stepCenter="50" alpha="0"><hc:color value="%s"/><hc:color value="%s"/></hc:gradation></hc:fillBrush>'
                % (kind, c1, c2))
    if f[0] == "img":
        return ('<hc:fillBrush><hc:imgBrush mode="%s"><hc:img binaryItemIDRef="image1" bright="0" contrast="0" '
                'effect="REAL_PIC" alpha="0"/></hc:imgBrush></hc:fillBrush>' % f[1])
    raise ValueError(f)


def line_xml(o):
    return ('<hp:lineShape color="%s" width="%d" style="%s" endCap="FLAT" headStyle="%s" tailStyle="%s" headfill="1" '
            'tailfill="1" headSz="MEDIUM_MEDIUM" tailSz="MEDIUM_MEDIUM" outlineStyle="NORMAL" alpha="0"/>'
            % (o["color"], o["lw"], o["style"], o["head"], o["tail"]))


def draw_text_xml(o):
    if o["text"] is None:
        return ""
    m = o["margin"]
    return ('<hp:drawText lastWidth="%d" name="" editable="0"><hp:subList id="" textDirection="HORIZONTAL" '
            'lineWrap="BREAK" vertAlign="%s" linkListIDRef="0" linkListNextIDRef="0" textWidth="0" textHeight="0" '
            'hasTextRef="0" hasNumRef="0"><hp:p id="0" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" '
            'merged="0"><hp:run charPrIDRef="0"><hp:t>%s</hp:t></hp:run></hp:p></hp:subList>'
            '<hp:textMargin left="%d" right="%d" top="%d" bottom="%d"/></hp:drawText>'
            % (o["w"], o["va"], escape(o["text"]), m, m, m, m))


def caption_xml(o):
    if o["cap"] is None:
        return ""
    return ('<hp:caption side="%s" fullSz="0" width="%d" gap="%d" lastWidth="%d"><hp:subList id="" '
            'textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="TOP" linkListIDRef="0" linkListNextIDRef="0" '
            'textWidth="0" textHeight="0" hasTextRef="0" hasNumRef="0"><hp:p id="0" paraPrIDRef="0" styleIDRef="0" '
            'pageBreak="0" columnBreak="0" merged="0"><hp:run charPrIDRef="0"><hp:t>%s</hp:t></hp:run></hp:p>'
            '</hp:subList></hp:caption>' % (o["cap"], o["cap_w"], o["cap_gap"], o["w"], escape(o["cap_text"])))


def pos_xml(o):
    if o["tac"]:
        return ('<hp:pos treatAsChar="1" affectLSpacing="0" flowWithText="1" allowOverlap="0" holdAnchorAndSO="0" '
                'vertRelTo="PARA" horzRelTo="PARA" vertAlign="TOP" horzAlign="LEFT" vertOffset="0" horzOffset="0"/>')
    return ('<hp:pos treatAsChar="0" affectLSpacing="0" flowWithText="0" allowOverlap="1" holdAnchorAndSO="0" '
            'vertRelTo="PAPER" horzRelTo="PAPER" vertAlign="TOP" horzAlign="LEFT" vertOffset="%d" horzOffset="%d"/>'
            % (o["vo"], o["ho"]))


def rot_matrix(o):
    """hc:rotMatrix as [cos sin -sin cos] for angle in degrees (convention: rows e1 e2 / e4 e5)."""
    import math
    a = math.radians(o["angle"])
    c, sn = math.cos(a), math.sin(a)
    return ('<hc:rotMatrix e1="%.6f" e2="%.6f" e3="0" e4="%.6f" e5="%.6f" e6="0"/>' % (c, sn, -sn, c))


def shape_xml(o, ids):
    """hp:rect, hp:ellipse, hp:line or textbox (= rect with drawText). Element order as in Hangul's own files."""
    W, H = o["w"], o["h"]
    sid = ids.next()
    z = ids.zorder()
    flip = '<hp:flip horizontal="%d" vertical="%d"/>' % (o["flipH"], o["flipV"])
    rot = ('<hp:rotationInfo angle="%d" centerX="%d" centerY="%d" rotateimage="1"/>' % (o["angle"], W // 2, H // 2))
    if o["kind"] == "line":
        tag = "line"
        geom = '<hc:startPt x="0" y="0"/><hc:endPt x="%d" y="%d"/>' % (W, H)
        attrs = 'isReverseHV="0"'
        body = line_xml(o) + '<hp:shadow type="NONE" color="#B2B2B2" offsetX="0" offsetY="0" alpha="0"/>' + geom
    elif o["kind"] == "ellipse":
        tag = "ellipse"
        attrs = 'intervalDirty="0" hasArcPr="0" arcType="NORMAL"'
        body = (line_xml(o) + fill_xml(o) + '<hp:shadow type="NONE" color="#B2B2B2" offsetX="0" offsetY="0" alpha="0"/>'
                + draw_text_xml(o) +
                '<hc:center x="%d" y="%d"/><hc:ax1 x="%d" y="%d"/><hc:ax2 x="%d" y="0"/>'
                '<hc:start1 x="0" y="0"/><hc:end1 x="%d" y="%d"/><hc:start2 x="%d" y="%d"/><hc:end2 x="%d" y="%d"/>'
                % (W // 2, H // 2, W, H // 2, W // 2, W, H // 2, W // 2, H, W // 2, H))
    else:
        tag = "rect"
        attrs = ""
        body = (line_xml(o) + fill_xml(o) + '<hp:shadow type="NONE" color="#B2B2B2" offsetX="0" offsetY="0" alpha="0"/>'
                + draw_text_xml(o) +
                '<hc:pt0 x="0" y="0"/><hc:pt1 x="%d" y="0"/><hc:pt2 x="%d" y="%d"/><hc:pt3 x="0" y="%d"/>' % (W, W, H, H))
    head = ('<hp:%s id="%d" zOrder="%d" numberingType="PICTURE" textWrap="%s" textFlow="BOTH_SIDES" lock="0" '
            'dropcapstyle="None" href="" groupLevel="0" instid="%d" %s>' % (tag, sid, z, o["wrap"], sid, attrs))
    return (head + '<hp:offset x="0" y="0"/><hp:orgSz width="%d" height="%d"/><hp:curSz width="0" height="0"/>' % (W, H)
            + flip + rot
            + '<hp:renderingInfo>' + ZERO_MATRIX + '<hc:scaMatrix e1="1" e2="0" e3="0" e4="0" e5="1" e6="0"/>'
            + rot_matrix(o) + '</hp:renderingInfo>'
            + body
            + '<hp:sz width="%d" widthRelTo="ABSOLUTE" height="%d" heightRelTo="ABSOLUTE" protect="0"/>' % (W, H)
            + pos_xml(o) + '<hp:outMargin left="0" right="0" top="0" bottom="0"/>' + caption_xml(o)
            + '</hp:%s>' % tag)


def group_xml(o, ids):
    """hp:container with two child rects; child boxes are in the group's own (unscaled) coordinates."""
    W, H = o["w"], o["h"]
    s = o["scale"]
    kids = []
    for k, (x, y, cw, ch) in enumerate(((0, 0, 5000, 3000), (10000, 5000, 5000, 3000))):
        child = S(kind="rect", w=cw, h=ch, fill="#FF0000" if k == 0 else "#0000FF", lw=33, tag="G%d" % k)
        child.update(tac=0)
        x_xml = shape_xml(child, ids)
        x_xml = x_xml.replace('<hp:offset x="0" y="0"/>', '<hp:offset x="%d" y="%d"/>' % (x, y), 1)
        x_xml = x_xml.replace('<hp:pos treatAsChar="0"', '<hp:pos treatAsChar="0"', 1)
        x_xml = x_xml.replace('<hp:renderingInfo>' + ZERO_MATRIX,
                              '<hp:renderingInfo><hc:transMatrix e1="1" e2="0" e3="0" e4="0" e5="1" e6="0"/>', 1)
        x_xml = x_xml.replace('<hc:scaMatrix e1="1" e2="0" e3="0" e4="0" e5="1" e6="0"/>',
                              '<hc:scaMatrix e1="%g" e2="0" e3="0" e4="0" e5="%g" e6="0"/>' % (s, s), 1)
        kids.append(x_xml)
    gid = ids.next()
    head = ('<hp:container id="%d" zOrder="%d" numberingType="PICTURE" textWrap="IN_FRONT_OF_TEXT" textFlow="BOTH_SIDES" '
            'lock="0" dropcapstyle="None" href="" groupLevel="0" instid="%d">' % (gid, ids.zorder(), gid))
    cw, ch = int(W * s), int(H * s)
    return (head + '<hp:offset x="0" y="0"/><hp:orgSz width="%d" height="%d"/><hp:curSz width="%d" height="%d"/>'
            % (W, H, cw, ch)
            + '<hp:flip horizontal="0" vertical="0"/><hp:rotationInfo angle="0" centerX="%d" centerY="%d" rotateimage="1"/>'
            % (W // 2, H // 2)
            + '<hp:renderingInfo>' + ZERO_MATRIX + '<hc:scaMatrix e1="%g" e2="0" e3="0" e4="0" e5="%g" e6="0"/>'
            '<hc:rotMatrix e1="1" e2="0" e3="0" e4="0" e5="1" e6="0"/></hp:renderingInfo>' % (s, s)
            + "".join(kids)
            + '<hp:sz width="%d" widthRelTo="ABSOLUTE" height="%d" heightRelTo="ABSOLUTE" protect="0"/>' % (cw, ch)
            + pos_xml(o) + '<hp:outMargin left="0" right="0" top="0" bottom="0"/></hp:container>')


class Ids(fo.Ids):
    pass


def obj_xml(o, ids):
    if o["kind"] == "group":
        return group_xml(o, ids)
    return shape_xml(o, ids)


def para_xml(items, pid, ids):
    runs = []
    for it in items:
        if isinstance(it, str):
            runs.append('<hp:run charPrIDRef="0"><hp:t>%s</hp:t></hp:run>' % escape(it))
        else:
            runs.append('<hp:run charPrIDRef="0">%s</hp:run>' % obj_xml(it, ids))
    return '<hp:p id="%d" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0">%s</hp:p>' % (
        pid, "".join(runs))


def build_case(c, path):
    with zipfile.ZipFile(BASE) as z:
        header = z.read("Contents/header.xml").decode("utf8")
        section = z.read("Contents/section0.xml").decode("utf8")
        hpf = z.read("Contents/content.hpf").decode("utf8")
        items = [(i, z.read(i.filename)) for i in z.infolist()]
    end_first = section.index("</hp:p>") + len("</hp:p>")
    lead = section[:end_first]
    ids = Ids()
    body = [para_xml(p, 1001 + k, ids) for k, p in enumerate(c["paras"])]
    section = lead + "".join(body) + "</hs:sec>"
    header = re.sub(r'<hh:borderFills itemCnt="2">', '<hh:borderFills itemCnt="2">', header, count=1)
    hpf = hpf.replace("</opf:manifest>", '<opf:item id="image1" href="BinData/image1.png" media-type="image/png" isEmbeded="1"/></opf:manifest>', 1)
    with zipfile.ZipFile(path, "w") as out:
        for info, data in items:
            if info.filename == "Contents/section0.xml":
                data = section.encode("utf8")
            elif info.filename == "Contents/content.hpf":
                data = hpf.encode("utf8")
            out.writestr(info.filename, data, compress_type=info.compress_type)
        out.writestr("BinData/image1.png", fo.png_bytes(), compress_type=zipfile.ZIP_DEFLATED)
    with zipfile.ZipFile(path) as z:
        ET.fromstring(z.read("Contents/section0.xml"))
        ET.fromstring(z.read("Contents/content.hpf"))


# ---------------------------------------------------------------- matrix

def cases():
    cs = [case("D00", "reference: BEFORE, empty paragraph, AFTER", [["BEFORE"], [""], ["AFTER"]])]
    # S01 / S02: stroke width of a box and an ellipse with fill none. Declared width units are checked from the PDF.
    lws = [0, 12, 33, 100, 200, 400]
    cs.append(case("D01", "rect 10000x6000, fill none, six line widths (slot k = width lws[k])",
                   [["BEFORE"]] + [[S(lw=lw, slot=k, tag="W%d" % lw)] for k, lw in enumerate(lws)] + [["AFTER"]]))
    cs.append(case("D02", "ellipse 10000x6000, fill none, six line widths",
                   [["BEFORE"]] + [[S(kind="ellipse", lw=lw, slot=k, tag="E%d" % lw)] for k, lw in enumerate(lws)] + [["AFTER"]]))
    # S03 lines: horizontal length 10000, height 0; styles and arrows
    cs.append(case("D03", "lines 10000x0 with widths 0, 33, 100",
                   [["BEFORE"]] + [[S(kind="line", w=10000, h=3000, lw=lw, slot=k)] for k, lw in enumerate([0, 33, 100])] + [["AFTER"]]))
    styles = ["SOLID", "DASH", "DOT", "DASH_DOT", "LONG_DASH", "DASH_DOT_DOT"]
    cs.append(case("D04", "lines 10000x0 width 33, six styles",
                   [["BEFORE"]] + [[S(kind="line", w=10000, h=3000, lw=33, style=st, slot=k)] for k, st in enumerate(styles)] + [["AFTER"]]))
    heads = [("NORMAL", "NORMAL"), ("ARROW", "NORMAL"), ("NORMAL", "ARROW"), ("EMPTY_BOX", "FILLED_BOX"),
             ("CIRCLE", "DIAMOND"), ("SPEAR", "ARROW")]
    cs.append(case("D05", "lines 10000x0 width 33 with head and tail markers",
                   [["BEFORE"]] + [[S(kind="line", w=10000, h=3000, lw=33, head=h, tail=t, slot=k)] for k, (h, t) in enumerate(heads)] + [["AFTER"]]))
    # S04 fills
    fills = ["#FF0000", "none", ("grad", "LINEAR", "#FF0000", "#0000FF"), ("grad", "RADIAL", "#FF0000", "#0000FF"),
             ("img", "TILE"), ("img", "STRETCH")]
    cs.append(case("D06", "rect 10000x6000 lw 33: solid, none, linear, radial, image TILE, image STRETCH",
                   [["BEFORE"]] + [[S(fill=f, slot=k, tag="F%d" % k)] for k, f in enumerate(fills)] + [["AFTER"]]))
    # S05 rotation and flip
    cs.append(case("D07", "rect 10000x6000 lw 33: angle 0, 30, 90, flipH on a 0 angle rect, flipV",
                   [["BEFORE"]] + [[S(angle=a, slot=k, tag="R%d" % a)] for k, a in enumerate([0, 30, 90])]
                   + [[S(flipH=1, slot=3, tag="FH")], [S(flipV=1, slot=4, tag="FV")]] + [["AFTER"]]))
    cs.append(case("D08", "line 10000x0 head ARROW: flip 0, flipH, flipV, angle 90",
                   [["BEFORE"]] + [[S(kind="line", w=10000, h=3000, head="ARROW", slot=0, tag="L0")],
                                   [S(kind="line", w=10000, h=3000, head="ARROW", flipH=1, slot=1, tag="LFH")],
                                   [S(kind="line", w=10000, h=3000, head="ARROW", flipV=1, slot=2, tag="LFV")],
                                   [S(kind="line", w=10000, h=3000, head="ARROW", angle=90, slot=3, tag="L90")]] + [["AFTER"]]))
    # S06 group with scaled children (renderingInfo scale 1 and 0.5)
    cs.append(case("D09", "group 20000x10000, child scale 1 (curSz = orgSz)", [["BEFORE"], [S(kind="group", w=20000, h=10000, slot=0, scale=1.0)], ["AFTER"]]))
    cs.append(case("D10", "group 20000x10000, child scale 0.5 (curSz = half)", [["BEFORE"], [S(kind="group", w=20000, h=10000, slot=0, scale=0.5)], ["AFTER"]]))
    # S07 text box: margins and vertical alignment, and overflow
    tb = []
    for k, (m, va) in enumerate([(283, "TOP"), (283, "CENTER"), (283, "BOTTOM"), (1000, "TOP"), (1000, "CENTER"), (1000, "BOTTOM")]):
        tb.append([S(kind="rect", w=20000, h=10000, slot=k, fill="none", lw=0, text=TEXT, margin=m, va=va, tag="T%d" % k)])
    cs.append(case("D11", "text box 20000x10000 lw 0: margin 283 / 1000 x TOP / CENTER / BOTTOM", [["BEFORE"]] + tb + [["AFTER"]]))
    cs.append(case("D12", "text box 20000x3000 lw 0, text longer than the box (overflow): TOP and CENTER",
                   [["BEFORE"], [S(kind="rect", w=20000, h=3000, slot=0, fill="none", lw=0, text=TEXT + " " + TEXT, margin=283, va="TOP")],
                    [S(kind="rect", w=20000, h=3000, slot=1, fill="none", lw=0, text=TEXT + " " + TEXT, margin=283, va="CENTER")], ["AFTER"]]))
    # S08 captions: floating side and inline
    for cid, side, cw, gap in [("D13", "BOTTOM", 8504, 850), ("D14", "TOP", 8504, 850), ("D15", "LEFT", 8504, 850),
                               ("D16", "RIGHT", 8504, 850), ("D17", "LEFT", 4000, 850), ("D18", "BOTTOM", 8504, 2000)]:
        cs.append(anchored(cid, "floating rect 20000x10000 lw 0, caption %s width %d gap %d" % (side, cw, gap),
                           S(kind="rect", w=20000, h=10000, slot=0, fill="none", lw=0, cap=side, cap_w=cw, cap_gap=gap,
                             cap_text="가나다라마바사 아자차카타파하 거너더러머버서어저처커터퍼허")))
    cs.append(inline("D19", "inline rect 20000x10000 lw 0, no caption", S(kind="rect", w=20000, h=10000, fill="none", lw=0)))
    cs.append(inline("D20", "inline rect 20000x10000 lw 0, caption BOTTOM width 8504 gap 850",
                     S(kind="rect", w=20000, h=10000, fill="none", lw=0, cap="BOTTOM", cap_w=8504, cap_gap=850, cap_text="CAP")))
    cs.append(inline("D21", "inline rect 20000x10000 lw 0, caption TOP width 8504 gap 850",
                     S(kind="rect", w=20000, h=10000, fill="none", lw=0, cap="TOP", cap_w=8504, cap_gap=850, cap_text="CAP")))
    cs.append(inline("D22", "inline rect 20000x2000 lw 0, no caption", S(kind="rect", w=20000, h=2000, fill="none", lw=0)))
    cs.append(inline("D23", "inline rect 20000x2000 lw 0, caption BOTTOM gap 850",
                     S(kind="rect", w=20000, h=2000, fill="none", lw=0, cap="BOTTOM", cap_w=8504, cap_gap=850, cap_text="CAP")))
    return cs


def build(work):
    os.makedirs(work, exist_ok=True)
    made = []
    for c in cases():
        path = os.path.join(work, "%s.hwpx" % c["id"])
        build_case(c, path)
        made.append((c["id"], path))
    return made


# ---------------------------------------------------------------- PDF

def read_drawings(path):
    import pymupdf
    pages = []
    with pymupdf.open(path) as doc:
        for pno, page in enumerate(doc):
            k = 100.0  # PDF points -> HWPUNIT (1/100 pt); the 0.12 pt grid gives about +-12
            draws = []
            for d in page.get_drawings():
                items = []
                for it in d["items"][:12]:
                    if it[0] == "l":
                        items.append([round(it[1].x * k), round(it[1].y * k), round(it[2].x * k), round(it[2].y * k)])
                    elif it[0] == "re":
                        r = it[1]
                        items.append(["re", round(r.x0 * k), round(r.y0 * k), round(r.x1 * k), round(r.y1 * k)])
                    elif it[0] == "qu":
                        q = it[1]
                        items.append(["qu"] + [[round(p.x * k), round(p.y * k)] for p in (q.ul, q.ur, q.lr, q.ll)])
                    else:
                        items.append([it[0]])
                r = d["rect"]
                draws.append({
                    "box": [round(r.x0 * k), round(r.y0 * k), round(r.x1 * k), round(r.y1 * k)],
                    "fill": ("#%02X%02X%02X" % tuple(round(c * 255) for c in d["fill"][:3])) if d.get("fill") else None,
                    "stroke": ("#%02X%02X%02X" % tuple(round(c * 255) for c in d["color"][:3])) if d.get("color") else None,
                    "width": round(d["width"] * k, 1) if d.get("width") is not None else None,
                    "dashes": d.get("dashes"),
                    "items": items,
                })
            lines = []
            for block in page.get_text("rawdict")["blocks"]:
                for line in block.get("lines", ()):
                    chars = [c for s in line["spans"] for c in s["chars"]]
                    if not chars:
                        continue
                    x0, y0, x1, y1 = line["bbox"]
                    lines.append({"t": "".join(c["c"] for c in chars).strip(), "x0": round(x0 * k), "x1": round(x1 * k),
                                  "top": round(y0 * k), "bottom": round(y1 * k)})
            pages.append({"page": pno + 1, "drawings": draws, "lines": lines,
                          "images": [[round(v * k) for v in im["bbox"]] for im in page.get_image_info()]})
    return pages


def com_probe(h):
    """Reads shape positions through COM for the first gso control. Records which calls work; failures are kept."""
    out = {"calls": {}}
    c = h.hwp.HeadCtrl
    found = None
    n = 0
    while c is not None and n < 200:
        n += 1
        try:
            if c.CtrlID == "gso":
                found = c
                break
        except Exception as e:  # noqa: BLE001
            out["error"] = str(e)[:120]
            break
        c = c.Next
    if found is None:
        out["gso"] = "not found"
        return out
    for name in ("Width", "Height", "HorzOffset", "VertOffset", "TreatAsChar"):
        try:
            p = found.Properties
            out["calls"]["Properties." + name] = repr(p.Item(name))[:60]
        except Exception as e:  # noqa: BLE001
            out["calls"]["Properties." + name] = "ERR " + str(e)[:80]
    for name in ("Width", "Height"):
        try:
            out["calls"]["attr." + name] = repr(getattr(found, name))[:60]
        except Exception as e:  # noqa: BLE001
            out["calls"]["attr." + name] = "ERR " + str(e)[:80]
    try:
        out["calls"]["GetAnchorPos"] = repr(found.GetAnchorPos(0))[:80]
    except Exception as e:  # noqa: BLE001
        out["calls"]["GetAnchorPos"] = "ERR " + str(e)[:80]
    return out


def measure(work, out_path):
    made = build(work)
    results = []
    fo.acquire_lock()
    h = None
    try:
        from hangul_axes import Hangul
        h = Hangul()
        for k, (cid, path) in enumerate(made):
            pdf = os.path.join(work, "%s.pdf" % cid)
            if os.path.exists(pdf):
                os.remove(pdf)
            h.deadline = time.time() + 600
            h.open(path)
            probe = None
            if not h.hwp.SaveAs(os.path.abspath(pdf), "PDF", ""):
                raise RuntimeError("Hangul did not save PDF for %s" % cid)
            if k == 0 or cid in ("D09", "D11"):
                probe = com_probe(h)
            h.deadline = None
            results.append({"case": cid, "pages": read_drawings(pdf), "com": probe})
    finally:
        if h is not None:
            h.deadline = None
            h.close()
        fo.release_lock()
    desc = {c["id"]: c["desc"] for c in cases()}
    with open(out_path, "w", encoding="utf-8") as f:
        for r in results:
            r["desc"] = desc[r["case"]]
            f.write(json.dumps(r, ensure_ascii=False) + "\n")
    return len(results)


def show(path, cid):
    with open(path, encoding="utf-8") as f:
        for line in f:
            r = json.loads(line)
            if r["case"] == cid:
                for pg in r["pages"]:
                    for d in pg["drawings"]:
                        print(d["box"], d["fill"], d["stroke"], d["width"], d["dashes"], d["items"][:4])
                    for ln in pg["lines"]:
                        print("  ", ln)
                print("COM", r.get("com"))


def main(argv):
    if argv[1] == "build":
        for cid, path in build(argv[2]):
            print(cid)
    elif argv[1] == "measure":
        print("measured", measure(argv[2], argv[3]))
    elif argv[1] == "show":
        show(argv[2], argv[3])
    else:
        raise SystemExit(__doc__)


if __name__ == "__main__":
    main(sys.argv)
