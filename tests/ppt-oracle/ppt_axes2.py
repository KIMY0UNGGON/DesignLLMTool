# -*- coding: utf-8 -*-
"""Measure PowerPoint's answers for the second slice of crossed conditions (docs/office/ppt-axes2.md).

    python -I tests/ppt-oracle/ppt_axes2.py measure docs/office/ppt-axes2.jsonl [id-filter]
    python -I tests/ppt-oracle/ppt_axes2.py reopen <dump-dir> docs/office/ppt-axes2.reopen.jsonl

Families (method: docs/office/excel-test-method.md; first slice: ppt_axes.py):
- `runs`: replace, insert and delete at the start, middle and end of runs and across runs with different formatting
  (size 32 against 18, colour, underline, hyperlink; bold and face in the `face` set) x text box, body placeholder and bulleted text box
  x Latin and Hangul.
- `inherit`: fonts, sizes and colours that come from the master, the layout, the placeholder, the theme fonts and the
  colour scheme (with lumMod/lumOff) x slide, layout and master overrides x theme colour and font changes.
- `geometry`: move, resize, rotate and flip of shapes, pictures, a cropped picture, lines and a connector with arrowheads,
  an adjusted rounded rectangle, a group and a group member; crop and adjustment edits; added shapes, lines and a picture.
- `slides`: reorder, delete, duplicate (notes and comments), hide and unhide, sections, PDF.
- `notes`: speaker notes set, replaced, cleared, on a neighbour slide; the notes slide's placeholders.

Every expected value is PowerPoint's: COM readings, the XML PowerPoint saved, and the text of PowerPoint's PDF. The script
checks its own setup against the saved XML before it measures and stops at the first case whose setup differs.
PowerPoint runs in its own DispatchEx instance, windowless, and is quit in `finally` (ppt_axes.start/assert_fresh).
"""
import base64
import datetime
import hashlib
import json
import os
import re
import sys
import tempfile
import zipfile
import xml.etree.ElementTree as ET

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import ppt_axes as P  # noqa: E402

NS = dict(P.NS)
NS["p14"] = "http://schemas.microsoft.com/office/powerpoint/2010/main"
NS["rel"] = "http://schemas.openxmlformats.org/package/2006/relationships"
MSO_TRUE, MSO_FALSE = -1, 0
LAYOUT_TITLE, LAYOUT_CONTENT, LAYOUT_TITLE_ONLY, LAYOUT_BLANK = 1, 2, 6, 7
PNG = os.path.join(tempfile.gettempdir(), "dlt_ppt_axes2.png")
LINK = "https://example.com/a"

# ---------------------------------------------------------------- runs

RUNSETS = {
    ("main", "latin"): ["Plain text ", "Big red ", "underlined ", "link"],
    ("main", "korean"): ["보통 글자 ", "큰 빨강 ", "밑줄 글자 ", "링크"],
    ("face", "latin"): ["Plain text ", "not bold ", "Black face ", "link"],
    ("face", "korean"): ["보통 글자 ", "굵지 않음 ", "블랙 글꼴 ", "링크"],
}
INSERT = {"latin": "XY", "korean": "새글"}
REPLACE = {"latin": "QQ", "korean": "바꿈"}


def run_edits(runset, script):
    lens = [len(t) for t in RUNSETS[(runset, script)]]
    b12, b23, b34, end = lens[0], lens[0] + lens[1], lens[0] + lens[1] + lens[2], sum(lens)
    mid1, mid2, mid4 = lens[0] // 2, b12 + lens[1] // 2, b34 + lens[3] // 2
    ins, rep = INSERT[script], REPLACE[script]
    if runset == "face":
        return [("insert/b12", b12, b12, ins), ("insert/b23", b23, b23, ins), ("insert/b34", b34, b34, ins),
                ("insert/end", end, end, ins), ("replace/run3", b23, b34, rep), ("delete/b23", b23 - 2, b23 + 2, "")]
    out = []
    for name, at in (("start", 0), ("mid1", mid1), ("b12", b12), ("mid2", mid2), ("b23", b23), ("b34", b34), ("mid4", mid4), ("end", end)):
        out.append((f"insert/{name}", at, at, ins))
    for name, (s, e) in (("start", (0, 2)), ("mid2", (mid2, mid2 + 2)), ("end", (end - 2, end)), ("b12", (b12 - 2, b12 + 2)),
                         ("run3", (b23, b34)), ("b34", (b34 - 1, b34 + 1))):
        out.append((f"delete/{name}", s, e, ""))
    for name, (s, e) in (("start", (0, 2)), ("mid2", (mid2, mid2 + 2)), ("end", (end - 2, end)), ("b12", (b12 - 2, b12 + 2)),
                         ("run2", (b12, b23)), ("b34", (b34 - 2, b34 + 2))):
        out.append((f"replace/{name}", s, e, rep))
    out.append(("split/b23", b23, b23, "\n"))
    return out


def runs_cases():
    cases = []
    for runset, containers in (("main", ("textbox", "placeholder", "bullets")), ("face", ("textbox",))):
        for container in containers:
            for script in ("latin", "korean"):
                for name, start, end, text in run_edits(runset, script):
                    cases.append({
                        "id": f"runs/{runset}/{container}/{script}/{name}", "family": "runs",
                        "axes": {"runset": runset, "container": container, "script": script, "edit": name},
                        "base": "16x9",
                        "edit": [{"op": "replace_text", "shape": "T1", "para": 0, "start": start, "end": end, "text": text}],
                    })
    return cases


