"""Word 16: the face of Hangul in text whose `w:rFonts` names no East Asian face (docs/office/word-layout-model.md §4.42, record 423).

Letter, 1 in margins, document default font Times New Roman 12 (`w:ascii`, `w:hAnsi`, `w:cs` only), single spacing, no space after,
compatibility mode 15. The body is "Abc 가나다 Abc" and "Xyz". One variable per case: the default `w:lang w:eastAsia`, a theme part
and its minor Hangul face, or an `w:eastAsia` face named (control). The result is every span (page, baseline, x, font, text).

    python -I tests/word-oracle/ea_fallback_cases.py run DIR [CASE ...]
"""
import json
import os
import sys
import zipfile

NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'


def theme(hang, ea=""):
    font = f'<a:latin typeface="Calibri"/><a:ea typeface="{ea}"/><a:cs typeface=""/>' + (f'<a:font script="Hang" typeface="{hang}"/>' if hang else "")
    return (HEAD + '<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Office"><a:themeElements>'
            '<a:clrScheme name="Office"><a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>'
            '<a:dk2><a:srgbClr val="44546A"/></a:dk2><a:lt2><a:srgbClr val="E7E6E6"/></a:lt2><a:accent1><a:srgbClr val="4472C4"/></a:accent1>'
            '<a:accent2><a:srgbClr val="ED7D31"/></a:accent2><a:accent3><a:srgbClr val="A5A5A5"/></a:accent3><a:accent4><a:srgbClr val="FFC000"/></a:accent4>'
            '<a:accent5><a:srgbClr val="5B9BD5"/></a:accent5><a:accent6><a:srgbClr val="70AD47"/></a:accent6><a:hlink><a:srgbClr val="0563C1"/></a:hlink>'
            '<a:folHlink><a:srgbClr val="954F72"/></a:folHlink></a:clrScheme>'
            f'<a:fontScheme name="Office"><a:majorFont>{font}</a:majorFont><a:minorFont>{font}</a:minorFont></a:fontScheme>'
            '<a:fmtScheme name="Office"><a:fillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:fillStyleLst>'
            '<a:lnStyleLst><a:ln w="6350"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln><a:ln w="12700"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln><a:ln w="19050"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln></a:lnStyleLst>'
            '<a:effectStyleLst><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle></a:effectStyleLst>'
            '<a:bgFillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:bgFillStyleLst></a:fmtScheme>'
            '</a:themeElements></a:theme>')


# name: (extra w:rFonts attributes, default w:lang attributes, theme part or None)
CASES = {
    "base": ("", "", None),
    "named": (' w:eastAsia="맑은 고딕"', "", None),
    "named_batang": (' w:eastAsia="바탕"', "", None),
    "lang_ko": ("", ' w:eastAsia="ko-KR"', None),
    "lang_en": ("", ' w:eastAsia="en-US"', None),
    "lang_ja": ("", ' w:eastAsia="ja-JP"', None),
    "theme_hang": ("", "", theme("맑은 고딕")),
    "theme_hang_batang": ("", "", theme("바탕")),
    "theme_noea": ("", "", theme("")),
    "theme_ea_gulim": ("", "", theme("", "Gulim")),
}


def document(case):
    fonts, lang, _ = CASES[case]
    rpr = (f'<w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:cs="Times New Roman"{fonts}/><w:sz w:val="24"/>'
           + (f"<w:lang{lang}/>" if lang else "") + "</w:rPr></w:rPrDefault>")
    styles = (f'{HEAD}<w:styles {NS}><w:docDefaults>{rpr}<w:pPrDefault><w:pPr><w:widowControl w:val="0"/><w:spacing w:after="0" w:line="240" w:lineRule="auto"/>'
              '</w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/>'
              '</w:style></w:styles>')
    body = ('<w:p><w:r><w:t xml:space="preserve">Abc 가나다 Abc</w:t></w:r></w:p><w:p><w:r><w:t>Xyz</w:t></w:r></w:p>'
            '<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" '
            'w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>')
    settings = f'{HEAD}<w:settings {NS}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>'
    return f"{HEAD}<w:document {NS}><w:body>{body}</w:body></w:document>", styles, settings


def write(path, case):
    doc, styles, settings = document(case)
    part = CASES[case][2]
    R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/"
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                   '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                   '<Default Extension="xml" ContentType="application/xml"/>'
                   '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
                   '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
                   '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>'
                   + ('<Override PartName="/word/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>' if part else "")
                   + "</Types>")
        z.writestr("_rels/.rels", HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                   f'<Relationship Id="rId1" Type="{R}officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr("word/_rels/document.xml.rels", HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                   f'<Relationship Id="rId1" Type="{R}styles" Target="styles.xml"/><Relationship Id="rId2" Type="{R}settings" Target="settings.xml"/>'
                   + (f'<Relationship Id="rId3" Type="{R}theme" Target="theme/theme1.xml"/>' if part else "")
                   + "</Relationships>")
        z.writestr("word/document.xml", doc)
        z.writestr("word/styles.xml", styles)
        z.writestr("word/settings.xml", settings)
        if part:
            z.writestr("word/theme/theme1.xml", part)


def read_pdf(pdf):
    """Every span [page, baseline, x, font, text]."""
    import pymupdf
    out = []
    with pymupdf.open(pdf) as d:
        for n, page in enumerate(d):
            for block in page.get_text("dict")["blocks"]:
                for line in block.get("lines", []):
                    for s in line["spans"]:
                        if s["text"].strip():
                            out.append([n + 1, round(s["origin"][1], 2), round(s["origin"][0], 2), s["font"], s["text"]])
    return out


def export(directory, names):
    """Word's spans of the DOCX files `names` of `directory` into `directory`/result.json (opened without repair)."""
    import threading
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    from corpus_roundtrip import Word, retry
    out_path = os.path.join(directory, "result.json")
    out = json.load(open(out_path, encoding="utf-8")) if os.path.exists(out_path) else {}
    for name in names:
        path = os.path.abspath(os.path.join(directory, name + ".docx"))
        pdf = path[:-5] + ".pdf"
        word = Word()
        timer = threading.Timer(90, word.kill)
        timer.start()
        doc = None
        try:
            doc = retry(lambda: word.app.Documents.Open(FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False, OpenAndRepair=False))
            retry(lambda: doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False))
        finally:
            timer.cancel()
            if doc is not None:
                try:
                    doc.Close(False)
                except Exception:
                    pass
            word.quit()
        out[name] = read_pdf(pdf)
        print(name, " ".join(f"{s[4]}@{s[1]}:{s[3]}" for s in out[name]), flush=True)
        with open(out_path, "w", encoding="utf-8") as f:
            json.dump(out, f, ensure_ascii=False)


if __name__ == "__main__":
    if sys.argv[1] == "run":
        os.makedirs(sys.argv[2], exist_ok=True)
        cases = sys.argv[3:] or list(CASES)
        for case in cases:
            write(os.path.join(sys.argv[2], case + ".docx"), case)
        export(sys.argv[2], cases)
    elif sys.argv[1] == "files":
        # Word's spans of DOCX files already in DIR (the product's saved edits): files DIR NAME ...
        export(sys.argv[2], sys.argv[3:])
