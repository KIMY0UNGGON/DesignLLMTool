# -*- coding: utf-8 -*-
"""Measure PowerPoint's answers for crossed test conditions (docs/office/ppt-axes.md, method: docs/office/excel-test-method.md).

    python -I tests/ppt-oracle/ppt_axes.py measure docs/office/ppt-axes.jsonl [id-filter]
    python -I tests/ppt-oracle/ppt_axes.py reopen <dump-dir> docs/office/ppt-axes-reopen.jsonl

`measure` generates the cases here from condition axes. PowerPoint builds every input deck from a blank base deck it saved
itself, saves it, performs the case's edit, and saves again. The truth file stores the two base decks once, and per case
only the parts that differ from the base (a small ZIP, base64), so the Rust replay rebuilds exactly the bytes PowerPoint
opened and saved. Every expected value comes from this PowerPoint: COM readings (lines, bounds, shapes) and the saved XML.

`reopen` opens the product's saved files (written by the Rust replay with DLT_PPT_DUMP=<dir>) in PowerPoint and records
what PowerPoint reads from them, keyed by the file's SHA-256, so the replay can check that PowerPoint opens the product's
output and sees the same slides, texts, tables and chart values.

PowerPoint runs in its own DispatchEx instance, windowless (Presentations.Open/Add with WithWindow=False), and is quit in
`finally`. The script refuses to start when POWERPNT.EXE is already running, so the user's PowerPoint is never touched.
Needs pywin32, fontTools and PyMuPDF. Python: python -I.
"""
import base64
import datetime
import hashlib
import io
import json
import os
import re
import subprocess
import sys
import tempfile
import time
import zipfile
import xml.etree.ElementTree as ET

import pythoncom
import win32com.client as wc

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
FONT = os.path.join(ROOT, "assets", "fonts", "Pretendard-Bold.ttf")
FIXTURE = os.path.join(ROOT, "fixtures", "office", "native-data.pptx")
NS = {
    "a": "http://schemas.openxmlformats.org/drawingml/2006/main",
    "p": "http://schemas.openxmlformats.org/presentationml/2006/main",
    "r": "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
}
SKIP = {"docProps/thumbnail.jpeg", "docProps/core.xml"}
SIZES = {"16x9": (960, 540), "4x3": (720, 540)}
MSO_TRUE, MSO_FALSE = -1, 0
LAYOUT_BLANK, LAYOUT_CONTENT, LAYOUT_TITLE_ONLY = 7, 2, 6

TEXTS = {
    "latin": {
        "short": "Quarterly revenue grew",
        "long": "Quarterly revenue grew in every region while operating costs stayed flat, so the margin improved for the "
                "third year in a row and the team expects a similar result next year.",
        "paras": "Revenue grew in every region this quarter.\nOperating costs stayed flat across the year.\n"
                 "The margin improved for the third year.\nThe team expects a similar result next year.",
    },
    "korean": {
        "short": "분기 매출이 늘었다",
        "long": "모든 지역에서 분기 매출이 늘었고 운영 비용은 그대로였다. 그래서 이익률이 삼 년 연속 개선되었고 팀은 "
                "내년에도 비슷한 결과를 예상한다. 다만 환율 변동은 계속 지켜봐야 한다.",
        "paras": "이번 분기에는 모든 지역에서 매출이 늘었다.\n운영 비용은 한 해 내내 그대로였다.\n"
                 "이익률은 삼 년 연속 개선되었다.\n팀은 내년에도 비슷한 결과를 예상한다.",
    },
}
SEED = {"latin": "A", "korean": "가"}
TEXTBOX = (80, 90, 320, 110)


# ---------------------------------------------------------------- case generation

def text_cases():
    cases = []
    for container in ("textbox", "placeholder"):
        for autofit in ("none", "shape"):
            for script in ("latin", "korean"):
                for size in (18, 32):
                    for length in ("short", "long", "paras"):
                        cases.append({
                            "id": f"text/edit/{container}/{autofit}/{script}/{size}/{length}", "family": "text",
                            "axes": {"container": container, "autofit": autofit, "script": script, "size": size, "length": length},
                            "base": "16x9", "edit": [{"op": "set_text", "shape": "T1", "text": TEXTS[script][length]}],
                        })
        for script in ("latin", "korean"):
            for size in (18, 32):
                for scale in ("none", "85000/10000", "62500/20000"):
                    cases.append({
                        "id": f"text/shrink/{container}/{script}/{size}/{scale.replace('/', '-')}", "family": "text",
                        "axes": {"container": container, "autofit": "shrink", "script": script, "size": size, "length": "long",
                                 "stored_scale": scale},
                        "base": "16x9", "edit": [],
                    })
            for para in ("levels", "spacing150", "exact30", "before_after"):
                cases.append({
                    "id": f"text/para/{container}/{script}/{para}", "family": "text",
                    "axes": {"container": container, "autofit": "none", "script": script, "size": 18, "length": "paras", "para": para},
                    "base": "16x9", "edit": [],
                })
    return cases


