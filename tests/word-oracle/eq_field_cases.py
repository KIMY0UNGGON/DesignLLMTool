"""Word 16: EQ fields (`{ eq ... }`) as Word lays them out (docs/office/word-layout-model.md §4.32, record 402).

Letter, 1 in margins, Arial 12, single spacing, no paragraph spacing, mode 15. Every case is three paragraphs: "Before", then
"A" + the field + "Z", then "After". Each case is laid out by a new Word (DispatchEx, hidden) and exported to PDF; the result is
every glyph (text, origin, size, font) and every vector drawing of the page, and the baselines of "Before", "A", "Z" and "After".

Hypotheses (written before measuring; one switch per case, the corpus's 11 fields last):
  H1 the line holding a field is as tall as the field's box: room above its baseline = max(font ascent + gap, box top), below =
     max(font descent, box bottom); the next line's baseline follows at that bottom + the font's ascent (+ gap).
  H2 \\a(e1,...,en): one column, rows a font line (13.8 pt at Arial 12) apart, centred on the baseline's math axis; \\coN puts the
     elements in N columns, row by row; \\hsN adds N pt between columns; columns are centred (\\ac default).
  H3 \\f(a,b): a over b, both at the run's size, centred over a bar as wide as the wider, the bar on the math axis.
  H4 \\r(x): a radical sign as tall as x, then x under a bar; \\r(n,x) puts n small at the sign's top left.
  H5 \\b(x): parentheses as tall as x around it.
  H6 \\i(lo,hi,x): an integral sign (\\su: a sigma, \\pr: a pi) with lo below and hi above it in a smaller size, then x.
  H7 \\s\\upN(x): x raised N pt at the run's size; \\s(x) alone puts x as a superscript.
  H8 \\d\\baN(): moves the following text N pt left; \\d\\foN(): N pt right; nothing is drawn.
  H9 \\x(x): x in a box (four rules) with no extra room.

    python -I tests/word-oracle/eq_field_cases.py run DIR [CASE ...]
    python -I tests/word-oracle/eq_field_cases.py show DIR [CASE ...]
"""
import json
import os
import sys
import zipfile

NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'

SUP = '<w:vertAlign w:val="superscript"/>'
BIG = '<w:sz w:val="40"/>'
TNR = '<w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/>'

