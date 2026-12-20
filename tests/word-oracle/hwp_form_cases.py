# -*- coding: utf-8 -*-
"""Word 16 oracle: Korean forms converted from HWP (bug records 314, 331; docs/office/word-balance-model.md §8).

Two questions the corpus forms kr-nts__09-13 raise:

- `bsp/*`: the width of a balanced space (`w:balanceSingleByteDoubleByteWidth`) whose run has letter spacing (`w:spacing`), and
  in a font whose Hangul is narrower than its em (함초롬바탕, 0.97 em). Each case is written with the setting (`/on`) and
  without it (`/off`).
- `ltx/*`: where a table's first cell text starts in a document with no `compatibilityMode` but the `w:compat` options the HWP
  converter writes (the product moves such tables left by the cell margin, word-layout-model.md §4.8).

Every case stores its document, styles and settings parts in `params.parts`; the product test builds the same package from them.

    python -I tests/word-oracle/hwp_form_cases.py build DIR
    python -I tests/word-oracle/hwp_form_cases.py measure DIR OUT.jsonl
"""
import datetime
import json
import os
import sys
import time
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import layout_model_cases as L  # noqa: E402

HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
W = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
FACES = {"hcr": "함초롬바탕", "bat": "Batang", "tnr": "Times New Roman"}
BALANCE = "<w:balanceSingleByteDoubleByteWidth/>"
MODE = '<w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="{}"/>'
# The options of the HWP converter's `w:compat`, in its order (kr-nts__09-13).
HWP_OPTIONS = ["spaceForUL", "balanceSingleByteDoubleByteWidth", "doNotLeaveBackslashAlone", "ulTrailSpace", "doNotExpandShiftReturn",
               "adjustLineHeightInTable", "useFELayout"]


def esc(text):
    return text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def rpr(latin="hcr", east="hcr", size=10, spacing=0):
    a, e = FACES[latin], FACES[east]
    sp = f'<w:spacing w:val="{spacing}"/>' if spacing else ""
    half = int(round(size * 2))
    return (f'<w:rPr><w:rFonts w:ascii="{a}" w:hAnsi="{a}" w:eastAsia="{e}" w:cs="{a}"/>{sp}'
            f'<w:sz w:val="{half}"/><w:szCs w:val="{half}"/></w:rPr>')


def r(text, **kw):
    return f'<w:r>{rpr(**kw)}<w:t xml:space="preserve">{esc(text)}</w:t></w:r>'


def para(body, ppr=""):
    return f'<w:p><w:pPr>{ppr}<w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>{rpr()}</w:pPr>{body}</w:p>'


def document(body):
    sect = ('<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" '
            'w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>')
    first = para(r("B001 before", latin="tnr", east="bat", size=12))
    return f"{HEAD}<w:document {W}><w:body>{first}{body}{sect}</w:body></w:document>"


def styles():
    return (f'{HEAD}<w:styles {W}><w:docDefaults><w:rPrDefault>{rpr()}</w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:before="0" '
            'w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>'
            '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
            '<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" '
            'w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/>'
            '<w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style></w:styles>')


def settings(compat):
    return f'{HEAD}<w:settings {W}><w:defaultTabStop w:val="800"/><w:compat>{compat}</w:compat></w:settings>'


def case(cid, params, body, compat):
    return {"id": cid, "family": cid.split("/")[0], "params": dict(params, parts={"document": document(body), "styles": styles(),
                                                                                   "settings": settings(compat)})}


def pair(cid, params, body, mode=15):
    """The case with the setting (`/on`) and without it (`/off`); `mode` None leaves out `compatibilityMode`."""
    tail = MODE.format(mode) if mode else ""
    return [case(f"{cid}/{state}", dict(params, balance=state), body, (BALANCE if state == "on" else "") + tail) for state in ("on", "off")]


SPACINGS = (-20, -9, 0, 9, 20)


def spacing_body(face, size):
    """Per letter spacing (twips): one space and five spaces between Hangul, then a space between Hangul and Latin text."""
    body = ""
    for s in SPACINGS:
        body += para(r("가 나 다", latin=face, east=face, size=size, spacing=s))
        body += para(r("가     나", latin=face, east=face, size=size, spacing=s))
    for s in (-9, 9):
        body += para(r("가 abc", latin=face, east=face, size=size, spacing=s))
    return body