def layout_cases():
    cases = []
    for size in ("16x9", "4x3"):
        for src in (1, 2, 4, 6):
            for dst in range(1, 10):
                if dst == src:
                    continue
                for fill in (("all", "title") if size == "16x9" else ("all",)):
                    cases.append({
                        "id": f"layout/{size}/{src}-{dst}/{fill}", "family": "layout",
                        "axes": {"size": size, "from": src, "to": dst, "fill": fill},
                        "base": size, "edit": [{"op": "set_layout", "layout": dst}],
                    })
    return cases


LONG_CELL = "가나다라 마바사아 자차카타 파하 가나다라 마바사아 자차카타"


def table_cases():
    cases = []
    for rows, cols in ((3, 3), (4, 4)):
        shape = f"{rows}x{cols}"
        steps = []
        for (r, c) in ((0, 0), (1, 1), (rows - 1, cols - 1)):
            for name, text in (("short", "가"), ("long", LONG_CELL), ("lines", "첫째 줄\n둘째 줄")):
                steps.append((f"text/{r}-{c}/{name}", [{"op": "table_text", "row": r, "col": c, "text": text}]))
        for (r, c, h, w) in ((0, 0, 1, 2), (0, 0, 2, 1), (1, 1, 2, 2), (0, 1, 2, 2)):
            steps.append((f"merge/{r}-{c}-{h}x{w}", [{"op": "merge", "row": r, "col": c, "rows": h, "cols": w}]))
        for (r, c, h, w) in ((0, 0, 1, 2), (1, 1, 2, 2)):
            steps.append((f"merge-split/{r}-{c}-{h}x{w}", [{"op": "merge", "row": r, "col": c, "rows": h, "cols": w},
                                                            {"op": "split", "row": r, "col": c, "rows": h, "cols": w}]))
        steps.append(("merge-text/1-1-2x2", [{"op": "merge", "row": 1, "col": 1, "rows": 2, "cols": 2},
                                             {"op": "table_text", "row": 1, "col": 1, "text": "합친 칸"}]))
        steps.append(("insert_row/1", [{"op": "insert_row", "index": 1}]))
        steps.append(("delete_row/1", [{"op": "delete_row", "index": 1}]))
        steps.append(("insert_col/1", [{"op": "insert_col", "index": 1}]))
        steps.append(("delete_col/1", [{"op": "delete_col", "index": 1}]))
        for name, edit in steps:
            cases.append({
                "id": f"table/{shape}/{name}", "family": "table",
                "axes": {"table": shape, "edit": name.split("/")[0]},
                "base": "16x9", "rows": rows, "cols": cols, "edit": edit,
            })
    return cases


def group_cases():
    cases = []
    for nested in (False, True):
        for rotation in (0, 30, 90):
            for flip in ("none", "h", "v"):
                cases.append({
                    "id": f"group/{'nested' if nested else 'flat'}/{rotation}/{flip}", "family": "group",
                    "axes": {"nested": nested, "rotation": rotation, "flip": flip}, "base": "16x9", "edit": [],
                })
    return cases


def zorder_cases():
    cases = []
    for layout, names in ((LAYOUT_BLANK, ["R1", "R2", "R3"]), (LAYOUT_TITLE_ONLY, ["Title", "R1", "R2", "R3"])):
        for name in ("R1", "R2", "R3"):
            for index in range(len(names)):
                if names.index(name) == index:
                    continue
                cases.append({
                    "id": f"zorder/{'blank' if layout == LAYOUT_BLANK else 'title'}/{name}/{index}", "family": "zorder",
                    "axes": {"layout": layout, "shape": name, "index": index}, "base": "16x9", "layout": layout,
                    "edit": [{"op": "zorder", "shape": name, "index": index}],
                })
    return cases


def deck_cases():
    cases = []
    for size in ("16x9", "4x3"):
        cases.append({"id": f"deck/{size}/pdf", "family": "deck", "axes": {"size": size, "edit": "pdf"}, "base": size, "edit": []})
        for k in (1, 2, 3):
            cases.append({
                "id": f"deck/{size}/duplicate/{k}", "family": "deck", "axes": {"size": size, "edit": "duplicate", "slide": k},
                "base": size, "edit": [{"op": "duplicate", "slide": k}],
            })
    return cases


