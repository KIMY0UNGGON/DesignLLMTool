"""Word 16: does Word open a package one of whose XML parts is not well-formed (record 401)?

The corpus has two such files (`lo_core__tdf165348_broken_package`: `w:val` twice on one `w:jc` in word/document.xml;
`lo_import__math-malformed_xml`: `<m:t>` closed by `</m:sPre>` in word/document.xml). Word refused both, with and without
OpenAndRepair. These cases ask the same of every part a Word package commonly has, one part at a time.

The base package has a body paragraph with a footnote, a comment and a numbered list item, a default header, styles,
settings, numbering, font table, web settings, theme, core, app and custom properties and one custom XML item. A case
breaks exactly one part:
  <part>__end   the root's end tag is misspelt (`</w:stylesX>`): a mismatched end tag
  <part>__dup   the root carries the same attribute twice
`base` breaks nothing. Each case is opened by its own Word (DispatchEx, hidden, alerts off, read-only), once with
OpenAndRepair=False and once with True; the result is whether Documents.Open returned a document and, if so, its body text.

Hypotheses, written before measuring:
  H1 a malformed word/document.xml is refused with and without repair (both corpus files).
  H2 a malformed part that the body depends on (styles, numbering, settings, header, footnotes, comments, [Content_Types].xml,
     a .rels part) is refused as well.
  H3 a malformed part Word only reads for metadata (docProps/core, app, custom, customXml item, webSettings, fontTable,
     theme) does not stop Word from opening the document.

    python -I tests/word-oracle/malformed_part_cases.py run DIR [CASE ...]
    python -I tests/word-oracle/malformed_part_cases.py show DIR
    python -I tests/word-oracle/malformed_part_cases.py kept DIR CASE ...

`kept` (record 403) opens each case with OpenAndRepair=True and records what the repaired document keeps: each paragraph's text and
list string (`ListFormat.ListString`), the footnotes and their text, the footnote reference marks in the body, and a PDF.
"""
import json
import os
import sys
import threading
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
W = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
R = 'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"'
RELS = 'xmlns="http://schemas.openxmlformats.org/package/2006/relationships"'
RT = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/"
CT_W = "application/vnd.openxmlformats-officedocument.wordprocessingml."


def rels(items):
    body = "".join(f'<Relationship Id="{i}" Type="{t}" Target="{target}"/>' for i, t, target in items)
    return f"{HEAD}<Relationships {RELS}>{body}</Relationships>"


