# -*- coding: utf-8 -*-
"""Word half of the created-document check (crates/formats/docx/src/created_docs.rs, docs/office/word-created-docs.md).

    python -I tests/word-oracle/created_docs.py DIR [--only 01,02]

DIR holds `<name>.docx` and `<name>.json` from the Rust half. For each document the script
  1. checks the package against the OOXML rules Word enforces (content types, relationship targets, unique ids, child
     order of pPr/rPr/tblPr/tcPr/sectPr, a cell ending in a paragraph, numbering and style references);
  2. opens it in its own invisible Word (DispatchEx, alerts off, OpenAndRepair=False; a running Word is never used and the
     default printer is not touched) and reads the text, the object counts and the page setup;
  3. exports a PDF, reads its lines with PyMuPDF, and compares the page count and the line starts with the product's layout;
and prints one table of failures, worst first: open (repair or open error) > package > lost > structure > layout.
Results also go to DIR/word.json.
"""
import collections
import difflib
import json
import os
import re
import subprocess
import sys
import threading
import time
import unicodedata
import zipfile
import xml.etree.ElementTree as ET

LIMIT = 120
RPC_REJECTED = (-2147418111, -2147417846)
W = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"
R_NS = "{http://schemas.openxmlformats.org/officeDocument/2006/relationships}"
WP = "{http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing}"
PKG_REL = "{http://schemas.openxmlformats.org/package/2006/relationships}"
CT = "{http://schemas.openxmlformats.org/package/2006/content-types}"
RANK = {"open": 0, "package": 1, "lost": 2, "structure": 3, "layout": 4}


def norm(text):
    text = unicodedata.normalize("NFKC", text)
    return "".join(c for c in text if not (c.isspace() or unicodedata.category(c) in ("Cc", "Cf", "Co", "Zs", "Zl", "Zp") or c == "￼"))


# ---------------------------------------------------------------- package rules

ORDER = {
    "pPr": "pStyle keepNext keepLines pageBreakBefore framePr widowControl numPr suppressLineNumbers pBdr shd tabs suppressAutoHyphens kinsoku wordWrap overflowPunct topLinePunct autoSpaceDE autoSpaceDN bidi adjustRightInd snapToGrid spacing ind contextualSpacing mirrorIndents suppressOverlap jc textDirection textAlignment textboxTightWrap outlineLvl divId cnfStyle rPr sectPr pPrChange",
    "rPr": "rStyle rFonts b bCs i iCs caps smallCaps strike dstrike outline shadow emboss imprint noProof snapToGrid vanish webHidden color spacing w kern position sz szCs highlight u effect bdr shd fitText vertAlign rtl cs em lang eastAsianLayout specVanish oMath ins del moveFrom moveTo rPrChange",
    "tblPr": "tblStyle tblpPr tblOverlap bidiVisual tblStyleRowBandSize tblStyleColBandSize tblW jc tblCellSpacing tblInd tblBorders shd tblLayout tblCellMar tblLook tblCaption tblDescription tblPrChange",
    "tcPr": "cnfStyle tcW gridSpan hMerge vMerge tcBorders shd noWrap tcMar textDirection tcFitText vAlign hideMark headers cellIns cellDel cellMerge tcPrChange",
    "sectPr": "headerReference footerReference footnotePr endnotePr type pgSz pgMar paperSrc pgBorders lnNumType pgNumType cols formProt vAlign noEndnote titlePg textDirection bidi rtlGutter docGrid printerSettings sectPrChange",
    "tblBorders": "top left start bottom right end insideH insideV",
    "tcMar": "top left start bottom right end",
    "ind": "",
}
ORDER = {k: {name: i for i, name in enumerate(v.split())} for k, v in ORDER.items() if v}
# headerReference and footerReference may come in any order among themselves.
ORDER["sectPr"]["footerReference"] = ORDER["sectPr"]["headerReference"]


def local(tag):
    return tag.split("}")[-1]


