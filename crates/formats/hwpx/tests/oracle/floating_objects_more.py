"""More placement cases for Hangul's floating tables and pictures: parts F (text lines around an object, by font size), G (objects
in table cells) H and I (objects at the foot of a page) , J (the other combinations) and K (narrow sides), which tests/hangul-oracle/floating_objects.py does not measure. The same input file, the same reading.

    python -I crates/formats/hwpx/tests/oracle/floating_objects_more.py measure F WORK OUT.jsonl
    python -I crates/formats/hwpx/tests/oracle/floating_objects_more.py specs crates/formats/hwpx/tests/oracle/floating-cases.jsonl

`specs` writes the paragraphs of every case of both scripts (parts A to K), from which the Rust tests build the same files.
Beside the fields of floating_objects.py a case has `size` (the font size of every text, 1000 unless given), and a table has
`cells` (the paragraphs of a cell by "row,column", in place of its label), `valign` (of every cell) and `pad` (cell margin).
"""
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "..", "..", "..", "..", "tests", "hangul-oracle"))
import floating_objects as fo  # noqa: E402
from floating_objects import P, T, para  # noqa: E402

LINES = [para("LINE %02d" % i) for i in range(1, 16)]


def case(cid, desc, paras, **kw):
    return dict(fo.case(cid, desc, paras), **kw)


def part_f():
    flow = fo.FLOW.strip()
    cs = [case("F00", "reference lines", [para("")] + LINES)]
    cs.append(case("F01", "picture vo 3000, many lines after", [para(P(vo=3000))] + LINES))
    cs.append(case("F02", "table vo 6000, many lines after", [para(T(vo=6000))] + LINES))
    for cid, vo in (("F03", 3000), ("F04", 5100), ("F05", 5300)):
        cs.append(case(cid, "font 2000, picture vo %d" % vo, [para(P(vo=vo))] + LINES[:8], size=2000))
    for cid, vo in (("F06", 0), ("F07", 500), ("F08", 990), ("F09", 1010), ("F10", 1500), ("F11", 2700)):
        cs.append(case(cid, "text in the paragraph, picture vo %d" % vo, [para("IN-A ", P(vo=vo))] + LINES[:8]))
    cs.append(case("F12", "text in the paragraph, picture 400 high", [para("IN-A ", P(h=400))] + LINES[:4]))
    cs.append(case("F13", "three lines of text, picture at the start", [para(P(), flow)] + LINES[:4]))
    cs.append(case("F14", "three lines of text, picture at the end", [para(flow, P())] + LINES[:4]))
    cs.append(case("F15", "three lines of text, picture at the end, vo 2700", [para(flow, P(vo=2700))] + LINES[:8]))
    cs.append(case("F16", "font 2000, empty paragraph", [para(P())] + LINES[:4], size=2000))
    cs.append(case("F17", "two pictures in one paragraph, second vo 1000", [para(P(), P(vo=1000))] + LINES[:4]))
    cs.append(case("F18", "two pictures in one paragraph, second vo 12000", [para(P(), P(vo=12000))] + LINES))
    cs.append(case("F19", "a picture and one in front in one paragraph", [para(P(), P(wrap="IN_FRONT_OF_TEXT", ho=20000))] + LINES[:4]))
    cs.append(case("F20", "a picture over the picture of the next paragraph", [para(P(vo=3000)), para(P())] + LINES))
    cs.append(case("F21", "outMargin 1000 all round, vo 3000", [para(P(vo=3000, om=(1000, 1000, 1000, 1000)))] + LINES))
    cs.append(case("F22", "vo -150", [para("BEFORE"), para(P(vo=-150))] + LINES[:4]))
    cs.append(case("F23", "vo -1700", [para("BEFORE"), para(P(vo=-1700))] + LINES[:4]))
    cs.append(case("F24", "text in the paragraph, vo -1700", [para("BEFORE"), para("IN-A ", P(vo=-1700))] + LINES[:4]))
    cs.append(case("F25", "square, outMargin top and bottom 1000", [para(P(wrap="SQUARE", vo=3000, om=(0, 0, 1000, 1000)))] + LINES))
    cs.append(case("F26", "square at vo 0, empty paragraph", [para(P(wrap="SQUARE"))] + LINES[:8]))
    cs.append(case("F27", "square at vo 0, text in the paragraph", [para(P(wrap="SQUARE"), flow, flow)] + LINES[:4]))
    cs.append(case("F28", "square, font 2000", [para(P(wrap="SQUARE", vo=3000))] + LINES[:8], size=2000))
    fill = [para("FILL %02d" % i) for i in range(1, 39)]
    cs.append(case("F29", "picture to the next page, lines after go on under it", fill + [para(P(h=10000))] + LINES))
    cs.append(case("F30", "TABLE table to the next page, lines after", fill + [para(T(pb="TABLE"))] + LINES))
    cs.append(case("F31", "CELL table cut by the page, lines after", fill + [para(T(pb="CELL", heights=[5000] * 3, rows=3))] + LINES))
    cs.append(case("F32", "text in the paragraph, picture to the next page", fill + [para("IN-A ", P(h=10000))] + LINES))
    cs.append(case("F33", "TABLE table to the next page, text in the paragraph", fill + [para("IN-A ", T(pb="TABLE"))] + LINES))
    return cs


