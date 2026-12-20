"""Word's placement of text frames in the body (`w:framePr`) and of drop caps (record 392, word-layout-model.md §4.29).

usage:
    python -I tests/word-oracle/body_frame_cases.py run OUT_DIR [CASE ...]   # one fresh hidden Word per case
    python -I tests/word-oracle/body_frame_cases.py show OUT_DIR

Each case is a Letter page (margins 1 in, column x 72-540), Calibri 11 (line 13.43 pt), single spacing, no paragraph spacing,
compatibility mode 15. The body is B01, the framed paragraph(s) (yellow shading, "Frame text"), a paragraph L of many words
(`a001 a002 ...`), B03 and B04, unless the case says otherwise. The default frame is `w:w="3720"` (186 pt), `w:hSpace="180"`
(9 pt), `w:wrap="around"`, `w:vAnchor="text"`, `w:hAnchor="margin"`, `w:x="1440"` (72 pt), `w:y="289"` (14.45 pt); each case
changes one thing. The result records the PDF's text lines (first span origin), fills and images, and Word's own frames
(`Document.Frames`: size, position, wrap) and the frame text's place (`Range.Information`).

Hypotheses, written before measuring (word-layout-model.md §4.29):
  B1 a framed paragraph leaves the flow; the next paragraph starts where it would have started.
  B2 horizontal: margin = left margin + x, page = x, text = column left + x; xAlign left/center/right aligns in the reference;
     inside is left and outside right on an odd page.
  B3 no hAnchor is page (ECMA default).
  B4 vertical text: frame top = where the framed paragraph would have started + y; y may be negative.
  B5 vertical margin = top margin + y, page = y; yAlign top/center/bottom aligns in the reference.
  B6 no vAnchor is page.
  B7 yAlign inline is y 0.
  B8 a frame fixed to the page also wraps the lines placed before it on that page.
  B9 width w; without w the paragraph's indents + its longest line; a long text breaks at the column width.
  B10 height: h alone is a minimum, hRule exact is h (the text is cut), hRule auto ignores h.
  B11 neighbouring framed paragraphs with the same properties are one frame; different properties, two frames.
  B12 the text starts at the frame's left + the paragraph's indents and breaks at the frame's width.
  B13 around, auto, tight, through and no wrap attribute wrap both sides as a square object, hSpace beside and vSpace above
      and below; notBeside keeps text above and below only; none does not wrap.
  B14 a side narrower than 18 pt takes no text (word-layout-model.md §4.16, mode 15).
  B15 a line whose first word fits no side moves below the frame (§4.28 frame_wide).
  B16 the framed paragraph's space before and after is inside the frame (text = frame top + space before); the space after
      the paragraph before and the space before the paragraph after meet as if the frame were not there.
  B17 a text frame that would run past the bottom moves up to end at the bottom margin.
  B18 a table after a frame starts below the frame (as below a header frame, §4.20).
  B19 a frame that is the last block stays in its place.
  D1 drop: the frame's left is the column's left, its top the top of the next paragraph's first line, its width the letter's;
     the next paragraph's first `lines` lines start at the frame's right + hSpace, the later lines at the column's left.
  D2 margin: the frame's right is the column's left; the next paragraph keeps its place.
  D3 the letter's baseline is set by the framed paragraph's own line spacing (exact) and w:position.
  D4 a drop cap Word makes itself (DropCap) writes the same properties.

Second round (after the first; the first round's narrow17/narrow19 gaps were not 17 and 19 pt, and table_after's table ended
above its frame):
  B14' beside a frame at x 520 (a left side of 17 pt) a paragraph of short words takes no text on the left; at x 560 (19 pt) it does.
  B18' a table right after a frame at y 0 starts below the frame.
  B20 no hAnchor is the margin (as no vAnchor is, first round v_none): in the second column a frame at x 0 is at the left margin.
  B21 hAnchor text is the column: in the second column a frame at x 0 is at the column's left.
  B16' the space after the paragraph before and the frame's own space before both apply: the frame stands at the place after the
      space after, and its text a space before lower.
  D5 a margin drop cap with hSpace stands hSpace left of the column: its right is the column's left minus hSpace.
  B22 a frame whose place is the foot of a full page stays on that page; the next paragraph starts the next page.
"""
import json
import os
import re
import sys
import zipfile

