# -*- coding: utf-8 -*-
"""Word 16 `w:keepNext` at the end of a section followed by a continuous section (bug record 373,
docs/office/word-layout-model.md §4.19). Hypotheses are fixed here before measuring; `run` builds the cases, opens each in a new
Word (read only), reads every paragraph's page and position, exports a PDF and prints hypothesis | hits/N.

    python -I tests/word-oracle/keep_section_cases.py run DIR [CASE...]   build, measure with Word (DIR/result.json, DIR/*.pdf), score
    python -I tests/word-oracle/keep_section_cases.py score DIR           score DIR/result.json again

Found in the corpus line comparison (docs/office/word-corpus-roundtrip.md, round 11): `oxmlsdk__complex0`/`complex2010` page 2 ends
with a 2-column section (5280 / 2640 twips) holding an empty paragraph, a two-line Heading2 (`keepNext`) and the empty paragraph
that holds the continuous section break; a one-column section with a Heading3 (`keepNext`) and its empty break paragraph follows,
then the body. Word puts the Heading2 at the top of page 3, one line in each column; the product leaves it on page 2.

Cases `empty` ... `empty_nextpage`: Letter, margins 72 pt, 12 pt Times New Roman, single spacing (13.8 pt a line), no space before
or after, widow control off. Section 1 (one column) holds `Lnn` one-line paragraphs 1-44 and HEAD (line 45, 679.2-693.0); room for
one more 13.8 pt line is left. Section 2 (one column, continuous) starts with NEXT, 24 pt (27.6 pt), which does not fit on page 1
whatever the break paragraph takes (693.0 + 27.6 > 720), then AFTER. One variable per case against `empty`:
  none            HEAD without keepNext, then the empty break paragraph (control)
  empty           HEAD keepNext, then an empty paragraph that holds the continuous section break (complex0)
  empty_keep      the empty break paragraph has keepNext too
  text            the break paragraph holds the text BRK (one line, fits on page 1)
  text_keep       BRK with keepNext
  sect_on_head    HEAD holds the break itself (no break paragraph)
  empty_nextpage  section 2 starts on the next page
Cases `cx`, `cx_nokeep`: the complex0 page 2 end (Letter, margins 72 / 90 pt). Section 1 (one column): 45 lines of exact 13 pt, so
section 2 starts at 657.0. Section 2 (2 columns 5280 / 2640, space 720, continuous): an empty paragraph (Arial 14 pt bold), the
Heading2 "Format Columns: Line Between" (Verdana 18 pt, before 12, after 3, keepNext), its empty break paragraph. Section 3 (one
column, continuous): Heading3 "Left Wide Column, Right Small Column" (Verdana 14 pt, before 12, after 3, keepNext), its empty break
paragraph. Section 4 (2 columns 5280 / 2640, continuous): body (Arial 12 pt), the document end.
  cx              as complex0
  cx_nokeep       the Heading2 without keepNext (control: does the Heading2 move for another reason?)

Hypotheses (the page of HEAD's / the Heading2's first line):
  H0  (product) keepNext does not reach past the last paragraph of a section: HEAD stays on page 1 in every case
  H1  an empty paragraph that holds a continuous section break is passed over: the keep paragraph before it keeps with the next
      section's first paragraph and moves when that is on a later page; any other paragraph ends the chain as usual
  H2  as H1, and a keepNext paragraph that holds a continuous break (itself, or a non-empty break paragraph) keeps with the next
      section's first paragraph too
  H3  the empty break paragraph carries the chain only when it has keepNext itself
No hypothesis moves HEAD across a next-page break.
Later rounds are written above their cases: `_c12` (mode 12), `_w` (widow control on) with H5, the balancing cases `b*`/`t*` with
HR/HI/HT and the next-section spacing cases `g1`/`g2` with GA/GM. Results (record 373): H0 12/12, H5 15/15, HT 10/10, GM 2/2.
"""
import json
import os
import sys
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import justify_break_cases as JB  # noqa: E402

W_NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"'
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
WORDS = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau upsilon".split()
PG = '<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>'
PG_CX = '<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1800" w:bottom="1440" w:left="1800" w:header="720" w:footer="720" w:gutter="0"/>'

