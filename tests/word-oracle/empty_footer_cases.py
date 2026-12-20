"""Word 16: the room a footer or header without text takes from the body (docs/office/word-layout-model.md §4.39, record 420).

Letter, left/right/top margins 1 in, bottom margin 14 pt, footer and header distance 36 pt, compatibility mode 15. The body is a
tower of empty paragraphs of exact height 1 pt, so the number of them on page 1 gives the body's bottom to 1 pt: the last one
on page 1 ends at top + n, the next would end past the bottom. The header cases move the top margin to 14 pt instead and read the
first paragraph's top. One variable per case; `F` is the footer (or header) part's body XML, None for no part.

    python -I tests/word-oracle/empty_footer_cases.py run DIR [CASE ...]
"""
import json
import os
import sys
import zipfile

NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"'
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
EXACT10 = '<w:p><w:pPr><w:spacing w:line="200" w:lineRule="exact"/></w:pPr></w:p>'
SZ0 = '<w:p><w:pPr><w:spacing w:line="0" w:lineRule="atLeast"/><w:rPr><w:sz w:val="0"/><w:szCs w:val="0"/></w:rPr></w:pPr></w:p>'

# name: (edge "footer"/"header", part body XML or None, bottom (top) margin in twips)
CASES = {
    "none": ("footer", None, 280),
    "f_text": ("footer", '<w:p><w:r><w:t>X</w:t></w:r></w:p>', 280),
    "f_exact10": ("footer", EXACT10, 280),
    "f_auto": ("footer", "<w:p/>", 280),
    "f_auto_sz20": ("footer", '<w:p><w:pPr><w:rPr><w:sz w:val="40"/></w:rPr></w:pPr></w:p>', 280),
    "f_exact10_after": ("footer", '<w:p><w:pPr><w:spacing w:after="200" w:line="200" w:lineRule="exact"/></w:pPr></w:p>', 280),
    "f_two_exact10": ("footer", EXACT10 + EXACT10, 280),
    "f_sz0": ("footer", SZ0, 280),
    "f_exact10_b72": ("footer", EXACT10, 1440),
    "f_empty_run": ("footer", '<w:p><w:pPr><w:spacing w:line="200" w:lineRule="exact"/></w:pPr><w:r><w:t></w:t></w:r></w:p>', 280),
    "f_space": ("footer", '<w:p><w:pPr><w:spacing w:line="200" w:lineRule="exact"/></w:pPr><w:r><w:t xml:space="preserve"> </w:t></w:r></w:p>', 280),
    "h_exact10": ("header", EXACT10, 280),
    "h_auto": ("header", "<w:p/>", 280),
    "h_none": ("header", None, 280),
}
TOWER = 800


def document(case):
    edge, part, margin = CASES[case]
    top, bottom = (margin, 1440) if edge == "header" else (1440, margin)
    ref = f'<w:{edge}Reference w:type="default" r:id="rId9"/>' if part is not None else ""
    tower = '<w:p><w:pPr><w:spacing w:line="20" w:lineRule="exact"/></w:pPr></w:p>' * TOWER
    body = (tower + f'<w:sectPr>{ref}<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="{top}" w:right="1440" w:bottom="{bottom}" '
            'w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>')
    rpr = '<w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/></w:rPr></w:rPrDefault>'
    styles = (f'{HEAD}<w:styles {NS}><w:docDefaults>{rpr}<w:pPrDefault><w:pPr><w:widowControl w:val="0"/><w:spacing w:after="0" w:line="240" w:lineRule="auto"/>'
              '</w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/>'
              '</w:style></w:styles>')
    settings = f'{HEAD}<w:settings {NS}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>'
    tag = "ftr" if edge == "footer" else "hdr"
    part_xml = f"{HEAD}<w:{tag} {NS}>{part}</w:{tag}>" if part is not None else None
    return f"{HEAD}<w:document {NS}><w:body>{body}</w:body></w:document>", styles, settings, edge, part_xml


def write(path, case):
    doc, styles, settings, edge, part = document(case)
    R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/"
    ct = "footer" if edge == "footer" else "header"
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                   '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                   '<Default Extension="xml" ContentType="application/xml"/>'
                   '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
                   '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
                   '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>'
                   + (f'<Override PartName="/word/part1.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.{ct}+xml"/>' if part else "")
                   + "</Types>")
        z.writestr("_rels/.rels", HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                   f'<Relationship Id="rId1" Type="{R}officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr("word/_rels/document.xml.rels", HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                   f'<Relationship Id="rId1" Type="{R}styles" Target="styles.xml"/><Relationship Id="rId2" Type="{R}settings" Target="settings.xml"/>'
                   + (f'<Relationship Id="rId9" Type="{R}{ct}" Target="part1.xml"/>' if part else "")
                   + "</Relationships>")
        z.writestr("word/document.xml", doc)
        z.writestr("word/styles.xml", styles)
        z.writestr("word/settings.xml", settings)
        if part:
            z.writestr("word/part1.xml", part)


def measure(doc):
    """(paragraphs on page 1, top of paragraph 1, top of the last paragraph on page 1) in points."""
    paras = doc.Paragraphs
    first = paras(1).Range
    top = first.Information(6)
    # Binary search for the first paragraph on page 2.
    lo, hi = 1, TOWER
    while lo < hi:
        mid = (lo + hi) // 2
        if paras(mid).Range.Information(3) >= 2:
            hi = mid
        else:
            lo = mid + 1
    n = lo - 1
    return n, round(top, 2), round(paras(n).Range.Information(6), 2)


def run_cases(directory, only=None):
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
        write(path, case)
        word = Word()
        timer = threading.Timer(120, word.kill)
        timer.start()
        doc = None
        try:
            doc = retry(lambda: word.app.Documents.Open(FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False))
            retry(lambda: doc.Repaginate())
            n, top, last = retry(lambda: measure(doc))
        finally:
            timer.cancel()
            if doc is not None:
                try:
                    doc.Close(False)
                except Exception:
                    pass
            word.quit()
        out[case] = {"page1": n, "top": top, "last_top": last, "bottom_in": [round(last + 1, 2), round(last + 2, 2)]}
        print(case, out[case], flush=True)
        with open(out_path, "w", encoding="utf-8") as f:
            json.dump(out, f, ensure_ascii=False)


if __name__ == "__main__":
    if sys.argv[1] == "run":
        run_cases(sys.argv[2], sys.argv[3:] or None)
    elif sys.argv[1] == "build":
        os.makedirs(sys.argv[2], exist_ok=True)
        for case in CASES:
            write(os.path.join(sys.argv[2], case + ".docx"), case)