def validate(path):
    """Problems Word reports as unreadable content, or refuses to open, as short strings."""
    out = []
    try:
        z = zipfile.ZipFile(path)
    except zipfile.BadZipFile as e:
        return [f"zip: {e}"]
    names = set(z.namelist())
    if "[Content_Types].xml" not in names:
        return ["no [Content_Types].xml"]
    ct = ET.fromstring(z.read("[Content_Types].xml"))
    defaults = {e.get("Extension").lower() for e in ct.iter(CT + "Default")}
    overrides = {e.get("PartName").lstrip("/") for e in ct.iter(CT + "Override")}
    for o in overrides - names:
        out.append(f"content type override for missing part {o}")
    for n in names:
        if n.endswith("/") or n == "[Content_Types].xml":
            continue
        if n not in overrides and n.rsplit(".", 1)[-1].lower() not in defaults:
            out.append(f"no content type for {n}")
    trees = {}
    for n in names:
        if n.endswith(".xml") or n.endswith(".rels"):
            try:
                trees[n] = ET.fromstring(z.read(n))
            except ET.ParseError as e:
                out.append(f"{n}: not well formed ({e})")
    rel_ids = {}
    for n, t in trees.items():
        if not n.endswith(".rels"):
            continue
        base = n.replace("_rels/", "").rsplit(".rels", 1)[0]
        folder = base.rsplit("/", 1)[0] if "/" in base else ""
        ids = collections.Counter()
        for r in t.iter(PKG_REL + "Relationship"):
            ids[r.get("Id")] += 1
            if r.get("TargetMode") == "External":
                continue
            target = r.get("Target")
            full = os.path.normpath(os.path.join(folder, target)).replace("\\", "/") if not target.startswith("/") else target.lstrip("/")
            if full not in names:
                out.append(f"{n}: {r.get('Id')} targets missing {full}")
        for i, k in ids.items():
            if k > 1:
                out.append(f"{n}: duplicate relationship id {i}")
        rel_ids[base] = set(ids)
    styles = trees.get("word/styles.xml")
    style_ids = {s.get(W + "styleId") for s in styles.iter(W + "style")} if styles is not None else set()
    numbering = trees.get("word/numbering.xml")
    num_ids = set()
    if numbering is not None:
        seen_num = False
        for child in numbering:
            if local(child.tag) == "num":
                seen_num = True
                num_ids.add(child.get(W + "numId"))
            elif local(child.tag) == "abstractNum" and seen_num:
                out.append("numbering.xml: abstractNum after num")
        abstract = {a.get(W + "abstractNumId") for a in numbering.iter(W + "abstractNum")}
        for n in numbering.iter(W + "num"):
            a = n.find(W + "abstractNumId")
            if a is None or a.get(W + "val") not in abstract:
                out.append(f"numbering.xml: num {n.get(W + 'numId')} names a missing abstractNum")
    doc_pr = collections.Counter()
    for n, t in trees.items():
        if not n.startswith("word/") or n.endswith(".rels"):
            continue
        rels = rel_ids.get(n, set())
        for e in t.iter():
            name = local(e.tag)
            for attr, value in e.attrib.items():
                if attr.startswith(R_NS) and value not in rels:
                    out.append(f"{n}: {name} names missing relationship {value}")
            if e.tag == WP + "docPr":
                doc_pr[e.get("id")] += 1
            if e.tag.startswith(W):
                if name in ORDER:
                    rank = ORDER[name]
                    last = -1
                    for c in e:
                        r = rank.get(local(c.tag))
                        if r is None:
                            continue
                        if r < last:
                            out.append(f"{n}: {name} child {local(c.tag)} out of schema order")
                            break
                        last = r
                if name == "tc":
                    blocks = [local(c.tag) for c in e if local(c.tag) in ("p", "tbl", "sdt", "customXml")]
                    if not blocks or blocks[-1] != "p":
                        out.append(f"{n}: table cell does not end with a paragraph")
                if name == "body":
                    kids = [local(c.tag) for c in e]
                    if "sectPr" in kids and kids[-1] != "sectPr":
                        out.append(f"{n}: body sectPr is not last")
                if name in ("pStyle", "rStyle", "tblStyle") and style_ids and e.get(W + "val") not in style_ids:
                    out.append(f"{n}: {name} {e.get(W + 'val')} is not a defined style")
                if name == "numId" and e.get(W + "val") not in num_ids and e.get(W + "val") != "0":
                    out.append(f"{n}: numId {e.get(W + 'val')} has no num")
    for i, k in doc_pr.items():
        if k > 1:
            out.append(f"duplicate wp:docPr id {i}")
    # One line per kind of problem, with a count.
    kinds = collections.Counter(re.sub(r"\d+", "#", p) for p in out)
    return [f"{k} (x{c})" if c > 1 else k for k, c in kinds.items()]


# ---------------------------------------------------------------- Word

def word_pids():
    out = subprocess.run(["tasklist", "/FI", "IMAGENAME eq WINWORD.EXE", "/FO", "CSV", "/NH"], capture_output=True, text=True).stdout
    return {int(line.split('","')[1]) for line in out.splitlines() if line.startswith('"WINWORD')}


class Word:
    def __init__(self):
        import pythoncom
        import win32com.client as wc
        pythoncom.CoInitialize()
        before = word_pids()
        self.app = wc.DispatchEx("Word.Application")
        self.app.Visible = False
        self.app.DisplayAlerts = 0
        mine = word_pids() - before
        self.pid = mine.pop() if len(mine) == 1 else None

    def kill(self):
        if self.pid:
            subprocess.run(["taskkill", "/F", "/PID", str(self.pid)], capture_output=True)

    def quit(self):
        try:
            self.app.Quit(0)
        except Exception:
            self.kill()


def retry(f, tries=40):
    for i in range(tries):
        try:
            return f()
        except Exception as e:
            if getattr(e, "hresult", None) in RPC_REJECTED and i < tries - 1:
                time.sleep(0.5)
                continue
            raise