CASES = ["none", "empty", "empty_keep", "text", "text_keep", "sect_on_head", "empty_nextpage", "cx", "cx_nokeep",
         "empty_c12", "cx_c12", "cx_c12_nokeep", "cx_w", "cx_w_nokeep", "cx_w_c12"]
# Predicted page of HEAD (Heading2 in cx) per hypothesis.
PREDICT = {
    "none": dict(H0=1, H1=1, H2=1, H3=1),
    "empty": dict(H0=1, H1=2, H2=2, H3=1),
    "empty_keep": dict(H0=1, H1=2, H2=2, H3=2),
    "text": dict(H0=1, H1=1, H2=1, H3=1),
    "text_keep": dict(H0=1, H1=1, H2=2, H3=1),
    "sect_on_head": dict(H0=1, H1=1, H2=2, H3=1),
    "empty_nextpage": dict(H0=1, H1=1, H2=1, H3=1),
    "cx": dict(H0=1, H1=2, H2=2, H3=1),
    "cx_nokeep": dict(H0=1, H1=1, H2=1, H3=1),
    # Round 2, after H0 held 9/9 and `cx` stayed on page 1: complex0 has no compatibilityMode (Word opens it in mode 12).
    "empty_c12": dict(H0=1, H1=2, H2=2, H3=1),
    "cx_c12": dict(H0=1, H1=2, H2=2, H3=1),
    "cx_c12_nokeep": dict(H0=1, H1=1, H2=1, H3=1),
    # Round 3, after H0 held 12/12: complex0 sets no w:widowControl, so its paragraphs keep widow control (Word's default); the cases
    # above set it off. H5: under widow control the two-line Heading2 split over the columns moves to column 2, where it breaks
    # into three lines and its last line is alone on page 2, so the whole paragraph moves again, to page 2 (keepNext plays no part).
    "cx_w": dict(H0=1, H1=1, H2=1, H3=1, H5=2),
    "cx_w_nokeep": dict(H0=1, H1=1, H2=1, H3=1, H5=2),
    "cx_w_c12": dict(H0=1, H1=1, H2=1, H3=1, H5=2),
}
for _cid, _p in PREDICT.items():
    _p.setdefault("H5", _p["H0"])


WIDOW = ['<w:widowControl w:val="0"/>']  # set to "" for the `_w` cases (no w:widowControl anywhere)


def ppr(keep=False, sect="", extra=""):
    return f'<w:pPr>{"<w:keepNext/>" if keep else ""}{WIDOW[0]}{extra}{sect}</w:pPr>'


def run(text, rpr=""):
    return f'<w:r>{f"<w:rPr>{rpr}</w:rPr>" if rpr else ""}<w:t xml:space="preserve">{text}</w:t></w:r>' if text else ""


def sect(kind="continuous", cols='<w:cols w:space="720"/>', pg=PG):
    return f'<w:sectPr>{f"<w:type w:val=\"{kind}\"/>" if kind else ""}{pg}{cols}</w:sectPr>'


def body_simple(cid):
    out = [f'<w:p>{ppr()}{run(f"L{k:02d} " + " ".join(WORDS[k % 7:k % 7 + 4]))}</w:p>' for k in range(1, 45)]
    first = sect(None)  # section 1 starts the document
    head_keep = cid != "none"
    if cid == "sect_on_head":
        out.append(f'<w:p>{ppr(True, first)}{run("HEAD line")}</w:p>')
    else:
        out.append(f'<w:p>{ppr(head_keep)}{run("HEAD line")}</w:p>')
        text = "BRK line" if cid.startswith("text") else ""
        out.append(f'<w:p>{ppr(cid in ("empty_keep", "text_keep"), first)}{run(text)}</w:p>')
    big = '<w:sz w:val="48"/><w:szCs w:val="48"/>'
    out.append(f'<w:p>{ppr()}{run("NEXT line", big)}</w:p>')
    out.append(f'<w:p>{ppr()}{run("AFTER line")}</w:p>')
    kind = "nextPage" if cid == "empty_nextpage" else "continuous"
    return "".join(out) + sect(kind)


