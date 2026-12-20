# -*- coding: utf-8 -*-
"""Word 16 column balancing of a multi-column section (docs/office/word-layout-model.md §4.17, bug record 356).
Hypotheses are fixed here before measuring; `run` builds the cases, exports them with Word (a new Word per case) and prints
hypothesis | hits/N.

    python -I tests/word-oracle/column_balance_cases.py run DIR [CASE...]  build, export with Word (DIR/*.pdf), score
    python -I tests/word-oracle/column_balance_cases.py score DIR  score the PDFs already in DIR

Found in the corpus line comparison (docs/office/word-corpus-roundtrip.md, round 9): `oxmlsdk__complex0` page 1 holds a 2-column
section ended by a continuous section break; Word puts its third paragraph in the second column, the product stacks all three in
the first column and starts the next section 25.8 pt lower.

A4, margins 72 pt, column gap 36 pt, 12 pt Times New Roman, single spacing, no space after (one line 13.8 pt). Section 1 has
`cols` columns and holds one-line paragraphs `Lnn text`; it ends in the paragraph that holds its `w:sectPr`. Section 2 is one
column, `w:type` continuous, and holds `AFTER line`. One variable per case against `n5`:
  n3 n4 n5 n7 n10  3, 4, 5, 7, 10 one-line paragraphs
  n5_empty       5 lines, then an empty paragraph holds the break (complex0)
  p9             one paragraph of 9 lines instead of one-line paragraphs
  p9_widow       p9 with w:widowControl
  n5_gap         w:spacing after 12 pt
  n5_big         L01 and L02 at 24 pt
  c3_n7          3 columns, 7 lines
  n5_last        section 1 is the document's last section (no section 2)
  n5_nextpage    section 2 starts on the next page (`nextPage`)
  n5_nobal       w:compat/w:noColumnBalance
  n5_c12         no compatibilityMode (Word 2007, as complex0)
  n5_nobal_c12   noColumnBalance without compatibilityMode (added after round 1: mode 15 balanced with it)
  mid            a one-column section with one line first (section 1 then starts mid-page, continuous)
  long           130 lines: page 1 full, the rest on page 2
The page and column of each `Lnn` line, by its x (first column x < 72 + column width).

Hypotheses (the number of lines in each column of the last page of section 1):
  H0  (product) no balancing: the first column takes every line that fits
  H1a the last page of a section that a continuous section follows is balanced to the smallest column height that holds its
      lines, filled column by column (3 columns, 7 lines: 3/3/1); no balancing at the document's end, before a page break or
      with noColumnBalance
  H1b as H1a, but the lines are shared as evenly as possible, the earlier columns taking the extra ones (7 in 3: 3/2/2)
  H2  as H1a, also at the document's end and before a next-page section
"""
import os
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import justify_break_cases as JB  # noqa: E402

W_NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"'
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
WORDS = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau upsilon".split()
PG = '<w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/>'


def case(n=5, cols=2, empty=False, para=False, widow=False, gap=0, big=False, end="continuous", nobal=False, mode=15, mid=False):
    return dict(n=n, cols=cols, empty=empty, para=para, widow=widow, gap=gap, big=big, end=end, nobal=nobal, mode=mode, mid=mid)


CASES = {
    "n3": case(3), "n4": case(4), "n5": case(5), "n7": case(7), "n10": case(10),
    "n5_empty": case(empty=True),
    "p9": case(9, para=True), "p9_widow": case(9, para=True, widow=True),
    "n5_gap": case(gap=240), "n5_big": case(big=True),
    "c3_n7": case(7, cols=3),
    "n5_last": case(end="last"), "n5_nextpage": case(end="nextPage"), "n5_nobal": case(nobal=True), "n5_c12": case(mode=None),
    "mid": case(mid=True),
    "long": case(130),
    "n5_nobal_c12": case(nobal=True, mode=None),
}