def tables_of(container):
    out = []
    for i in range(1, container.Tables.Count + 1):
        t = container.Tables(i)
        out.append({"rows": t.Rows.Count})
        # The top-left corner of each cell of this table (not of a nested one), as row and cell index in the row: a merge shows
        # as fewer cells and later indices.
        out[-1]["cells"] = sorted([c.RowIndex, c.ColumnIndex] for c in t.Range.Cells if c.NestingLevel == t.NestingLevel)
        shaded = 0
        for c in t.Range.Cells:
            if c.Shading.BackgroundPatternColor not in (-16777216, 16777215):
                shaded += 1
        out[-1]["shaded"] = shaded
        for c in t.Range.Cells:
            if c.Tables.Count:
                out.extend(tables_of(c))
    return out


def paragraph_starting(doc, prefix):
    """The first body paragraph whose text starts with `prefix` (normalized), or None."""
    want = norm(prefix)
    for i in range(1, doc.Paragraphs.Count + 1):
        p = doc.Paragraphs(i)
        if norm(p.Range.Text).startswith(want):
            return p
    return None


def read_review(doc, exp):
    """What the review-tool steps asked for, as Word reads it: highlight colours, paragraph styles, indents, tracking."""
    rec = {}
    if "highlights" in exp:
        found = []
        for text, _ in exp["highlights"]:
            rng = doc.Content
            hit = rng.Find.Execute(FindText=text, MatchCase=True, Forward=True, Wrap=0)
            found.append([text, rng.HighlightColorIndex if hit else None])
        rec["highlights"] = found
    if "paragraph_styles" in exp:
        found = []
        for prefix, builtin in exp["paragraph_styles"]:
            p = paragraph_starting(doc, prefix)
            found.append([prefix, p.Style.NameLocal if p is not None else None, doc.Styles(builtin).NameLocal])
        rec["paragraph_styles"] = found
    if "left_indents" in exp:
        rec["left_indents"] = [[prefix, (lambda p: round(p.LeftIndent, 1) if p is not None else None)(paragraph_starting(doc, prefix))] for prefix, _ in exp["left_indents"]]
    if "track_revisions" in exp:
        rec["track_revisions"] = bool(doc.TrackRevisions)
        rec["revisions"] = doc.Revisions.Count
    if "comments" in exp:
        rec["comments"] = [{"author": c.Author, "initials": c.Initial, "text": c.Range.Text, "scope": c.Scope.Text} for c in doc.Comments]
    if "toc" in exp:
        # The table as saved, then as Word's Update Field (F9) rebuilds it; the update is undone before the layout is read.
        toc = {"count": doc.TablesOfContents.Count}
        if doc.TablesOfContents.Count:
            t = doc.TablesOfContents(1)
            toc["code"] = " ".join(t.Range.Fields(1).Code.Text.split())
            toc["stored"] = [line for line in t.Range.Text.split("\r") if line]
            t.Update()
            toc["updated"] = [line for line in doc.TablesOfContents(1).Range.Text.split("\r") if line]
            doc.Undo(1)
        rec["toc"] = toc
    if "paragraph_borders" in exp:
        # wdBorderTop -1, wdBorderLeft -2, wdBorderBottom -3, wdBorderRight -4; a side draws when its line style is not none.
        sides = [("top", -1), ("left", -2), ("bottom", -3), ("right", -4)]
        found = []
        for prefix, _ in exp["paragraph_borders"]:
            p = paragraph_starting(doc, prefix)
            found.append([prefix, None if p is None else [name for name, k in sides if p.Borders(k).LineStyle != 0]])
        rec["paragraph_borders"] = found
    if "paragraph_shading" in exp:
        rec["paragraph_shading"] = [[prefix, (lambda p: p.Shading.BackgroundPatternColor if p is not None else None)(paragraph_starting(doc, prefix))] for prefix, _ in exp["paragraph_shading"]]
    if "text_shading" in exp or "text_borders" in exp:
        def found_range(text):
            rng = doc.Content
            return rng if rng.Find.Execute(FindText=text, MatchCase=True, Forward=True, Wrap=0) else None
        if "text_shading" in exp:
            rec["text_shading"] = [[text, (lambda r: r.Font.Shading.BackgroundPatternColor if r is not None else None)(found_range(text))] for text, _ in exp["text_shading"]]
        if "text_borders" in exp:
            # The character box: Font.Borders(1) (top) is on for each of Word's box sides.
            rec["text_borders"] = [[text, (lambda r: r.Font.Borders(1).LineStyle != 0 if r is not None else None)(found_range(text))] for text, _ in exp["text_borders"]]
    if "hyperlinks" in exp:
        rec["hyperlinks"] = [[h.TextToDisplay, h.Address, h.ScreenTip or ""] for h in doc.Hyperlinks]
    if "painter" in exp:
        rec["painter"] = [read_painter(doc, case) for case in exp["painter"]]
    if "font_box" in exp:
        rec["font_box"] = [read_font_box(doc, case) for case in exp["font_box"]]
    if "list_buttons" in exp:
        rec["list_buttons"] = [read_list_button(doc, case) for case in exp["list_buttons"]]
    if "multilevel" in exp:
        rec["multilevel"] = [read_multilevel(doc, case) for case in exp["multilevel"]]
    if "list_indent" in exp:
        rec["list_indent"] = [read_list_indent(doc, case) for case in exp["list_indent"]]
    return rec