def runs_setup(pres, case):
    ax = case["axes"]
    if ax["container"] == "placeholder":
        slide = pres.Slides.AddSlide(1, pres.SlideMaster.CustomLayouts(LAYOUT_CONTENT))
        slide.Shapes.Placeholders(1).TextFrame.TextRange.Text = "제목"
        shp = slide.Shapes.Placeholders(2)
    else:
        slide = pres.Slides.AddSlide(1, pres.SlideMaster.CustomLayouts(LAYOUT_BLANK))
        shp = slide.Shapes.AddTextbox(1, 80, 90, 360, 140)
    shp.Name = "T1"
    other = slide.Shapes.AddTextbox(1, 520, 90, 300, 60)
    other.Name = "Other"
    other.TextFrame.TextRange.Text = "옆 글상자 Other"
    P.set_font(other.TextFrame2.TextRange, 18)
    tf = shp.TextFrame2
    tf.WordWrap = MSO_TRUE
    texts = RUNSETS[(ax["runset"], ax["script"])]
    tr = shp.TextFrame.TextRange
    tr.Text = "".join(texts)
    P.set_font(tf.TextRange, 18)
    if ax["container"] == "bullets":
        tr.ParagraphFormat.Bullet.Visible = MSO_TRUE
        tr.ParagraphFormat.Bullet.Type = 1  # ppBulletUnnumbered
        tr.ParagraphFormat.Bullet.Character = 8226
    starts = [sum(len(t) for t in texts[:i]) for i in range(4)]
    piece = [tr.Characters(starts[i] + 1, len(texts[i])) for i in range(4)]
    if ax["runset"] == "main":
        piece[1].Font.Size = 32
        piece[1].Font.Color.RGB = 0x0000C0  # BGR: C00000
        piece[2].Font.Underline = MSO_TRUE
    else:
        piece[1].Font.Bold = MSO_FALSE
        piece[2].Font.Name = "Pretendard Black"
        piece[2].Font.NameFarEast = "Pretendard Black"
    piece[3].ActionSettings(1).Hyperlink.Address = LINK
    tf.AutoSize = 0
    return slide


def xml_runs(slide_xml, rels_xml, shape_name):
    """Paragraphs of a shape as the saved XML states them: per paragraph its level/bullet and its runs, adjacent runs with
    equal properties merged. Properties: b, i, u, sz, colour, latin, ea, hyperlink target."""
    rels = {r.get("Id"): r.get("Target") for r in ET.fromstring(rels_xml)} if rels_xml else {}
    sp = P.slide_sp(slide_xml, shape_name)
    out = []
    for p in sp.findall("p:txBody/a:p", NS):
        ppr = p.find("a:pPr", NS)
        bullet = "-"
        if ppr is not None:
            for tag in ("buNone", "buChar", "buAutoNum"):
                if ppr.find("a:" + tag, NS) is not None:
                    bullet = tag
        runs = []
        for r in p:
            tag = r.tag.split("}")[1]
            if tag not in ("r", "fld"):
                continue
            rpr = r.find("a:rPr", NS)
            props = {}
            if rpr is not None:
                for k in ("b", "i", "u", "sz"):
                    if rpr.get(k) is not None:
                        props[k] = rpr.get(k)
                fill = rpr.find("a:solidFill/*", NS)
                if fill is not None:
                    props["color"] = fill.tag.split("}")[1] + ":" + (fill.get("val") or "")
                for face in ("latin", "ea"):
                    f = rpr.find("a:" + face, NS)
                    if f is not None:
                        props[face] = f.get("typeface")
                link = rpr.find("a:hlinkClick", NS)
                if link is not None:
                    props["link"] = rels.get(link.get("{%s}id" % NS["r"]), "?")
            text = "".join(t.text or "" for t in r.iter("{%s}t" % NS["a"]))
            if runs and runs[-1][1] == props:
                runs[-1][0] += text
            else:
                runs.append([text, props])
        out.append({"level": (ppr.get("lvl") if ppr is not None else None) or "0", "bullet": bullet, "runs": runs})
    return out


def check_runs_input(src, case):
    ax = case["axes"]
    xml, rels = P.part(src, "ppt/slides/slide1.xml"), P.part(src, "ppt/slides/_rels/slide1.xml.rels")
    paras = xml_runs(xml, rels, "T1")
    texts = RUNSETS[(ax["runset"], ax["script"])]
    assert len(paras) == 1 and [r[0] for r in paras[0]["runs"]] == texts, f"{case['id']}: input runs {paras}"
    runs = [r[1] for r in paras[0]["runs"]]
    assert all(r.get("latin") in ("Pretendard", "Pretendard Black") for r in runs), f"{case['id']}: faces {runs}"
    if ax["runset"] == "main":
        assert runs[1].get("sz") == "3200" and runs[1].get("color") == "srgbClr:C00000", f"{case['id']}: run 2 {runs[1]}"
        assert runs[2].get("u") == "sng" and "link" not in runs[2], f"{case['id']}: run 3 {runs[2]}"
    else:
        assert runs[1].get("b") in (None, "0") and runs[2].get("latin") == "Pretendard Black", f"{case['id']}: {runs}"
    assert runs[3].get("link") == LINK, f"{case['id']}: link {runs[3]}"
    want_bullet = {"textbox": ("-", "buNone"), "bullets": ("buChar",), "placeholder": ("-",)}[ax["container"]]
    assert paras[0]["bullet"] in want_bullet, f"{case['id']}: bullet {paras[0]['bullet']}"


def com_runs(shp):
    tr = shp.TextFrame2.TextRange
    out = []
    for i in range(1, tr.Runs.Count + 1):
        r = tr.Runs.Item(i)
        f = r.Font
        out.append({"text": r.Text, "size": f.Size, "bold": f.Bold, "name": f.Name, "underline": f.UnderlineStyle,
                    "rgb": "%06X" % _rgb(f.Fill.ForeColor.RGB)})
    return out


def _rgb(bgr):
    return ((bgr & 0xFF) << 16) | (bgr & 0xFF00) | ((bgr >> 16) & 0xFF)


# ---------------------------------------------------------------- inherit

THEME_COLORS = {"dk1": "#203040", "accent1": "#2E7D32", "accent2": "#8E24AA"}
THEME_SLOT = {"dk1": 1, "lt1": 2, "dk2": 3, "lt2": 4, "accent1": 5, "accent2": 6, "accent3": 7, "accent4": 8, "accent5": 9,
              "accent6": 10, "hlink": 11, "folHlink": 12}
THEME_FONTS = {"major_latin": "Georgia", "major_ea": "Batang", "minor_latin": "Pretendard", "minor_ea": "Pretendard"}