def chart_cases():
    # PowerPoint cannot create or edit a chart without a window, so the input is the committed fixture and PowerPoint's
    # part is to read it (here) and to read the product's edited file (`reopen`).
    edits = [
        ("value-0-0", {"op": "chart", "series": 0, "field": "value", "index": 0, "value": "1234"}),
        ("value-1-last", {"op": "chart", "series": 1, "field": "value", "index": -1, "value": "-7.5"}),
        ("category-1", {"op": "chart", "series": 0, "field": "category", "index": 1, "value": "새 항목"}),
        ("name-1", {"op": "chart", "series": 1, "field": "name", "index": 0, "value": "계열 이름"}),
    ]
    return [{"id": f"chart/{name}", "family": "chart", "axes": {"edit": name}, "base": None, "fixture": "native-data",
             "edit": [edit]} for name, edit in edits]


# ---------------------------------------------------------------- package helpers

def b64_zip(parts):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
        for name in sorted(parts):
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, parts[name])
    return base64.b64encode(buf.getvalue()).decode("ascii")


def delta(base, path):
    """The parts of `path` that differ from `base` (docProps thumbnail and core excepted) and the parts it lacks."""
    with zipfile.ZipFile(base) as zb, zipfile.ZipFile(path) as zp:
        bnames = set(zb.namelist())
        pnames = set(zp.namelist())
        parts = {n: zp.read(n) for n in pnames - SKIP if n not in bnames or zb.read(n) != zp.read(n)}
        return {"parts": b64_zip(parts), "removed": sorted(bnames - pnames - SKIP)}


def part(path, name):
    with zipfile.ZipFile(path) as z:
        return z.read(name)


def slide_sp(xml, shape_name):
    root = ET.fromstring(xml)
    for sp in root.iter("{%s}sp" % NS["p"]):
        c = sp.find("p:nvSpPr/p:cNvPr", NS)
        if c is not None and c.get("name") == shape_name:
            return sp
    raise AssertionError(f"no shape {shape_name}")


def layouts_of(path):
    """Slide layouts of the base deck in CustomLayouts order: index, name and part."""
    with zipfile.ZipFile(path) as z:
        master = ET.fromstring(z.read("ppt/slideMasters/slideMaster1.xml"))
        rels = {r.get("Id"): r.get("Target") for r in ET.fromstring(z.read("ppt/slideMasters/_rels/slideMaster1.xml.rels"))}
        out = []
        for i, entry in enumerate(master.find("p:sldLayoutIdLst", NS), start=1):
            target = rels[entry.get("{%s}id" % NS["r"])]
            name = "ppt/slideLayouts/" + target.split("/")[-1]
            out.append({"index": i, "part": name, "name": ET.fromstring(z.read(name)).find("p:cSld", NS).get("name")})
        return out


# ---------------------------------------------------------------- PowerPoint side

def font_check(app, scratch):
    """PowerPoint draws Pretendard bold with the bundled Pretendard-Bold.ttf. BoundWidth of a no-wrap line is the advance
    sum plus a constant of about 0.22 em, so the check compares width differences between lines: they must equal the
    differences of the font file's advance sums. Otherwise every text comparison would measure a substitute font."""
    from fontTools.ttLib import TTFont
    font = TTFont(FONT)
    cmap, hmtx, upem = font.getBestCmap(), font["hmtx"], font["head"].unitsPerEm
    texts, size = ["W" * 20, "i" * 20, "가" * 10, "Quarterly 분기"], 20
    computed = [sum(hmtx[cmap[ord(ch)]][0] for ch in t) * size / upem for t in texts]
    measured = []
    pres = app.Presentations.Add(MSO_FALSE)
    try:
        slide = pres.Slides.AddSlide(1, pres.SlideMaster.CustomLayouts(LAYOUT_BLANK))
        for t in texts:
            shp = slide.Shapes.AddTextbox(1, 10, 10, 800, 50)
            tf = shp.TextFrame2
            tf.WordWrap = MSO_FALSE
            tr = tf.TextRange
            tr.Text = t
            set_font(tr, size)
            measured.append(tr.BoundWidth)
    finally:
        pres.Close()
    for i in range(1, len(texts)):
        got, want = measured[0] - measured[i], computed[0] - computed[i]
        assert abs(got - want) < 1.0, f"PowerPoint does not draw Pretendard Bold: width difference {got} vs font file {want}"
    return {"texts": texts, "size": size, "powerpoint_width": [round(m, 3) for m in measured],
            "font_file_width": [round(c, 3) for c in computed]}


def make_base(app, size, path):
    pres = app.Presentations.Add(MSO_FALSE)
    try:
        w, h = SIZES[size]
        if pres.PageSetup.SlideWidth != w:
            pres.PageSetup.SlideWidth = w
            pres.PageSetup.SlideHeight = h
        assert (pres.PageSetup.SlideWidth, pres.PageSetup.SlideHeight) == (w, h)
        pres.SaveAs(path)
    finally:
        pres.Close()