PARTS = {
    "[Content_Types].xml": (
        f'{HEAD}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        f'<Override PartName="/word/document.xml" ContentType="{CT_W}document.main+xml"/>'
        f'<Override PartName="/word/styles.xml" ContentType="{CT_W}styles+xml"/>'
        f'<Override PartName="/word/settings.xml" ContentType="{CT_W}settings+xml"/>'
        f'<Override PartName="/word/numbering.xml" ContentType="{CT_W}numbering+xml"/>'
        f'<Override PartName="/word/fontTable.xml" ContentType="{CT_W}fontTable+xml"/>'
        f'<Override PartName="/word/webSettings.xml" ContentType="{CT_W}webSettings+xml"/>'
        f'<Override PartName="/word/header1.xml" ContentType="{CT_W}header+xml"/>'
        f'<Override PartName="/word/footnotes.xml" ContentType="{CT_W}footnotes+xml"/>'
        f'<Override PartName="/word/comments.xml" ContentType="{CT_W}comments+xml"/>'
        '<Override PartName="/word/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>'
        '<Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>'
        '<Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/>'
        '<Override PartName="/docProps/custom.xml" ContentType="application/vnd.openxmlformats-officedocument.custom-properties+xml"/>'
        '<Override PartName="/customXml/itemProps1.xml" ContentType="application/vnd.openxmlformats-officedocument.customXmlProperties+xml"/>'
        "</Types>"),
    "_rels/.rels": rels([
        ("rId1", RT + "officeDocument", "word/document.xml"),
        ("rId2", "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties", "docProps/core.xml"),
        ("rId3", RT + "extended-properties", "docProps/app.xml"),
        ("rId4", RT + "custom-properties", "docProps/custom.xml"),
    ]),
    "word/_rels/document.xml.rels": rels([
        ("rId1", RT + "styles", "styles.xml"),
        ("rId2", RT + "settings", "settings.xml"),
        ("rId3", RT + "numbering", "numbering.xml"),
        ("rId4", RT + "fontTable", "fontTable.xml"),
        ("rId5", RT + "webSettings", "webSettings.xml"),
        ("rId6", RT + "header", "header1.xml"),
        ("rId7", RT + "footnotes", "footnotes.xml"),
        ("rId8", RT + "comments", "comments.xml"),
        ("rId9", RT + "theme", "theme/theme1.xml"),
        ("rId10", RT + "customXml", "../customXml/item1.xml"),
    ]),
    "word/document.xml": (
        f"{HEAD}<w:document {W} {R}><w:body>"
        '<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Body one</w:t></w:r>'
        '<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r></w:p>'
        '<w:p><w:commentRangeStart w:id="0"/><w:r><w:t>Body two</w:t></w:r><w:commentRangeEnd w:id="0"/>'
        '<w:r><w:commentReference w:id="0"/></w:r></w:p>'
        '<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Body three</w:t></w:r></w:p>'
        '<w:sectPr><w:headerReference w:type="default" r:id="rId6"/><w:pgSz w:w="12240" w:h="15840"/>'
        '<w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>'
        "</w:sectPr></w:body></w:document>"),
    "word/styles.xml": (
        f'{HEAD}<w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults>'
        '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>'),
    "word/settings.xml": f'{HEAD}<w:settings {W}><w:defaultTabStop w:val="720"/></w:settings>',
    "word/numbering.xml": (
        f'{HEAD}<w:numbering {W}><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/>'
        '<w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum>'
        '<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>'),
    "word/fontTable.xml": f'{HEAD}<w:fonts {W}><w:font w:name="Calibri"/></w:fonts>',
    "word/webSettings.xml": f"{HEAD}<w:webSettings {W}/>",
    "word/header1.xml": f"{HEAD}<w:hdr {W}><w:p><w:r><w:t>Header text</w:t></w:r></w:p></w:hdr>",
    "word/footnotes.xml": (
        f'{HEAD}<w:footnotes {W}><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>'
        '<w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>'
        '<w:footnote w:id="1"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> Note text</w:t></w:r></w:p></w:footnote>'
        "</w:footnotes>"),
    "word/comments.xml": (
        f'{HEAD}<w:comments {W}><w:comment w:id="0" w:author="A" w:initials="A"><w:p><w:r><w:t>Comment text</w:t></w:r></w:p>'
        "</w:comment></w:comments>"),
    "word/theme/theme1.xml": (
        f'{HEAD}<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="T"><a:themeElements>'
        '<a:clrScheme name="C"><a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>'
        '<a:dk2><a:srgbClr val="44546A"/></a:dk2><a:lt2><a:srgbClr val="E7E6E6"/></a:lt2><a:accent1><a:srgbClr val="4472C4"/></a:accent1>'
        '<a:accent2><a:srgbClr val="ED7D31"/></a:accent2><a:accent3><a:srgbClr val="A5A5A5"/></a:accent3><a:accent4><a:srgbClr val="FFC000"/></a:accent4>'
        '<a:accent5><a:srgbClr val="5B9BD5"/></a:accent5><a:accent6><a:srgbClr val="70AD47"/></a:accent6><a:hlink><a:srgbClr val="0563C1"/></a:hlink>'
        '<a:folHlink><a:srgbClr val="954F72"/></a:folHlink></a:clrScheme>'
        '<a:fontScheme name="F"><a:majorFont><a:latin typeface="Calibri Light"/><a:ea typeface=""/><a:cs typeface=""/></a:majorFont>'
        '<a:minorFont><a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface=""/></a:minorFont></a:fontScheme>'
        '<a:fmtScheme name="M"><a:fillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
        '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:fillStyleLst><a:lnStyleLst><a:ln><a:noFill/></a:ln><a:ln><a:noFill/></a:ln>'
        '<a:ln><a:noFill/></a:ln></a:lnStyleLst><a:effectStyleLst><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle>'
        '<a:effectStyle><a:effectLst/></a:effectStyle></a:effectStyleLst><a:bgFillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
        '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:bgFillStyleLst></a:fmtScheme>'
        "</a:themeElements></a:theme>"),
    "docProps/core.xml": (
        f'{HEAD}<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" '
        'xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Title</dc:title></cp:coreProperties>'),
    "docProps/app.xml": (
        f'{HEAD}<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties">'
        "<Application>Test</Application></Properties>"),
    "docProps/custom.xml": (
        f'{HEAD}<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties" '
        'xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes">'
        '<property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="2" name="P"><vt:lpwstr>V</vt:lpwstr></property></Properties>'),
    "customXml/item1.xml": f'{HEAD}<root xmlns="urn:test"><a>1</a></root>',
    "customXml/_rels/item1.xml.rels": rels([(
        "rId1", RT + "customXmlProps", "itemProps1.xml")]),
    "customXml/itemProps1.xml": (
        f'{HEAD}<ds:datastoreItem ds:itemID="{{11111111-2222-3333-4444-555555555555}}" '
        'xmlns:ds="http://schemas.openxmlformats.org/officeDocument/2006/customXml"><ds:schemaRefs/></ds:datastoreItem>'),
}

BROKEN = [p for p in PARTS if p != "customXml/_rels/item1.xml.rels"]


def short(part):
    return part.replace("[Content_Types].xml", "ct").replace("/", "_").replace(".xml", "").replace(".rels", "rels").strip("_")


def cases():
    out = {"base": (None, None)}
    for part in BROKEN:
        out[f"{short(part)}__end"] = (part, "end")
        out[f"{short(part)}__dup"] = (part, "dup")
    return out