def body_cx(cid):
    arial = '<w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Arial"/>'
    verdana = '<w:rFonts w:ascii="Verdana" w:hAnsi="Verdana" w:cs="Verdana"/><w:color w:val="FF0000"/>'
    exact = '<w:spacing w:before="0" w:after="0" w:line="260" w:lineRule="exact"/>'
    heading = '<w:spacing w:before="240" w:after="60"/>'
    two = '<w:cols w:num="2" w:space="720" w:equalWidth="0"><w:col w:w="5280" w:space="720"/><w:col w:w="2640"/></w:cols>'
    out = [f'<w:p>{ppr(extra=exact)}{run(f"L{k:02d} " + " ".join(WORDS[k % 7:k % 7 + 4]), arial)}</w:p>' for k in range(1, 46)]
    # The paragraph that ends section 1 is the 45th line itself.
    out[-1] = out[-1].replace("</w:pPr>", sect(None, pg=PG_CX) + "</w:pPr>", 1)
    out.append(f'<w:p>{ppr()}<w:r><w:rPr>{arial}<w:b/><w:sz w:val="28"/></w:rPr></w:r></w:p>')
    out.append(f'<w:p>{ppr(cid == "cx", extra=heading)}{run("Format Columns: Line Between", verdana + "<w:sz w:val=\"36\"/>")}</w:p>')
    out.append(f'<w:p>{ppr(sect=sect(cols=two, pg=PG_CX))}</w:p>')
    out.append(f'<w:p>{ppr(True, extra=heading)}{run("Left Wide Column, Right Small Column", verdana + "<w:sz w:val=\"28\"/>")}</w:p>')
    out.append(f'<w:p>{ppr(sect=sect(pg=PG_CX))}</w:p>')
    text = " ".join(WORDS * 4)
    out.append(f'<w:p>{ppr(extra="<w:jc w:val=\"both\"/>")}{run("BODY " + text, arial)}</w:p>')
    return "".join(out) + sect(cols=two.replace('w:num="2"', 'w:num="2" w:sep="1"'), pg=PG_CX)


# Round 4, after H5 held 15/15: `cx_w` (mode 15) put both Heading2 lines in column 1 of page 2, `cx_w_c12` (no compatibilityMode,
# as complex0) one line in each column. Balancing with widow control: section 1 has two equal columns and holds L01 (one line) and
# P (n lines joined by w:br), widow control unset (on); section 2 (one column, continuous) holds AFTER. Lines per column of section 1:
#   HR  (product) balancing keeps widow control in both modes: b2 1/2, b3 1/3, b5 3/3
#   HI  without compatibilityMode (mode 12) balancing breaks P where the height falls, as if widow control were off: b2 2/1,
#       b3 2/2, b5 3/3; mode 15 as HR
# Round 5, after HR held 6/6: the `t` cases leave L01 out, so P starts the column (as the Heading2 starts page 2 in `cx_w`).
#   HR  (product) a paragraph that starts the column is split where the height falls: t2 1/1, t3 2/1, both modes
#   HT  mode 15 keeps widow control there too (t2 2/0, t3 3/0); mode 12 splits it (t2 1/1, t3 2/1)
BAL = {"b2_15": (2, 15), "b3_15": (3, 15), "b5_15": (5, 15), "b2_12": (2, None), "b3_12": (3, None), "b5_12": (5, None),
       "t2_15": (2, 15), "t3_15": (3, 15), "t2_12": (2, None), "t3_12": (3, None)}
BAL_PREDICT = {"HR": {2: [1, 2], 3: [1, 3], 5: [3, 3], "t2": [1, 1], "t3": [2, 1]},
               "HI": {2: [2, 1], 3: [2, 2], 5: [3, 3], "t2": [1, 1], "t3": [2, 1]},
               "HT": {2: [1, 2], 3: [1, 3], 5: [3, 3], "t2": [2, 0], "t3": [3, 0]}}