def set_font(tr, size):
    f = tr.Font
    f.Name, f.NameFarEast, f.Bold, f.Size = "Pretendard", "Pretendard", MSO_TRUE, size


def com_font(shp, case):
    """PowerPoint resolves every run of T1 to Pretendard bold at the spec's size (no stored shrink)."""
    f = shp.TextFrame2.TextRange.Font
    got = (f.Name, f.NameFarEast, f.Bold, f.Size)
    assert got == ("Pretendard", "Pretendard", MSO_TRUE, case["axes"]["size"]), f"{case['id']}: font {got}"


def text_lines(shp):
    tr = shp.TextFrame2.TextRange
    lines = tr.Lines
    return {
        "lines": [lines.Item(i).Text for i in range(1, lines.Count + 1)],
        "line_tops": [round(lines.Item(i).BoundTop, 3) for i in range(1, lines.Count + 1)],
        "bound": [round(v, 3) for v in (tr.BoundLeft, tr.BoundTop, tr.BoundWidth, tr.BoundHeight)],
        "shape": [round(v, 3) for v in (shp.Left, shp.Top, shp.Width, shp.Height)],
        "font_size": tr.Font.Size,
    }


AUTOSIZE = {"none": 0, "shape": 1, "shrink": 2}


def text_setup(pres, case):
    ax = case["axes"]
    if ax["container"] == "textbox":
        slide = pres.Slides.AddSlide(1, pres.SlideMaster.CustomLayouts(LAYOUT_BLANK))
        shp = slide.Shapes.AddTextbox(1, *TEXTBOX)
    else:
        slide = pres.Slides.AddSlide(1, pres.SlideMaster.CustomLayouts(LAYOUT_CONTENT))
        shp = slide.Shapes.Placeholders(2)
    shp.Name = "T1"
    tf = shp.TextFrame2
    tf.WordWrap = MSO_TRUE
    first = TEXTS[ax["script"]][ax["length"]] if not case["edit"] else SEED[ax["script"]]
    tf.TextRange.Text = first.replace("\n", "\r")
    para = ax.get("para")
    if para:
        paras = tf.TextRange.Paragraphs
        for i in range(1, paras.Count + 1):
            pf = paras.Item(i).ParagraphFormat
            if para == "levels":
                paras.Item(i).ParagraphFormat.IndentLevel = [1, 2, 3, 1][i - 1]
                pf.Bullet.Visible = MSO_TRUE
            elif para == "spacing150":
                pf.LineRuleWithin = MSO_TRUE
                pf.SpaceWithin = 1.5
            elif para == "exact30":
                pf.LineRuleWithin = MSO_FALSE
                pf.SpaceWithin = 30
            elif para == "before_after":
                pf.LineRuleBefore = MSO_FALSE
                pf.LineRuleAfter = MSO_FALSE
                pf.SpaceBefore = 12
                pf.SpaceAfter = 6
    # After the levels: a level change sets the level's own size on the paragraph. Before the autofit: a size set on
    # overflowing text turns shrink-on-overflow off.
    set_font(tf.TextRange, ax["size"])
    tf.AutoSize = AUTOSIZE[ax["autofit"]]
    if ax["container"] == "textbox" and ax["autofit"] != "shape":
        shp.Height = TEXTBOX[3]
    return slide


def check_text_xml(xml, case, text):
    """The saved shape holds the spec's text, font and paragraph settings."""
    ax = case["axes"]
    sp = slide_sp(xml, "T1")
    paras = sp.findall("p:txBody/a:p", NS)
    got = "\n".join("".join(t.text or "" for t in p.iter("{%s}t" % NS["a"])) for p in paras)
    assert got == text, f"{case['id']}: saved text {got!r}"
    for rpr in sp.iter("{%s}rPr" % NS["a"]):
        latin, ea = rpr.find("a:latin", NS), rpr.find("a:ea", NS)
        # A size equal to the inherited one is left out (`com_font` checks the size PowerPoint resolves).
        assert rpr.get("b") == "1" and rpr.get("sz") in (None, str(ax["size"] * 100)), f"{case['id']}: run {rpr.attrib}"
        assert latin is not None and latin.get("typeface") == "Pretendard" and ea is not None and ea.get("typeface") == "Pretendard"
    para = ax.get("para")
    ppr = [p.find("a:pPr", NS) for p in paras]
    if para == "levels":
        assert [q.get("lvl") if q is not None else None for q in ppr] == [None, "1", "2", None], f"{case['id']}: levels"
    elif para == "spacing150":
        assert all(q.find("a:lnSpc/a:spcPct", NS).get("val") == "150000" for q in ppr)
    elif para == "exact30":
        assert all(q.find("a:lnSpc/a:spcPts", NS).get("val") == "3000" for q in ppr)
    elif para == "before_after":
        assert all(q.find("a:spcBef/a:spcPts", NS).get("val") == "1200" and q.find("a:spcAft/a:spcPts", NS).get("val") == "600" for q in ppr)
    fit = sp.find("p:txBody/a:bodyPr", NS)
    kinds = [c.tag.split("}")[1] for c in fit if c.tag.split("}")[1] in ("noAutofit", "spAutoFit", "normAutofit")]
    want = {"none": "noAutofit", "shape": "spAutoFit", "shrink": "normAutofit"}[ax["autofit"]]
    assert kinds == [want], f"{case['id']}: autofit {kinds}"