def inherit_cases():
    cases = []
    for layout in (LAYOUT_TITLE, LAYOUT_CONTENT):
        for setup, edit in (("none", None), ("slide", None), ("layout", None), ("master", None), ("theme_colors", None),
                            ("theme_fonts", None), ("none", "theme_colors"), ("none", "theme_fonts"),
                            ("slide", "theme_colors"), ("slide", "theme_fonts")):
            steps = []
            if edit == "theme_colors":
                steps = [{"op": "theme", "colors": THEME_COLORS}]
            elif edit == "theme_fonts":
                steps = [{"op": "theme", "fonts": THEME_FONTS}]
            cases.append({
                "id": f"inherit/{layout}/{setup}/{edit or 'open'}", "family": "inherit",
                "axes": {"layout": layout, "setup": setup, "edit": edit or "open"}, "base": "16x9", "edit": steps,
            })
    return cases


def apply_theme(pres, step):
    theme = pres.SlideMaster.Theme
    for slot, value in step.get("colors", {}).items():
        rgb = int(value[1:], 16)
        theme.ThemeColorScheme(THEME_SLOT[slot]).RGB = ((rgb & 0xFF) << 16) | (rgb & 0xFF00) | ((rgb >> 16) & 0xFF)
    fonts = theme.ThemeFontScheme
    for key, value in step.get("fonts", {}).items():
        group = fonts.MajorFont if key.startswith("major") else fonts.MinorFont
        index = 1 if key.endswith("latin") else 3  # msoThemeLatin, msoThemeEastAsian (2 is complex script)
        group(index).Name = value
        assert group(index).Name == value, f"theme font {key}: {group(index).Name}"


def inherit_setup(pres, case):
    ax = case["axes"]
    if ax["setup"] == "layout":
        lay = pres.SlideMaster.CustomLayouts(ax["layout"])
        for i in range(1, lay.Shapes.Placeholders.Count + 1):
            ph = lay.Shapes.Placeholders(i)
            kind = ph.PlaceholderFormat.Type
            if kind in (1, 3):  # title, centre title
                ph.TextFrame2.TextRange.Font.Size = 50
                ph.TextFrame2.TextRange.Font.Fill.ForeColor.ObjectThemeColor = 6  # accent2
            elif kind in (2, 4, 7):  # body, subtitle, object
                ph.TextFrame2.TextRange.Paragraphs.Item(1).Font.Size = 30
    if ax["setup"] == "master":
        master = pres.SlideMaster
        for i in range(1, master.Shapes.Placeholders.Count + 1):
            ph = master.Shapes.Placeholders(i)
            kind = ph.PlaceholderFormat.Type
            if kind == 1:
                ph.TextFrame2.TextRange.Font.Fill.ForeColor.RGB = 0x2F6B1F  # BGR of 1F6B2F
                ph.TextFrame2.TextRange.Font.Size = 40
            elif kind == 2:
                ph.TextFrame2.TextRange.Paragraphs.Item(1).Font.Size = 26
                ph.TextFrame2.TextRange.Paragraphs.Item(2).Font.Fill.ForeColor.ObjectThemeColor = 5  # accent1
    if ax["setup"] == "theme_colors":
        apply_theme(pres, {"colors": THEME_COLORS})
    if ax["setup"] == "theme_fonts":
        apply_theme(pres, {"fonts": THEME_FONTS})
    slide = pres.Slides.AddSlide(1, pres.SlideMaster.CustomLayouts(ax["layout"]))
    title, body = slide.Shapes.Placeholders(1), slide.Shapes.Placeholders(2)
    title.Name, body.Name = "Title", "Body"
    title.TextFrame.TextRange.Text = "제목 Title"
    body.TextFrame.TextRange.Text = "첫째 수준 First\r둘째 수준 Second"
    body.TextFrame.TextRange.Paragraphs(2).IndentLevel = 2
    tb = slide.Shapes.AddTextbox(1, 560, 300, 300, 50)
    tb.Name = "TB"
    tb.TextFrame.TextRange.Text = "글상자 Textbox"
    sh = slide.Shapes.AddShape(1, 560, 380, 160, 70)
    sh.Name = "SH"
    sh.TextFrame.TextRange.Text = "도형 Shape"
    sh2 = slide.Shapes.AddShape(1, 740, 380, 160, 70)
    sh2.Name = "SH2"
    sh2.TextFrame.TextRange.Text = "명도 Tint"
    sh2.Fill.ForeColor.ObjectThemeColor = 6  # accent2
    sh2.Fill.ForeColor.Brightness = -0.25
    sh2.TextFrame2.TextRange.Font.Fill.ForeColor.ObjectThemeColor = 13  # text 1
    sh2.TextFrame2.TextRange.Font.Fill.ForeColor.Brightness = 0.5
    if ax["setup"] == "slide":
        f = title.TextFrame2.TextRange.Font
        f.Size, f.Fill.ForeColor.RGB = 40, 0x794E1F  # 1F4E79
        body.TextFrame2.TextRange.Paragraphs.Item(1).Font.Name = "Pretendard"
        tb.TextFrame2.TextRange.Font.Size = 24
        sh.Fill.ForeColor.RGB = 0x3366CC  # CC6633
    return slide


INHERIT_SHAPES = ("Title", "Body", "TB", "SH", "SH2")


def check_inherit_input(src, case):
    xml = P.part(src, "ppt/slides/slide1.xml")
    sh2 = P.slide_sp(xml, "SH2")
    fill = sh2.find("p:spPr/a:solidFill/a:schemeClr", NS)
    assert fill is not None and fill.get("val") == "accent2", f"{case['id']}: SH2 fill"
    assert [(m.tag.split("}")[1], m.get("val")) for m in fill] == [("lumMod", "75000")], f"{case['id']}: SH2 fill mods"
    clr = sh2.find(".//a:rPr/a:solidFill/a:schemeClr", NS)
    assert clr is not None and clr.get("val") == "tx1" and sorted((m.tag.split("}")[1], m.get("val")) for m in clr) == [("lumMod", "50000"), ("lumOff", "50000")], f"{case['id']}: SH2 text colour"
    title = P.slide_sp(xml, "Title")
    sizes = [r.get("sz") for r in title.iter("{%s}rPr" % NS["a"])]
    want = ["4000"] if case["axes"]["setup"] == "slide" else [None]
    assert set(sizes) <= set(want), f"{case['id']}: title sizes {sizes}"


