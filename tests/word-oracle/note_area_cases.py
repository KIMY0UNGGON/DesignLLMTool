# -*- coding: utf-8 -*-
"""Measure Word's footnote area rules (bugs/docx-note-area-space-and-separator.md, crates/formats/docx/src/notes.rs).

    python -I tests/word-oracle/note_area_cases.py OUT_DIR > result.json

Writes small DOCX files into OUT_DIR and opens each read-only in Word (invisible, Quit in `finally`). Three measurements:

- `threshold`: the page of body paragraph K (one 18 pt exact line, the last paragraph before a few followers) is a function of the
  bottom margin m. The largest m (pt, 0.125 pt steps, bisection) at which K is still on page 1 is the threshold. The difference of
  thresholds between cases with and without a footnote, and between space-after values X of paragraph K, tells which space Word
  reserves above the note area: X itself, the document default space-after (8 pt), or none.
- `separator`: the top of the separator paragraph (`Footnotes.Separator`) and the top of the first footnote line, read at a margin
  where the page is not full, for each font of the document default style, with one and two note lines.
- `continuation`: a footnote longer than page 1 continues on page 2. The top of the continuation separator
  (`Footnotes.ContinuationSeparator`) and the first continued line are read on page 2.

Page: 842 pt high, top margin 72 pt, left and right 72 pt. The note text is 10 pt, the body text 18 pt exact lines.
"""
import json
import os
import sys
import zipfile
from xml.sax.saxutils import escape

WD_ACTIVE_END_PAGE = 3
WD_VERTICAL_POSITION = 6
PAGE_H = 842
TOP = 72
W_NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"'
BODY_LINES = 32  # paragraph K is the 32nd: its top is 72 + 31 * 18 = 630 pt
K = 32
# Body line rule: exact 18 pt lines (the default) or automatic single lines (`LINE_RULE = "auto"`, the line height of the font).
LINE_RULE = "exact"


def write_docx(path, font, paragraphs, note_lines, margin_bottom_pt, footnotes_part=True):
    """paragraphs: list of (space_after_pt, refs). `refs` is a bool (one reference to footnote 1, or none) or a list of footnote ids.
    note_lines: lines of the footnote text: an int for every footnote, or a dict id -> lines. 0 means no footnote.
    `footnotes_part=False` writes no footnotes part and no footnotePr: the baseline of a document without any note machinery."""
    if isinstance(note_lines, int):
        ids = sorted({i for _, refs in paragraphs for i in ([1] if refs is True else [] if refs in (False, None) else refs)} or {1})
        note_lines = {i: note_lines for i in ids}
    styles = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles %s><w:docDefaults><w:rPrDefault><w:rPr>'
              '<w:rFonts w:ascii="%s" w:hAnsi="%s" w:eastAsia="%s" w:cs="%s"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr></w:rPrDefault>'
              '<w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>'
              '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
              '<w:style w:type="paragraph" w:styleId="FootnoteText"><w:name w:val="footnote text"/><w:basedOn w:val="Normal"/>'
              '<w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:rPr><w:sz w:val="20"/></w:rPr></w:style>'
              '</w:styles>') % (W_NS, font, font, font, font)
    body = []
    for index, item in enumerate(paragraphs):
        after, refs = item[0], item[1]
        brk = '<w:pageBreakBefore/>' if len(item) > 2 and item[2] else ''  # a paragraph that starts a page
        ids = [1] if refs is True else [] if refs in (False, None) else list(refs)
        ref = ''.join('<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="%d"/></w:r>' % i for i in ids)
        # `after` None leaves w:after out, so the paragraph takes the document default (8 pt).
        after_attr = '' if after is None else ' w:after="%d"' % round(after * 20)
        line_attr = ' w:line="360" w:lineRule="exact"' if LINE_RULE == "exact" else ' w:line="240" w:lineRule="auto"'
        body.append('<w:p><w:pPr>%s<w:spacing w:before="0"%s%s/></w:pPr>'
                    '<w:r><w:t xml:space="preserve">paragraph %d</w:t></w:r>%s</w:p>' % (brk, after_attr, line_attr, index + 1, ref))
    note_pr = '<w:footnotePr><w:numFmt w:val="decimal"/></w:footnotePr>' if footnotes_part else ''
    sect = ('<w:sectPr>' + note_pr + '<w:pgSz w:w="11906" w:h="%d"/>'
            '<w:pgMar w:top="1440" w:right="1440" w:bottom="%d" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>'
            '</w:sectPr>') % (PAGE_H * 20, round(margin_bottom_pt * 20))
    document = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document %s><w:body>%s%s</w:body></w:document>'
                % (W_NS, ''.join(body), sect))
    def note_body(count):
        return ''.join('<w:r><w:t xml:space="preserve">note line %d</w:t></w:r>%s' % (k + 1, '<w:r><w:br/></w:r>' if k + 1 < count else '')
                       for k in range(count))
    footnotes = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:footnotes %s>'
                 '<w:footnote w:type="separator" w:id="-1"><w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>'
                 '<w:r><w:separator/></w:r></w:p></w:footnote>'
                 '<w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>'
                 '<w:r><w:continuationSeparator/></w:r></w:p></w:footnote>'
                 '%s</w:footnotes>') % (W_NS, ''.join(
                     '<w:footnote w:id="%d"><w:p><w:pPr><w:pStyle w:val="FootnoteText"/></w:pPr>'
                     '<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> </w:t></w:r>%s'
                     '</w:p></w:footnote>' % (i, note_body(count)) for i, count in sorted(note_lines.items())))
    content_types = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                     '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                     '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                     '<Default Extension="xml" ContentType="application/xml"/>'
                     '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
                     '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
                     + ('<Override PartName="/word/footnotes.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml"/>' if footnotes_part else '')
                     + '</Types>')
    rels = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>'
            '</Relationships>')
    doc_rels = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
                + ('<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes" Target="footnotes.xml"/>' if footnotes_part else '')
                + '</Relationships>')
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", content_types)
        z.writestr("_rels/.rels", rels)
        z.writestr("word/_rels/document.xml.rels", doc_rels)
        z.writestr("word/document.xml", document)
        z.writestr("word/styles.xml", styles)
        if footnotes_part:
            z.writestr("word/footnotes.xml", footnotes)