NS = ('xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
      'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"')
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
PG = ('<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" '
      'w:footer="720" w:gutter="0"/>')
FRAME = {"w": "3720", "hSpace": "180", "wrap": "around", "vAnchor": "text", "hAnchor": "margin", "x": "1440", "y": "289"}
SHADE = '<w:shd w:val="clear" w:color="auto" w:fill="FFFF00"/>'


def p(text, ppr=""):
    pp = f"<w:pPr>{ppr}</w:pPr>" if ppr else ""
    return f'<w:p>{pp}<w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>'


def frame(text="Frame text", extra="", **change):
    """A framed paragraph: the default frame with `change` (None drops an attribute), yellow shading, `extra` after the shading
    (spacing, indents)."""
    attrs = dict(FRAME)
    for key, value in change.items():
        if value is None:
            attrs.pop(key, None)
        else:
            attrs[key] = value
    a = " ".join(f'w:{k}="{v}"' for k, v in attrs.items())
    return f'<w:p><w:pPr><w:framePr {a}/>{SHADE}{extra}</w:pPr><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>'


L = p(" ".join(f"a{n:03}" for n in range(1, 161)))
WIDE = ("<w:p><w:r><w:t>" + "x" * 45 + "</w:t></w:r></w:p>")
TABLE = ('<w:tbl><w:tblPr><w:tblW w:w="9360" w:type="dxa"/><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="000000"/>'
         '<w:bottom w:val="single" w:sz="4" w:space="0" w:color="000000"/></w:tblBorders></w:tblPr><w:tblGrid><w:gridCol w:w="4680"/>'
         '<w:gridCol w:w="4680"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="4680" w:type="dxa"/></w:tcPr>' + p("T1A") +
         '</w:tc><w:tc><w:tcPr><w:tcW w:w="4680" w:type="dxa"/></w:tcPr>' + p("T1B") + "</w:tc></w:tr></w:tbl>")


LS = p(" ".join(["ii"] * 300))
COLS = '<w:cols w:num="2" w:space="720"/>'


def drop(letter="D", kind="drop", lines="3", hspace=None, size="112", line="844", position="-12", shade=False):
    """A drop cap paragraph as pandoc writes it (pandoc2__drop_cap): Cambria, exact line spacing, lowered."""
    h = f' w:hSpace="{hspace}"' if hspace else ""
    anchor = "page" if kind == "margin" else "text"
    rpr = f'<w:rFonts w:ascii="Cambria" w:hAnsi="Cambria"/><w:position w:val="{position}"/><w:sz w:val="{size}"/>'
    return (f'<w:p><w:pPr><w:keepNext/><w:framePr w:dropCap="{kind}" w:lines="{lines}"{h} w:wrap="around" w:vAnchor="text" '
            f'w:hAnchor="{anchor}"/>{SHADE if shade else ""}<w:spacing w:line="{line}" w:lineRule="exact"/><w:rPr>{rpr}</w:rPr></w:pPr>'
            f'<w:r><w:rPr>{rpr}</w:rPr><w:t>{letter}</w:t></w:r></w:p>')


def body(frames, pre=None, after=None):
    return (pre if pre is not None else [p("B01")]) + frames + (after if after is not None else [L, p("B03"), p("B04")])