def com_shape_style(shp):
    out = {"fill": None, "line": None, "paras": [], "box": [round(v, 3) for v in (shp.Left, shp.Top, shp.Width, shp.Height)]}
    try:
        if shp.Fill.Visible:
            out["fill"] = "%06X" % _rgb(shp.Fill.ForeColor.RGB)
        if shp.Line.Visible:
            out["line"] = "%06X" % _rgb(shp.Line.ForeColor.RGB)
    except Exception:
        pass
    paras = shp.TextFrame2.TextRange.Paragraphs
    for i in range(1, paras.Count + 1):
        para = paras.Item(i)
        f = para.Runs.Item(1).Font if para.Runs.Count else para.Font
        c = f.Fill.ForeColor
        out["paras"].append({"text": para.Text.rstrip("\r"), "name": f.Name, "name_ea": f.NameFarEast, "size": f.Size,
                             "rgb": "%06X" % _rgb(c.RGB), "theme": c.ObjectThemeColor, "brightness": round(c.Brightness, 4)})
    return out


def pdf_spans(path):
    """Text spans of PowerPoint's PDF: text, font, size and colour, and the filled rectangles with their colour."""
    import pymupdf as fitz
    with fitz.open(path) as doc:
        page = doc[0]
        spans = []
        for block in page.get_text("dict")["blocks"]:
            for line in block.get("lines", []):
                for s in line["spans"]:
                    if s["text"].strip():
                        spans.append({"text": s["text"], "font": s["font"], "size": round(s["size"], 2),
                                      "color": "%06X" % s["color"], "bbox": [round(v, 2) for v in s["bbox"]]})
        fills = []
        for d in page.get_drawings():
            if d.get("fill") is not None and d.get("rect") is not None:
                r = d["rect"]
                fills.append({"rect": [round(r.x0, 2), round(r.y0, 2), round(r.x1, 2), round(r.y1, 2)],
                              "fill": "%02X%02X%02X" % tuple(round(c * 255) for c in d["fill"][:3])})
        return {"spans": spans, "fills": fills}


# ---------------------------------------------------------------- geometry

GEOMETRY_TARGETS = {
    "move": ("R", "RR", "ROT", "PIC", "CROP", "LN", "LN2", "CX", "GA", "G"),
    "resize": ("R", "RR", "ROT", "PIC", "CROP", "LN", "LN2", "CX", "GA", "G"),
    "rotate": ("R", "RR", "ROT", "PIC", "CROP", "LN", "CX", "GA", "G"),
    "flip_h": ("R", "RR", "PIC", "LN", "LN2", "CX", "GA", "G"),
    "flip_v": ("R", "PIC", "LN", "LN2", "CX"),
}
BOXES = {"R": (100, 100, 160, 90), "RR": (320, 100, 160, 90), "ROT": (540, 100, 160, 90), "PIC": (100, 250, 160, 120),
         "CROP": (320, 250, 160, 120), "GA": (100, 420, 100, 60), "GB": (240, 420, 100, 60)}


def geometry_cases():
    cases = []
    for op, targets in GEOMETRY_TARGETS.items():
        for target in targets:
            step = {"op": op, "shape": target}
            if op == "move":
                step.update(dx=40, dy=30)
            elif op == "resize":
                step.update(sx=1.5, sy=0.75)
            elif op == "rotate":
                step.update(deg=0 if target == "ROT" else 45)
            cases.append({"id": f"geometry/{op}/{target}", "family": "geometry", "axes": {"op": op, "shape": target},
                          "base": "16x9", "edit": [step]})
    extra = [
        ("crop/CROP", {"op": "crop", "shape": "CROP", "right": 15}),
        ("adjust/RR", {"op": "adjust", "shape": "RR", "index": 1, "value": 0.1}),
        ("delete/R", {"op": "delete", "shape": "R"}),
        ("delete/GA", {"op": "delete", "shape": "GA"}),
        ("add/rect", {"op": "add", "kind": "rect", "box": [600, 420, 120, 80]}),
        ("add/ellipse", {"op": "add", "kind": "ellipse", "box": [740, 420, 120, 80]}),
        ("add/line", {"op": "add", "kind": "line", "from": [600, 20], "to": [760, 80], "end": "triangle"}),
        ("add/line-reversed", {"op": "add", "kind": "line", "from": [900, 20], "to": [780, 80], "end": "arrow"}),
        ("add/picture", {"op": "add", "kind": "picture", "box": [600, 300, 80, 60]}),
    ]
    for name, step in extra:
        cases.append({"id": f"geometry/{name}", "family": "geometry", "axes": {"op": name.split("/")[0], "shape": step.get("shape", name.split("/")[1])},
                      "base": "16x9", "edit": [step]})
    return cases


def label(shp, text):
    shp.Name = text
    if shp.HasTextFrame:
        shp.TextFrame.TextRange.Text = text
        P.set_font(shp.TextFrame2.TextRange, 14)


