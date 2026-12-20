# -*- coding: utf-8 -*-
"""Word 16 Latin line breaks at a hyphen before a digit (bug record 354) and at a closing mark that ends the line (bug record
355), docs/office/word-linebreak-model.md. Hypotheses are fixed here before measuring; `run` builds the cases, exports them with
Word and prints one row per experiment.

    python -I tests/word-oracle/linebreak_punct_cases.py run DIR     build, export with Word (DIR/*.pdf), report
    python -I tests/word-oracle/linebreak_punct_cases.py report DIR  report the PDFs already in DIR

Every experiment is one document of paragraphs `Qnnn <prefix words> <target> tail words`, one paragraph per line width: the right
indent sweeps the line end across the target. Letter page, 72 pt margins, no spacing, one variable per experiment against its base.

Record 354, `hy_*` (Calibri 11, en-US, compatibility mode 15, w:jc left; the line end sweeps from the end of the target's first half
and hyphen to the end of the whole target, so the line holds the hyphen but not what follows):
  hy_dd `1234567-1234567` (the corpus `8-12`)   hy_dl `1234567-abcdefg`   hy_ld `abcdefg-1234567`   hy_ll `abcdefg-abcdefg`
  hy_2010 / hy_2011 / hy_2013   `1234567?1234567` with U+2010 hyphen, U+2011 non-breaking hyphen, U+2013 en dash
  hy_lead `-1234567` after a space (a minus sign)            hy_dd11 hy_dd in compatibility mode 11 (no w:compat, as the corpus)
  Hypotheses: H1 Word breaks after `-` and U+2010 whatever stands around it (not U+2011): dd dl ld ll 2010 lead break.
              H2 as H1 but not after a hyphen that starts a word (lead does not break).
              H3 (product, UAX #14 LB25 HY x NU): no break before a digit: dd ld 2010 do not break, dl ll do.
              H4 an en dash breaks after it as a hyphen does (UAX #14 BA); the product does not break there.

Record 355, `pu_*` (Calibri 11, en-US, compatibility mode 14, w:jc left, as the corpus `Notes`; the target `lists` + mark, the line
end sweeping from 1.5 pt before the end of `lists` to 1.5 pt past the end of the mark, 0.2 pt steps):
  pu_comma `lists,`  pu_period `.`  pu_semi `;`  pu_colon `:`  pu_excl `!`  pu_quest `?`  pu_paren `)`  pu_pct `%`  pu_rdq U+201D
  pu_letter `listsa` (a letter: the boundary without hanging)
  pu_m15 comma in compatibility mode 15   pu_both comma with w:jc both   pu_nooverflow comma with w:overflowPunct 0
  pu_ko `목록,` Hangul (Malgun Gothic) and a comma, mode 14, w:lang eastAsia ko-KR   pu_m11 comma in mode 11
  Hypotheses (A = the end of the letters, p = the mark's advance; a mark hangs when the word stays while A <= L < A + p):
              H1 a Latin `,` or `.` hangs past the line end; `;` `:` `!` do not.
              H2 Word fits by ink: letters as well as marks pass the line end a little (pu_letter too).
              H3 marks hang in modes 14 and 11, not in mode 15 left (record 285 measured mode 15 left: no hanging).
              H4 the marks that hang are the overflowPunct list of the language (OI 2.1.52; Korean = the no-line-start list
                 `!%),.:;?]}...`, so all but U+201D... hang under H4k).
              H5 w:overflowPunct 0 stops the hanging.

Results (Word 16 build 10417, 2026-12-19): hy H1 8/8 (U+2011 does not break, the rest break, `-5` too), H2 and H3 fail, H4 2/2
(en dash, em dash). pu: every mark of the list hangs in modes 14 and 11 (left and both, Hangul context too), none in mode 15 left,
none with overflowPunct 0, not a letter or a hyphen, and of `),` only the comma: H3 H4 H5 H6a H7 hold, H1 H2 H6b fail.
"""
import json
import os
import sys
import time
import zipfile
from xml.sax.saxutils import escape