CASES = {
    # B1, B2, B4: the default frame (left 144), and the horizontal references and alignments.
    "base": body([frame()]),
    "h_page": body([frame(hAnchor="page")]),
    "h_text": body([frame(hAnchor="text")]),
    "h_none": body([frame(hAnchor=None)]),
    "h_left": body([frame(x=None, xAlign="left")]),
    "h_center": body([frame(x=None, xAlign="center")]),
    "h_right": body([frame(x=None, xAlign="right")]),
    "h_page_center": body([frame(hAnchor="page", x=None, xAlign="center")]),
    "h_page_right": body([frame(hAnchor="page", x=None, xAlign="right")]),
    "h_inside": body([frame(x=None, xAlign="inside")]),
    "h_text_right": body([frame(hAnchor="text", x=None, xAlign="right")]),
    # B4-B8: vertical references and alignments.
    "v_text0": body([frame(y="0")]),
    "v_text_neg": body([frame(y="-1440")], pre=[p("B01"), p("B02"), p("B02b"), p("B02c"), p("B02d"), p("B02e"), p("B02f")]),
    "v_margin": body([frame(vAnchor="margin", y="1440")]),
    "v_page": body([frame(vAnchor="page", y="2880")]),
    "v_none": body([frame(vAnchor=None, y="2880")]),
    "v_margin_center": body([frame(vAnchor="margin", y=None, yAlign="center")]),
    "v_margin_bottom": body([frame(vAnchor="margin", y=None, yAlign="bottom")]),
    "v_page_top": body([frame(vAnchor="page", y=None, yAlign="top")]),
    "v_inline": body([frame(y=None, yAlign="inline")]),
    "v_page_late": body([frame(vAnchor="page", y="1728")], pre=[p("B01"), L]),
    # B9-B12: size and text.
    "w_auto": body([frame(w=None)]),
    "w_auto_long": body([frame(" ".join(f"f{n:02}" for n in range(1, 61)), w=None)]),
    "h_min": body([frame(h="1440")]),
    "h_exact": body([frame(h="1440", hRule="exact")]),
    "h_auto": body([frame(h="1440", hRule="auto")]),
    "h_exact_small": body([frame("Frame text one two three four five six seven eight nine ten eleven twelve thirteen fourteen",
                                 h="144", hRule="exact")]),
    "two_paras": body([frame(), frame("Frame two")]),
    "two_diff": body([frame(), frame("Frame two", x="5040")]),
    "indent": body([frame(extra='<w:ind w:left="360" w:right="360"/>')]),
    "long_text": body([frame("Frame text one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen")]),
    # B13-B15: wrapping.
    "wrap_auto": body([frame(wrap="auto")]),
    "wrap_tight": body([frame(wrap="tight")]),
    "wrap_through": body([frame(wrap="through")]),
    "wrap_absent": body([frame(wrap=None)]),
    "wrap_notbeside": body([frame(wrap="notBeside")]),
    "wrap_none": body([frame(wrap="none")]),
    "vspace": body([frame(vSpace="360", h="1440")]),
    "hspace0": body([frame(hSpace="0")]),
    "narrow17": body([frame(x="160")]),
    "narrow19": body([frame(x="200")]),
    "push": body([frame(x=None, xAlign="center")], after=[WIDE, p("B03"), p("B04")]),
    # B16-B19: the frame in the flow.
    "spacing": body([frame(extra='<w:spacing w:before="240" w:after="240"/>')]),
    "prev_after": body([frame()], pre=[p("B01", '<w:spacing w:after="240"/>')]),
    "next_before": body([frame()], after=[p(" ".join(f"a{n:03}" for n in range(1, 161)), '<w:spacing w:before="240"/>'), p("B03"), p("B04")]),
    "bottom_margin": body([frame(y="12960", h="1440", hRule="exact")]),
    "bottom_page": body([frame(y="14400", h="1440", hRule="exact")]),
    "table_after": body([frame()], after=[TABLE, p("B03"), p("B04")]),
    "last": body([frame()], after=[]),
    # D1-D4: drop caps.
    "drop3": body([drop()]),
    "drop3_shd": body([drop(shade=True)]),
    "margin3": body([drop(kind="margin")]),
    "margin3_shd": body([drop(kind="margin", shade=True)]),
    "drop2_hspace": body([drop("L", lines="2", hspace="720", size="71", line="551", position="-6")]),
    "drop_word": body([], after=[L, p("B03"), p("B04")]),
    "drop_word_margin": body([], after=[L, p("B03"), p("B04")]),
    # Second round.
    "gap17": body([frame(x="520")], after=[LS, p("B03"), p("B04")]),
    "gap19": body([frame(x="560")], after=[LS, p("B03"), p("B04")]),
    "table_after0": body([frame(y="0")], after=[TABLE, p("B03"), p("B04")]),
    "col2_none": body([frame(hAnchor=None, x="0", w="2000")], pre=[p("B01"), '<w:p><w:r><w:br w:type="column"/></w:r></w:p>']),
    "col2_text": body([frame(hAnchor="text", x="0", w="2000")], pre=[p("B01"), '<w:p><w:r><w:br w:type="column"/></w:r></w:p>']),
    "col2_margin": body([frame(hAnchor="margin", x="0", w="2000")], pre=[p("B01"), '<w:p><w:r><w:br w:type="column"/></w:r></w:p>']),
    "prev_after_own_before": body([frame(extra='<w:spacing w:before="240"/>')], pre=[p("B01", '<w:spacing w:after="240"/>')]),
    "margin3_hspace": body([drop(kind="margin", hspace="288", shade=True)]),
    "page_end": body([frame(y="0")], pre=[p(f"B{n:02}") for n in range(1, 49)]),
}
# Cases laid out in two columns.
TWO_COLUMNS = {"col2_none", "col2_text", "col2_margin"}
# Cases whose paragraph L Word turns into a drop cap (`Paragraph.DropCap`): position 1 wdDropNormal, 2 wdDropMargin.
WORD_DROPS = {"drop_word": 1, "drop_word_margin": 2}