def ppr(c, sect=""):
    spacing = f'<w:spacing w:after="{c["gap"]}"/>' if c["gap"] else ""
    widow = "<w:widowControl/>" if c["widow"] else '<w:widowControl w:val="0"/>'
    return f"<w:pPr>{widow}{spacing}{sect}</w:pPr>"


def run(text, big=False):
    rpr = '<w:rPr><w:sz w:val="48"/><w:szCs w:val="48"/></w:rPr>' if big else ""
    return f'<w:r>{rpr}<w:t xml:space="preserve">{text}</w:t></w:r>'


def sect1(c):
    kind = '<w:type w:val="continuous"/>' if c["mid"] else ""
    return f'<w:sectPr>{kind}{PG}<w:cols w:num="{c["cols"]}" w:space="720"/></w:sectPr>'


def body(c):
    out = []
    if c["mid"]:
        out.append(f'<w:p><w:pPr><w:sectPr>{PG}<w:cols w:space="720"/></w:sectPr></w:pPr>{run("BEFORE line")}</w:p>')
    if c["para"]:
        text = " ".join(f"L{k:02d} " + " ".join(WORDS[:3]) for k in range(1, 4 * c["n"] + 1))
        lines = [text]
    else:
        lines = [f"L{k:02d} " + " ".join(WORDS[(k % 7):(k % 7) + 4]) for k in range(1, c["n"] + 1)]
    last = len(lines) - 1
    for k, text in enumerate(lines):
        holds = k == last and not c["empty"] and c["end"] != "last"
        out.append(f'<w:p>{ppr(c, sect1(c) if holds else "")}{run(text, c["big"] and k < 2)}</w:p>')
    if c["empty"]:
        out.append(f"<w:p>{ppr(c, sect1(c))}</w:p>")
    if c["end"] == "last":
        return "".join(out) + sect1(c).replace('<w:type w:val="continuous"/>', "") if not c["mid"] else "".join(out) + sect1(c)
    kind = "continuous" if c["end"] == "continuous" else "nextPage"
    out.append(f'<w:p>{run("AFTER line")}</w:p>')
    return "".join(out) + f'<w:sectPr><w:type w:val="{kind}"/>{PG}<w:cols w:space="720"/></w:sectPr>'


def write(path, c):
    styles = (HEAD + f'<w:styles {W_NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" '
              'w:eastAsia="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/><w:szCs w:val="24"/><w:lang w:val="en-US"/></w:rPr>'
              '</w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>'
              '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>')
    document = HEAD + f"<w:document {W_NS}><w:body>{body(c)}</w:body></w:document>"
    compat = (f'<w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="{c["mode"]}"/>'
              if c["mode"] else "")
    nobal = "<w:noColumnBalance/>" if c["nobal"] else ""
    settings = HEAD + f"<w:settings {W_NS}><w:compat>{nobal}{compat}</w:compat></w:settings>"
    parts = {
        "[Content_Types].xml": HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" '
        'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
        '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
        '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>'
        "</Types>",
        "_rels/.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" '
        'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>',
        "word/_rels/document.xml.rels": HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
        '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>'
        "</Relationships>",
        "word/document.xml": document,
        "word/styles.xml": styles,
        "word/settings.xml": settings,
    }
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, xml in parts.items():
            z.writestr(name, xml.encode("utf-8"))


def export(directory, only=None):
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    pythoncom.CoInitialize()
    try:
        for cid, c in CASES.items():
            if only and cid not in only:
                continue
            word = wc.DispatchEx("Word.Application")  # our own instance per case; a running Word is not touched
            try:
                word.Visible = False
                word.DisplayAlerts = 0
                path = os.path.abspath(os.path.join(directory, f"cb_{cid}.docx"))
                write(path, c)
                doc = JB.retry(word.Documents.Open, FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False)
                try:
                    JB.retry(doc.ExportAsFixedFormat, OutputFileName=path[:-5] + ".pdf", ExportFormat=17, OpenAfterExport=False)
                finally:
                    JB.retry(doc.Close, SaveChanges=0)
            finally:
                word.Quit(0)
    finally:
        pythoncom.CoUninitialize()