def inject_scale(path, scale):
    """Stores a shrink result PowerPoint computed elsewhere: fontScale and lnSpcReduction on T1's normAutofit."""
    font_scale, reduction = scale.split("/")
    with zipfile.ZipFile(path) as z:
        items = [(i, z.read(i.filename)) for i in z.infolist()]
    out = []
    for info, data in items:
        if info.filename == "ppt/slides/slide1.xml":
            at = data.index(b'name="T1"')
            j = data.index(b"<a:normAutofit/>", at)
            data = data[:j] + f'<a:normAutofit fontScale="{font_scale}" lnSpcReduction="{reduction}"/>'.encode() + data[j + 16:]
        out.append((info, data))
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for info, data in out:
            z.writestr(info, data)


def layout_setup(pres, case):
    slide = pres.Slides.AddSlide(1, pres.SlideMaster.CustomLayouts(case["axes"]["from"]))
    for i in range(1, slide.Shapes.Count + 1):
        shp = slide.Shapes(i)
        is_title = shp.PlaceholderFormat.Type in (1, 3)
        if shp.HasTextFrame and (case["axes"]["fill"] == "all" or is_title):
            shp.TextFrame.TextRange.Text = f"P{i} 텍스트"
    return slide


def read_shapes(slide):
    out = []
    for i in range(1, slide.Shapes.Count + 1):
        shp = slide.Shapes(i)
        item = {"name": shp.Name, "type": shp.Type, "box": [round(v, 3) for v in (shp.Left, shp.Top, shp.Width, shp.Height)]}
        if shp.Type == 14:
            item["ph"] = shp.PlaceholderFormat.Type
        if shp.HasTextFrame:
            item["text"] = shp.TextFrame.TextRange.Text.replace("\r", "\n")
        if shp.HasTable:
            t = shp.Table
            item["table"] = [[t.Cell(r, c).Shape.TextFrame.TextRange.Text.replace("\r", "\n") for c in range(1, t.Columns.Count + 1)]
                             for r in range(1, t.Rows.Count + 1)]
        if shp.HasChart:
            ch = shp.Chart
            item["chart"] = [{"name": ch.SeriesCollection(s).Name, "values": [float(v) for v in ch.SeriesCollection(s).Values],
                              "categories": [str(v) for v in ch.SeriesCollection(s).XValues]}
                             for s in range(1, ch.SeriesCollection().Count + 1)]
        if shp.Type == 6:
            item["leaves"] = [leaf(shp.GroupItems(k)) for k in range(1, shp.GroupItems.Count + 1)]
        out.append(item)
    return out


def leaf(shp):
    return {"name": shp.Name, "text": shp.TextFrame.TextRange.Text if shp.HasTextFrame else None,
            "box": [round(v, 3) for v in (shp.Left, shp.Top, shp.Width, shp.Height)], "rotation": round(shp.Rotation, 3),
            "flip_h": bool(shp.HorizontalFlip), "flip_v": bool(shp.VerticalFlip)}


def read_deck(pres):
    slides = []
    for i in range(1, pres.Slides.Count + 1):
        s = pres.Slides(i)
        notes = ""
        if s.HasNotesPage:
            for k in range(1, s.NotesPage.Shapes.Placeholders.Count + 1):
                ph = s.NotesPage.Shapes.Placeholders(k)
                if ph.PlaceholderFormat.Type == 2 and ph.HasTextFrame:
                    notes = ph.TextFrame.TextRange.Text.replace("\r", "\n")
        slides.append({"layout": s.CustomLayout.Name, "shapes": read_shapes(s), "notes": notes})
    return slides