CASES = {
    "plain": None,
    "a1": r"eq \a(1)",
    "a2": r"eq \a(1,2)",
    "a3": r"eq \a(1,2,3)",
    "a4": r"eq \a(1,2,3,4)",
    "a3_co3": r"eq \a\co3(1,2,3,2,3,1,3,1,2)",
    "a2_co3_hs3": r"eq \a\co3\hs3(1,2,3,4,5,6)",
    "a3_wide": r"eq \a(1,222,3)",
    "a3_vs3": r"eq \a\vs3(1,2,3)",
    "f": r"eq \f(1,2)",
    "f_wide": r"eq \f(Sum,Count)",
    "f_nest": r"eq \f(1,\r(b))",
    "r": r"eq \r(b)",
    "r_idx": r"eq \r(3,a)",
    "r_tall": r"eq \r(\f(1,2))",
    "b": r"eq \b(x)",
    "b_tall": r"eq \b(\a(5,4,3))",
    "i": r"eq \i(a,b,x)",
    "i_su": r"eq \i\su(i=0,n,x)",
    "i_pr": r"eq \i\pr(i=0,n,x)",
    "s_up": r"eq \s\up9(re)",
    "s": r"eq \s(n)",
    "s_do": r"eq \s\do5(n)",
    "d_ba": r"eq x\d\ba8()y",
    "d_fo": r"eq x\d\fo8()y",
    "x": r"eq \x(p)",
    "f24": (r"eq \f(1,2)", 48),
    "a3_24": (r"eq \a(1,2,3)", 48),
    # The corpus's fields (oxmlsdk__complex0), Arial 12.
    "c01": r"eq \a\co3(1,2,3,2,3,1,3,1,2)",
    "c02": r"eq x = \f(1,2)",
    "c03": r"eq x = -b + \f(\r(b2 - 4ac),2a)",
    "c04": r"eq V\d\ba8()\s\up9(re)\d\ba1()isionary Manuals",
    "c05": r"eq \b(\a\co3\hs3(1,2,3,4,5,6))\b(\a(5,4,3))",
    "c06": r"eq \f(a,b)",
    "c07": r"eq Average = \f(Sum,Count)",
    "c08": r"eq \i(\r(-3,a),\f(1,\r(b)),e\s(n))",
    "c09": r"eq \i\su(i=0,n\s(2),\r(i))",
    "c10": r"eq \i\pr(i=0,n\s(2),\r(i))",
    "c11": r"eq \x(p=(x,y,z))",
    # Record 404: the instruction runs' own formatting. A dict gives the field's runs: `begin` (the begin and end runs' w:rPr),
    # `runs` [(w:rPr, instruction text)], `z` (the w:rPr of "Z", the run after the field).
    "c03_sup": {"runs": [("", r"eq x = -b + \f(\r(b"), (SUP, "2 "), ("", r"- 4ac),2a)")]},
    "sup": {"runs": [("", "eq b"), (SUP, "2")]},
    "sup_frac": {"runs": [("", r"eq \f(b"), (SUP, "2"), ("", ",2)")]},
    "z_big": {"runs": [("", "eq x")], "z": BIG},
    "own_big": {"runs": [(BIG, "eq x")]},
    "begin_big": {"runs": [("", "eq x")], "begin": BIG},
    "part_big": {"runs": [("", "eq x"), (BIG, "y"), ("", "z")]},
    "own_font": {"runs": [(TNR, "eq x")]},
}


def t(text):
    return f'<w:r><w:t xml:space="preserve">{text}</w:t></w:r>'


def esc(text):
    return text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def field(instr):
    return (f'<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve">{esc(instr)}</w:instrText></w:r>'
            '<w:r><w:fldChar w:fldCharType="end"/></w:r>')


def document(case):
    spec = CASES[case]
    size = 24
    if isinstance(spec, tuple):
        spec, size = spec
    rpr = f'<w:rPrDefault><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Arial"/><w:sz w:val="24"/></w:rPr></w:rPrDefault>'
    if isinstance(spec, dict):
        r = lambda rpr: f"<w:r><w:rPr>{rpr}</w:rPr>" if rpr else "<w:r>"
        begin = spec.get("begin", "")
        runs = "".join(f'{r(rpr)}<w:instrText xml:space="preserve">{esc(text)}</w:instrText></w:r>' for rpr, text in spec["runs"])
        mid = (t("A") + f'{r(begin)}<w:fldChar w:fldCharType="begin"/></w:r>{runs}{r(begin)}<w:fldChar w:fldCharType="end"/></w:r>'
               + f'{r(spec.get("z", ""))}<w:t>Z</w:t></w:r>')
        spec = None
    else:
        mid = t("A") + (field(spec) if spec else "") + t("Z")
    if size != 24:
        mid = f'<w:r><w:rPr><w:sz w:val="{size}"/></w:rPr><w:t>A</w:t></w:r>' + \
              field(spec).replace("<w:r>", f'<w:r><w:rPr><w:sz w:val="{size}"/></w:rPr>') + \
              f'<w:r><w:rPr><w:sz w:val="{size}"/></w:rPr><w:t>Z</w:t></w:r>'
    body = (f"<w:p>{t('Before')}</w:p><w:p>{mid}</w:p><w:p>{t('After')}</w:p>"
            '<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" '
            'w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>')
    styles = (f'{HEAD}<w:styles {NS}><w:docDefaults>{rpr}<w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/>'
              '</w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/>'
              '</w:style></w:styles>')
    settings = f'{HEAD}<w:settings {NS}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>'
    return f"{HEAD}<w:document {NS}><w:body>{body}</w:body></w:document>", styles, settings