def geometry_setup(pres, case):
    slide = pres.Slides.AddSlide(1, pres.SlideMaster.CustomLayouts(LAYOUT_BLANK))
    label(slide.Shapes.AddShape(1, *BOXES["R"]), "R")
    rr = slide.Shapes.AddShape(5, *BOXES["RR"])
    label(rr, "RR")
    rr.Adjustments.SetItem(1, 0.3)
    rot = slide.Shapes.AddShape(1, *BOXES["ROT"])
    label(rot, "ROT")
    rot.Rotation = 30
    pic = slide.Shapes.AddPicture(PNG, MSO_FALSE, MSO_TRUE, *BOXES["PIC"])
    pic.Name = "PIC"
    crop = slide.Shapes.AddPicture(PNG, MSO_FALSE, MSO_TRUE, *BOXES["CROP"])
    crop.Name = "CROP"
    crop.LockAspectRatio = MSO_FALSE
    crop.PictureFormat.CropLeft = 20
    crop.PictureFormat.CropTop = 10
    crop.Left, crop.Top, crop.Width, crop.Height = BOXES["CROP"]
    ln = slide.Shapes.AddLine(560, 250, 720, 350)
    ln.Name = "LN"
    ln.Line.EndArrowheadStyle = 2  # triangle
    ln2 = slide.Shapes.AddLine(900, 250, 760, 370)
    ln2.Name = "LN2"
    ln2.Line.EndArrowheadStyle = 3  # open
    cx = slide.Shapes.AddConnector(1, 600, 400, 860, 470)
    cx.Name = "CX"
    cx.Line.BeginArrowheadStyle = 6  # oval
    cx.Line.EndArrowheadStyle = 2
    label(slide.Shapes.AddShape(1, *BOXES["GA"]), "GA")
    label(slide.Shapes.AddShape(1, *BOXES["GB"]), "GB")
    g = slide.Shapes.Range(["GA", "GB"]).Group()
    g.Name = "G"
    return slide


def check_geometry_input(src, case, slide_shapes):
    xml = P.part(src, "ppt/slides/slide1.xml")
    root = ET.fromstring(xml)
    names = [c.get("name") for c in root.iter("{%s}cNvPr" % NS["p"])]
    for n in ("R", "RR", "ROT", "PIC", "CROP", "LN", "LN2", "CX", "G", "GA", "GB"):
        assert n in names, f"{case['id']}: no {n} in {names}"
    by = {s["name"]: s for s in slide_shapes}
    for n in ("R", "RR", "PIC", "CROP"):
        assert [round(v, 1) for v in by[n]["box"]] == [float(v) for v in BOXES[n]], f"{case['id']}: {n} box {by[n]['box']}"
    assert by["ROT"]["rotation"] == 30 and abs(by["RR"]["adjust"][0] - 0.3) < 1e-4, f"{case['id']}: ROT/RR"
    assert by["CROP"]["crop"][:2] == [20.0, 10.0], f"{case['id']}: crop {by['CROP']['crop']}"
    assert by["LN2"]["flip_h"], f"{case['id']}: LN2 is not mirrored"


def read_geometry(slide):
    out = []

    def one(shp):
        item = {"name": shp.Name, "type": shp.Type, "box": [round(v, 3) for v in (shp.Left, shp.Top, shp.Width, shp.Height)],
                "rotation": round(shp.Rotation, 3), "flip_h": bool(shp.HorizontalFlip), "flip_v": bool(shp.VerticalFlip)}
        if shp.Type == 13:
            pf = shp.PictureFormat
            item["crop"] = [round(v, 3) for v in (pf.CropLeft, pf.CropTop, pf.CropRight, pf.CropBottom)]
        try:
            adj = shp.Adjustments
            item["adjust"] = [round(adj.Item(i), 5) for i in range(1, adj.Count + 1)]
        except Exception:
            pass
        if shp.Type in (9,) or shp.Connector:
            item["arrows"] = [shp.Line.BeginArrowheadStyle, shp.Line.EndArrowheadStyle]
        if shp.HasTextFrame:
            item["text"] = shp.TextFrame.TextRange.Text
        return item

    for i in range(1, slide.Shapes.Count + 1):
        shp = slide.Shapes(i)
        item = one(shp)
        if shp.Type == 6:
            item["children"] = [one(shp.GroupItems(k)) for k in range(1, shp.GroupItems.Count + 1)]
        out.append(item)
    return out


def geometry_edit(pres, slide, step):
    op = step["op"]
    if op == "add":
        kind = step["kind"]
        if kind in ("rect", "ellipse"):
            shp = slide.Shapes.AddShape(1 if kind == "rect" else 9, *step["box"])
        elif kind == "line":
            shp = slide.Shapes.AddLine(*step["from"], *step["to"])
            shp.Line.EndArrowheadStyle = {"triangle": 2, "arrow": 3}[step["end"]]
        else:
            shp = slide.Shapes.AddPicture(PNG, MSO_FALSE, MSO_TRUE, *step["box"])
        shp.Name = "NEW"
        return
    shp = find_shape(slide, step["shape"])
    if op == "move":
        shp.Left, shp.Top = shp.Left + step["dx"], shp.Top + step["dy"]
    elif op == "resize":
        shp.LockAspectRatio = MSO_FALSE
        left, top = shp.Left, shp.Top
        shp.Width, shp.Height = shp.Width * step["sx"], shp.Height * step["sy"]
        # COM resizes a rotated shape about another anchor; the product's operation keeps the top-left of the
        # unrotated box, so the oracle puts it back (Left/Top are those of the unrotated box).
        shp.Left, shp.Top = left, top
    elif op == "rotate":
        shp.Rotation = step["deg"]
    elif op == "flip_h":
        shp.Flip(0)
    elif op == "flip_v":
        shp.Flip(1)
    elif op == "crop":
        shp.PictureFormat.CropRight = step["right"]
    elif op == "adjust":
        shp.Adjustments.SetItem(step["index"], step["value"])
    elif op == "delete":
        shp.Delete()
    else:
        raise ValueError(op)


def find_shape(slide, name):
    for i in range(1, slide.Shapes.Count + 1):
        shp = slide.Shapes(i)
        if shp.Name == name:
            return shp
        if shp.Type == 6:
            for k in range(1, shp.GroupItems.Count + 1):
                if shp.GroupItems(k).Name == name:
                    return shp.GroupItems(k)
    raise KeyError(name)


def pdf_layout(path):
    """Words with their boxes and images with their boxes on each page of a PDF, in points."""
    import pymupdf as fitz
    pages = []
    with fitz.open(path) as doc:
        for page in doc:
            words = [[w[4]] + [round(v, 2) for v in w[:4]] for w in page.get_text("words")]
            images = [[round(v, 2) for v in info["bbox"]] for info in page.get_image_info()]
            pages.append({"words": words, "images": images})
    return pages