def table_setup(pres, case):
    slide = pres.Slides.AddSlide(1, pres.SlideMaster.CustomLayouts(LAYOUT_BLANK))
    rows, cols = case["rows"], case["cols"]
    shp = slide.Shapes.AddTable(rows, cols, 60, 60, 120 * cols, 40 * rows)
    shp.Name = "Table"
    for r in range(1, rows + 1):
        for c in range(1, cols + 1):
            shp.Table.Cell(r, c).Shape.TextFrame.TextRange.Text = f"r{r}c{c}"
    return slide


def group_setup(pres, case):
    slide = pres.Slides.AddSlide(1, pres.SlideMaster.CustomLayouts(LAYOUT_BLANK))
    for name, kind, box in (("A", 1, (100, 100, 120, 80)), ("B", 9, (260, 140, 100, 100)), ("C", 1, (420, 120, 80, 60))):
        shp = slide.Shapes.AddShape(kind, *box)
        shp.Name = name
        shp.TextFrame.TextRange.Text = name
    inner = slide.Shapes.Range(["A", "B"]).Group()
    inner.Name = "G1"
    if case["axes"]["nested"]:
        outer = slide.Shapes.Range(["G1", "C"]).Group()
        outer.Name = "G2"
    else:
        outer = inner
    if case["axes"]["rotation"]:
        outer.Rotation = case["axes"]["rotation"]
    if case["axes"]["flip"] == "h":
        outer.Flip(0)
    elif case["axes"]["flip"] == "v":
        outer.Flip(1)
    return slide


def zorder_setup(pres, case):
    slide = pres.Slides.AddSlide(1, pres.SlideMaster.CustomLayouts(case["layout"]))
    if case["layout"] == LAYOUT_TITLE_ONLY:
        slide.Shapes(1).Name = "Title"
        slide.Shapes(1).TextFrame.TextRange.Text = "제목"
    for i, name in enumerate(("R1", "R2", "R3")):
        shp = slide.Shapes.AddShape(1, 100 + 60 * i, 150 + 40 * i, 200, 120)
        shp.Name = name
        shp.TextFrame.TextRange.Text = name
    return slide


def deck_setup(pres, case):
    lay = pres.SlideMaster.CustomLayouts
    s1 = pres.Slides.AddSlide(1, lay(1))
    s1.Shapes(1).TextFrame.TextRange.Text = "발표 제목"
    s1.Shapes(2).TextFrame.TextRange.Text = "부제목"
    s2 = pres.Slides.AddSlide(2, lay(LAYOUT_CONTENT))
    s2.Shapes(1).TextFrame.TextRange.Text = "본문 슬라이드"
    s2.Shapes(2).TextFrame.TextRange.Text = "첫 항목\r둘째 항목"
    s2.NotesPage.Shapes.Placeholders(2).TextFrame.TextRange.Text = "발표자 노트"
    s3 = pres.Slides.AddSlide(3, lay(LAYOUT_BLANK))
    t = s3.Shapes.AddTable(2, 2, 60, 60, 300, 80)
    for r in (1, 2):
        for c in (1, 2):
            t.Table.Cell(r, c).Shape.TextFrame.TextRange.Text = f"칸 {r}-{c}"
    box = s3.Shapes.AddTextbox(1, 60, 200, 300, 40)
    box.TextFrame.TextRange.Text = "표 설명"
    return s1


def apply_edit(pres, slide, step):
    op = step["op"]
    if op == "set_text":
        tr = slide.Shapes(step["shape"]).TextFrame2.TextRange
        tr.Text = step["text"].replace("\n", "\r")
    elif op == "set_layout":
        slide.CustomLayout = pres.SlideMaster.CustomLayouts(step["layout"])
    elif op in ("table_text", "merge", "split", "insert_row", "delete_row", "insert_col", "delete_col"):
        t = slide.Shapes("Table").Table
        if op == "table_text":
            t.Cell(step["row"] + 1, step["col"] + 1).Shape.TextFrame.TextRange.Text = step["text"].replace("\n", "\r")
        elif op == "merge":
            t.Cell(step["row"] + 1, step["col"] + 1).Merge(t.Cell(step["row"] + step["rows"], step["col"] + step["cols"]))
        elif op == "split":
            t.Cell(step["row"] + 1, step["col"] + 1).Split(step["rows"], step["cols"])
        elif op == "insert_row":
            t.Rows.Add(step["index"] + 1)
        elif op == "delete_row":
            t.Rows(step["index"] + 1).Delete()
        elif op == "insert_col":
            t.Columns.Add(step["index"] + 1)
        elif op == "delete_col":
            t.Columns(step["index"] + 1).Delete()
    elif op == "zorder":
        shp = slide.Shapes(step["shape"])
        while shp.ZOrderPosition - 1 < step["index"]:
            shp.ZOrder(2)  # msoBringForward
        while shp.ZOrderPosition - 1 > step["index"]:
            shp.ZOrder(3)  # msoSendBackward
        assert shp.ZOrderPosition - 1 == step["index"]
    elif op == "duplicate":
        pres.Slides(step["slide"]).Duplicate()
    else:
        raise ValueError(op)


