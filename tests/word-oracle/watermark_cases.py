"""Word oracle: the text watermark (`v:textpath`): its font and its shape in the box, record 377. Results: word-layout-model.md
§4.31 (F1-F6 and R1 failed: Arial always; the turned watermark's place is open).

vml_cases.py `wm_horiz` (`font-family:&quot;Calibri&quot;`) and `wm_font` (`&quot;Times New Roman&quot;`), and the Word-made
watermark of the corpus file oxmlsdk__Strict01 (`&quot;Calibri&quot;`), all come out of Word's PDF in Arial: each glyph's ink
width over its Arial ink width (at the drawn cap height) is one constant per string (1.201, 1.233, 0.527), while over Calibri
or Times New Roman it varies by glyph (1.27-1.59). These cases change one thing, the quotes around the family name.

Hypotheses (written before measuring):
  F1  Word looks the family name up with its quotes, does not find it and falls back to Arial; without quotes it draws the
      named font (Calibri, Times New Roman).
  F2  (after F1 failed) the watermark takes the document's default font (Arial in vml_cases.py), not the textpath's family:
      with the default font Calibri it is Calibri.
  F3  a family Word cannot confuse with Arial (Courier New, monospaced) in the textpath is drawn as itself.
  F4  a watermark Word itself makes (Shapes.AddTextEffect with Courier New, then saved) is drawn in its font.
  F5  (after F1-F4 failed: every PDF is Arial) Word's XPS export draws the same documents in the textpath's font, so Arial is
      a quirk of the PDF export only.
  F6  (after F5 failed: XPS paths are Arial too) Word's page picture for the screen (Pages(1).EnhMetaFileBits) names the
      textpath's font.

Geometry, in Arial (written before measuring the g_ cases; G1 fitted on vml_cases.py wm_horiz and wm_font):
  G1  the string is laid out in Arial at the size of the box's height with Arial's advances; the advance run (first pen position
      to last advance end) is stretched to the box's width; the baseline is the box's bottom less Arial's descent (0.212 h).
  G2  lowercase letters and descenders keep G1's baseline and size: the frame comes from the font, not from the ink (g_lower).
  G3  a narrower box only narrows the horizontal stretch (g_narrow).
  G4  `trim="t" fitpath="t"` (Word's Shapes.AddTextEffect writes them) stretches the ink box of the string, not its advance
      run and font frame, to the shape box (g_trim).
  G5  `rotation` turns G1's glyphs about the box's centre (vml_cases.py wm_diag).
  R1  (after G5: wm_diag is right in x but every glyph 2.97 pt lower in Word) Word turns about a point off the box's centre, fixed in
      the box's frame and in proportion to its height: centre + (0.0272 h, 0.0113 h) (the offset that gives wm_diag's shift). So
      the 468 x 117 pt DRAFT box turned 315 is 2.63 pt lower (x 0.0), turned 45 is 1.87 pt right and 1.86 pt higher (r315, r45).

Usage (Windows, Word installed; python -I):
  watermark_cases.py run DIR [CASE...]   write the cases, open each in a new Word, export a PDF and read it (vml_cases.py)
  watermark_cases.py com DIR             F4: let Word make the watermark (vml_com_courier.docx/.pdf)
  watermark_cases.py xps DIR CASE...     F5: export the cases' DOCX files of DIR as XPS and list the fonts and paths in them
  watermark_cases.py emf DIR CASE...     F6: save page 1's picture (EMF) of each case and list the fonts it creates
  watermark_cases.py fit DIR             fit each case's glyph ink widths to Arial and to the named font
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import vml_cases as VC  # noqa: E402

CASES = {
    "q_calibri": ("header", VC.watermark("DRAFT", VC.WM_HORIZ, font="&quot;Calibri&quot;")),
    "u_calibri": ("header", VC.watermark("DRAFT", VC.WM_HORIZ, font="Calibri")),
    "q_times": ("header", VC.watermark("SAMPLE", VC.WM_HORIZ, font="&quot;Times New Roman&quot;")),
    "u_times": ("header", VC.watermark("SAMPLE", VC.WM_HORIZ, font="Times New Roman")),
    "doc_calibri": ("header", VC.watermark("SAMPLE", VC.WM_HORIZ, font="&quot;Times New Roman&quot;"), {"font": "Calibri"}),
    "q_courier": ("header", VC.watermark("DRAFT", VC.WM_HORIZ, font="&quot;Courier New&quot;")),
    "g_lower": ("header", VC.watermark("Draft copy", VC.WM_HORIZ)),
    "g_narrow": ("header", VC.watermark("DRAFT", VC.WM_HORIZ.replace("width:468pt", "width:234pt"))),
    "g_trim": ("header", VC.watermark("DRAFT", VC.WM_HORIZ).replace('font-size:1pt"', 'font-size:1pt" trim="t" fitpath="t"')),
    "r315": ("header", VC.watermark("DRAFT", VC.WM_HORIZ.replace("height:117pt;", "height:117pt;rotation:315;"))),
    "r45": ("header", VC.watermark("DRAFT", VC.WM_HORIZ.replace("height:117pt;", "height:117pt;rotation:45;"))),
}
FONTS = {"q_calibri": "calibri", "u_calibri": "calibri", "q_times": "times", "u_times": "times", "doc_calibri": "calibri",
         "q_courier": "cour", "com_courier": "cour"}
TEXT = {"q_calibri": "DRAFT", "u_calibri": "DRAFT", "q_times": "SAMPLE", "u_times": "SAMPLE", "doc_calibri": "SAMPLE",
        "q_courier": "DRAFT", "com_courier": "DRAFT"}


def com_case(directory):
    """F4: a new document where Word adds the watermark (Shapes.AddTextEffect), saved as DOCX and exported as PDF."""
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    path = os.path.abspath(os.path.join(directory, "vml_com_courier.docx"))
    pythoncom.CoInitialize()
    try:
        word = wc.DispatchEx("Word.Application")  # our own instance; a running Word is not touched
        try:
            word.Visible = False
            word.DisplayAlerts = 0
            doc = VC.JB.retry(word.Documents.Add)
            try:
                doc.Content.Text = "Body text"
                header = doc.Sections(1).Headers(1)
                shape = VC.JB.retry(header.Shapes.AddTextEffect, 0, "DRAFT", "Courier New", 1, False, False, 0, 0)
                shape.Width, shape.Height = 468, 117
                VC.JB.retry(doc.SaveAs2, FileName=path, FileFormat=16)
                VC.JB.retry(doc.ExportAsFixedFormat, OutputFileName=path[:-5] + ".pdf", ExportFormat=17, OpenAfterExport=False)
            finally:
                VC.JB.retry(doc.Close, SaveChanges=0)
        finally:
            word.Quit(0)
    finally:
        pythoncom.CoUninitialize()


def xps(directory, cases):
    """F5: each case's DOCX (written by `run` or `com`) exported by Word as XPS; prints the fonts its pages use and the count of
    paths and glyph runs."""
    import re
    import zipfile
    import pythoncom
    import win32com.client as wc
    pythoncom.CoInitialize()
    try:
        for cid in cases:
            path = os.path.abspath(os.path.join(directory, f"vml_{cid}.docx"))
            word = wc.DispatchEx("Word.Application")  # our own instance per case; a running Word is not touched
            try:
                word.Visible = False
                word.DisplayAlerts = 0
                doc = VC.JB.retry(word.Documents.Open, FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False)
                try:
                    VC.JB.retry(doc.ExportAsFixedFormat, OutputFileName=path[:-5] + ".xps", ExportFormat=18, OpenAfterExport=False)
                finally:
                    VC.JB.retry(doc.Close, SaveChanges=0)
            finally:
                word.Quit(0)
            z = zipfile.ZipFile(path[:-5] + ".xps")
            fonts = sorted(n for n in z.namelist() if n.lower().endswith((".odttf", ".ttf")))
            page = next(n for n in z.namelist() if n.endswith(".fpage"))
            x = z.read(page).decode("utf-8", "replace")
            glyphs = re.findall(r'<Glyphs[^>]*FontUri="([^"]*)"[^>]*UnicodeString="([^"]*)"', x)
            print(cid, "fonts", fonts, "paths", x.count("<Path"), "glyph runs", [(u.rsplit("/", 1)[-1], t[:20]) for u, t in glyphs])
    finally:
        pythoncom.CoUninitialize()


def emf(directory, cases):
    """F6: page 1 as Word draws it on screen (`Pages(1).EnhMetaFileBits`), with the face names of its EMR_EXTCREATEFONTINDIRECTW
    records and the count of path records (EMR_BEGINPATH)."""
    import struct
    import pythoncom
    import win32com.client as wc
    pythoncom.CoInitialize()
    try:
        for cid in cases:
            path = os.path.abspath(os.path.join(directory, f"vml_{cid}.docx"))
            word = wc.DispatchEx("Word.Application")  # our own instance per case; a running Word is not touched
            try:
                word.Visible = False
                word.DisplayAlerts = 0
                doc = VC.JB.retry(word.Documents.Open, FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=True)
                try:
                    VC.JB.retry(doc.Repaginate)
                    data = bytes(VC.JB.retry(lambda: doc.ActiveWindow.Panes(1).Pages(1).EnhMetaFileBits))
                finally:
                    VC.JB.retry(doc.Close, SaveChanges=0)
            finally:
                word.Quit(0)
            with open(path[:-5] + ".emf", "wb") as f:
                f.write(data)
            faces, paths, at = [], 0, 0
            while at + 8 <= len(data):
                kind, size = struct.unpack_from("<II", data, at)
                if kind == 82:
                    faces.append(data[at + 40:at + 104].decode("utf-16-le").split("\0")[0])
                elif kind == 59:
                    paths += 1
                if size < 8:
                    break
                at += size
            print(cid, "emf bytes", len(data), "fonts", sorted(set(faces)), "paths", paths)
    finally:
        pythoncom.CoUninitialize()


def glyph_boxes(pdf):
    """The ink box of each filled path on page 1 (the watermark's glyphs: the cases draw nothing else), left to right."""
    import pymupdf
    page = pymupdf.open(pdf)[0]
    boxes = []
    for d in page.get_drawings():
        if d.get("fill"):
            r = d["rect"]
            boxes.append((r.x0, r.y0, r.x1, r.y1))
    return sorted(boxes)


def ink_widths(font, text):
    from fontTools.pens.boundsPen import BoundsPen
    from fontTools.ttLib import TTFont
    f = TTFont("C:/Windows/Fonts/" + font + ".ttf")
    cmap, glyphs = f.getBestCmap(), f.getGlyphSet()
    out = []
    for c in text:
        pen = BoundsPen(glyphs)
        glyphs[cmap[ord(c)]].draw(pen)
        out.append(pen.bounds[2] - pen.bounds[0])
    return out, f["OS/2"].sCapHeight


def fit(directory):
    for cid in list(CASES) + ["com_courier"]:
        pdf = os.path.join(directory, f"vml_{cid}.pdf")
        if not os.path.exists(pdf):
            continue
        boxes = glyph_boxes(pdf)
        cap = max(b[3] for b in boxes) - min(b[1] for b in boxes)
        print(cid, "glyphs", len(boxes), "x %.2f..%.2f" % (boxes[0][0], boxes[-1][2]))
        for font in ("arial", FONTS[cid]):
            widths, font_cap = ink_widths(font, TEXT[cid])
            ratios = [(b[2] - b[0]) / (w * cap / font_cap) for b, w in zip(boxes, widths)]
            print(f"  {font:8s} ratio {min(ratios):.3f}..{max(ratios):.3f}", [round(r, 3) for r in ratios])


if __name__ == "__main__":
    VC.CASES.clear()
    VC.CASES.update(CASES)
    if sys.argv[1] == "run":
        VC.run_cases(sys.argv[2], set(sys.argv[3:]) or None)
    elif sys.argv[1] == "com":
        com_case(sys.argv[2])
    elif sys.argv[1] == "emf":
        emf(sys.argv[2], sys.argv[3:])
    elif sys.argv[1] == "xps":
        xps(sys.argv[2], sys.argv[3:])
    else:
        fit(sys.argv[2])