def fam_bsp():
    out = []
    out += pair("bsp/hcr", {"face": "함초롬바탕", "size": 10, "spacing": SPACINGS}, spacing_body("hcr", 10))
    out += pair("bsp/bat", {"face": "Batang", "size": 10, "spacing": SPACINGS}, spacing_body("bat", 10))
    out += pair("bsp/hcr12", {"face": "함초롬바탕", "size": 12, "spacing": SPACINGS}, spacing_body("hcr", 12))
    out += pair("bsp/none", {"face": "함초롬바탕", "size": 10, "spacing": SPACINGS, "compat": "none"}, spacing_body("hcr", 10), mode=None)
    mix = (para(r("가", east="hcr") + r(" ", latin="bat", east="bat") + r("나", east="hcr"))
           + para(r("가", latin="bat", east="bat") + r(" ", east="hcr") + r("나", latin="bat", east="bat"))
           + para(r("가") + r(" ", latin="tnr", east="hcr") + r("나"))
           + para(r("가") + r(" ", latin="tnr", east="bat") + r("나"))
           + para(r("가") + r("     ", spacing=-9) + r("나"))
           + para(r("가", spacing=-9) + r("     ") + r("나", spacing=-9))
           + para(r("가", spacing=-9) + r("     ", spacing=-20) + r("나", spacing=9))
           + para(r("⑤ abc"))
           + para(r("abc ⑤"))
           + para(r(" ⑤ 가")))
    out += pair("bsp/mix", {"runs": "space run in another face (bat/hcr, hcr/bat, tnr+hcr, tnr+bat); spacing on the spaces only, "
                                    "on the Hangul only, both differing; ⑤ before and after a space"}, mix)
    return out


def table(cell_par, tbl_extra="", overlap=True, cell_mar=True):
    pr = ('<w:tblOverlap w:val="never"/>' if overlap else "") + '<w:tblW w:w="9000" w:type="dxa"/>'
    pr += ('<w:tblBorders><w:top w:val="single" w:color="000000" w:sz="3"/><w:left w:val="single" w:color="000000" w:sz="3"/>'
           '<w:bottom w:val="single" w:color="000000" w:sz="3"/><w:right w:val="single" w:color="000000" w:sz="3"/></w:tblBorders>')
    pr += '<w:tblLayout w:type="fixed"/>' + tbl_extra
    if cell_mar:
        pr += ('<w:tblCellMar><w:top w:w="57" w:type="dxa"/><w:left w:w="57" w:type="dxa"/><w:bottom w:w="57" w:type="dxa"/>'
               '<w:right w:w="57" w:type="dxa"/></w:tblCellMar>')
    tc = ('<w:tcPr><w:tcW w:w="9000" w:type="dxa"/><w:tcBorders><w:top w:val="single" w:color="000000" w:sz="9"/><w:left '
          'w:val="single" w:color="000000" w:sz="9"/><w:bottom w:val="single" w:color="000000" w:sz="3"/><w:right w:val="single" '
          'w:color="000000" w:sz="9"/></w:tcBorders></w:tcPr>')
    return f'<w:tbl><w:tblPr>{pr}</w:tblPr><w:tblGrid><w:gridCol w:w="9000"/></w:tblGrid><w:tr><w:tc>{tc}{cell_par}</w:tc></w:tr></w:tbl>'


def fam_ltx():
    cell = para(r("가나다 abc"), ppr='<w:ind w:left="100" w:right="100"/>')
    after = para(r("AFTER line", latin="tnr", east="bat", size=12))
    hwp = "".join(f"<w:{o}/>" for o in HWP_OPTIONS)
    out = [
        case("ltx/hwp", {"compat": "HWP options, no mode"}, table(cell) + after, hwp),
        case("ltx/hwp15", {"compat": "HWP options, mode 15"}, table(cell) + after, hwp + MODE.format(15)),
        case("ltx/hwp14", {"compat": "HWP options, mode 14"}, table(cell) + after, hwp + MODE.format(14)),
        case("ltx/empty", {"compat": "empty"}, table(cell) + after, ""),
        case("ltx/nooverlap", {"compat": "HWP options, no mode", "table": "no tblOverlap"}, table(cell, overlap=False) + after, hwp),
        case("ltx/nocellmar", {"compat": "HWP options, no mode", "table": "no tblCellMar"}, table(cell, cell_mar=False) + after, hwp),
    ]
    for o in HWP_OPTIONS:
        out.append(case(f"ltx/only_{o}", {"compat": f"only {o}"}, table(cell) + after, f"<w:{o}/>"))
    return out


def fam_amb():
    """A space beside an ambiguous-width symbol (⑤ U+2464, ○ U+25CB) with Hangul or Latin text beyond it."""
    texts = [" ⑤ 가", " ⑤ abc", " ⑤가", "가 ⑤ abc", "abc ⑤ 가", "abc ⑤ abc", " ○ 가", " a 가", " 1 가", "x ⑤ 가", "⑤  가", "가 ⑤"]
    body = "".join(para(r(t)) for t in texts) + para(r(" ") + r("⑤") + r(" ") + r("가"))
    return pair("amb", {"texts": texts + ["' ' '⑤' ' ' '가' in four runs"]}, body)