W_NS = ('xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"')
XML_HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
FONTS = {"cal": ("Calibri", "C:/Windows/Fonts/calibri.ttf"), "ari": ("Arial", "C:/Windows/Fonts/arial.ttf"),
         "mal": ("Malgun Gothic", "C:/Windows/Fonts/malgun.ttf")}
TEXT_W = 468.0  # Letter 612 pt less two 72 pt margins
PREFIX = "Qnnn aaaa bbbb cccc dddd eeee ffff gggg hhhh iiii jjjj kkkk llll mmmm nnnn oooo pppp qqqq rrrr ssss tttt uuuu"
TAIL = " cover pages and more words after it."


def length(text, font, size):
    import pymupdf
    return pymupdf.Font(fontfile=FONTS[font][1]).text_length(text, fontsize=size)


def experiments():
    out = []

    def hy(cid, target, cut, compat=15, font="cal", size=11, params=None):
        # the line end sweeps between the end of target[:cut] and the end of the whole target
        out.append({"id": cid, "kind": "hy", "target": target, "cut": cut, "compat": compat, "font": font, "size": size,
                    "jc": None, "lang": "en-US", "overflow": None, "params": params or {}})
    hy("hy_dd", "1234567-1234567", 8)
    hy("hy_dl", "1234567-abcdefg", 8)
    hy("hy_ld", "abcdefg-1234567", 8)
    hy("hy_ll", "abcdefg-abcdefg", 8)
    hy("hy_2010", "1234567\u20101234567", 8)
    hy("hy_2011", "1234567\u20111234567", 8)
    hy("hy_2013", "1234567\u20131234567", 8)
    hy("hy_lead", "-1234567", 1)
    hy("hy_dd11", "1234567-1234567", 8, compat=11)
    # second round, fixed after the first (H1 held 7/7; the Arial case of the first round was wider than the line):
    #   hy_ari11 `8-12` in Arial 12, mode 11, as the corpus line: H1 breaks after the hyphen.
    #   hy_2014 `1234567` U+2014 `1234567` (em dash): H4e breaks after it (UAX #14 B2).
    hy("hy_ari11", "8-12", 2, compat=11, font="ari", size=12, params={"words": 16})
    hy("hy_2014", "1234567\u20141234567", 8)

    def pu(cid, mark, compat=14, jc=None, overflow=None, word="lists", font="cal", lang="en-US"):
        out.append({"id": cid, "kind": "pu", "target": word + mark, "cut": len(word), "compat": compat, "font": font, "size": 11,
                    "jc": jc, "lang": lang, "overflow": overflow, "params": {}})
        return out[-1]
    for cid, mark in (("comma", ","), ("period", "."), ("semi", ";"), ("colon", ":"), ("excl", "!"), ("quest", "?"),
                      ("paren", ")"), ("pct", "%"), ("rdq", "\u201d"), ("letter", "a")):
        pu("pu_" + cid, mark)
    pu("pu_m15", ",", compat=15)
    pu("pu_both", ",", jc="both")
    pu("pu_nooverflow", ",", overflow="0")
    pu("pu_m11", ",", compat=11)
    pu("pu_ko", ",", word="\ubaa9\ub85d", lang="ko-KR")
    # second round, fixed after the first (every mark of the list hung in modes 14 and 11, none in mode 15 or with overflowPunct 0):
    #   pu_two `lists),`: H6a only the last mark hangs (the word stays while `lists)` fits); H6b both hang (while `lists` fits).
    #   pu_dash `lists-` (a hyphen, not on the list): H7 it does not hang.
    pu("pu_two", "),", )
    pu("pu_dash", "-")
    return out


def prefix(c):
    words = c["params"].get("words")
    return " ".join(PREFIX.split()[:words]) if words else PREFIX


def widths(c):
    """The line widths of the sweep: the line end from before the cut to past the whole target."""
    size, font = c["size"], c["font"]
    head = prefix(c) + " "
    if c["kind"] == "pu" and c["lang"] == "ko-KR":
        a = length(head, font, size) + length(c["target"][:c["cut"]], "mal", size)
        full = a + length(c["target"][c["cut"]:], font, size)
    else:
        a = length(head + c["target"][:c["cut"]], font, size)
        full = length(head + c["target"], font, size)
    lo, hi = (a - 1.5, full + 1.5) if c["kind"] == "pu" else (a - 0.5, full + 0.5)
    step = 0.2 if c["kind"] == "pu" else 1.0
    n = int((hi - lo) / step) + 1
    return [round(lo + step * k, 2) for k in range(n)], a, full