def host(*paras, **kw):
    """BEFORE, a table treated as a character whose first cell holds `paras`, AFTER."""
    return [para("BEFORE"), para(T(treat=1, w=30000, tag="H", cells={"0,0": list(paras)}, **kw)), para("AFTER")]


def part_g():
    aft = para("AFT")
    cs = [case("G00", "reference", host(para(""), aft))]
    cs.append(case("G01", "picture 8000 high and a line", host(para(P(w=6000)), aft)))
    cs.append(case("G02", "picture 8000 high alone", host(para(P(w=6000)))))
    cs.append(case("G03", "picture 2000 high alone", host(para(P(w=6000, h=2000)))))
    cs.append(case("G04", "text and the picture in one paragraph", host(para("IN ", P(w=6000)), aft)))
    cs.append(case("G05", "vo 1000", host(para(P(w=6000, vo=1000)), aft)))
    cs.append(case("G06", "vo 3000", host(para(P(w=6000, vo=3000)), aft)))
    cs.append(case("G07", "CENTER across", host(para(P(w=6000, hrel="COLUMN", ha="CENTER")), aft)))
    cs.append(case("G08", "RIGHT across", host(para(P(w=6000, hrel="COLUMN", ha="RIGHT")), aft)))
    cs.append(case("G09", "ho 1000", host(para(P(w=6000, hrel="COLUMN", ho=1000)), aft)))
    cs.append(case("G10", "outMargin 500 all round", host(para(P(w=6000, om=(500, 500, 500, 500))), aft)))
    cs.append(case("G11", "in front", host(para(P(w=6000, wrap="IN_FRONT_OF_TEXT")), aft)))
    cs.append(case("G12", "square", host(para(P(w=6000, wrap="SQUARE")), para("AFT ONE"), para("AFT TWO"))))
    cs.append(case("G13", "a table in the cell", host(para(T(w=8000, heights=[2000, 2000], tag="N")), aft)))
    cs.append(case("G14", "a table in the cell alone", host(para(T(w=8000, heights=[4000, 4000], tag="N")))))
    cs.append(case("G15", "two pictures", host(para(P(w=6000, h=3000), P(w=6000, h=3000)), aft)))
    cs.append(case("G16", "cell centred, picture 4000 and a line", host(para(P(w=6000, h=4000)), aft, rh=12000, valign="CENTER")))
    cs.append(case("G17", "cell centred, picture 4000 alone", host(para(P(w=6000, h=4000)), rh=12000, valign="CENTER")))
    cs.append(case("G18", "cell at the bottom, picture 4000 and a line", host(para(P(w=6000, h=4000)), aft, rh=12000, valign="BOTTOM")))
    cs.append(case("G19", "cell centred, picture vo 1000 and a line", host(para(P(w=6000, h=4000, vo=1000)), aft, rh=12000, valign="CENTER")))
    cs.append(case("G20", "cell centred, picture vo 1000 alone", host(para(P(w=6000, h=4000, vo=1000)), rh=12000, valign="CENTER")))
    cs.append(case("G21", "cell centred, picture in front and a line", host(para(P(w=6000, h=4000, wrap="IN_FRONT_OF_TEXT")), aft, rh=12000, valign="CENTER")))
    cs.append(case("G22", "cell centred, text in the paragraph", host(para("IN ", P(w=6000, h=4000)), rh=12000, valign="CENTER")))
    cs.append(case("G23", "picture wider than the cell", host(para(P(w=18000, h=3000)), aft)))
    cs.append(case("G24", "a line before the picture", host(para("BEF"), para(P(w=6000)), aft)))
    cs.append(case("G25", "vo 6000 alone", host(para(P(w=6000, vo=6000)))))
    return cs


