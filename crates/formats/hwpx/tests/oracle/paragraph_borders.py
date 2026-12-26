"""Where Hangul draws the lines and the background of a paragraph (hh:paraPr/hh:border), and the room they take.

    python -I paragraph_borders.py WORK OUT.jsonl [CASE...]      (the given cases only; the others in OUT.jsonl are kept)

Builds one HWPX per case from tests/hangul-oracle/shape/base.hwpx, saves each as PDF in a hidden Hangul under the lock in
DLT_HANGUL_LOCK (as tests/hangul-oracle/floating_objects.py does), and reads the PDF with PyMuPDF. Each case has the lines
A, then its framed paragraphs, then Z. Values are HWPUNIT (1/100 pt) from the top left of the sheet: `lines` is
[text, left, baseline], `boxes` is [colour, x0, y0, x1, y1] of each filled or stroked box in drawing order.
"""
import json
import math
import os
import re
import sys
import time
import zipfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "..", "..", "..", "..", "tests", "hangul-oracle"))
import floating_objects as fo  # noqa: E402
from hangul_axes import Hangul  # noqa: E402

LONG = "가나다라마바사아자차카타파하 " * 8
ALL = "LRTB"


def F(sides=ALL, width="0.12", fill=None, kind="SOLID", color="#FF0000", offsets=(0, 0, 0, 0), connect=0, ignore=0,
      margins=(0, 0, 0), space=(0, 0), text="가나다", line=160):
    """A framed paragraph. offsets: left, right, top, bottom; margins: left, right, first line."""
    return dict(sides=sides, width=width, fill=fill, kind=kind, color=color, offsets=offsets, connect=connect, ignore=ignore,
                margins=margins, space=space, text=text, line=line)


N = F(sides="", text="줄")
# The paragraphs of the cases `cell*` stand in a table of one cell.
CASES = {
    "none": [F(sides="")],
    "box": [F()],
    "box_wide": [F(width="1.0")],
    "box_fill": [F(width="1.0", fill="#FFFF00")],
    "fill": [F(sides="", fill="#FFFF00")],
    "fill_offsets": [F(sides="", fill="#FFFF00", offsets=(300, 500, 700, 900))],
    "box_offsets": [F(offsets=(300, 500, 700, 900))],
    "box_wide_offsets": [F(width="1.0", fill="#FFFF00", offsets=(300, 500, 700, 900))],
    "top_only": [F(sides="T", offsets=(0, 0, 700, 900))],
    "bottom_only": [F(sides="B", offsets=(0, 0, 700, 900))],
    "left_only": [F(sides="L", offsets=(300, 0, 0, 0))],
    "long": [F(text=LONG, fill="#FFFF00")],
    "margins": [F(margins=(2000, 3000, 0), fill="#FFFF00")],
    "indent": [F(margins=(2000, 3000, 1500), text=LONG, fill="#FFFF00")],
    "hanging": [F(margins=(2000, 3000, -1500), text=LONG, fill="#FFFF00")],
    "ignore": [F(margins=(2000, 3000, 0), fill="#FFFF00", ignore=1)],
    "ignore_offsets": [F(margins=(2000, 3000, 0), fill="#FFFF00", ignore=1, offsets=(300, 500, 700, 900))],
    "space": [F(space=(1000, 2000), fill="#FFFF00")],
    "space_ignore": [F(space=(1000, 2000), fill="#FFFF00", ignore=1)],
    "two": [F(), F()],
    "two_connect": [F(connect=1), F(connect=1)],
    "two_connect_space": [F(connect=1, space=(500, 1000), fill="#FFFF00"), F(connect=1, space=(500, 1000), fill="#FFFF00")],
    "two_connect_offsets": [F(connect=1, offsets=(300, 500, 700, 900)), F(connect=1, offsets=(300, 500, 700, 900))],
    "two_connect_first": [F(connect=1), F()],
    "two_connect_second": [F(), F(connect=1)],
    "two_connect_fills": [F(connect=1, fill="#FFFF00"), F(connect=1, fill="#00FF00")],
    "two_connect_margins": [F(connect=1), F(connect=1, margins=(2000, 0, 0))],
    "three_connect": [F(connect=1, fill="#FFFF00"), F(connect=1, fill="#FFFF00", text=LONG), F(connect=1, fill="#FFFF00")],
    "two_space": [F(space=(500, 1000), fill="#FFFF00"), F(space=(500, 1000), fill="#FFFF00")],
    "line_100": [F(line=100, fill="#FFFF00")],
    "line_200": [F(line=200, fill="#FFFF00")],
    "empty": [F(text="", fill="#FFFF00")],
    "double": [F(kind="DOUBLE_SLIM", width="1.0")],
    "dash": [F(kind="DASH", width="1.0")],
    "page_split": [N] * 38 + [F(text=LONG, fill="#FFFF00", offsets=(0, 0, 700, 900))],
    "page_split_ignore": [N] * 38 + [F(text=LONG, fill="#FFFF00", ignore=1)],
    "page_end_after": [N] * 39 + [F(fill="#FFFF00", space=(500, 5000))],
    "page_top_before": [N] * 41 + [F(fill="#FFFF00", space=(2000, 500))],
    "page_connect": [N] * 40 + [F(fill="#FFFF00", connect=1), F(fill="#FFFF00", connect=1)],
    "connect_color": [F(connect=1), F(connect=1, color="#0000FF")],
    "connect_width": [F(connect=1), F(connect=1, width="1.0")],
    "connect_sides": [F(connect=1), F(connect=1, sides="LR")],
    "connect_no_lines": [F(connect=1), F(connect=1, sides="")],
    "connect_fill": [F(connect=1), F(connect=1, sides="", fill="#FFFF00")],
    "connect_fill_only": [F(connect=1, sides="", fill="#FFFF00", offsets=(0, 0, 700, 900)), F(connect=1, sides="", fill="#00FF00", offsets=(0, 0, 700, 900))],
    "connect_one_side": [F(connect=1), F(connect=1, sides="T")],
    "connect_offsets": [F(connect=1), F(connect=1, offsets=(300, 500, 700, 900))],
    "connect_offset_top": [F(connect=1), F(connect=1, offsets=(0, 0, 700, 900))],
    "connect_ignore": [F(connect=1, ignore=1, margins=(2000, 0, 0), space=(500, 1000)), F(connect=1, ignore=1, margins=(2000, 0, 0), space=(500, 1000))],
    "connect_ignore_margins": [F(connect=1, ignore=1, margins=(2000, 0, 0)), F(connect=1, ignore=1, margins=(4000, 0, 0))],
    "connect_ignore_one": [F(connect=1, ignore=1), F(connect=1)],
    "ignore_indent": [F(ignore=1, margins=(2000, 3000, 1500), text=LONG, fill="#FFFF00")],
    "ignore_hanging": [F(ignore=1, margins=(2000, 3000, -1500), text=LONG, fill="#FFFF00")],
    "cell": [F(fill="#FFFF00", margins=(1000, 500, 0)), F(sides="", text="칸")],
    "cell_last": [F(sides="", text="칸"), F(fill="#FFFF00", offsets=(300, 500, 700, 900), space=(500, 1000))],
    "cell_ignore": [F(fill="#FFFF00", margins=(1000, 500, 0), ignore=1), F(fill="#FFFF00", ignore=1)],
    "cover": [F(sides="", text="위"), F(fill="#FFFF00", offsets=(0, 0, 1600, 1600)), F(sides="", text="밑")],
}