def styles_bare(defaults=True, table_style=True):
    s = styles()
    if not defaults:
        s = s[:s.index("<w:docDefaults>")] + s[s.index("</w:docDefaults>") + len("</w:docDefaults>"):]
    if not table_style:
        s = s[:s.index('<w:style w:type="table"')] + "</w:styles>"
    return s


def fam_ltx2():
    """The corpus forms' styles part has no `w:docDefaults` and no table style; their table opens the body."""
    cell = para(r("가나다 abc"), ppr='<w:ind w:left="100" w:right="100"/>')
    after = para(r("AFTER line", latin="tnr", east="bat", size=12))
    hwp = "".join(f"<w:{o}/>" for o in HWP_OPTIONS)
    out = []
    for name, defaults, table_style in (("nodefaults", False, True), ("notablestyle", True, False), ("bare", False, False)):
        c = case(f"ltx2/{name}", {"compat": "HWP options, no mode", "styles": name}, table(cell) + after, hwp)
        c["params"]["parts"]["styles"] = styles_bare(defaults, table_style)
        out.append(c)
    c = case("ltx2/bare15", {"compat": "HWP options, mode 15", "styles": "bare"}, table(cell) + after, hwp + MODE.format(15))
    c["params"]["parts"]["styles"] = styles_bare(False, False)
    out.append(c)
    c = case("ltx2/first", {"compat": "HWP options, no mode", "body": "table first"}, table(cell) + after, hwp)
    doc = c["params"]["parts"]["document"]
    first = para(r("B001 before", latin="tnr", east="bat", size=12))
    c["params"]["parts"]["document"] = doc.replace(first, "", 1)
    out.append(c)
    return out


def fam_ltx3():
    """Which part of the default table style the legacy move needs: its `w:tblInd`, its `w:tblCellMar`, or the style itself; and
    a `w:tblInd` of the table's own without a table style."""
    cell = para(r("가나다 abc"), ppr='<w:ind w:left="100" w:right="100"/>')
    after = para(r("AFTER line", latin="tnr", east="bat", size=12))
    hwp = "".join(f"<w:{o}/>" for o in HWP_OPTIONS)
    ind = '<w:tblInd w:w="0" w:type="dxa"/>'
    mar = ('<w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/>'
           '<w:right w:w="108" w:type="dxa"/></w:tblCellMar>')
    out = []
    for name, style_pr, tbl_extra in (("style_noind", mar, ""), ("style_nomar", ind, ""), ("style_empty", "", ""),
                                      ("style_ind200", ind + mar, '<w:tblInd w:w="200" w:type="dxa"/>'),
                                      ("nostyle_ind0", None, ind), ("nostyle_ind200", None, '<w:tblInd w:w="200" w:type="dxa"/>')):
        tbl = table(cell)
        if tbl_extra:
            tbl = tbl.replace('<w:tblLayout w:type="fixed"/>', tbl_extra + '<w:tblLayout w:type="fixed"/>', 1)
        c = case(f"ltx3/{name}", {"compat": "HWP options, no mode", "table style": style_pr, "tblPr": tbl_extra}, tbl + after, hwp)
        s = styles_bare(False, False)
        if style_pr is not None:
            s = s.replace("</w:styles>", '<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/>'
                          f'<w:tblPr>{style_pr}</w:tblPr></w:style></w:styles>')
        c["params"]["parts"]["styles"] = s
        out.append(c)
    return out


def fam_amb2():
    """A space at the start of a paragraph or after a line break, before Latin text."""
    body = (para(r(" abc")) + para(r("abc") + f'<w:r>{rpr()}<w:br/></w:r>' + r(" abc")) + para(r("가") + f'<w:r>{rpr()}<w:br/></w:r>' + r(" abc"))
            + para(r("abc  def")))
    return pair("amb2", {"texts": "' abc', 'abc' br ' abc', '가' br ' abc', 'abc  def'"}, body)


DBL_FACES = {"bat": "Batang", "mal": "Malgun Gothic", "gul": "Gulim", "gun": "Gungsuh", "hcr": "함초롬바탕", "hcrd": "함초롬돋움",
             "hgot": "한컴 고딕", "nsans": "Noto Sans KR", "nserif": "Noto Serif KR", "msg": "MS Gothic", "sim": "SimSun",
             "yug": "Yu Gothic", "batche": "BatangChe"}