def part_h():
    """Tables and pictures at the foot of a page: where a cell's lines are cut, and where a moved object stands."""
    def fill(n):
        return [para("FILL %02d" % i) for i in range(1, n + 1)]

    def lines(n, tag="C"):
        return [para("%s%02d" % (tag, i)) for i in range(1, n + 1)]
    aft = [para("AFT %d" % i) for i in range(1, 4)]
    cs = []
    for cid, n in (("H01", 30), ("H02", 31), ("H03", 38)):
        cs.append(case(cid, "CELL, 12 lines in a cell of row 1, %d lines before" % n,
                       fill(n) + [para(T(rows=3, heights=[2000] * 3, cells={"1,0": lines(12)}))] + aft))
    cs.append(case("H04", "CELL, one paragraph of many lines in row 1", fill(31) + [para(T(rows=3, heights=[2000] * 3, cells={"1,0": [para(fo.FLOW.strip() * 3)]}))] + aft))
    cs.append(case("H05", "CELL, both cells with lines", fill(31) + [para(T(rows=3, heights=[2000] * 3, cells={"1,0": lines(12), "1,1": lines(9, "D")}))] + aft))
    cs.append(case("H06", "CELL, row 20000 with one centred line", fill(31) + [para(T(rows=3, heights=[2000, 20000, 2000], valign="CENTER"))] + aft))
    cs.append(case("H07", "CELL, row 20000 with four lines at the top", fill(31) + [para(T(rows=3, heights=[2000, 20000, 2000], cells={"1,0": lines(4)}))] + aft))
    cs.append(case("H08", "CELL, header row repeated, 12 lines", fill(31) + [para(T(rows=3, heights=[2000] * 3, rep=1, hdr=1, cells={"1,0": lines(12)}))] + aft))
    cs.append(case("H09", "TABLE, 40 rows of 2000 with lines", fill(31) + [para(T(rows=40, heights=[2000] * 40, pb="TABLE", cells={"30,0": lines(4)}))] + aft))
    cs.append(case("H10", "CELL, a floating picture in the cut row", fill(31) + [para(T(rows=3, heights=[2000] * 3, cells={"1,0": lines(2) + [para(P(w=6000, h=8000))] + lines(3, "D")}))] + aft))
    cs.append(case("H11", "CELL, an inline picture in the cut row", fill(31) + [para(T(rows=3, heights=[2000] * 3, cells={"1,0": lines(2) + [para(P(w=6000, h=8000, treat=1))] + lines(3, "D")}))] + aft))
    cs.append(case("H12", "CELL, a row of one line starts 1500 above the page end", fill(38) + [para(T(rows=3, heights=[1862, 2000, 2000]))] + aft))
    cs.append(case("H13", "CELL, a row of one line starts 1200 above the page end", fill(38) + [para(T(rows=3, heights=[2162, 2000, 2000]))] + aft))
    cs.append(case("H14", "CELL, a row of 282 + 1000 high just fits", fill(38) + [para(T(rows=3, heights=[2062, 1282, 2000]))] + aft))
    cs.append(case("H15", "CELL, cells centred, 12 lines beside one", fill(31) + [para(T(rows=3, heights=[2000] * 3, valign="CENTER", cells={"1,0": lines(12)}))] + aft))
    cs.append(case("H16", "CELL, outMargin 1000 all round, 12 lines", fill(31) + [para(T(rows=3, heights=[2000] * 3, om=(1000,) * 4, cells={"1,0": lines(12)}))] + aft))
    cs.append(case("H17", "CELL, 60 lines over three pages", fill(31) + [para(T(rows=3, heights=[2000] * 3, cells={"1,0": lines(60)}))] + aft))
    more = fill(37)
    cs.append(case("H20", "picture moved, outMargin top 1000", more + [para(P(om=(0, 0, 1000, 0)))] + LINES))
    cs.append(case("H21", "picture moved, vo 1000", more + [para(P(vo=1000))] + LINES))
    cs.append(case("H22", "picture moved, vo 3000", more + [para(P(vo=3000))] + LINES))
    cs.append(case("H23", "two pictures moved, two paragraphs", more + [para(P()), para(P())] + LINES))
    cs.append(case("H24", "two pictures moved, one paragraph", more + [para(P(), P())] + LINES))
    cs.append(case("H25", "TABLE table moved, vo 1000", more + [para(T(pb="TABLE", vo=1000))] + LINES))
    cs.append(case("H26", "square picture moved", more + [para(P(wrap="SQUARE"))] + LINES))
    cs.append(case("H27", "picture in front moved", more + [para(P(wrap="IN_FRONT_OF_TEXT"))] + LINES))
    cs.append(case("H28", "picture at the end of a line, moved", more + [para("IN-A ", P(om=(0, 0, 0, 1000)))] + LINES))
    cs.append(case("H29", "CELL table, vo 1000, cut", more + [para(T(rows=3, vo=1000))] + LINES))
    cs.append(case("H30", "NONE table moved, then a CELL table", more + [para(T(pb="NONE")), para(T(tag="U"))] + LINES))
    for n, rest in enumerate((1200, 1300, 1400, 1500, 1600, 1700, 2000, 3000)):
        cs.append(case("H%d" % (40 + n), "CELL, row 1 is cut with %d left, 1900 on the page" % rest,
                       fill(38) + [para(T(rows=3, heights=[1364, 1900 + rest, 2000]))] + aft))
    for n, rest in enumerate((1132, 1500, 1700, 3000)):
        cs.append(case("H%d" % (50 + n), "CELL, row 1 is cut with %d left, 12464 on the page" % rest,
                       fill(31) + [para(T(rows=3, heights=[2000, 12464 + rest, 2000]))] + aft))
    for n, rest in enumerate((1132, 1736, 2600, 3300)):
        cs.append(case("H%d" % (54 + n), "font 2000, CELL, row 1 is cut with %d left" % rest,
                       fill(15) + [para(T(rows=3, heights=[2000, 9664 + rest, 2000]))] + aft, size=2000))
    for n, (start, high) in enumerate(((2464, 2000), (2464, 5000), (2214, 5000), (2264, 5000))):
        cs.append(case("H%d" % (60 + n), "CELL, row 1 of %d starts %d above the end" % (high, 3264 - start),
                       fill(38) + [para(T(rows=3, heights=[start, high, 2000]))] + aft))
    cs.append(case("H64", "CELL, row 20000 with 12 lines", fill(31) + [para(T(rows=3, heights=[2000, 20000, 2000], cells={"1,0": lines(12)}))] + aft))
    cs.append(case("H65", "CELL, row 20000 centred with 12 lines", fill(31) + [para(T(rows=3, heights=[2000, 20000, 2000], valign="CENTER", cells={"1,0": lines(12)}))] + aft))
    cs.append(case("H66", "CELL, the table starts 600 above the end, outMargin", fill(38) + [para(T(rows=3, om=(0, 0, 2664, 0)))] + aft))
    cs.append(case("H67", "CELL, the table starts 600 above the end, vo", fill(38) + [para(T(rows=3, vo=2664))] + aft))
    cs.append(case("H68", "CELL, row 5000 of empty cells is cut with 1736 left", fill(38) + [para(T(rows=3, cells={"0,0": [para("")], "0,1": [para("")]}))] + aft))
    cs.append(case("H69", "CELL, row 4300 of empty cells is cut with 1036 left", fill(38) + [para(T(rows=3, heights=[4300, 5000, 5000], cells={"0,0": [para("")], "0,1": [para("")]}))] + aft))
    return cs