def write(path, case):
    doc, styles, settings = document(case)
    R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/"
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                   '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                   '<Default Extension="xml" ContentType="application/xml"/>'
                   '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
                   '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
                   '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>'
                   "</Types>")
        z.writestr("_rels/.rels", HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                   f'<Relationship Id="rId1" Type="{R}officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr("word/_rels/document.xml.rels", HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                   f'<Relationship Id="rId1" Type="{R}styles" Target="styles.xml"/><Relationship Id="rId2" Type="{R}settings" Target="settings.xml"/>'
                   "</Relationships>")
        z.writestr("word/document.xml", doc)
        z.writestr("word/styles.xml", styles)
        z.writestr("word/settings.xml", settings)


def read_pdf(pdf):
    import pymupdf
    page = pymupdf.open(pdf)[0]
    glyphs = []
    for block in page.get_text("rawdict")["blocks"]:
        for line in block.get("lines", []):
            for span in line["spans"]:
                for ch in span["chars"]:
                    glyphs.append([ch["c"], round(ch["origin"][0], 2), round(ch["origin"][1], 2), round(ch["bbox"][2] - ch["bbox"][0], 2),
                                   round(span["size"], 2), span["font"]])
    drawings = []
    for d in page.get_drawings():
        items = []
        for it in d["items"]:
            items.append([it[0]] + [[round(p.x, 2), round(p.y, 2)] if hasattr(p, "x") else
                                    ([round(p.x0, 2), round(p.y0, 2), round(p.x1, 2), round(p.y1, 2)] if hasattr(p, "x0") else str(p)) for p in it[1:]])
        drawings.append({"rect": [round(v, 2) for v in d["rect"]], "width": d.get("width"), "fill": d.get("fill"), "items": items})
    return {"glyphs": glyphs, "drawings": drawings}


def run_cases(directory, only=None):
    import pythoncom
    import threading
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    from corpus_roundtrip import Word, retry
    os.makedirs(directory, exist_ok=True)
    out_path = os.path.join(directory, "result.json")
    out = json.load(open(out_path, encoding="utf-8")) if os.path.exists(out_path) else {}
    for case in CASES:
        if only and case not in only:
            continue
        path = os.path.abspath(os.path.join(directory, case + ".docx"))
        pdf = path[:-5] + ".pdf"
        write(path, case)
        word = Word()
        timer = threading.Timer(90, word.kill)
        timer.start()
        doc = None
        try:
            doc = retry(lambda: word.app.Documents.Open(FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False))
            retry(lambda: doc.Fields.Update())
            retry(lambda: doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False))
        finally:
            timer.cancel()
            if doc is not None:
                try:
                    doc.Close(False)
                except Exception:
                    pass
            word.quit()
        out[case] = read_pdf(pdf)
        print(case, len(out[case]["glyphs"]), len(out[case]["drawings"]), flush=True)
        with open(out_path, "w", encoding="utf-8") as f:
            json.dump(out, f, ensure_ascii=False)


def show(directory, only=None):
    out = json.load(open(os.path.join(directory, "result.json"), encoding="utf-8"))
    for case, r in out.items():
        if only and case not in only:
            continue
        g = r["glyphs"]
        marks = {c: (x, y) for c, x, y, *_ in g if c in "BZ"}
        print(f"== {case}  Before y {marks.get('B', (0, 0))[1]}  Z {marks.get('Z')}  After y "
              f"{[y for c, x, y, *_ in g if c == 'f'][-1:]}")
        for c, x, y, w, size, font in g:
            print(f"   {c!r} x {x} y {y} w {w} {size} {font}")
        for d in r["drawings"]:
            print("   draw", d["rect"], d["width"], d["fill"], d["items"][:4])


if __name__ == "__main__":
    if sys.argv[1] == "run":
        run_cases(sys.argv[2], sys.argv[3:] or None)
    elif sys.argv[1] == "show":
        show(sys.argv[2], sys.argv[3:] or None)