def level_props(doc, text):
    """A multilevel list item as Word shows it: the number, the level, and the left and first-line indents (pt)."""
    p = paragraph_starting(doc, text)
    f = p.Range.ListFormat
    return [f.ListString, f.ListLevelNumber, round(p.Format.LeftIndent, 1), round(p.Format.FirstLineIndent, 1)]


def read_multilevel(doc, case):
    """Word's 다단계 목록 gallery entry on the twins (as the gallery applies it: a new list, `ApplyListTemplateWithLevel`), then
    목록 수준 변경 (`ListLevelNumber`) to the case's levels; the product's items and the twins as Word shows them. Undone."""
    first, last = paragraph_starting(doc, case["word"][0]), paragraph_starting(doc, case["word"][-1])
    template = doc.Application.ListGalleries(3).ListTemplates(case["entry"])
    doc.Range(first.Range.Start, last.Range.End).ListFormat.ApplyListTemplateWithLevel(
        ListTemplate=template, ContinuePreviousList=False, ApplyTo=0, DefaultListBehavior=2)
    moved = 0
    for text, level in zip(case["word"], case["levels"]):
        if level:
            paragraph_starting(doc, text).Range.ListFormat.ListLevelNumber = level + 1
            moved += 1
    got = [[level_props(doc, text) for text in case["product"]], [level_props(doc, text) for text in case["word"]]]
    doc.Undo(1 + moved)
    return got


def read_list_indent(doc, case):
    """Word's 다단계 목록 entry on the twins (as `read_multilevel`), then Word's 들여쓰기 늘림/줄임 buttons (`ExecuteMso`) at the
    start of the case's items in order (a button that is off does nothing); the product's items and the twins as Word shows
    them. Everything done here is undone."""
    first, last = paragraph_starting(doc, case["word"][0]), paragraph_starting(doc, case["word"][-1])
    template = doc.Application.ListGalleries(3).ListTemplates(case["entry"])
    doc.Range(first.Range.Start, last.Range.End).ListFormat.ApplyListTemplateWithLevel(
        ListTemplate=template, ContinuePreviousList=False, ApplyTo=0, DefaultListBehavior=2)
    for item, step in case["steps"]:
        p = paragraph_starting(doc, case["word"][item])
        doc.Range(p.Range.Start, p.Range.Start).Select()
        try:
            retry(lambda: doc.Application.CommandBars.ExecuteMso("IndentIncrease" if step > 0 else "IndentDecrease"))
        except pythoncom.com_error:
            pass
    got = [[level_props(doc, text) for text in case["product"]], [level_props(doc, text) for text in case["word"]]]
    for _ in range(1 + len(case["steps"])):
        if not doc.Undo(1):
            break
    return got


def read_list_button(doc, case):
    """Word's own ribbon button (`ExecuteMso`) at the start of the twin, then the list of the product's paragraph and of the
    twin as Word numbers them. The button is undone."""
    product, twin, mso = case
    p = paragraph_starting(doc, twin)
    doc.Range(p.Range.Start, p.Range.Start).Select()
    retry(lambda: doc.Application.CommandBars.ExecuteMso(mso))
    got = [list_props(doc, [product]), list_props(doc, [twin])]
    doc.Undo(1)
    return got


def font_faces(doc, text):
    """The faces Word gives the paragraph's first Hangul character and first Latin letter: Name, NameAscii, NameFarEast,
    NameOther."""
    p = paragraph_starting(doc, text)
    start = p.Range.Start
    out = []
    for ch in ("가", "A"):
        r = doc.Range(start + text.index(ch, 1), start + text.index(ch, 1) + 1)
        out.append([ch, r.Font.Name, r.Font.NameAscii, r.Font.NameFarEast, r.Font.NameOther])
    return out


def read_font_box(doc, case):
    """Word's 글꼴 box (`Font.Name` on the selection) on the twin's text, font after font, then the faces of both paragraphs.
    The edits are undone."""
    p = paragraph_starting(doc, case["word"])
    for font in case["fonts"]:
        doc.Range(p.Range.Start, p.Range.End - 1).Select()
        retry(lambda: setattr(doc.Windows(1).Selection.Font, "Name", font))
    got = [font_faces(doc, case["product"]), font_faces(doc, case["word"])]
    doc.Undo(len(case["fonts"]))
    return got


def painter_range(doc, spec):
    """The range of [paragraph text, start, end]: a caret, characters, or the whole paragraph with its mark when the range
    covers all of its text."""
    text, start, end = spec
    p = paragraph_starting(doc, text)
    whole = p.Range
    if start == 0 and end >= len(text):
        return whole
    return doc.Range(whole.Start + start, whole.Start + end)