def build(paras, path, in_cell=False):
    with zipfile.ZipFile(fo.BASE) as z:
        items = [(i, z.read(i.filename)) for i in z.infolist()]
        header = z.read("Contents/header.xml").decode("utf8")
        section = z.read("Contents/section0.xml").decode("utf8")
    shape = re.search(r'<hh:paraPr id="0".*?</hh:paraPr>', header, re.S).group(0)
    shapes = int(re.search(r'<hh:paraProperties itemCnt="(\d+)"', header).group(1))
    fills, new, body, known = [], [], [], {}
    for p in [None] + paras + [None]:
        if p is None:
            ref, text = 0, "A" if not body else "Z"
        else:
            key = json.dumps({k: v for k, v in p.items() if k != "text"})
            if key not in known:
                known[key] = shapes + len(new)
                fill = 3 + len(fills)
                side = lambda name, letter: '<hh:%s type="%s" width="%s mm" color="%s"/>' % (
                    name, p["kind"] if letter in p["sides"] else "NONE", p["width"], p["color"])
                brush = '<hc:fillBrush><hc:winBrush faceColor="%s" hatchColor="#999999" alpha="0"/></hc:fillBrush>' % p["fill"] if p["fill"] else ""
                fills.append('<hh:borderFill id="%d" threeD="0" shadow="0" centerLine="NONE" breakCellSeparateLine="0">'
                             '<hh:slash type="NONE" Crooked="0" isCounter="0"/><hh:backSlash type="NONE" Crooked="0" isCounter="0"/>%s%s%s%s'
                             '<hh:diagonal type="SOLID" width="0.1 mm" color="#000000"/>%s</hh:borderFill>'
                             % (fill, side("leftBorder", "L"), side("rightBorder", "R"), side("topBorder", "T"), side("bottomBorder", "B"), brush))
                x = shape.replace('<hh:paraPr id="0"', '<hh:paraPr id="%d"' % known[key], 1)
                x = re.sub(r"<hh:border [^>]*/>", '<hh:border borderFillIDRef="%d" offsetLeft="%d" offsetRight="%d" offsetTop="%d" offsetBottom="%d" connect="%d" ignoreMargin="%d"/>'
                           % ((fill,) + tuple(p["offsets"]) + (p["connect"], p["ignore"])), x)
                # hp:case holds the values in HWPUNIT, hp:default twice as much.
                case, default = x.split("<hp:default>")
                for part, k in ((case, 1), (default, 2)):
                    out = part
                    for name, v in zip(("left", "right", "intent"), p["margins"]):
                        out = re.sub(r'<hc:%s value="[^"]*"' % name, '<hc:%s value="%d"' % (name, v * k), out)
                    for name, v in zip(("prev", "next"), p["space"]):
                        out = re.sub(r'<hc:%s value="[^"]*"' % name, '<hc:%s value="%d"' % (name, v * k), out)
                    out = re.sub(r'<hh:lineSpacing type="PERCENT" value="\d+"', '<hh:lineSpacing type="PERCENT" value="%d"' % p["line"], out)
                    if k == 1:
                        case = out
                    else:
                        default = out
                new.append(case + "<hp:default>" + default)
            ref, text = known[key], p["text"]
        body.append('<hp:p id="%d" paraPrIDRef="%d" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0"><hp:run charPrIDRef="0"><hp:t>%s</hp:t></hp:run></hp:p>'
                    % (1000 + len(body), ref, text))
    header = header.replace('<hh:borderFills itemCnt="2">', '<hh:borderFills itemCnt="%d">' % (2 + len(fills)), 1)
    header = header.replace("</hh:borderFills>", "".join(fills) + "</hh:borderFills>", 1)
    header = re.sub(r'<hh:paraProperties itemCnt="\d+"', '<hh:paraProperties itemCnt="%d"' % (shapes + len(new)), header)
    header = header.replace("</hh:paraProperties>", "".join(new) + "</hh:paraProperties>", 1)
    if in_cell:
        table = fo.table_xml(fo.T(rows=1, cols=1, treat=1, rh=1000, w=30000), 1, fo.Ids())
        table = re.sub(r"<hp:p .*?</hp:p>", lambda _: "".join(body[1:-1]), table, count=1, flags=re.S)
        body[1:-1] = ['<hp:p id="0" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0"><hp:run charPrIDRef="0">%s</hp:run></hp:p>' % table]
    end = section.index("</hp:p>") + len("</hp:p>")
    section = section[:end] + "".join(body) + "</hs:sec>"
    with zipfile.ZipFile(path, "w") as out:
        for info, data in items:
            data = {"Contents/header.xml": header.encode("utf8"), "Contents/section0.xml": section.encode("utf8")}.get(info.filename, data)
            out.writestr(info.filename, data, compress_type=info.compress_type)