def write(path, cid):
    cols = COLS if cid in TWO_COLUMNS else ""
    document = HEAD + f'<w:document {NS}><w:body>{"".join(CASES[cid])}<w:sectPr>{PG}{cols}</w:sectPr></w:body></w:document>'
    styles = HEAD + (f'<w:styles {NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Calibri" '
              'w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/><w:lang w:val="en-US"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr>'
              '<w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>'
              '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>')
    settings = HEAD + (f'<w:settings {NS}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" '
                       'w:val="15"/></w:compat></w:settings>')
    ct = "application/vnd.openxmlformats-officedocument.wordprocessingml"
    rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    rels = lambda b: HEAD + f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{b}</Relationships>'
    parts = {
        "[Content_Types].xml": HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" '
        'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>'
        f'<Override PartName="/word/document.xml" ContentType="{ct}.document.main+xml"/>'
        f'<Override PartName="/word/styles.xml" ContentType="{ct}.styles+xml"/>'
        f'<Override PartName="/word/settings.xml" ContentType="{ct}.settings+xml"/></Types>',
        "_rels/.rels": rels(f'<Relationship Id="rId1" Type="{rel}/officeDocument" Target="word/document.xml"/>'),
        "word/_rels/document.xml.rels": rels(f'<Relationship Id="rId1" Type="{rel}/styles" Target="styles.xml"/>'
                                             f'<Relationship Id="rId2" Type="{rel}/settings" Target="settings.xml"/>'),
        "word/document.xml": document,
        "word/styles.xml": styles,
        "word/settings.xml": settings,
    }
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, xml in parts.items():
            z.writestr(name, xml.encode("utf-8"))


def read_pdf(pdf):
    import pymupdf
    doc = pymupdf.open(pdf)
    fills, lines = [], []
    for number, page in enumerate(doc, 1):
        for d in page.get_drawings():
            r = d["rect"]
            fill = d.get("fill")
            if fill:
                fills.append([number, [round(r.x0, 2), round(r.y0, 2), round(r.x1, 2), round(r.y1, 2)],
                              "#%02X%02X%02X" % tuple(int(c * 255 + 0.5) for c in fill)])
        for block in page.get_text("dict")["blocks"]:
            for line in block.get("lines", []):
                spans = [s for s in line["spans"] if s["text"].strip()]
                if spans:
                    lines.append([number, round(spans[0]["origin"][0], 2), round(spans[0]["origin"][1], 2), round(spans[0]["size"], 1),
                                  "".join(s["text"] for s in line["spans"])[:24]])
    return {"pages": doc.page_count, "fills": fills, "lines": sorted(lines, key=lambda r: (r[0], r[2], r[1]))}


def word_frames(doc):
    out = []
    for f in doc.Frames:
        rng = f.Range
        out.append({
            "width": round(f.Width, 2), "height": round(f.Height, 2), "h_pos": round(f.HorizontalPosition, 2),
            "v_pos": round(f.VerticalPosition, 2), "rel_h": f.RelativeHorizontalPosition, "rel_v": f.RelativeVerticalPosition,
            "width_rule": f.WidthRule, "height_rule": f.HeightRule, "wrap": f.TextWrap,
            "h_dist": round(f.HorizontalDistanceFromText, 2), "v_dist": round(f.VerticalDistanceFromText, 2),
            "text_x": round(rng.Information(5), 2), "text_y": round(rng.Information(6), 2), "page": rng.Information(3),
        })
    return out