def painter_props(doc, spec, chars):
    """What Word reads of a painted paragraph: its style and paragraph formatting, and the character formatting of `chars`
    and of its first character."""
    p = paragraph_starting(doc, spec[0])
    f = p.Format
    para = [p.Style.NameLocal, f.Alignment, round(f.SpaceBefore, 1), round(f.SpaceAfter, 1), round(f.LeftIndent, 1),
            round(f.FirstLineIndent, 1), p.Range.ListFormat.ListType]
    def font(r):
        return [r.Font.Name, r.Font.Size, r.Font.Bold, r.Font.Italic, r.Font.Color, r.Font.Underline, r.HighlightColorIndex]
    start = p.Range.Start
    return [para, font(doc.Range(start + chars[0], start + chars[1])), font(doc.Range(start, start + 1))]


def list_props(doc, spec):
    """The list of a painted paragraph as Word numbers it: type, level, and the number it shows (`ListValue`), which is 3
    when it numbers on from a two-item list and 1 when it starts a list of its own."""
    f = paragraph_starting(doc, spec[0]).Range.ListFormat
    return [f.ListType, f.ListLevelNumber, f.ListValue]


def read_painter(doc, case):
    """Word's own 서식 복사 from the source (or `word_source`, a twin list) onto the twin of the product's target, then both
    as Word reads them, with their list numbers when `lists` is set. The paste is undone so that the layout is read from
    the saved document."""
    painter_range(doc, case.get("word_source", case["source"])).Select()
    retry(lambda: doc.Windows(1).Selection.CopyFormat())
    painter_range(doc, case["word"]).Select()
    retry(lambda: doc.Windows(1).Selection.PasteFormat())
    got = [painter_props(doc, case["product"], case["word_chars"]), painter_props(doc, case["word"], case["word_chars"])]
    if case.get("lists"):
        got = [got[0] + [list_props(doc, case["product"])], got[1] + [list_props(doc, case["word"])]]
    doc.Undo(1)
    return got