def part_i():
    """Rows cut at the foot of a page, by cell margin and font size. The last cut is at 75580 (docs section 3)."""
    fill = [para("FILL %02d" % i) for i in range(1, 32)]
    aft = [para("AFT %d" % i) for i in range(1, 4)]
    c12 = {"1,0": [para("C%02d" % i) for i in range(1, 13)]}

    def tbl(cid, desc, heights, n=31, **kw):
        size = {"size": kw.pop("size")} if "size" in kw else {}
        return case(cid, desc, fill[:n] + [para(T(rows=3, heights=heights, **kw))] + aft, **size)
    cs = [tbl("I01", "cell margin 500, 12 lines", [2000] * 3, pad=500, cells=c12),
          tbl("I02", "cell margin 500, a row of 20000 and one line", [2000, 20000, 2000], pad=500),
          tbl("I03", "cell margin 141, 12 lines", [2000] * 3, pad=141, cells=c12)]
    for n, rest in enumerate((1200, 1500, 1900, 2050)):
        cs.append(tbl("I%02d" % (4 + n), "cell margin 500, cut with %d left" % rest, [2000, 12460 + rest, 2000], pad=500))
    for n, rest in enumerate((1200, 1400, 2200, 2400)):
        cs.append(tbl("I%02d" % (8 + n), "font 2000, cut with %d left" % rest, [2000, 14060 + rest, 2000], n=15, size=2000))
    for n, rest in enumerate((1260, 1270, 1290)):
        cs.append(tbl("I%02d" % (12 + n), "cut with %d left" % rest, [2000, 12460 + rest, 2000]))
    for n, room in enumerate((1450, 1550, 1950, 2050)):
        cs.append(tbl("I%02d" % (15 + n), "cell margin 500, row 1 of 5000 starts %d above the end" % room, [14460 - room, 5000, 2000], pad=500))
    cs.append(tbl("I19", "cell margin 500, centred, row of 20000 with 12 lines", [2000, 20000, 2000], pad=500, valign="CENTER", cells=c12))
    return cs