# ---------------------------------------------------------------- slides and notes

DECK = [
    {"layout": LAYOUT_TITLE, "title": "첫째 장", "body": "표지", "notes": None, "comment": None, "hidden": False},
    {"layout": LAYOUT_CONTENT, "title": "둘째 장", "body": "본문", "notes": "둘째 노트", "comment": "검토 의견", "hidden": False},
    {"layout": LAYOUT_TITLE_ONLY, "title": "셋째 장", "body": None, "notes": None, "comment": None, "hidden": True},
    {"layout": LAYOUT_CONTENT, "title": "넷째 장", "body": "끝", "notes": "넷째 노트", "comment": None, "hidden": False},
]


def slides_cases():
    cases = []
    for sections in ("none", "two"):
        steps = [("reorder/1-to-4", {"op": "reorder", "order": [2, 3, 4, 1]}),
                 ("reorder/4-to-1", {"op": "reorder", "order": [4, 1, 2, 3]}),
                 ("reorder/reverse", {"op": "reorder", "order": [4, 3, 2, 1]})]
        steps += [(f"delete/{k}", {"op": "delete", "slide": k}) for k in (1, 2, 3, 4)]
        steps += [(f"duplicate/{k}", {"op": "duplicate", "slide": k}) for k in (1, 2, 3, 4)]
        steps += [("hide/2", {"op": "hide", "slide": 2, "hidden": True}), ("unhide/3", {"op": "hide", "slide": 3, "hidden": False})]
        if sections == "none":
            steps.append(("section/add", {"op": "section_add", "before": 3, "name": "새 구역"}))
        else:
            steps.append(("section/rename", {"op": "section_rename", "index": 2, "name": "바꾼 구역"}))
        steps.append(("pdf", None))
        for name, step in steps:
            cases.append({"id": f"slides/{sections}/{name}", "family": "slides", "axes": {"sections": sections, "edit": name},
                          "base": "16x9", "edit": [step] if step else []})
    return cases


def notes_cases():
    cases = []
    edits = [("set", {"op": "notes", "slide": 1, "text": "새 노트"}),
             ("paras", {"op": "notes", "slide": 1, "text": "첫 문단\n둘째 문단\n셋째 문단"}),
             ("long", {"op": "notes", "slide": 1, "text": "발표할 때 강조할 점은 지역별 매출이 모두 늘었다는 사실과 비용이 그대로였다는 점이며 "
                                                           "질문이 나오면 환율 영향은 다음 분기에 따로 설명한다."}),
             ("clear", {"op": "notes", "slide": 1, "text": ""}),
             ("neighbour", {"op": "notes", "slide": 2, "text": "바뀐 옆 노트"})]
    for initial in ("none", "text"):
        for name, step in edits:
            cases.append({"id": f"notes/{initial}/{name}", "family": "notes", "axes": {"initial": initial, "edit": name},
                          "base": "16x9", "edit": [step]})
    return cases


def notes_body(slide):
    page = slide.NotesPage
    for k in range(1, page.Shapes.Placeholders.Count + 1):
        ph = page.Shapes.Placeholders(k)
        if ph.PlaceholderFormat.Type == 2:
            return ph
    raise AssertionError("notes page has no body placeholder")


def deck_setup(pres, case):
    ax = case["axes"]
    lay = pres.SlideMaster.CustomLayouts
    spec = DECK
    if case["family"] == "notes":
        spec = [{"layout": LAYOUT_CONTENT, "title": "노트 시험", "body": "본문", "notes": "기존 노트" if ax["initial"] == "text" else None,
                 "comment": None, "hidden": False},
                {"layout": LAYOUT_CONTENT, "title": "옆 장", "body": "옆 본문", "notes": "옆 노트", "comment": None, "hidden": False}]
    for i, s in enumerate(spec, start=1):
        slide = pres.Slides.AddSlide(i, lay(s["layout"]))
        slide.Shapes.Placeholders(1).TextFrame.TextRange.Text = s["title"]
        if s["body"]:
            slide.Shapes.Placeholders(2).TextFrame.TextRange.Text = s["body"]
        if s["notes"]:
            notes_body(slide).TextFrame.TextRange.Text = s["notes"]
        if s["comment"]:
            slide.Comments.Add(10, 10, "Tester", "T", s["comment"])
        if s["hidden"]:
            slide.SlideShowTransition.Hidden = MSO_TRUE
    if case["family"] == "slides" and ax["sections"] == "two":
        pres.SectionProperties.AddBeforeSlide(1, "앞")
        pres.SectionProperties.AddBeforeSlide(3, "뒤")
    return pres.Slides(1)


def read_deck2(pres):
    slides = []
    for i in range(1, pres.Slides.Count + 1):
        s = pres.Slides(i)
        texts = [s.Shapes(k).TextFrame.TextRange.Text.replace("\r", "\n") for k in range(1, s.Shapes.Count + 1)
                 if s.Shapes(k).HasTextFrame and s.Shapes(k).TextFrame.HasText]
        notes = ""
        if s.HasNotesPage:
            for k in range(1, s.NotesPage.Shapes.Placeholders.Count + 1):
                ph = s.NotesPage.Shapes.Placeholders(k)
                if ph.PlaceholderFormat.Type == 2 and ph.HasTextFrame:
                    notes = ph.TextFrame.TextRange.Text.replace("\r", "\n")
        comments = [[s.Comments(k).Author, s.Comments(k).Text] for k in range(1, s.Comments.Count + 1)]
        slides.append({"id": s.SlideID, "layout": s.CustomLayout.Name, "texts": texts, "notes": notes,
                       "hidden": bool(s.SlideShowTransition.Hidden), "comments": comments, "section": s.sectionIndex})
    sp = pres.SectionProperties
    return {"slides": slides, "sections": [sp.Name(k) for k in range(1, sp.Count + 1)]}