def rpr(c, east=False):
    face = FONTS["mal" if east else c["font"]][0]
    sz = int(round(c["size"] * 2))
    return (f'<w:rPr><w:rFonts w:ascii="{face}" w:hAnsi="{face}" w:eastAsia="{face}" w:cs="{face}"/>'
            f'<w:sz w:val="{sz}"/><w:szCs w:val="{sz}"/></w:rPr>')


def paragraph(c, k, line):
    right = int(round((TEXT_W - line) * 20))
    ppr = (f'<w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/><w:ind w:left="0" w:right="{right}"/>'
           + (f'<w:overflowPunct w:val="{c["overflow"]}"/>' if c["overflow"] is not None else "")
           + (f'<w:jc w:val="{c["jc"]}"/>' if c["jc"] else "") + "</w:pPr>")
    head = prefix(c).replace("Qnnn", f"Q{k:03d}") + " "
    target = c["target"]
    if c["kind"] == "pu" and c["lang"] == "ko-KR":
        runs = (f'<w:r>{rpr(c)}<w:t xml:space="preserve">{escape(head)}</w:t></w:r>'
                f'<w:r>{rpr(c, east=True)}<w:t>{escape(target[:c["cut"]])}</w:t></w:r>'
                f'<w:r>{rpr(c)}<w:t xml:space="preserve">{escape(target[c["cut"]:] + TAIL)}</w:t></w:r>')
    else:
        runs = f'<w:r>{rpr(c)}<w:t xml:space="preserve">{escape(head + target + TAIL)}</w:t></w:r>'
    return f"<w:p>{ppr}{runs}</w:p>"


def write(path, c):
    lines, _, _ = widths(c)
    body = "".join(paragraph(c, k, line) for k, line in enumerate(lines))
    sect = ('<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" '
            'w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>')
    document = XML_HEAD + f"<w:document {W_NS}><w:body>{body}{sect}</w:body></w:document>"
    lang = f'<w:lang w:val="en-US" w:eastAsia="{"ko-KR" if c["lang"] == "ko-KR" else "en-US"}"/>'
    styles = (XML_HEAD + f'<w:styles {W_NS}><w:docDefaults><w:rPrDefault><w:rPr>{lang}</w:rPr></w:rPrDefault>'
              '<w:pPrDefault><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault>'
              '</w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>')
    compat = ("" if c["compat"] == 11 else
              f'<w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" '
              f'w:val="{c["compat"]}"/></w:compat>')
    settings = XML_HEAD + f"<w:settings {W_NS}>{compat}</w:settings>"
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", XML_HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                   '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                   '<Default Extension="xml" ContentType="application/xml"/>'
                   '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
                   '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
                   '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>'
                   "</Types>")
        z.writestr("_rels/.rels", XML_HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                   '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr("word/_rels/document.xml.rels", XML_HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                   '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
                   '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/></Relationships>')
        z.writestr("word/document.xml", document)
        z.writestr("word/styles.xml", styles)
        z.writestr("word/settings.xml", settings)


RPC_E_CALL_REJECTED = -2147418111


def com_retry(fn, *args, **kwargs):
    import pythoncom
    for _ in range(120):
        try:
            return fn(*args, **kwargs)
        except pythoncom.com_error as e:
            if e.args[0] != RPC_E_CALL_REJECTED:
                raise
            time.sleep(0.5)
    raise RuntimeError("Word kept rejecting the call")