SETUP = {"text": text_setup, "layout": layout_setup, "table": table_setup, "group": group_setup, "zorder": zorder_setup,
         "deck": deck_setup}


def pdf_pages(path):
    import pymupdf as fitz
    with fitz.open(path) as doc:
        return [page.get_text() for page in doc]


def measure(app, case, bases, inputs, scratch):
    if case["family"] == "chart":
        pres = app.Presentations.Open(FIXTURE, MSO_TRUE, MSO_FALSE, MSO_FALSE)
        try:
            return {"input": read_deck(pres)}
        finally:
            pres.Close()
    base = bases[case["base"]]
    ax = case["axes"]
    # PowerPoint writes random creation ids, so cases with the same setup share one input deck built once.
    key = setup_key(case)
    src = os.path.join(scratch, "input-" + key + ".pptx")
    out = os.path.join(scratch, "output.pptx")
    if os.path.exists(out):
        os.remove(out)
    if key not in inputs:
        pres = app.Presentations.Open(base, MSO_FALSE, MSO_FALSE, MSO_FALSE)
        try:
            SETUP[case["family"]](pres, case)
            pres.SaveAs(src)
        finally:
            pres.Close()
        if case["family"] == "text" and ax["autofit"] == "shrink" and ax["stored_scale"] != "none":
            inject_scale(src, ax["stored_scale"])
        if case["family"] == "text":
            first = TEXTS[ax["script"]][ax["length"]] if not case["edit"] else SEED[ax["script"]]
            check_text_xml(part(src, "ppt/slides/slide1.xml"), case, first)
        inputs[key] = {"input": key, "base": case["base"], **delta(base, src)}
    case["input"] = key
    result = {}
    pres = app.Presentations.Open(src, MSO_FALSE, MSO_FALSE, MSO_FALSE)
    try:
        slide = pres.Slides(1)
        if case["family"] in ("group", "deck"):
            result["before"] = read_deck(pres)
        if case["family"] == "deck" and ax["edit"] == "pdf":
            pdf = os.path.join(scratch, "deck.pdf")
            pres.SaveCopyAs(pdf, 32)  # ppSaveAsPDF
            result["pdf"] = pdf_pages(pdf)
        refused = None
        for step in case["edit"]:
            try:
                apply_edit(pres, slide, step)
            except Exception as e:  # PowerPoint's own refusal is a result; a script error stops the run below
                if not getattr(e, "excepinfo", None):
                    raise
                refused = str(e.excepinfo[2])
                break
        if refused is not None:
            result["refused"] = refused
        if case["family"] == "text":
            if ax.get("stored_scale", "none") == "none":
                com_font(slide.Shapes("T1"), case)
            result.update(text_lines(slide.Shapes("T1")))
        if case["family"] in ("layout", "deck"):
            result["after"] = read_deck(pres)
        if case["edit"]:
            pres.SaveAs(out)
    finally:
        pres.Close()
    if case["edit"]:
        if case["family"] == "text":
            check_text_xml(part(out, "ppt/slides/slide1.xml"), case, case["edit"][0]["text"])
        case["output"] = delta(src, out)
    return result


def setup_key(case):
    """The case's input deck: every axis that its setup reads."""
    ax = case["axes"]
    if case["family"] == "text":
        parts = [ax["container"], ax["autofit"], ax["script"], ax["size"], ax["length"] if not case["edit"] else "seed",
                 ax.get("para"), ax.get("stored_scale")]
    elif case["family"] == "layout":
        parts = [ax["size"], ax["from"], ax["fill"]]
    elif case["family"] == "table":
        parts = [case["rows"], case["cols"]]
    elif case["family"] == "zorder":
        parts = [case["layout"]]
    elif case["family"] == "deck":
        parts = [ax["size"]]
    else:
        parts = sorted(ax.items())
    return case["family"] + "-" + hashlib.sha256(repr(parts).encode()).hexdigest()[:12]


def assert_fresh():
    """Waits for an instance this script quit a moment ago; refuses to start next to any other PowerPoint."""
    for _ in range(30):
        listing = subprocess.run(["tasklist", "/FI", "IMAGENAME eq POWERPNT.EXE", "/NH"], capture_output=True, text=True).stdout
        if "POWERPNT.EXE" not in listing:
            return
        time.sleep(1)
    sys.exit("PowerPoint is already running; close it first so this script never attaches to the user's PowerPoint.")