def part_j():
    """Objects beside each other, the other references with margins, narrow sides, and what just fits."""
    def fill(n):
        return [para("FILL %02d" % i) for i in range(1, n + 1)]
    flow = fo.FLOW.strip()
    m = (1000, 1000, 1000, 1000)
    first = [para("BEFORE")]
    cs = [case("J01", "two pictures side by side in one paragraph", first + [para(P(), P(ho=20000))] + LINES),
          case("J02", "two pictures side by side, two paragraphs", first + [para(P()), para(P(ho=20000))] + LINES),
          case("J03", "a table, then a picture at its right", first + [para(T()), para(P(ho=22000))] + LINES),
          case("J04", "a space in the paragraph", first + [para(" ", P())] + LINES[:4]),
          case("J05", "PAGE vo 10000, outMargin 1000", first + [para(P(vrel="PAGE", vo=10000, om=m))] + LINES),
          case("J06", "PAPER vo 20000, outMargin 1000", first + [para(P(vrel="PAPER", vo=20000, om=m))] + LINES)]
    for n, (rel, va) in enumerate((("PAGE", "CENTER"), ("PAGE", "BOTTOM"), ("PAPER", "CENTER"), ("PAPER", "BOTTOM"))):
        cs.append(case("J%02d" % (7 + n), "%s %s, outMargin 1000" % (rel, va), first + [para(P(vrel=rel, va=va, om=m))] + LINES[:3]))
    cs += [case("J11", "in the left margin of the paper", first + [para(P(w=6000, hrel="PAPER"))] + LINES),
           case("J12", "CELL, a floating picture that does not fit the cut row",
                fill(31) + [para(T(rows=3, heights=[2000] * 3, cells={"1,0": [para("C1"), para("C2"), para("C3"), para("C4"), para(P(w=6000)), para("D1"), para("D2")]}))] + LINES[:2]),
           case("J13", "CELL, a picture that does not fit beside a line that does",
                fill(38) + [para(T(rows=3, heights=[1264, 2000, 2000], cells={"1,0": [para(P(w=6000, h=3000))]}))] + LINES[:2]),
           case("J14", "square at both sides", first + [para(P(wrap="SQUARE", w=10000), P(wrap="SQUARE", w=10000, ha="RIGHT"))] + [para(flow)] * 2 + LINES[:2])]
    for n, ho in enumerate((500, 900, 1100, 2100, 28500, 29500)):
        cs.append(case("J%02d" % (15 + n), "square, ho %d" % ho, first + [para(P(wrap="SQUARE", ho=ho))] + [para(flow)] * 2 + LINES[:2]))
    cs += [case("J21", "square and top and bottom", first + [para(P(wrap="SQUARE")), para(P(ho=20000, vo=2000, h=3000))] + LINES),
           case("J22", "ho -2000", first + [para(P(ho=-2000))] + LINES[:2]),
           case("J23", "square CELL table cut", fill(37) + [para(T(rows=3, wrap="SQUARE"))] + LINES),
           case("J24", "CELL table in front cut", fill(37) + [para(T(rows=3, wrap="IN_FRONT_OF_TEXT"))] + LINES),
           case("J25", "allowOverlap 1 both, two paragraphs", first + [para(P(vo=3000, ao=1)), para(P(ao=1))] + LINES)]
    for n, h in enumerate((3240, 3300, 3340, 3400)):
        cs.append(case("J%02d" % (26 + n), "picture %d high, 3362 above the end" % h, fill(38) + [para(P(h=h))] + LINES[:2]))
    for n, h in enumerate((3240, 3300, 3340, 3400)):
        cs.append(case("J%02d" % (30 + n), "NONE table %d high, 3362 above the end" % h, fill(38) + [para(T(rows=1, heights=[h], pb="NONE"))] + LINES[:2]))
    for n, h in enumerate((3240, 3300, 3340, 3400)):
        cs.append(case("J%02d" % (34 + n), "CELL table %d high, 3362 above the end" % h, fill(38) + [para(T(rows=1, heights=[h]))] + LINES[:2]))
    cs.append(case("J38", "PAGE vo 60000, 8000 past the end", first + [para(P(vrel="PAGE", vo=62000))] + LINES[:2]))
    cs.append(case("J39", "PAGE vo 62000, CELL table past the end", first + [para(T(vrel="PAGE", vo=62000))] + LINES[:2]))
    return cs