# Round 6, after the product put `cx_w`'s Heading3 3 pt high: the next section after balanced columns. Section 1: two equal columns,
# L01-L05 one line each, 12 pt after, widow control off; `g1` L05 holds the break, `g2` an empty paragraph after L05 holds it.
# Section 2 (one column, continuous): AFTER with 24 pt before. Column 1 (L01-L03) ends at 137.4 pt. AFTER's baseline:
#   GA  the next section starts below the lowest column and its space after; AFTER's space before adds: 184.58 both
#   GM  (product) the space after and AFTER's space before collapse to the larger: 172.58 both
GAP = {"g1": False, "g2": True}
GAP_PREDICT = {"GA": 184.58, "GM": 172.58}


def body_gap(cid):
    two = '<w:cols w:num="2" w:space="720"/>'
    out = []
    for k in range(1, 6):
        holds = k == 5 and not GAP[cid]
        out.append(f'<w:p><w:pPr><w:widowControl w:val="0"/><w:spacing w:after="240"/>{sect(None, cols=two) if holds else ""}</w:pPr>'
                   f'{run(f"L{k:02d} " + " ".join(WORDS[k:k + 3]))}</w:p>')
    if GAP[cid]:
        out.append(f'<w:p><w:pPr><w:widowControl w:val="0"/><w:spacing w:after="240"/>{sect(None, cols=two)}</w:pPr></w:p>')
    out.append(f'<w:p><w:pPr><w:widowControl w:val="0"/><w:spacing w:before="480"/></w:pPr>{run("AFTER line")}</w:p>')
    return "".join(out) + sect()


def body_bal(cid):
    n, _ = BAL[cid]
    p = "<w:br/>".join(f'<w:t xml:space="preserve">P{k} {" ".join(WORDS[k:k + 3])}</w:t>' for k in range(1, n + 1))
    two = '<w:cols w:num="2" w:space="720"/>'
    first = "" if cid.startswith("t") else '<w:p><w:r><w:t>L01 alpha beta</w:t></w:r></w:p>'
    return (f'{first}<w:p><w:pPr>{sect(None, cols=two)}</w:pPr><w:r>{p}</w:r></w:p>'
            f'<w:p><w:r><w:t>AFTER line</w:t></w:r></w:p>' + sect())


def write(path, cid):
    styles = (HEAD + f'<w:styles {W_NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" '
              'w:eastAsia="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/><w:szCs w:val="24"/><w:lang w:val="en-US"/></w:rPr>'
              '</w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>'
              '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>')
    base = cid.replace("_c12", "").replace("_w", "")
    WIDOW[0] = "" if "_w" in cid else '<w:widowControl w:val="0"/>'
    body = body_gap(cid) if cid in GAP else body_bal(cid) if cid in BAL else body_cx(base) if base.startswith("cx") else body_simple(base)
    document = HEAD + f"<w:document {W_NS}><w:body>{body}</w:body></w:document>"
    compat = '<w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/>'
    if "_c12" in cid or BAL.get(cid, (0, 15))[1] is None:
        compat = ""
    settings = HEAD + f"<w:settings {W_NS}><w:compat>{compat}</w:compat></w:settings>"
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


def measure(directory, only=None):
    """Per case, every paragraph's text, page and position (pt) of its first and last character, from a new Word per case."""
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    out_path = os.path.join(directory, "result.json")
    results = json.load(open(out_path, encoding="utf-8")) if os.path.exists(out_path) else {}
    pythoncom.CoInitialize()
    try:
        for cid in CASES + list(BAL) + list(GAP):
            if only and cid not in only:
                continue
            path = os.path.abspath(os.path.join(directory, f"ks_{cid}.docx"))
            write(path, cid)
            word = wc.DispatchEx("Word.Application")  # our own instance per case; a running Word is not touched
            try:
                word.Visible = False
                word.DisplayAlerts = 0
                doc = JB.retry(word.Documents.Open, FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False)
                try:
                    JB.retry(doc.Repaginate)
                    rows = []
                    for k in range(1, JB.retry(lambda: doc.Paragraphs.Count) + 1):
                        r = JB.retry(lambda: doc.Paragraphs(k).Range)
                        first, last = doc.Range(r.Start, r.Start), doc.Range(max(r.Start, r.End - 1), max(r.Start, r.End - 1))
                        rows.append({"text": r.Text.split("\r")[0][:24], "page": JB.retry(first.Information, 3),
                                     "x": round(JB.retry(first.Information, 5), 2), "y": round(JB.retry(first.Information, 6), 2),
                                     "last_page": JB.retry(last.Information, 3), "last_x": round(JB.retry(last.Information, 5), 2),
                                     "last_y": round(JB.retry(last.Information, 6), 2)})
                    JB.retry(doc.ExportAsFixedFormat, OutputFileName=path[:-5] + ".pdf", ExportFormat=17, OpenAfterExport=False)
                    results[cid] = {"pages": JB.retry(doc.ComputeStatistics, 2), "paragraphs": rows}
                finally:
                    JB.retry(doc.Close, SaveChanges=0)
            finally:
                word.Quit(0)
            with open(out_path, "w", encoding="utf-8") as f:
                json.dump(results, f, ensure_ascii=False, indent=1)
    finally:
        pythoncom.CoUninitialize()