def check_deck_input(src, case, deck):
    with zipfile.ZipFile(src) as z:
        names = z.namelist()
        pres_xml = z.read("ppt/presentation.xml").decode("utf-8")
    if case["family"] == "slides":
        texts = [s["texts"][0] for s in deck["slides"]]
        assert texts == [s["title"] for s in DECK], f"{case['id']}: titles {texts}"
        assert [s["hidden"] for s in deck["slides"]] == [s["hidden"] for s in DECK], f"{case['id']}: hidden"
        assert [len(s["comments"]) for s in deck["slides"]] == [1 if s["comment"] else 0 for s in DECK], f"{case['id']}: comments"
        assert [s["notes"] for s in deck["slides"]] == [s["notes"] or "" for s in DECK], f"{case['id']}: notes"
        want = ["앞", "뒤"] if case["axes"]["sections"] == "two" else []
        assert deck["sections"] == want or (not want and deck["sections"] in ([], ["기본 구역"], ["Default Section"])), f"{case['id']}: sections {deck['sections']}"
        assert ("sectionLst" in pres_xml) == bool(want), f"{case['id']}: section list in XML"
        assert any(n.startswith("ppt/comments/") for n in names), f"{case['id']}: no comment part"
    else:
        want = ["기존 노트" if case["axes"]["initial"] == "text" else "", "옆 노트"]
        assert [s["notes"] for s in deck["slides"]] == want, f"{case['id']}: notes {deck['slides']}"


def deck_edit(pres, step):
    op = step["op"]
    if op == "reorder":
        ids = [pres.Slides(i).SlideID for i in range(1, pres.Slides.Count + 1)]
        for pos, original in enumerate(step["order"], start=1):
            pres.Slides.FindBySlideID(ids[original - 1]).MoveTo(pos)
        got = [pres.Slides(i).SlideID for i in range(1, pres.Slides.Count + 1)]
        assert got == [ids[k - 1] for k in step["order"]], f"reorder gave {got}"
    elif op == "delete":
        pres.Slides(step["slide"]).Delete()
    elif op == "duplicate":
        pres.Slides(step["slide"]).Duplicate()
    elif op == "hide":
        pres.Slides(step["slide"]).SlideShowTransition.Hidden = MSO_TRUE if step["hidden"] else MSO_FALSE
    elif op == "section_add":
        pres.SectionProperties.AddBeforeSlide(step["before"], step["name"])
    elif op == "section_rename":
        pres.SectionProperties.Rename(step["index"], step["name"])
    elif op == "notes":
        notes_body(pres.Slides(step["slide"])).TextFrame.TextRange.Text = step["text"].replace("\n", "\r")
    else:
        raise ValueError(op)


# ---------------------------------------------------------------- driver

SETUP = {"runs": runs_setup, "inherit": inherit_setup, "geometry": geometry_setup, "slides": deck_setup, "notes": deck_setup}


def setup_key(case):
    ax = case["axes"]
    fam = case["family"]
    if fam == "runs":
        parts = [ax["runset"], ax["container"], ax["script"]]
    elif fam == "inherit":
        parts = [ax["layout"], ax["setup"]]
    elif fam == "geometry":
        parts = []
    elif fam == "slides":
        parts = [ax["sections"]]
    else:
        parts = [ax["initial"]]
    return fam + "-" + hashlib.sha256(repr(parts).encode()).hexdigest()[:12]


def measure(app, case, bases, inputs, scratch):
    base = bases[case["base"]]
    fam, ax = case["family"], case["axes"]
    key = setup_key(case)
    src = os.path.join(scratch, "input-" + key + ".pptx")
    out = os.path.join(scratch, "output.pptx")
    pdf = os.path.join(scratch, "output.pdf")
    for f in (out, pdf):
        if os.path.exists(f):
            os.remove(f)
    if key not in inputs:
        pres = app.Presentations.Open(base, MSO_FALSE, MSO_FALSE, MSO_FALSE)
        try:
            SETUP[fam](pres, case)
            pres.SaveAs(src)
        finally:
            pres.Close()
        # The setup as PowerPoint reads it back from the saved file.
        pres = app.Presentations.Open(src, MSO_TRUE, MSO_FALSE, MSO_FALSE)
        try:
            if fam == "runs":
                check_runs_input(src, case)
            elif fam == "inherit":
                check_inherit_input(src, case)
            elif fam == "geometry":
                check_geometry_input(src, case, read_geometry(pres.Slides(1)))
            else:
                check_deck_input(src, case, read_deck2(pres))
        finally:
            pres.Close()
        inputs[key] = {"input": key, "base": case["base"], **P.delta(base, src)}
    case["input"] = key
    result = {}
    pres = app.Presentations.Open(src, MSO_FALSE, MSO_FALSE, MSO_FALSE)
    try:
        slide = pres.Slides(1)
        if fam in ("slides", "notes"):
            result["before"] = read_deck2(pres)
        for step in case["edit"]:
            if fam == "runs":
                tr = slide.Shapes(step["shape"]).TextFrame.TextRange
                tr.Characters(step["start"] + 1, step["end"] - step["start"]).Text = step["text"].replace("\n", "\r")
            elif fam == "inherit":
                apply_theme(pres, step)
            elif fam == "geometry":
                geometry_edit(pres, slide, step)
            else:
                deck_edit(pres, step)
        if fam == "runs":
            shp = slide.Shapes("T1")
            result.update(P.text_lines(shp))
            result["runs"] = com_runs(shp)
            text = shp.TextFrame.TextRange.Text.replace("\r", "\n")
            s, e = case["edit"][0]["start"], case["edit"][0]["end"]
            full = "".join(RUNSETS[(ax["runset"], ax["script"])])
            assert text == full[:s] + case["edit"][0]["text"] + full[e:], f"{case['id']}: PowerPoint text {text!r}"
        if case["edit"]:
            pres.SaveAs(out)
    finally:
        pres.Close()
    if case["edit"]:
        case["output"] = P.delta(src, out)
    if fam == "runs":
        return result
    # Everything else is read from a fresh open of the file PowerPoint saved: a PDF exported in the session that changed the
    # theme still draws text in the old dk1, while the saved file and a fresh open use the new one.
    pres = app.Presentations.Open(out if case["edit"] else src, MSO_TRUE, MSO_FALSE, MSO_FALSE)
    try:
        slide = pres.Slides(1)
        if fam == "inherit":
            result["shapes"] = {n: com_shape_style(slide.Shapes(n)) for n in INHERIT_SHAPES}
        elif fam == "geometry":
            result["shapes"] = read_geometry(slide)
        else:
            result["after"] = read_deck2(pres)
        if fam in ("inherit", "geometry", "slides"):
            pres.SaveCopyAs(pdf, 32)
    finally:
        pres.Close()
    if fam == "inherit":
        result["pdf"] = pdf_spans(pdf)
        check_inherit_pdf(case, result)
    elif fam == "geometry":
        result["pdf"] = pdf_layout(pdf)
    elif fam == "slides":
        result["pdf"] = P.pdf_pages(pdf)
    return result