def start():
    assert_fresh()
    pythoncom.CoInitialize()
    app = wc.DispatchEx("PowerPoint.Application")
    assert app.Presentations.Count == 0, "attached to a PowerPoint that has presentations open"
    app.DisplayAlerts = 1  # ppAlertsNone
    return app


def run_measure(out, only):
    cases = text_cases() + layout_cases() + table_cases() + group_cases() + zorder_cases() + deck_cases() + chart_cases()
    ids = [c["id"] for c in cases]
    assert len(ids) == len(set(ids)), "duplicate case id"
    if only:
        cases = [c for c in cases if only in c["id"]]
    app = start()
    try:
        with tempfile.TemporaryDirectory() as scratch:
            bases = {}
            base_lines = []
            for size in SIZES:
                path = os.path.join(scratch, f"base-{size}.pptx")
                make_base(app, size, path)
                bases[size] = path
                with open(path, "rb") as f:
                    data = f.read()
                base_lines.append({"base": size, "slide_size": SIZES[size], "layouts": layouts_of(path),
                                   "pptx": base64.b64encode(data).decode("ascii")})
            names = [app.Presentations.Add(MSO_FALSE)]
            try:
                lay = names[0].SlideMaster.CustomLayouts
                com_names = [lay(i).Name for i in range(1, lay.Count + 1)]
            finally:
                names[0].Close()
            assert com_names == [l["name"] for l in base_lines[0]["layouts"]], "layout order differs from the master's list"
            meta = {"meta": {"powerpoint": app.Version, "build": app.Build, "language": app.LanguageSettings.LanguageID(2),
                             "measured": datetime.date.today().isoformat(), "generator": "tests/ppt-oracle/ppt_axes.py",
                             "cases": len(cases), "font_check": font_check(app, scratch)}}
            lines = [json.dumps(meta, ensure_ascii=False)] + [json.dumps(b, ensure_ascii=False) for b in base_lines]
            inputs, case_lines = {}, []
            for i, case in enumerate(cases, start=1):
                try:
                    case["ppt"] = measure(app, case, bases, inputs, scratch)
                except Exception:
                    print("failed case", case["id"], flush=True)
                    raise
                case_lines.append(json.dumps(case, ensure_ascii=False))
                if i % 20 == 0:
                    print(f"{i}/{len(cases)}", flush=True)
            lines += [json.dumps(v, ensure_ascii=False) for v in inputs.values()] + case_lines
    finally:
        app.Quit()
        del app
        pythoncom.CoUninitialize()
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines) + "\n")
    print(f"{len(cases)} cases, {len(inputs)} inputs -> {out}")


def run_reopen(dump, out):
    with open(os.path.join(dump, "index.json"), encoding="utf-8") as f:
        index = json.load(f)
    app = start()
    lines = []
    try:
        for entry in index:
            path = os.path.join(dump, entry["file"])
            with open(path, "rb") as f:
                digest = hashlib.sha256(f.read()).hexdigest()
            assert digest == entry["sha256"], f"{entry['id']}: dump changed"
            record = {"id": entry["id"], "sha256": digest}
            if entry.get("pdf"):
                # The product's own PDF export of the case: its pages' text as PyMuPDF extracts it.
                with open(os.path.join(dump, entry["pdf"]), "rb") as f:
                    record["pdf_sha256"] = hashlib.sha256(f.read()).hexdigest()
                record["pdf"] = pdf_pages(os.path.join(dump, entry["pdf"]))
            try:
                pres = app.Presentations.Open(os.path.abspath(path), MSO_TRUE, MSO_FALSE, MSO_FALSE)
            except Exception as e:
                record["opened"] = False
                record["error"] = str(getattr(e, "excepinfo", None) or e)
            else:
                try:
                    record["opened"] = True
                    record["slides"] = read_deck(pres)
                finally:
                    pres.Close()
            lines.append(json.dumps(record, ensure_ascii=False, sort_keys=True))
    finally:
        app.Quit()
        del app
        pythoncom.CoUninitialize()
    meta = {"meta": {"generator": "tests/ppt-oracle/ppt_axes.py reopen", "measured": datetime.date.today().isoformat(),
                     "files": len(lines)}}
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join([json.dumps(meta)] + lines) + "\n")
    print(f"{len(lines)} files -> {out}")


def main():
    mode = sys.argv[1] if len(sys.argv) > 1 else "measure"
    if mode == "measure":
        run_measure(sys.argv[2] if len(sys.argv) > 2 else "docs/office/ppt-axes.jsonl", sys.argv[3] if len(sys.argv) > 3 else None)
    elif mode == "reopen":
        run_reopen(sys.argv[2], sys.argv[3])
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