def roman_lower(n):
    """Word's lower-case Roman numeral of `n`: the number of an endnote reference."""
    out = ""
    for value, digits in ((1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"),
                          (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")):
        while n >= value:
            out += digits
            n -= value
    return out


def read(doc, pdf, exp=None):
    content = doc.Content
    content.TextRetrievalMode.IncludeFieldCodes = False
    # A footnote or endnote reference is chr(2) in Word's text; the product shows its number, 1, 2, ... for a footnote and
    # i, ii, ... for an endnote (record 430).
    kinds = sorted([(doc.Footnotes(i).Reference.Start, "f") for i in range(1, doc.Footnotes.Count + 1)]
                   + [(doc.Endnotes(i).Reference.Start, "e") for i in range(1, doc.Endnotes.Count + 1)])
    kinds = iter([kind for _, kind in kinds])
    counts = collections.Counter()

    def mark(_):
        kind = next(kinds, "f")
        counts[kind] += 1
        return str(counts[kind]) if kind == "f" else roman_lower(counts[kind])

    rec = {"text": norm(re.sub("\x02", mark, content.Text)), "pages": doc.ComputeStatistics(2)}
    rec["tables"] = tables_of(doc)
    rec["inline_shapes"] = doc.InlineShapes.Count
    rec["shapes"] = doc.Shapes.Count
    rec["list_paragraphs"] = doc.ListParagraphs.Count
    rec["footnotes"] = doc.Footnotes.Count
    # Each note's text and the text of its paragraph before its reference.
    notes = []
    for i in range(1, doc.Footnotes.Count + 1):
        f = doc.Footnotes(i)
        start = f.Reference.Paragraphs(1).Range.Start
        notes.append({"text": norm(f.Range.Text), "before": norm(doc.Range(start, f.Reference.Start).Text)})
    rec["footnote_list"] = notes
    rec["endnotes"] = doc.Endnotes.Count
    notes = []
    for i in range(1, doc.Endnotes.Count + 1):
        e = doc.Endnotes(i)
        start = e.Reference.Paragraphs(1).Range.Start
        notes.append({"text": norm(e.Range.Text), "before": norm(doc.Range(start, e.Reference.Start).Text)})
    rec["endnote_list"] = notes
    secs = []
    for i in range(1, doc.Sections.Count + 1):
        s = doc.Sections(i)
        ps = s.PageSetup
        secs.append({"columns": ps.TextColumns.Count, "landscape": ps.Orientation == 1, "width_mm": round(ps.PageWidth / 72 * 25.4, 1), "height_mm": round(ps.PageHeight / 72 * 25.4, 1),
                     "header": norm(s.Headers(1).Range.Text), "footer_fields": s.Footers(1).Range.Fields.Count,
                     "footer_codes": [f.Code.Text.strip() for f in s.Footers(1).Range.Fields]})
    rec["sections"] = secs
    rec.update(read_review(doc, exp or {}))
    doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False)
    return rec


def measure(word, path, pdf, exp=None):
    timer = threading.Timer(LIMIT, word.kill)
    timer.start()
    doc = None
    try:
        doc = retry(lambda: word.app.Documents.Open(FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False,
                                                    Visible=False, OpenAndRepair=False, NoEncodingDialog=True))
        rec = {"opened": True}
        rec.update(retry(lambda: read(doc, pdf, exp)))
        return rec
    except Exception as e:
        return {"opened": False, "error": str(e)[:300], "hang": not timer.is_alive()}
    finally:
        timer.cancel()
        if doc is not None:
            try:
                doc.Close(False)
            except Exception:
                pass


def pdf_lines(pdf):
    import pymupdf
    pages = []
    with pymupdf.open(pdf) as d:
        for page in d:
            spans = []
            for block in page.get_text("dict")["blocks"]:
                for line in block.get("lines", []):
                    for s in line["spans"]:
                        if s["text"].strip():
                            spans.append((s["origin"][1], s["bbox"][0], s["text"]))
            spans.sort()
            lines = []
            for y, x, t in spans:
                if lines and abs(y - lines[-1][0]) <= 1.0:
                    lines[-1][1].append((x, t))
                else:
                    lines.append([y, [(x, t)]])
            pages.append([" ".join(t for _, t in sorted(parts)) for _, parts in lines])
    return pages


# ---------------------------------------------------------------- compare

MARKERS = "•·▪◦■□○●‐-–※"


def key(line):
    t = norm(line).lstrip(MARKERS)
    t = re.sub(r"^(\(?\d+[.)]|[a-z][.)]|[ivx]+[.)])", "", t)  # list numbers
    return t[:8]


def compare(product, word):
    fails = []
    if not product.get("saved"):
        return [("open", f"product save failed: {product.get('save_error', '')[:120]}")]
    if not word["opened"]:
        return [("open", f"Word: {word.get('error', '')[:160]}")]
    model = product["model"]
    reopen = product.get("reopen")
    if reopen is None:
        fails.append(("open", f"product cannot reopen its save: {product.get('reopen_error', '')[:120]}"))
    p_text, w_text = norm(model["text"]), word["text"]
    lost = collections.Counter(p_text) - collections.Counter(w_text)
    lost["/"] = 0
    lost = +lost
    if lost:
        fails.append(("lost", f"{sum(lost.values())} chars of the product text not in Word: {''.join(c for c, _ in lost.most_common(15))}"))
    extra = collections.Counter(w_text) - collections.Counter(p_text)
    extra["/"] = max(0, extra["/"] - word["inline_shapes"] - word["shapes"])
    extra = +extra
    if extra:
        fails.append(("lost", f"{sum(extra.values())} chars in Word not in the product: {''.join(c for c, _ in extra.most_common(15))}"))
    if reopen is not None and norm(reopen["text"]) != p_text:
        fails.append(("lost", "the product's reopen of its save has other text"))
    if reopen is not None and (reopen["tables"] != model["tables"] or len(reopen["sections"]) != len(model["sections"])):
        fails.append(("structure", "the product's reopen of its save has other tables or sections"))
    pt, wt = model["tables"], word["tables"]
    if [t["rows"] for t in pt] != [t["rows"] for t in wt]:
        fails.append(("structure", f"table rows product {[t['rows'] for t in pt]} Word {[t['rows'] for t in wt]}"))
    for i, (a, b) in enumerate(zip(pt, wt)):
        if "cells" in a and a["cells"] != b["cells"]:
            fails.append(("structure", f"table {i} cells product {len(a['cells'])} Word {len(b['cells'])} (merged cells differ)"))
    w_shaded = sum(t["shaded"] for t in wt)
    if model["shaded_cells"] != w_shaded:
        fails.append(("structure", f"shaded cells product {model['shaded_cells']} Word {w_shaded}"))
    if model["images"] != word["inline_shapes"] + word["shapes"]:
        fails.append(("structure", f"pictures product {model['images']} Word {word['inline_shapes']}+{word['shapes']}"))
    if model["list_paragraphs"] != word["list_paragraphs"]:
        fails.append(("structure", f"list paragraphs product {model['list_paragraphs']} Word {word['list_paragraphs']}"))
    ps, ws = model["sections"], word["sections"]
    if len(ps) != len(ws):
        fails.append(("structure", f"sections product {len(ps)} Word {len(ws)}"))
    for i, (a, b) in enumerate(zip(ps, ws)):
        for k in ("columns", "landscape"):
            if a[k] != b[k]:
                fails.append(("structure", f"section {i} {k} product {a[k]} Word {b[k]}"))
        if abs(a["width_mm"] - b["width_mm"]) > 0.5 or abs(a["height_mm"] - b["height_mm"]) > 0.5:
            fails.append(("structure", f"section {i} page product {a['width_mm']:.0f}x{a['height_mm']:.0f} Word {b['width_mm']}x{b['height_mm']}"))
    # What the steps asked for, which an accepted or refused step may not have given.
    exp = product.get("expect", {})
    if "columns" in exp and ws and ws[0]["columns"] != exp["columns"]:
        fails.append(("structure", f"asked for {exp['columns']} columns; Word shows {ws[0]['columns']} (product model {ps[0]['columns']})"))
    if "sections" in exp and len(ws) != exp["sections"]:
        fails.append(("structure", f"asked for {exp['sections']} sections; Word shows {len(ws)}"))
    if "landscape" in exp and [s["landscape"] for s in ws] != exp["landscape"]:
        fails.append(("structure", f"asked for landscape {exp['landscape']}; Word shows {[s['landscape'] for s in ws]}"))
    if "section_headers" in exp and [s["header"] for s in ws] != [norm(h) for h in exp["section_headers"]]:
        fails.append(("structure", f"asked for section headers {exp['section_headers']}; Word shows {[s['header'] for s in ws]}"))
    if "header_text" in exp and ws and norm(exp["header_text"]) not in ws[0]["header"]:
        fails.append(("structure", "asked for a header; Word shows none"))
    if exp.get("footer_page_numbers") and ws and ws[0]["footer_fields"] == 0:
        fails.append(("structure", "asked for page numbers; Word's footer has no field"))
    if "footer_fields" in exp and ws and ws[0]["footer_codes"] != exp["footer_fields"]:
        fails.append(("structure", f"asked for footer fields {exp['footer_fields']}; Word shows {ws[0]['footer_codes']}"))
    if "footnotes" in exp and word["footnotes"] != exp["footnotes"]:
        fails.append(("structure", f"asked for {exp['footnotes']} footnotes; Word shows {word['footnotes']}"))
    if "footnote_list" in exp:
        want = [{"text": norm(n["text"]), "before": norm(n["before"])} for n in exp["footnote_list"]]
        if word["footnote_list"] != want:
            fails.append(("structure", f"asked for notes {want}; Word shows {word['footnote_list']}"))
    if "endnotes" in exp and word["endnotes"] != exp["endnotes"]:
        fails.append(("structure", f"asked for {exp['endnotes']} endnotes; Word shows {word['endnotes']}"))
    if "endnote_list" in exp:
        want = [{"text": norm(n["text"]), "before": norm(n["before"])} for n in exp["endnote_list"]]
        if word["endnote_list"] != want:
            fails.append(("structure", f"asked for endnotes {want}; Word shows {word['endnote_list']}"))
    if "highlights" in exp:
        for (text, want), (_, got) in zip(exp["highlights"], word.get("highlights", [])):
            if got != want:
                fails.append(("structure", f"asked for highlight {want} on '{text}'; Word shows {got}"))
    if "paragraph_styles" in exp:
        for prefix, got, want in word.get("paragraph_styles", []):
            if got != want:
                fails.append(("structure", f"asked for style '{want}' on '{prefix}'; Word shows {got}"))
    if "left_indents" in exp:
        for (prefix, want), (_, got) in zip(exp["left_indents"], word.get("left_indents", [])):
            if got is None or abs(got - want) > 0.5:
                fails.append(("structure", f"asked for left indent {want} pt on '{prefix}'; Word shows {got}"))
    if "track_revisions" in exp and word.get("track_revisions") != exp["track_revisions"]:
        fails.append(("structure", f"asked for track changes {exp['track_revisions']}; Word shows {word.get('track_revisions')}"))
    if "revisions" in exp and word.get("revisions") != exp["revisions"]:
        fails.append(("structure", f"asked for {exp['revisions']} revisions; Word shows {word.get('revisions')}"))
    if "comments" in exp:
        want = [{k: norm(v) for k, v in c.items()} for c in exp["comments"]]
        got = [{k: norm(v) for k, v in c.items()} for c in word.get("comments", [])]
        if got != want:
            fails.append(("structure", f"asked for comments {want}; Word shows {got}"))
    if "toc" in exp:
        toc = word.get("toc", {})
        if toc.get("count") != 1:
            fails.append(("structure", f"asked for a table of contents; Word shows {toc.get('count')}"))
        else:
            if toc.get("code") != exp["toc"]["code"]:
                fails.append(("structure", f"asked for field code {exp['toc']['code']}; Word shows {toc.get('code')}"))
            entries = [line.split("\t")[0] for line in toc.get("stored", [])]
            if entries != exp["toc"]["entries"]:
                fails.append(("structure", f"asked for entries {exp['toc']['entries']}; Word reads {entries}"))
            if toc.get("stored") != toc.get("updated"):
                fails.append(("structure", f"Word's update gives {toc.get('updated')}; the saved table holds {toc.get('stored')}"))
    for field in ("paragraph_borders", "paragraph_shading", "text_shading", "text_borders"):
        if field in exp:
            for (prefix, want), (_, got) in zip(exp[field], word.get(field, [])):
                if got != want:
                    fails.append(("structure", f"asked for {field} {want} on '{prefix}'; Word shows {got}"))
    if "multilevel" in exp:
        for case, (product_items, word_items) in zip(exp["multilevel"], word.get("multilevel", [])):
            if product_items != word_items:
                fails.append(("structure", f"다단계 목록 {case['entry']}: product {product_items}; Word's gallery {word_items}"))
    if "list_indent" in exp:
        for case, (product_items, word_items) in zip(exp["list_indent"], word.get("list_indent", [])):
            if product_items != word_items:
                fails.append(("structure", f"들여쓰기 {case['steps']} on entry {case['entry']}: product {product_items}; Word's buttons {word_items}"))
    if "list_buttons" in exp:
        for case, (product_list, word_list) in zip(exp["list_buttons"], word.get("list_buttons", [])):
            if product_list != word_list:
                fails.append(("structure", f"{case[2]} on {case[0]}: product {product_list}; Word's button {word_list}"))
    if "font_box" in exp:
        for case, (product_faces, word_faces) in zip(exp["font_box"], word.get("font_box", [])):
            if product_faces != word_faces:
                fails.append(("structure", f"글꼴 {case['fonts']}: product {product_faces}; Word's box {word_faces}"))
    if "painter" in exp:
        for case, (product_props, word_props) in zip(exp["painter"], word.get("painter", [])):
            if product_props != word_props:
                fails.append(("structure", f"서식 복사 {case['source']} -> {case['product']}: product {product_props}; Word's painter {word_props}"))
    if "hyperlinks" in exp:
        want = [[norm(t), a, norm(tip)] for t, a, tip in exp["hyperlinks"]]
        got = [[norm(t), a, norm(tip)] for t, a, tip in word.get("hyperlinks", [])]
        if got != want:
            fails.append(("structure", f"asked for links {want}; Word shows {got}"))
    # Layout: page count, then line starts in order.
    pp, wp = product.get("pages"), word["pages"]
    if pp != wp:
        fails.append(("layout", f"pages product {pp} Word {wp}"))
    pl, wl = product.get("page_lines", []), word.get("page_lines", [])
    pk = [(i, key(l)) for i, page in enumerate(pl) for l in page if key(l)]
    wk = [(i, key(l)) for i, page in enumerate(wl) for l in page if key(l)]
    sm = difflib.SequenceMatcher(None, [k for _, k in pk], [k for _, k in wk], autojunk=False)
    matched = sum(b.size for b in sm.get_matching_blocks())
    moved = 0
    first = None
    for blk in sm.get_matching_blocks():
        for j in range(blk.size):
            a, b = pk[blk.a + j], wk[blk.b + j]
            if a[0] != b[0]:
                moved += 1
                first = first if first is not None else (a[0] + 1, b[0] + 1, a[1])
    unmatched = max(len(pk), len(wk)) - matched
    if unmatched or moved:
        where = f"; first on another page: product p{first[0]} Word p{first[1]} '{first[2]}'" if first else ""
        fails.append(("layout", f"lines product {len(pk)} Word {len(wk)}: {unmatched} line starts differ, {moved} on another page{where}"))
    return fails


def main():
    args = sys.argv[1:]
    only = None
    if "--only" in args:
        i = args.index("--only")
        only = args[i + 1].split(",")
        del args[i:i + 2]
    directory = os.path.abspath(args[0])
    names = sorted(n[:-5] for n in os.listdir(directory) if n.endswith(".json") and n != "word.json" and (not only or n[:2] in only))
    results = {}
    word = Word()
    try:
        for name in names:
            product = json.load(open(os.path.join(directory, name + ".json"), encoding="utf-8"))
            path = os.path.join(directory, name + ".docx")
            rec = {"package": validate(path) if os.path.exists(path) else ["no file"]}
            if os.path.exists(path):
                pdf = os.path.join(directory, name + ".pdf")
                w = measure(word, path, pdf, product.get("expect", {}))
                if not w["opened"]:
                    word.quit()
                    word = Word()
                elif os.path.exists(pdf):
                    w["page_lines"] = pdf_lines(pdf)
            else:
                w = {"opened": False, "error": "no file"}
            rec["word"] = w
            fails = [("package", p) for p in rec["package"]] + compare(product, w)
            rec["fails"] = fails
            rec["refused"] = [f"{s['step']}: {s['error'][:90]}" for s in product["steps"] if not s["ok"]]
            results[name] = rec
    finally:
        word.quit()
    with open(os.path.join(directory, "word.json"), "w", encoding="utf-8") as f:
        json.dump(results, f, ensure_ascii=False, indent=1)
    rows = sorted(((RANK[c], n, c, d) for n, r in results.items() for c, d in r["fails"]), key=lambda x: (x[0], x[1]))
    counts = collections.Counter(c for _, _, c, _ in rows)
    print("class counts: " + ", ".join(f"{c} {counts.get(c, 0)}" for c in RANK))
    print(f"{'doc':<24} {'class':<10} detail")
    for _, n, c, d in rows:
        print(f"{n:<24} {c:<10} {d[:150]}")
    refused = [(n, s) for n, r in results.items() for s in r["refused"]]
    if refused:
        print("refused steps:")
        for n, s in refused:
            print(f"{n:<24} {s}")
    ok = [n for n, r in results.items() if not r["fails"]]
    print("no failure: " + (", ".join(ok) or "-"))


if __name__ == "__main__":
    main()