def fam_dbl():
    """The character spacing of East Asian letters with the setting: per face, Hangul, kana and Han, a space and Latin letters, at
    −1 pt (`w:spacing` −20)."""
    FACES.update(DBL_FACES)
    body = "".join(para(r("가나 あ漢ab", latin=k, east=k, spacing=-20)) for k in DBL_FACES)
    body += "".join(para(r("가나 あ漢ab", latin="tnr", east=k, spacing=-20)) for k in ("bat", "hcr", "mal"))
    return pair("dbl", {"faces": list(DBL_FACES.values()) + ["TNR + Batang", "TNR + 함초롬바탕", "TNR + Malgun Gothic"], "spacing": -20}, body)


def all_cases():
    FACES.update(DBL_FACES)
    return fam_bsp() + fam_ltx() + fam_amb() + fam_ltx2() + fam_ltx3() + fam_amb2() + fam_dbl()


def write(path, c):
    parts = c["params"]["parts"]
    ct = "application/vnd.openxmlformats-officedocument.wordprocessingml"
    rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    files = {
        "[Content_Types].xml": (f'{HEAD}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" '
                                'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" '
                                f'ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{ct}.document.main+xml"/>'
                                f'<Override PartName="/word/styles.xml" ContentType="{ct}.styles+xml"/><Override PartName="/word/settings.xml" '
                                f'ContentType="{ct}.settings+xml"/></Types>'),
        "_rels/.rels": (f'{HEAD}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" '
                        f'Type="{rel}/officeDocument" Target="word/document.xml"/></Relationships>'),
        "word/_rels/document.xml.rels": (f'{HEAD}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                                         f'<Relationship Id="rId1" Type="{rel}/styles" Target="styles.xml"/><Relationship Id="rId2" '
                                         f'Type="{rel}/settings" Target="settings.xml"/></Relationships>'),
        "word/document.xml": parts["document"],
        "word/styles.xml": parts["styles"],
        "word/settings.xml": parts["settings"],
    }
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, xml in files.items():
            z.writestr(name, xml.encode("utf-8"))


def build(directory):
    os.makedirs(directory, exist_ok=True)
    for c in all_cases():
        write(os.path.join(directory, c["id"].replace("/", "_") + ".docx"), c)


def retry(fn, *args, **kw):
    """`fn` again while Word answers RPC_E_CALL_REJECTED (busy)."""
    for k in range(30):
        try:
            return fn(*args, **kw)
        except Exception as e:  # pywintypes.com_error
            if getattr(e, "hresult", None) != -2147418111 or k == 29:
                raise
            time.sleep(0.5)


def measure(directory, out):
    import pythoncom
    import win32com.client as wc
    os.makedirs(directory, exist_ok=True)
    cases = all_cases()
    pythoncom.CoInitialize()
    word = wc.DispatchEx("Word.Application")  # a new instance of our own; other Word windows are not touched
    word.Visible = False
    word.DisplayAlerts = 0
    meta = {"word": retry(lambda: word.Version), "build": retry(lambda: word.Build), "dpi": L.dpi_info(), "cases": len(cases),
            "date": str(datetime.date.today()), "generator": "tests/word-oracle/hwp_form_cases.py measure", "file": os.path.basename(out),
            "chars": "page 1 lines as [[char (spaces too), origin x, origin y, advance, font, size]]",
            "drawings": "per page [x0, y0, x1, y1, fill, stroke, width]"}
    records = []
    try:
        for c in cases:
            path = os.path.join(directory, c["id"].replace("/", "_") + ".docx")
            write(path, c)
            pdf = path[:-5] + ".pdf"
            if os.path.exists(pdf):
                os.remove(pdf)
            doc = retry(word.Documents.Open, FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False, Visible=False,
                        OpenAndRepair=False, NoEncodingDialog=True)
            try:
                retry(doc.Repaginate)
                retry(doc.ExportAsFixedFormat, OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0, Range=0, Item=0,
                      IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0, DocStructureTags=False, BitmapMissingFonts=True,
                      UseISO19005_1=False)
                rec_mode = retry(lambda: doc.CompatibilityMode)
            finally:
                retry(doc.Close, SaveChanges=0)
            rec = {"id": c["id"], "family": c["family"], "params": c["params"], "compatibility_mode": rec_mode}
            rec.update(L.read_pdf8(pdf, c))
            rec["chars"] = L.chars9(pdf)
            records.append(rec)
            print(c["id"], rec["pages"], len(rec["chars"]), rec_mode, flush=True)
    finally:
        try:
            word.Quit(0)
        finally:
            pythoncom.CoUninitialize()
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps({"meta": meta}, ensure_ascii=False) + "\n")
        for rec in records:
            f.write(json.dumps(rec, ensure_ascii=False) + "\n")


def main():
    if len(sys.argv) == 3 and sys.argv[1] == "build":
        build(sys.argv[2])
    elif len(sys.argv) == 4 and sys.argv[1] == "measure":
        measure(sys.argv[2], sys.argv[3])
    else:
        print(__doc__)


if __name__ == "__main__":
    main()