def read(path):
    import pymupdf
    pages = []
    with pymupdf.open(path) as doc:
        for page in doc:
            kx = math.ceil(fo.SHEET_W / 12) * 0.12 / page.rect.width * 100
            ky = math.ceil(fo.SHEET_H / 12) * 0.12 / page.rect.height * 100
            lines = []
            for block in page.get_text("rawdict")["blocks"]:
                for line in block.get("lines", ()):
                    chars = [c for s in line["spans"] for c in s["chars"]]
                    text = "".join(c["c"] for c in chars).strip()
                    if text:
                        lines.append([text[:12], round(line["bbox"][0] * kx), round(line["spans"][0]["origin"][1] * ky)])
            boxes = []
            for d in page.get_drawings():
                color = d.get("fill") or d.get("color")
                r, w = d["rect"], (d.get("width") or 0) if d["type"] == "s" else 0
                name = "#%02X%02X%02X" % tuple(round(c * 255) for c in color[:3])
                boxes.append([name + ("" if d["type"] != "s" else "/%d" % round(w * ky)), round(r.x0 * kx), round(r.y0 * ky), round(r.x1 * kx), round(r.y1 * ky)])
            pages.append({"lines": lines, "boxes": boxes})
    return pages


def main(work, out, *names):
    os.makedirs(work, exist_ok=True)
    names = names or tuple(CASES)
    for name, paras in ((name, CASES[name]) for name in names):
        build(paras, os.path.join(work, name + ".hwpx"), name.startswith("cell"))
    fo.acquire_lock()
    h, rows = None, []
    try:
        h = Hangul()
        for name in names:
            pdf = os.path.join(work, name + ".pdf")
            if os.path.exists(pdf):
                os.remove(pdf)
            h.deadline = time.time() + 60
            h.open(os.path.join(work, name + ".hwpx"))
            if not h.hwp.SaveAs(os.path.abspath(pdf), "PDF", ""):
                raise RuntimeError("no PDF for " + name)
            rows.append({"case": name, "paras": CASES[name], "pages": read(pdf)})
    finally:
        if h is not None:
            h.deadline = None
            h.close()
        fo.release_lock()
    old = {}
    if os.path.exists(out):
        with open(out, encoding="utf-8") as f:
            old = {row["case"]: row for row in map(json.loads, f)}
    old.update({row["case"]: row for row in rows})
    rows = [old[name] for name in CASES if name in old]
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.writelines(json.dumps(row, ensure_ascii=False) + "\n" for row in rows)
    print(len(rows), "cases")


if __name__ == "__main__":
    main(*sys.argv[1:])