def frame_markup(path):
    """The framed paragraphs' properties as Word wrote them (for the drop caps Word makes)."""
    xml = zipfile.ZipFile(path).read("word/document.xml").decode("utf-8")
    out = []
    for m in re.finditer(r"<w:p\b(?:(?!</w:p>).)*?<w:framePr[^>]*/>(?:(?!</w:p>).)*</w:p>", xml, re.S):
        para = m.group(0)
        ppr = re.search(r"<w:pPr>(.*?)</w:pPr>", para, re.S)
        runs = re.findall(r"<w:rPr>(.*?)</w:rPr>", para, re.S)
        out.append({"pPr": re.sub(r'w:rsid\w*="[^"]*"', "", ppr.group(1)) if ppr else None, "rPr": runs[-1] if runs else None,
                    "text": "".join(re.findall(r"<w:t[^>]*>([^<]*)</w:t>", para))})
    return out


def run_cases(directory, only=None):
    import pythoncom
    import time
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    out_path = os.path.join(directory, "result.json")
    results = json.load(open(out_path, encoding="utf-8")) if os.path.exists(out_path) else {}

    def retry(fn, tries=60):
        for _ in range(tries):
            try:
                return fn()
            except Exception as e:  # RPC_E_CALL_REJECTED, server busy
                if "-2147418111" not in str(e) and "-2147417846" not in str(e):
                    raise
                time.sleep(0.5)
        return fn()

    def lay_out(word, path, drop_position=None):
        doc = retry(lambda: word.Documents.Open(FileName=path, ReadOnly=drop_position is None, AddToRecentFiles=False, Visible=False))
        try:
            markup = None
            if drop_position is not None:
                para = retry(lambda: doc.Paragraphs(2))
                cap = para.DropCap
                retry(lambda: setattr(cap, "Position", drop_position))
                retry(lambda: setattr(cap, "LinesToDrop", 3))
                saved = path[:-5] + "_word.docx"
                retry(lambda: doc.SaveAs2(FileName=saved, FileFormat=16, AddToRecentFiles=False))
                markup = frame_markup(saved)
            retry(lambda: doc.Repaginate())
            pdf = path[:-5] + ".pdf"
            retry(lambda: doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False))
            result = read_pdf(pdf)
            result["frames"] = retry(lambda: word_frames(doc))
            if markup is not None:
                result["markup"] = markup
            return result
        finally:
            retry(lambda: doc.Close(SaveChanges=0))

    pythoncom.CoInitialize()
    try:
        for cid in CASES:
            if only and cid not in only:
                continue
            path = os.path.abspath(os.path.join(directory, f"bf_{cid}.docx"))
            write(path, cid)
            word = wc.DispatchEx("Word.Application")  # our own instance per case; a running Word is not touched
            try:
                word.Visible = False
                word.DisplayAlerts = 0
                results[cid] = lay_out(word, path, WORD_DROPS.get(cid))
            except Exception as e:
                results[cid] = {"error": str(e)[:300]}
            finally:
                word.Quit(0)
            with open(out_path, "w", encoding="utf-8") as f:
                json.dump(results, f, ensure_ascii=False, indent=0)
    finally:
        pythoncom.CoUninitialize()


def show(directory):
    results = json.load(open(os.path.join(directory, "result.json"), encoding="utf-8"))
    for cid, r in results.items():
        if "error" in r:
            print(f"{cid}: ERROR {r['error'][:100]}")
            continue
        lines = " ".join(f"{t[:5]}@{x:.1f},{y:.2f}" for pg, x, y, size, t in r["lines"] if pg == 1)
        fills = " ".join(str(f[1]) for f in r["fills"] if f[2] == "#FFFF00")
        frames = " ".join(f"[{f['width']}x{f['height']} at {f['text_x']},{f['text_y']}]" for f in r["frames"])
        print(f"{cid}: pages {r['pages']} | fill {fills} | frames {frames} | {lines}")


if __name__ == "__main__":
    if sys.argv[1] == "run":
        run_cases(sys.argv[2], sys.argv[3:] or None)
    elif sys.argv[1] == "show":
        show(sys.argv[2])