def head_page(rows, cid):
    key = "Format Columns" if cid.startswith("cx") else "HEAD"
    return next(r["page"] for r in rows if r["text"].startswith(key))


def score(directory):
    results = json.load(open(os.path.join(directory, "result.json"), encoding="utf-8"))
    hyps = ["H0", "H1", "H2", "H3", "H5"]
    hits = dict.fromkeys(hyps, 0)
    n = 0
    for cid in CASES:
        if cid not in results:
            continue
        n += 1
        got = head_page(results[cid]["paragraphs"], cid)
        marks = [f"{h}={'ok' if PREDICT[cid][h] == got else PREDICT[cid][h]}" for h in hyps]
        for h in hyps:
            hits[h] += PREDICT[cid][h] == got
        print(f"{cid:15} Word page {got}  " + "  ".join(marks))
    for h in hyps:
        print(f"{h} {hits[h]}/{n}")
    score_bal(directory, results)
    score_gap(directory)


def score_gap(directory):
    import pymupdf
    hits, n = dict.fromkeys(GAP_PREDICT, 0), 0
    for cid in GAP:
        pdf = os.path.join(directory, f"ks_{cid}.pdf")
        if not os.path.exists(pdf):
            continue
        n += 1
        with pymupdf.open(pdf) as d:
            y = next(round(l["spans"][0]["origin"][1], 2) for b in d[0].get_text("dict")["blocks"] for l in b.get("lines", [])
                     if l["spans"][0]["text"].startswith("AFTER"))
        for h, want in GAP_PREDICT.items():
            hits[h] += abs(want - y) <= 0.05
        print(f"{cid:4} Word AFTER {y}  " + "  ".join(f"{h}={'ok' if abs(w - y) <= 0.05 else w}" for h, w in GAP_PREDICT.items()))
    for h in hits:
        print(f"{h} {hits[h]}/{n}")


def score_bal(directory, results):
    import pymupdf
    hits, n = dict.fromkeys(BAL_PREDICT, 0), 0
    for cid, (lines, mode) in BAL.items():
        pdf = os.path.join(directory, f"ks_{cid}.pdf")
        if not os.path.exists(pdf):
            continue
        n += 1
        counts = [0, 0]
        with pymupdf.open(pdf) as d:
            for w in d[0].get_text("words"):
                if w[4][0] in "LP" and w[4][1:].isdigit():
                    counts[0 if w[0] < 200 else 1] += 1
        marks = []
        for h, table in BAL_PREDICT.items():
            key = f"t{lines}" if cid.startswith("t") else lines
            # HI and HT differ from HR only in one mode each.
            special = h == "HR" or (h == "HI" and mode is None) or (h == "HT" and mode == 15)
            want = table[key] if special else BAL_PREDICT["HR"][key]
            hits[h] += want == counts
            marks.append(f"{h}={'ok' if want == counts else want}")
        print(f"{cid:8} Word {counts}  " + "  ".join(marks))
    for h in hits:
        print(f"{h} {hits[h]}/{n}")


if __name__ == "__main__":
    if len(sys.argv) >= 3 and sys.argv[1] == "run":
        measure(sys.argv[2], sys.argv[3:])
        score(sys.argv[2])
    elif len(sys.argv) == 3 and sys.argv[1] == "score":
        score(sys.argv[2])
    else:
        print(__doc__)