def broken(text, how):
    """`text` with the root's end tag misspelt (`end`) or the root's first attribute written twice (`dup`)."""
    body = text[len(HEAD):] if text.startswith(HEAD) else text
    start = body.index("<") + 1
    name_end = min(i for i in (body.find(" ", start), body.find(">", start), body.find("/", start)) if i > 0)
    name = body[start:name_end]
    if how == "end":
        if body.rstrip().endswith("/>"):  # an empty root: open it and close it wrongly
            body = body.rstrip()[:-2] + f"></{name}X>"
        else:
            tail = f"</{name}>"
            i = body.rindex(tail)
            body = body[:i] + f"</{name}X>" + body[i + len(tail):]
    else:
        attr_start = name_end + 1
        eq = body.index("=", attr_start)
        q = body[eq + 1]
        attr = body[attr_start:body.index(q, eq + 2) + 1]
        body = body[:name_end] + " " + attr + body[name_end:]
    return HEAD + body


def build(path, case):
    part, how = cases()[case]
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, text in PARTS.items():
            z.writestr(name, broken(text, how) if name == part else text)


def run_cases(directory, only=None):
    from corpus_roundtrip import Word, retry
    os.makedirs(directory, exist_ok=True)
    out = {}
    for case in cases():
        if only and case not in only:
            continue
        path = os.path.abspath(os.path.join(directory, case + ".docx"))
        build(path, case)
        rec = {}
        for repair in (False, True):
            word = Word()
            timer = threading.Timer(90, word.kill)
            timer.start()
            doc = None
            try:
                doc = retry(lambda: word.app.Documents.Open(FileName=path, ConfirmConversions=False, ReadOnly=True,
                                                            AddToRecentFiles=False, Visible=False, OpenAndRepair=repair,
                                                            NoEncodingDialog=True))
                text = retry(lambda: doc.Content.Text)
                rec["repair" if repair else "plain"] = {"opened": True, "text": text}
            except Exception as e:  # pywintypes.com_error
                rec["repair" if repair else "plain"] = {"opened": False, "error": str(e)[:200], "hang": not timer.is_alive()}
            finally:
                timer.cancel()
                if doc is not None:
                    try:
                        doc.Close(False)
                    except Exception:
                        pass
                word.quit()
        out[case] = rec
        print(case, rec["plain"]["opened"], rec["repair"]["opened"], flush=True)
    with open(os.path.join(directory, "result.json"), "w", encoding="utf-8") as f:
        json.dump(out, f, ensure_ascii=False, indent=1)


def show(directory):
    with open(os.path.join(directory, "result.json"), encoding="utf-8") as f:
        out = json.load(f)
    for case, rec in out.items():
        cells = []
        for k in ("plain", "repair"):
            r = rec[k]
            cells.append(("open " + repr(r["text"][:40])) if r["opened"] else "refused")
        print(f"{case:32} | {cells[0]:52} | {cells[1]}")


def kept(directory, only):
    from corpus_roundtrip import Word, retry
    os.makedirs(directory, exist_ok=True)
    out = {}
    for case in only:
        path = os.path.abspath(os.path.join(directory, case + ".docx"))
        build(path, case)
        word = Word()
        timer = threading.Timer(90, word.kill)
        timer.start()
        doc = None
        try:
            doc = retry(lambda: word.app.Documents.Open(FileName=path, ReadOnly=True, AddToRecentFiles=False, Visible=False,
                                                        OpenAndRepair=True, NoEncodingDialog=True))
            paragraphs = [{"text": p.Range.Text, "list": p.Range.ListFormat.ListString, "style": p.Style.NameLocal}
                          for p in doc.Paragraphs]
            notes = [{"text": n.Range.Text, "mark": n.Reference.Text} for n in doc.Footnotes]
            out[case] = {"paragraphs": paragraphs, "footnotes": notes, "pages": doc.ComputeStatistics(2),
                         "numbering_part": doc.ListTemplates.Count}
            retry(lambda: doc.ExportAsFixedFormat(OutputFileName=path[:-5] + ".pdf", ExportFormat=17, OpenAfterExport=False))
        except Exception as e:  # pywintypes.com_error
            out[case] = {"error": str(e)[:200]}
        finally:
            timer.cancel()
            if doc is not None:
                try:
                    doc.Close(False)
                except Exception:
                    pass
            word.quit()
        print(case, json.dumps(out[case], ensure_ascii=False), flush=True)
    with open(os.path.join(directory, "kept.json"), "w", encoding="utf-8") as f:
        json.dump(out, f, ensure_ascii=False, indent=1)


if __name__ == "__main__":
    if sys.argv[1] == "run":
        run_cases(sys.argv[2], sys.argv[3:] or None)
    elif sys.argv[1] == "show":
        show(sys.argv[2])
    elif sys.argv[1] == "kept":
        kept(sys.argv[2], sys.argv[3:])
    elif sys.argv[1] == "build":
        os.makedirs(sys.argv[2], exist_ok=True)
        for case in cases():
            build(os.path.join(sys.argv[2], case + ".docx"), case)
