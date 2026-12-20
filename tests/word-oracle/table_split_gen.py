# Generate split-row DOCX cases and measure Word's PDF line baselines for each.
# python -I splitgen.py gen DIR            -> DIR/manifest.json + DIR/*.docx
# python -I splitgen.py word DIR OUT.jsonl  -> Word PDF lines per case
import json
import os
import re
import sys
import zipfile

W_NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
TEXT_W = 11906 - 2 * 1440


def plain(text):
    return ('<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>'
            f'<w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>')


def para(text):
    return f'<w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>'


def styles():
    return ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            f'<w:styles {W_NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:eastAsia="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr></w:rPrDefault>'
            '<w:pPrDefault><w:pPr><w:spacing w:before="0" w:after="160" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>'
            '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
            '<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>'
            '<w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:tblPr><w:tblBorders>'
            + "".join(f'<w:{e} w:val="single" w:sz="4" w:space="0" w:color="auto"/>' for e in ["top", "left", "bottom", "right", "insideH", "insideV"])
            + '</w:tblBorders></w:tblPr></w:style></w:styles>')


def document(before, header, cant, lines, rows_after):
    body = "".join(para(f"B{k:02d}") for k in range(1, before + 1))
    trs = ""
    if header:
        trs += f'<w:tr><w:trPr><w:tblHeader/></w:trPr><w:tc><w:tcPr><w:tcW w:w="{TEXT_W}" w:type="dxa"/></w:tcPr>{plain("H01")}</w:tc></w:tr>'
    trpr = "<w:trPr><w:cantSplit/></w:trPr>" if cant else ""
    cell = "".join(plain(f"R02L{i:03d}") for i in range(1, lines + 1))
    trs += f'<w:tr>{trpr}<w:tc><w:tcPr><w:tcW w:w="{TEXT_W}" w:type="dxa"/></w:tcPr>{cell}</w:tc></w:tr>'
    for r in range(rows_after):
        trs += f'<w:tr><w:tc><w:tcPr><w:tcW w:w="{TEXT_W}" w:type="dxa"/></w:tcPr>{plain(f"R{r + 3:02d}L001")}</w:tc></w:tr>'
    body += f'<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="{TEXT_W}"/></w:tblGrid>{trs}</w:tbl>'
    body += para("AFTER")
    return ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            f'<w:document {W_NS}><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr></w:body></w:document>')


def write_docx(path, doc_xml):
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/></Types>')
        z.writestr("_rels/.rels", '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr("word/_rels/document.xml.rels", '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>')
        z.writestr("word/document.xml", doc_xml)
        z.writestr("word/styles.xml", styles())


def configs():
    out = []
    for lines in (24, 33, 41, 50, 58):
        for before in range(0, 31, 2):
            for header in (False, True):
                for cant in (False,):
                    out.append({"id": f"n{lines:02d}_b{before:02d}_{'h' if header else 'x'}_{'c' if cant else 's'}", "before": before, "header": header, "cant": cant, "lines": lines})
    return out


def gen(d):
    os.makedirs(d, exist_ok=True)
    man = configs()
    for c in man:
        write_docx(os.path.join(d, c["id"] + ".docx"), document(c["before"], c["header"], c["cant"], c["lines"], 1))
    with open(os.path.join(d, "manifest.json"), "w", encoding="utf-8") as f:
        json.dump(man, f)
    print("generated", len(man))


def word(d, out):
    import pymupdf
    import pythoncom
    import win32com.client as wc
    man = json.load(open(os.path.join(d, "manifest.json"), encoding="utf-8"))
    pythoncom.CoInitialize()
    app = wc.DispatchEx("Word.Application")
    app.Visible = False
    app.DisplayAlerts = 0
    res = []
    try:
        for c in man:
            path = os.path.abspath(os.path.join(d, c["id"] + ".docx"))
            pdf = os.path.abspath(os.path.join(d, c["id"] + ".pdf"))
            doc = app.Documents.Open(FileName=path, ConfirmConversions=False, ReadOnly=True, AddToRecentFiles=False, Visible=False, OpenAndRepair=False, NoEncodingDialog=True)
            try:
                doc.Repaginate()
                doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False, OptimizeFor=0, Range=0, Item=0, IncludeDocProps=False, KeepIRM=True, CreateBookmarks=0, DocStructureTags=False, BitmapMissingFonts=True, UseISO19005_1=False)
            finally:
                doc.Close(False)
            lines = []
            with pymupdf.open(pdf) as pd:
                for pno, page in enumerate(pd, start=1):
                    for block in page.get_text("dict")["blocks"]:
                        for line in block.get("lines", []):
                            text = "".join(s["text"] for s in line["spans"]).strip()
                            if re.fullmatch(r"(B\d\d|H01|R\d\dL\d{3}|AFTER)", text):
                                lines.append({"t": text, "page": pno, "base": round(line["spans"][0]["origin"][1], 4), "font": line["spans"][0]["font"]})
            res.append({"id": c["id"], "lines": lines})
            print(c["id"], len(lines), flush=True)
    finally:
        app.Quit(0)
        pythoncom.CoUninitialize()
    with open(out, "w", encoding="utf-8") as f:
        for r in res:
            f.write(json.dumps(r) + "\n")


if __name__ == "__main__":
    if sys.argv[1] == "gen":
        gen(sys.argv[2])
    else:
        word(sys.argv[2], sys.argv[3])