def export(directory):
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    cases = experiments()
    for c in cases:
        write(os.path.join(directory, c["id"] + ".docx"), c)
    pythoncom.CoInitialize()
    word = com_retry(wc.DispatchEx, "Word.Application")
    try:
        word.Visible = False
        word.DisplayAlerts = 0
        for c in cases:
            path = os.path.abspath(os.path.join(directory, c["id"] + ".docx"))
            doc = com_retry(word.Documents.Open, FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False,
                            Visible=False, OpenAndRepair=False, NoEncodingDialog=True)
            try:
                com_retry(doc.ExportAsFixedFormat, OutputFileName=path[:-5] + ".pdf", ExportFormat=17, OpenAfterExport=False,
                          OptimizeFor=0, Range=0, Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0,
                          DocStructureTags=False, BitmapMissingFonts=True, UseISO19005_1=False)
            finally:
                com_retry(doc.Close, SaveChanges=0)
            print(c["id"], flush=True)
    finally:
        try:
            com_retry(word.Quit, 0)
        finally:
            pythoncom.CoUninitialize()


def first_lines(pdf):
    """Per paragraph `Qnnn`: the characters of its first line, as (char, x0, x1)."""
    import pymupdf
    out = {}
    with pymupdf.open(pdf) as d:
        rows = []
        for page_no, page in enumerate(d):
            for block in page.get_text("rawdict")["blocks"]:
                for line in block.get("lines", []):
                    chars = [(ch["c"], ch["bbox"][0], ch["bbox"][2]) for span in line["spans"] for ch in span["chars"]]
                    if chars:
                        rows.append((page_no, round(line["spans"][0]["origin"][1], 1), chars))
        rows.sort(key=lambda r: (r[0], r[1]))
        merged = []
        for page_no, y, chars in rows:
            if merged and merged[-1][0] == page_no and abs(merged[-1][1] - y) < 0.5:
                merged[-1][2].extend(chars)
            else:
                merged.append([page_no, y, list(chars)])
        for _, _, chars in merged:
            chars.sort(key=lambda t: t[1])
            text = "".join(c for c, _, _ in chars)
            if text.startswith("Q") and text[1:4].isdigit():
                out[int(text[1:4])] = chars
    return out


def report(directory):
    rows = []
    for c in experiments():
        pdf = os.path.join(directory, c["id"] + ".pdf")
        if not os.path.exists(pdf):
            continue
        lines, a, full = widths(c)
        firsts = first_lines(pdf)
        left = 72.0
        result = []
        for k, line in enumerate(lines):
            chars = firsts.get(k)
            if chars is None:
                continue
            text = "".join(ch for ch, _, _ in chars).rstrip()
            target = c["target"]
            if text.endswith(target):
                state = "whole"
            elif text.endswith(target[:c["cut"]]):
                state = "cut"
            else:
                state = "before"
            # Word's own end of the letters (before the cut) and of the whole target, from a line that holds them
            ends = None
            if state == "whole":
                n = len(text)
                ends = (round(chars[n - len(target) + c["cut"] - 1][2] - left, 2), round(chars[n - 1][2] - left, 2))
            result.append({"line": line, "state": state, "ends": ends})
        rows.append({"id": c["id"], "a": round(a, 2), "full": round(full, 2), "sweep": result})
        states = collections_summary(result)
        print(f'{c["id"]:14} A {a:7.2f} full {full:7.2f} | {states}')
    with open(os.path.join(directory, "linebreak_punct.json"), "w", encoding="utf-8") as f:
        json.dump(rows, f, ensure_ascii=False, indent=1)


def collections_summary(result):
    """The sweep in runs of one state: `state [first line width .. last]`, and Word's ends of a whole target."""
    parts = []
    for r in result:
        if parts and parts[-1][0] == r["state"]:
            parts[-1][2] = r["line"]
        else:
            parts.append([r["state"], r["line"], r["line"]])
    ends = next((r["ends"] for r in result if r["ends"]), None)
    return " ".join(f"{s}[{lo}..{hi}]" for s, lo, hi in parts) + (f" | Word ends letters {ends[0]} whole {ends[1]}" if ends else "")


def main():
    if len(sys.argv) < 3 or sys.argv[1] not in ("run", "report"):
        print(__doc__)
        return
    if sys.argv[1] == "run":
        export(sys.argv[2])
    report(sys.argv[2])


if __name__ == "__main__":
    main()