def part_k():
    """The narrowest side of a square object that takes text, by font size."""
    flow = fo.FLOW.strip()
    cs = []
    for n, (size, ho) in enumerate(((1000, 1300), (1000, 1500), (1000, 1700), (1000, 1900), (1000, 1980), (1000, 2020), (2000, 1900), (2000, 2100),
                                    (2000, 3100), (2000, 3900), (2000, 4100), (500, 900), (500, 1100), (500, 1900), (500, 2100))):
        cs.append(case("K%02d" % (n + 1), "font %d, square, ho %d" % (size, ho), [para(P(wrap="SQUARE", ho=ho))] + [para(flow)] * 2, size=size))
    return cs


fo.PARTS.update(F=part_f(), G=part_g(), H=part_h(), I=part_i(), J=part_j(), K=part_k())


def obj_xml(o, ids, tables):
    if o["kind"] != "table":
        return fo.pic_xml(o, ids)
    k = len(tables)
    tables.append(k)
    xml = fo.table_xml(o, fo.FILL_BF0 + k, ids)
    for at, paras in o.get("cells", {}).items():
        r, c = at.split(",")
        label = "%s R%sC%s" % (o["tag"], r, c)
        start = xml.rindex("<hp:p ", 0, xml.index("<hp:t>%s</hp:t>" % label))
        end = xml.index("</hp:p>", start) + len("</hp:p>")
        xml = xml[:start] + "".join(fo.para_xml(p, 0, ids, tables) for p in paras) + xml[end:]
    if "pad" in o:
        xml = xml.replace('<hp:inMargin left="0" right="0" top="0" bottom="0"/>', '<hp:inMargin left="%d" right="%d" top="%d" bottom="%d"/>' % ((o["pad"],) * 4))
    if "valign" in o:
        xml = xml.replace('vertAlign="TOP" linkListIDRef', 'vertAlign="%s" linkListIDRef' % o["valign"])
    return xml