def case_paragraphs(after_k, has_note, followers=4, others=0, ref_at_k=False):  # noqa: E501
    """Paragraphs 1..K-1 with space after `others` (None: the document default); paragraph K with `after_k`; then followers.
    The reference is in paragraph 1, or in paragraph K when `ref_at_k`."""
    items = [(others, False) for _ in range(K - 1)] + [(after_k, False)] + [(others, False) for _ in range(followers)]
    items[K - 1 if ref_at_k else 0] = (items[K - 1 if ref_at_k else 0][0], has_note)
    return items


def open_word(word, path):
    doc = word.Documents.Open(os.path.abspath(path), ReadOnly=True, AddToRecentFiles=False)
    doc.ActiveWindow.View.Type = 3
    return doc


def page_of_k(doc):
    paragraph = doc.Paragraphs(K)
    return paragraph.Range.Information(WD_ACTIVE_END_PAGE)


def threshold(word, folder, font, note_lines, after_k, others=0, low=0.0, high=400.0, step=0.125, ref_at_k=False):
    """Largest bottom margin (pt) at which paragraph K is on page 1, by bisection. None when even `low` fails."""
    path = os.path.join(folder, "thr.docx")
    paragraphs = case_paragraphs(after_k, note_lines > 0, others=others, ref_at_k=ref_at_k)

    def on_page_one(margin):
        write_docx(path, font, paragraphs, note_lines, margin)
        doc = open_word(word, path)
        try:
            return page_of_k(doc) == 1
        finally:
            doc.Close(SaveChanges=0)

    if not on_page_one(low):
        return None
    while high - low > step:
        mid = (low + high) / 2
        if on_page_one(mid):
            low = mid
        else:
            high = mid
    return low


def separator_positions(word, folder, font, note_lines, margin):
    path = os.path.join(folder, "sep.docx")
    write_docx(path, font, case_paragraphs(0, True), note_lines, margin)
    doc = open_word(word, path)
    try:
        separator = doc.Footnotes.Separator
        note = doc.Footnotes(1).Range
        return {"separator_top": round(separator.Information(WD_VERTICAL_POSITION), 3),
                "first_note_line_top": round(note.Information(WD_VERTICAL_POSITION), 3),
                "page_of_reference": doc.Paragraphs(1).Range.Information(WD_ACTIVE_END_PAGE)}
    finally:
        doc.Close(SaveChanges=0)