def squeeze(text):
    return "".join(ch for ch in text if not ch.isspace())


def check_inherit_pdf(case, result):
    """PowerPoint's COM colours are the colours its PDF draws: every text span of a paragraph and the fill of SH and SH2."""
    for name, style in result["shapes"].items():
        for para in style["paras"]:
            want = squeeze(para["text"])
            spans = [s for s in result["pdf"]["spans"] if squeeze(s["text"]) and squeeze(s["text"]) in want and s["text"].strip() != "•"]
            assert spans, f"{case['id']}: no PDF text for {name} {para['text']!r}"
            colours = {s["color"] for s in spans}
            assert colours == {para["rgb"]}, f"{case['id']}: {name} {para['text']!r} COM {para['rgb']} PDF {colours}"
        if style["fill"] and name in ("SH", "SH2"):
            left, top = style["box"][:2]
            fills = [f["fill"] for f in result["pdf"]["fills"] if abs(f["rect"][0] - left) < 1 and abs(f["rect"][1] - top) < 1]
            assert fills == [style["fill"]], f"{case['id']}: {name} fill COM {style['fill']} PDF {fills}"


def run_measure(out, only):
    cases = runs_cases() + inherit_cases() + geometry_cases() + slides_cases() + notes_cases()
    ids = [c["id"] for c in cases]
    assert len(ids) == len(set(ids)), "duplicate case id"
    if only:
        cases = [c for c in cases if only in c["id"]]
    from PIL import Image
    im = Image.new("RGB", (160, 120), (40, 90, 160))
    for x in range(80, 160):
        for y in range(0, 60):
            im.putpixel((x, y), (220, 180, 40))
    im.save(PNG)
    app = P.start()
    try:
        with tempfile.TemporaryDirectory() as scratch:
            path = os.path.join(scratch, "base-16x9.pptx")
            P.make_base(app, "16x9", path)
            bases = {"16x9": path}
            with open(path, "rb") as f:
                data = f.read()
            with open(PNG, "rb") as f:
                png = f.read()
            base_lines = [{"base": "16x9", "slide_size": P.SIZES["16x9"], "layouts": P.layouts_of(path),
                           "pptx": base64.b64encode(data).decode("ascii")}]
            meta = {"meta": {"powerpoint": app.Version, "build": app.Build, "language": app.LanguageSettings.LanguageID(2),
                             "measured": datetime.date.today().isoformat(), "generator": "tests/ppt-oracle/ppt_axes2.py",
                             "cases": len(cases), "font_check": P.font_check(app, scratch),
                             "picture_png": base64.b64encode(png).decode("ascii")}}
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
        P.pythoncom.CoUninitialize()
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines) + "\n")
    print(f"{len(cases)} cases, {len(inputs)} inputs -> {out}")


def run_reopen(dump, out):
    with open(os.path.join(dump, "index.json"), encoding="utf-8") as f:
        index = json.load(f)
    app = P.start()
    lines = []
    try:
        for entry in index:
            path = os.path.join(dump, entry["file"])
            with open(path, "rb") as f:
                digest = hashlib.sha256(f.read()).hexdigest()
            assert digest == entry["sha256"], f"{entry['id']}: dump changed"
            record = {"id": entry["id"], "sha256": digest}
            if entry.get("pdf"):
                pdf = os.path.join(dump, entry["pdf"])
                with open(pdf, "rb") as f:
                    record["pdf_sha256"] = hashlib.sha256(f.read()).hexdigest()
                record["pdf_text"] = P.pdf_pages(pdf)
                record["pdf_layout"] = pdf_layout(pdf)
            try:
                pres = app.Presentations.Open(os.path.abspath(path), MSO_TRUE, MSO_FALSE, MSO_FALSE)
            except Exception as e:
                record["opened"] = False
                record["error"] = str(getattr(e, "excepinfo", None) or e)
            else:
                try:
                    record["opened"] = True
                    record["deck"] = read_deck2(pres)
                    slide = pres.Slides(1)
                    if entry.get("family") == "geometry":
                        record["shapes"] = read_geometry(slide)
                    if entry.get("family") == "runs":
                        shp = slide.Shapes("T1")
                        record["runs"] = com_runs(shp)
                    if entry.get("family") == "inherit":
                        record["styles"] = {n: com_shape_style(slide.Shapes(n)) for n in INHERIT_SHAPES}
                finally:
                    pres.Close()
            lines.append(json.dumps(record, ensure_ascii=False, sort_keys=True))
            if len(lines) % 20 == 0:
                print(f"{len(lines)}/{len(index)}", flush=True)
    finally:
        app.Quit()
        del app
        P.pythoncom.CoUninitialize()
    meta = {"meta": {"generator": "tests/ppt-oracle/ppt_axes2.py reopen", "measured": datetime.date.today().isoformat(),
                     "files": len(lines)}}
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join([json.dumps(meta)] + lines) + "\n")
    print(f"{len(lines)} files -> {out}")


def main():
    mode = sys.argv[1] if len(sys.argv) > 1 else "measure"
    if mode == "measure":
        run_measure(sys.argv[2] if len(sys.argv) > 2 else "docs/office/ppt-axes2.jsonl", sys.argv[3] if len(sys.argv) > 3 else None)
    elif mode == "reopen":
        run_reopen(sys.argv[2], sys.argv[3])
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