PLAIN_BUILD = fo.build_case
PLAIN_POS = fo.pos_xml


def pos_xml(o):
    return PLAIN_POS(o).replace('vertAlign="TOP"', 'vertAlign="%s"' % o.get("va", "TOP"))


fo.pos_xml = pos_xml


def build_case(c, path):
    info = PLAIN_BUILD(c, path)
    if "size" in c:
        import shutil
        import zipfile
        tmp = path + ".tmp"
        with zipfile.ZipFile(path) as z, zipfile.ZipFile(tmp, "w") as out:
            for i in z.infolist():
                data = z.read(i.filename)
                if i.filename == "Contents/header.xml":
                    old = b'<hh:charPr id="0" height="1000"'
                    assert data.count(old) == 1
                    data = data.replace(old, b'<hh:charPr id="0" height="%d"' % c["size"])
                out.writestr(i.filename, data, compress_type=i.compress_type)
        shutil.move(tmp, path)
    return info


fo.obj_xml = obj_xml
fo.build_case = build_case


def spec(value):
    """A case without its description and without the fields of its objects that T and P give anyway."""
    if isinstance(value, list):
        return [spec(v) for v in value]
    if not isinstance(value, dict):
        return value
    if "kind" in value:
        plain = json.loads(json.dumps(dict(T(), rows=None, heights=[value["rh"]] * value["rows"]) if value["kind"] == "table" else P()))
        return {k: spec(v) for k, v in value.items() if k == "kind" or json.loads(json.dumps(v)) != plain.get(k)}
    return {k: spec(v) for k, v in value.items() if k != "desc"}


def main(argv):
    if argv[1] == "measure":
        print("measured", fo.measure(argv[2], argv[3], argv[4]))
    elif argv[1] == "specs":
        with open(argv[2], "w", encoding="utf-8", newline="\n") as f:
            for part in "ABCDEFGHIJK":
                for c in fo.PARTS[part]:
                    f.write(json.dumps(spec(c), ensure_ascii=False, separators=(",", ":")) + "\n")
    else:
        raise SystemExit(__doc__)


if __name__ == "__main__":
    main(sys.argv)