def page_two_threshold(word, folder, paragraphs, notes, break_at=20, probe=42, margin_high=400.0):
    """Largest bottom margin at which paragraph `probe` is on page 2 (or earlier), with a page break before paragraph `break_at`."""
    path = os.path.join(folder, "page2.docx")

    def on_page_two(margin):
        write_docx(path, "Malgun Gothic", paragraphs, notes, margin)
        doc = open_word(word, path)
        try:
            return doc.Paragraphs(probe).Range.Information(WD_ACTIVE_END_PAGE) == 2
        finally:
            doc.Close(SaveChanges=0)

    low, high = 0.0, margin_high
    if not on_page_two(low):
        return None
    while high - low > 0.125:
        mid = (low + high) / 2
        if on_page_two(mid):
            low = mid
        else:
            high = mid
    return low


def first_reference_cases(word, folder):
    """Page 2 holds the reference in paragraph 25 (page 1 holds the reference in paragraph 1). Only the space after of the first
    reference of page 2 changes the threshold: the page 1 reference does not count there (Word 16, exact 18 pt lines)."""
    global LINE_RULE
    LINE_RULE = "exact"

    def paragraphs(after_p1, after_p2):
        items = [(0, False) for _ in range(60)]
        items[0] = (after_p1, [1])
        items[19] = (0, False, True)      # paragraph 20 starts page 2
        items[24] = (after_p2, [2])       # paragraph 25: the first reference of page 2
        return items

    notes = {1: 1, 2: 1}
    base = page_two_threshold(word, folder, paragraphs(0, 0), notes)
    result = {}
    for after_p1, after_p2 in ((0, 0), (20, 0), (0, 8), (0, 20), (20, 20)):
        t = page_two_threshold(word, folder, paragraphs(after_p1, after_p2), notes)
        result[f"page1_ref_after={after_p1}|page2_ref_after={after_p2}"] = None if t is None or base is None else round(base - t, 3)
    LINE_RULE = "auto"
    return result


def continuation_gap(word, folder, font="Malgun Gothic", note_lines=60):
    """Gap between the separator rule and the first note line, read from Word's PDF export (the separator is a thin filled rectangle),
    on page 1 and on the page that continues the note. The two gaps are the same, so the continuation separator adds no height."""
    path = os.path.join(folder, "cont.docx")
    pdf = os.path.join(folder, "cont.pdf")
    write_docx(path, font, [(0, [1])] + [(0, False)] * 40, {1: note_lines}, 72)
    doc = open_word(word, path)
    try:
        doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0, Range=0, Item=0,
                                IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0, DocStructureTags=False,
                                BitmapMissingFonts=True, UseISO19005_1=False)
    finally:
        doc.Close(SaveChanges=0)
    import pymupdf  # PyMuPDF, read-only use of the exported file
    gaps = {}
    with pymupdf.open(pdf) as exported:
        for number, page in enumerate(exported, start=1):
            rules = sorted(round(d["rect"].y0, 2) for d in page.get_drawings() if d["rect"].height < 1 and d["rect"].width > 100)
            notes = sorted(w[1] for w in page.get_text("words") if w[4] == "note")
            if rules and notes:
                gaps[number] = round(notes[0] - rules[-1], 2)
    return gaps


def main():
    import win32com.client  # pywin32; run with the interpreter that has it
    folder = os.path.abspath(sys.argv[1])
    os.makedirs(folder, exist_ok=True)
    result = {"threshold": {}, "separator": {}, "first_reference": {}, "continuation_gap": {}}
    word = win32com.client.DispatchEx("Word.Application")
    try:
        word.Visible = False
        word.DisplayAlerts = 0
        result["first_reference"] = first_reference_cases(word, folder)
        result["continuation_gap"] = continuation_gap(word, folder)
        for font in ("Calibri", "Malgun Gothic", "Times New Roman"):
            for after_k in (0, 8, 20):
                key = f"{font}|after_k={after_k}"
                result["threshold"][key + "|no_note"] = threshold(word, folder, font, 0, after_k)
                result["threshold"][key + "|note1"] = threshold(word, folder, font, 1, after_k)
            result["separator"][font] = {
                "note1": separator_positions(word, folder, font, 1, 100),
                "note2": separator_positions(word, folder, font, 2, 100),
            }
    finally:
        word.Quit()
    print(json.dumps(result, ensure_ascii=False, indent=1))


if __name__ == "__main__":
    main()
