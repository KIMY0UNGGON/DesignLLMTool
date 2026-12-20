"""What Word 16 applies to a DOCX without word/styles.xml, without w:docDefaults or without w:sectPr (bugs record 256).

    python -I tests/word-oracle/no_styles_defaults.py measure DIR     build the cases, open each in Word, cache DIR/defaults.json
    python -I tests/word-oracle/no_styles_defaults.py score DIR       test the hypotheses against the cache

Each case is a minimal package with two paragraphs "Hello 가나다" and one part left out or cut down (one variable each). Word is
read through COM (the first paragraph's font, size, spacing and line rule, the Normal style, the section's page setup) and through
its PDF (the baselines of the two paragraphs). Word is our own DispatchEx instance; the default printer is not changed.
"""
import json
import os
import sys
import time
import zipfile

NS_W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
NS_R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
TEXT = "Hello 가나다"
SECT_A4 = ('<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" '
           'w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>')
TNR_DD = ('<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" '
          'w:eastAsia="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr></w:rPrDefault>'
          '<w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>')
NORMAL = '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'


def styles(inner):
    return HEAD + f'<w:styles xmlns:w="{NS_W}">{inner}</w:styles>'


# (name, styles.xml or None, sectPr or None): one variable each against `full` (TNR 12 defaults, A4, 1 in margins).
CASES = [
    ("full", styles(TNR_DD + NORMAL), SECT_A4),
    ("no_styles", None, SECT_A4),
    ("no_styles_no_sect", None, None),
    ("no_sect", styles(TNR_DD + NORMAL), None),
    ("empty_sect", styles(TNR_DD + NORMAL), "<w:sectPr/>"),
    ("pgsz_only", styles(TNR_DD + NORMAL), '<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>'),
    ("pgmar_only", styles(TNR_DD + NORMAL), '<w:sectPr><w:pgMar w:top="1000" w:right="1100" w:bottom="1200" w:left="1300" w:header="500" w:footer="600" w:gutter="0"/></w:sectPr>'),
    ("pgmar_partial", styles(TNR_DD + NORMAL), '<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1000" w:left="1300"/></w:sectPr>'),
    ("no_docdefaults", styles(NORMAL), SECT_A4),
    ("empty_styles", styles(""), SECT_A4),
    ("rpr_default_only", styles(TNR_DD.split("<w:pPrDefault>")[0] + "</w:docDefaults>" + NORMAL), SECT_A4),
    ("ppr_default_only", styles("<w:docDefaults>" + TNR_DD.split("</w:rPrDefault>")[1] + NORMAL), SECT_A4),
    ("empty_docdefaults", styles("<w:docDefaults/>" + NORMAL), SECT_A4),
    ("theme_fonts_no_theme", styles('<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:asciiTheme="minorHAnsi" w:eastAsiaTheme="minorEastAsia" '
                                    'w:hAnsiTheme="minorHAnsi" w:cstheme="minorBidi"/><w:sz w:val="24"/></w:rPr></w:rPrDefault></w:docDefaults>' + NORMAL), SECT_A4),
]


def write(path, styles_xml, sect):
    body = "".join(f'<w:p><w:r><w:t xml:space="preserve">{TEXT}</w:t></w:r></w:p>' for _ in range(2))
    doc = HEAD + f'<w:document xmlns:w="{NS_W}" xmlns:r="{NS_R}"><w:body>{body}{sect or ""}</w:body></w:document>'
    ct = ('<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
          '<Default Extension="xml" ContentType="application/xml"/>'
          '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>')
    rels = ""
    if styles_xml is not None:
        ct += '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
        rels = f'<Relationship Id="rId1" Type="{NS_R}/styles" Target="styles.xml"/>'
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", HEAD + f'<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">{ct}</Types>')
        z.writestr("_rels/.rels", HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" '
                   f'Type="{NS_R}/officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr("word/_rels/document.xml.rels", HEAD + f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}</Relationships>')
        z.writestr("word/document.xml", doc)
        if styles_xml is not None:
            z.writestr("word/styles.xml", styles_xml)


def retry(fn, *a, **kw):
    for _ in range(60):
        try:
            return fn(*a, **kw)
        except Exception as ex:  # RPC_E_CALL_REJECTED / server busy
            if getattr(ex, "hresult", None) in (-2147418111, -2147417846) or "-2147418111" in str(ex):
                time.sleep(0.5)
                continue
            raise
    return fn(*a, **kw)


def baselines(pdf):
    import pymupdf
    with pymupdf.open(pdf) as d:
        page = d[0]
        out = []
        for block in page.get_text("rawdict")["blocks"]:
            for line in block.get("lines", []):
                for s in line.get("spans", []):
                    for ch in s.get("chars", []):
                        if ch["c"] == "H":
                            out.append([round(ch["origin"][0], 3), round(ch["origin"][1], 3), round(s["size"], 3), s["font"]])
        return {"pages": len(d), "size": [round(page.rect.width, 2), round(page.rect.height, 2)], "H": out}