def lines(pdf):
    """[(first word, page, x, y, height)] of every text line of the PDF: words on one baseline within a few points of each other
    are a line; `height` is the tallest word box of the line."""
    import pymupdf
    out = []
    with pymupdf.open(pdf) as d:
        for p, page in enumerate(d):
            words = sorted(page.get_text("words"), key=lambda w: (round(w[3], 1), w[0]))
            for w in words:
                if out and out[-1][1] == p + 1 and abs(out[-1][3] - w[3]) < 1.0 and w[0] - out[-1][5] < 30:
                    out[-1][5] = w[2]
                    out[-1][4] = max(out[-1][4], w[3] - w[1])
                    continue
                out.append([w[4], p + 1, round(w[0], 2), round(w[3], 2), w[3] - w[1], w[2]])
    return [tuple(t[:5]) for t in out]


def last_page(pdf, cols):
    """The lines of section 1 on its last page as (column, line height), in column then y order. A line's height is 1.15 times
    its font size (Times New Roman, single spacing), the size read from the word box height (1.15 em for this face)."""
    width = (451.3 - 36 * (cols - 1)) / cols
    body_ = [t for t in lines(pdf) if t[0] not in ("AFTER", "BEFORE")]
    last = max(t[1] for t in body_)
    out = []
    for tok, page, x, y, h in body_:
        if page == last:
            out.append((min(cols - 1, round((x - 72) / (width + 36))), y, 27.6 if h > 20 else 13.8))
    return [(col, height) for col, y, height in sorted(out)]


def fill(heights, cols, limit):
    """Lines per column when the lines fill column after column up to `limit`; None when they need more columns."""
    counts, used = [0], 0.0
    for h in heights:
        if used + h > limit + 0.01 and counts[-1] > 0:
            counts.append(0)
            used = 0.0
        counts[-1] += 1
        used += h
    return counts + [0] * (cols - len(counts)) if len(counts) <= cols else None


def predict(cid, hyp, heights):
    """Predicted lines per column of the last page of section 1, given its lines' heights in order (Word's own lines, so a
    page-1 overflow does not count against a hypothesis)."""
    c = CASES[cid]
    cols = c["cols"]
    balanced = c["end"] == "continuous" and not c["nobal"]
    if hyp == "H2":
        balanced = not c["nobal"]
    if hyp == "H0" or not balanced:
        return [len(heights)] + [0] * (cols - 1)
    if hyp == "H1b":
        base, extra = divmod(len(heights), cols)
        return [base + (1 if k < extra else 0) for k in range(cols)]
    # H1a, H2: the smallest column height that holds the lines, tried at each prefix sum of their heights.
    sums = sorted({round(sum(heights[i:j]), 2) for i in range(len(heights)) for j in range(i + 1, len(heights) + 1)})
    return next(f for limit in sums if (f := fill(heights, cols, limit)))


def score(directory):
    got = {cid: last_page(os.path.join(directory, f"cb_{cid}.pdf"), c["cols"]) for cid, c in CASES.items()}
    hyps = ["H0", "H1a", "H1b", "H2"]
    hits = dict.fromkeys(hyps, 0)
    for cid, placed in got.items():
        counts = [sum(1 for col, _ in placed if col == k) for k in range(CASES[cid]["cols"])]
        marks = []
        for h in hyps:
            p = predict(cid, h, [height for _, height in placed])
            hits[h] += p == counts
            marks.append(f"{h}={'ok' if p == counts else p}")
        print(f"{cid:12} Word {counts}  " + "  ".join(marks))
    for h in hyps:
        print(f"{h:4} {hits[h]}/{len(got)}")


if __name__ == "__main__":
    if len(sys.argv) >= 3 and sys.argv[1] == "run":
        export(sys.argv[2], sys.argv[3:])
        score(sys.argv[2])
    elif len(sys.argv) == 3 and sys.argv[1] == "score":
        score(sys.argv[2])
    else:
        print(__doc__)