def measure(directory):
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")  # our own instance; other Word windows are not touched
    rows = {}
    try:
        word.Visible = False
        word.DisplayAlerts = 0
        for name, styles_xml, sect in CASES:
            path = os.path.abspath(os.path.join(directory, f"defaults_{name}.docx"))
            write(path, styles_xml, sect)
            pdf = path[:-5] + ".pdf"
            if os.path.exists(pdf):
                os.remove(pdf)
            doc = retry(word.Documents.Open, FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False, Visible=False)
            try:
                p = retry(lambda: doc.Paragraphs(1))
                f = p.Range.Font
                normal = doc.Styles(-1)
                ps = doc.Sections(1).PageSetup
                row = {
                    "font": [f.Name, f.NameAscii, f.NameOther, f.NameFarEast], "size": f.Size,
                    "before": p.SpaceBefore, "after": p.SpaceAfter, "line": p.LineSpacing, "rule": p.LineSpacingRule,
                    "normal": [normal.Font.Name, normal.Font.NameFarEast, normal.Font.Size, normal.ParagraphFormat.SpaceAfter, normal.ParagraphFormat.LineSpacing, normal.ParagraphFormat.LineSpacingRule],
                    "page": [ps.PageWidth, ps.PageHeight], "margins": [ps.TopMargin, ps.RightMargin, ps.BottomMargin, ps.LeftMargin],
                    "header_footer": [ps.HeaderDistance, ps.FooterDistance], "compat": doc.CompatibilityMode,
                    "lang": p.Range.LanguageID, "lang_fe": p.Range.LanguageIDFarEast,
                }
                retry(doc.ExportAsFixedFormat, OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0, Range=0,
                      Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0, DocStructureTags=False,
                      BitmapMissingFonts=True, UseISO19005_1=False)
            finally:
                retry(doc.Close, SaveChanges=0)
            row["pdf"] = baselines(pdf)
            rows[name] = row
            print(name, json.dumps(row, ensure_ascii=False), flush=True)
        with open(os.path.join(directory, "defaults.json"), "w", encoding="utf-8", newline="\n") as fh:
            json.dump({"word": word.Build, "rows": rows}, fh, ensure_ascii=False, indent=1)
    finally:
        word.Quit(0)
        pythoncom.CoUninitialize()


# ---- hypotheses ----------------------------------------------------------------------------------------------------------------
# Word's Normal template (Korean UI): 맑은 고딕 10 pt, after 8 pt, 1.08 lines (259/240), A4, top 1701 tw (85.05 pt), others 1440 tw.
NORMAL_DOTM = {"font": "맑은 고딕", "size": 10, "after": 8, "line": 12 * 259 / 240, "page": [595.3, 841.9], "margins": [85.05, 72, 72, 72]}


def close(a, b, tol=0.06):
    return abs(a - b) <= tol


def hypotheses():
    def template_font(r):
        return r["font"][0] == NORMAL_DOTM["font"] and close(r["size"], NORMAL_DOTM["size"])

    def template_para(r):
        return close(r["after"], NORMAL_DOTM["after"]) and r["rule"] == 5 and close(r["line"], NORMAL_DOTM["line"])

    def template_page(r):
        return all(close(a, b, 0.1) for a, b in zip(r["page"] + r["margins"], NORMAL_DOTM["page"] + NORMAL_DOTM["margins"]))

    def tnr(r):
        return r["font"][0] == "Times New Roman" and close(r["size"], 12)

    def spec_para(r):  # no spacing after, single lines
        return close(r["after"], 0) and r["rule"] == 0
    return [
        ("no styles.xml: the Normal template's font and size", ["no_styles", "no_styles_no_sect"], template_font),
        ("no styles.xml: the Normal template's spacing (after 8 pt, 1.08 lines)", ["no_styles", "no_styles_no_sect"], template_para),
        ("no sectPr: the Normal template's page and margins", ["no_sect", "no_styles_no_sect"], template_page),
        ("empty sectPr: the Normal template's page and margins", ["empty_sect"], template_page),
        ("styles.xml without docDefaults: the Normal template's font and size", ["no_docdefaults", "empty_styles", "empty_docdefaults"], template_font),
        ("styles.xml without docDefaults: the Normal template's spacing", ["no_docdefaults", "empty_styles", "empty_docdefaults"], template_para),
        ("styles.xml without docDefaults: Times New Roman 10 pt (Word's built-in)", ["no_docdefaults", "empty_styles", "empty_docdefaults"],
         lambda r: r["font"][0] == "Times New Roman" and close(r["size"], 10)),
        ("styles.xml without docDefaults: no spacing after, single lines (spec-like)", ["no_docdefaults", "empty_styles", "empty_docdefaults"], spec_para),
        ("rPrDefault only: spacing after 0, single", ["rpr_default_only"], spec_para),
        ("pPrDefault only: Times New Roman 10 pt", ["ppr_default_only"], lambda r: r["font"][0] == "Times New Roman" and close(r["size"], 10)),
        ("full case: TNR 12, after 0, single", ["full"], lambda r: tnr(r) and spec_para(r)),
    ]


def score(directory):
    rows = json.load(open(os.path.join(directory, "defaults.json"), encoding="utf-8"))["rows"]
    for name, r in rows.items():
        print(f"{name:22} {r['font'][0]:16} {r['size']:5} after {r['after']:5} line {r['line']:6.2f} rule {r['rule']} page {r['page']} "
              f"margins {r['margins']} hf {r['header_footer']} H {[h[:2] for h in r['pdf']['H']]}")
    for text, cases, test in hypotheses():
        hits = sum(1 for c in cases if c in rows and test(rows[c]))
        print(f"{hits}/{len(cases)}  {text}")


if __name__ == "__main__":
    if len(sys.argv) < 3:
        print(__doc__)
        sys.exit(2)
    {"measure": measure, "score": score}[sys.argv[1]](sys.argv[2])
