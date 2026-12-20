# -*- coding: utf-8 -*-
"""Word's page breaks of a multi-line cell paragraph at a page bottom (widow and orphan control in table cells) and Word's cell
margins when no table style or another default table style gives them (bugs/docx-table-cell-widow-margins.md,
docs/office/word-layout-model.md §4.2 MAR2, §4.3 CW).

    python -I tests/word-oracle/table_cell_widow_cases.py DIR            -> writes DIR/*.docx, measures, prints the summary
    python -I tests/word-oracle/table_cell_widow_cases.py DIR --reuse --product P -> no Word; compares DIR/word.json with the
        product's dump P (`DLT_LM_X=1 DLT_LM_DIR=DIR DLT_LM_OUT=P cargo test -p designllm-docx --lib -- --ignored product_layout_lines`)

Page A4, margins 1 in (body 72 ~ 769.9 pt), Times New Roman 12 pt single (line 13.8 pt), compatibility mode 15.

W cases (widow): a filler paragraph of exact height leaves room for R lines of row 2 (6 pt slack); row 1 has one line; row 2's
first cell holds one paragraph of N lines joined by <w:br/> (marks R2L01..), its second cell one line; row 3 one line. Widow control
is set in w:docDefaults as on (<w:widowControl/>), off (w:val="0") or omitted. Case `W_p2_*`: the cell holds a one-line paragraph and
then a 3-line paragraph. Prints the page of every mark.

M cases (margins): one row, cell text "MX"; prints the x of the text minus the x of the table's left border line.
Word runs in its own DispatchEx instance (invisible, alerts off); a running Word is never used, the default printer is not touched.
"""
import json
import os
import subprocess
import sys
import time
import zipfile

W_NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
RPC_REJECTED = (-2147418111, -2147417846)
TEXT_W = 11906 - 2 * 1440
BORDERS = "".join(f'<w:{e} w:val="single" w:sz="4" w:space="0" w:color="auto"/>' for e in ["top", "left", "bottom", "right", "insideH", "insideV"])
NORMAL_TABLE = ('<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/>'
                '<w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="{m}" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="{m}" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>')


def styles(widow="omit", table_styles=""):
    w = {"on": "<w:widowControl/>", "off": '<w:widowControl w:val="0"/>', "omit": ""}[widow]
    return ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            f'<w:styles {W_NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:eastAsia="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr></w:rPrDefault>'
            f'<w:pPrDefault><w:pPr>{w}<w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>'
            '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>' + table_styles + '</w:styles>')


def p(*lines):
    runs = "<w:r><w:br/></w:r>".join(f'<w:r><w:t xml:space="preserve">{t}</w:t></w:r>' for t in lines)
    return f"<w:p>{runs}</w:p>"


def tc(width, content):
    return f'<w:tc><w:tcPr><w:tcW w:w="{width}" w:type="dxa"/></w:tcPr>{content}</w:tc>'


def document(body, tbl_pr_extra=""):
    return ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            f'<w:document {W_NS}><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr></w:body></w:document>')


def table(rows, extra=""):
    half = TEXT_W // 2
    trs = "".join(f"<w:tr>{tc(half, a)}{tc(TEXT_W - half, b)}</w:tr>" for a, b in rows)
    return (f'<w:tbl><w:tblPr>{extra}<w:tblW w:w="{TEXT_W}" w:type="dxa"/><w:tblBorders>{BORDERS}</w:tblBorders></w:tblPr>'
            f'<w:tblGrid><w:gridCol w:w="{half}"/><w:gridCol w:w="{TEXT_W - half}"/></w:tblGrid>{trs}</w:tbl>')


def widow_case(n, room, two_paragraphs=False):
    # Row 2's line k ends at 72 + F + 14.28 (row 1) + 0.48 (row 2's top line) + 13.8 k; with the bottom line 0.48 it fits when that
    # is <= 769.9. F leaves room for `room` lines and 6 pt to spare.
    filler = 769.9 - 6 - 0.48 - 14.76 - 72 - 13.8 * room
    fill = f'<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="{round(filler * 20)}" w:lineRule="exact"/></w:pPr><w:r><w:t>FILL</w:t></w:r></w:p>'
    cell = (p("R2P1") + p(*[f"R2L{k:02d}" for k in range(1, n + 1)])) if two_paragraphs else p(*[f"R2L{k:02d}" for k in range(1, n + 1)])
    rows = [(p("R1L01"), p("R1C2")), (cell, p("R2C2")), (p("R3L01"), p("R3C2"))]
    return fill + table(rows) + p("AFTER")


def cases():
    out = {}
    for n, room in [(3, 2), (3, 1), (2, 1), (5, 4), (5, 2), (5, 1), (4, 3)]:
        for widow in ["on", "off", "omit"]:
            out[f"W_n{n}_r{room}_{widow}"] = (document(widow_case(n, room)), styles(widow))
    for widow in ["on", "off"]:
        out[f"W_p2_n3_r3_{widow}"] = (document(widow_case(3, 3, True)), styles(widow))
    grid300 = ('<w:style w:type="table" w:styleId="Grid300"><w:name w:val="Grid 300"/><w:tblPr><w:tblCellMar><w:left w:w="300" w:type="dxa"/>'
               '<w:right w:w="300" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>')
    plain_def = grid300.replace('w:styleId="Grid300"', 'w:default="1" w:styleId="PlainDef"').replace("Grid 300", "Plain Def")
    one = table([(p("MX"), p("MY")), (p("MZ"), p("MW"))])
    styled = table([(p("MX"), p("MY")), (p("MZ"), p("MW"))], '<w:tblStyle w:val="Grid300"/>')
    tb200 = ('<w:style w:type="table" w:styleId="Grid300"><w:name w:val="Grid TB"/><w:tblPr><w:tblCellMar><w:top w:w="200" w:type="dxa"/>'
             '<w:bottom w:w="200" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>')
    bare = '<w:style w:type="table" w:styleId="Grid300"><w:name w:val="Bare"/><w:tblPr/></w:style>'
    out["M_none"] = (document(one), styles())
    out["M_normal108"] = (document(one), styles(table_styles=NORMAL_TABLE.format(m=108)))
    out["M_normal300"] = (document(one), styles(table_styles=NORMAL_TABLE.format(m=300)))
    out["M_otherdefault300"] = (document(one), styles(table_styles=plain_def))
    out["M_explicit300_normal108"] = (document(styled), styles(table_styles=NORMAL_TABLE.format(m=108) + grid300))
    out["M_explicit300_nodefault"] = (document(styled), styles(table_styles=grid300))
    out["M_nostylespart"] = (document(one), None)
    out["M_explicit_tb200"] = (document(styled), styles(table_styles=NORMAL_TABLE.format(m=108) + tb200))
    out["M_explicit_bare_otherdefault300"] = (document(styled), styles(table_styles=plain_def + bare))
    return out


def write_docx(path, doc_xml, styles_xml):
    rel_styles = '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>' if styles_xml else ""
    ct_styles = '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>' if styles_xml else ""
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
                   + ct_styles + '<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/></Types>')
        z.writestr("_rels/.rels", '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr("word/_rels/document.xml.rels", '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' + rel_styles
                   + '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/></Relationships>')
        z.writestr("word/document.xml", doc_xml)
        if styles_xml:
            z.writestr("word/styles.xml", styles_xml)
        z.writestr("word/settings.xml", f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings {W_NS}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>')


def retry(f, tries=40):
    for i in range(tries):
        try:
            return f()
        except Exception as e:
            if getattr(e, "hresult", None) in RPC_REJECTED and i < tries - 1:
                time.sleep(0.5)
                continue
            raise


def word_pids():
    out = subprocess.run(["tasklist", "/FI", "IMAGENAME eq WINWORD.EXE", "/FO", "CSV", "/NH"], capture_output=True, text=True).stdout
    return {int(line.split('","')[1]) for line in out.splitlines() if line.startswith('"WINWORD')}


def measure(d, names):
    import pymupdf
    import pythoncom
    import win32com.client as wc
    pythoncom.CoInitialize()
    before = word_pids()
    app = wc.DispatchEx("Word.Application")
    mine = word_pids() - before
    pid = mine.pop() if len(mine) == 1 else None
    res = {}
    try:
        app.Visible = False
        app.DisplayAlerts = 0
        for name in names:
            path = os.path.join(d, name + ".docx")
            pdf = os.path.join(d, name + ".pdf")
            doc = retry(lambda: app.Documents.Open(path, False, True, False))
            retry(lambda: doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=17, OpenAfterExport=False))
            retry(lambda: doc.Close(0))
            marks = {}
            left = None
            with pymupdf.open(pdf) as pd:
                for i, page in enumerate(pd):
                    for b in page.get_text("dict")["blocks"]:
                        for line in b.get("lines", []):
                            for s in line["spans"]:
                                t = s["text"].strip()
                                if t:
                                    marks[t] = (i + 1, round(s["origin"][1], 2), round(s["bbox"][0], 2))
                    for dr in page.get_drawings():
                        r = dr["rect"]
                        if r.width < 2 and r.height > 5:
                            left = round(r.x0 + r.width / 2, 2) if left is None else min(left, round(r.x0 + r.width / 2, 2))
            res[name] = {"marks": marks, "left_line": left}
    finally:
        try:
            app.Quit(0)
        except Exception:
            if pid:
                subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
    return res


def main():
    d = os.path.abspath(sys.argv[1])
    os.makedirs(d, exist_ok=True)
    all_cases = cases()
    for name, (doc, st) in all_cases.items():
        write_docx(os.path.join(d, name + ".docx"), doc, st)
    if "--reuse" in sys.argv:  # summary from DIR/word.json without opening Word again
        with open(os.path.join(d, "word.json"), encoding="utf-8") as f:
            res = json.load(f)
    else:
        res = measure(d, list(all_cases))
        with open(os.path.join(d, "word.json"), "w", encoding="utf-8") as f:
            json.dump(res, f, ensure_ascii=False, indent=1)
    product = {}
    if "--product" in sys.argv:
        for line in open(sys.argv[sys.argv.index("--product") + 1], encoding="utf-8"):
            r = json.loads(line)
            product[r["id"]] = {t: (pg, y, x) for t, pg, y, x in r["lines"]}
    for name, r in res.items():
        m = r["marks"]
        if name.startswith("W_"):
            keys = sorted(k for k in m if k.startswith("R2"))
            pages = " ".join(f"{k[2:]}:{m[k][0]}" for k in keys)
            row = f"{name:22s} word {pages} R3:{m.get('R3L01', ('-',))[0]}"
            if name in product:
                pm = product[name]
                row += " | product " + " ".join(f"{k[2:]}:{pm[k][0] if k in pm else '-'}" for k in keys) + f" R3:{pm.get('R3L01', ('-',))[0]}"
            print(row)
        else:
            row = f"{name:32s} word text-x {m['MX'][2]} left-line {r['left_line']} -> {round(m['MX'][2] - (r['left_line'] or 0), 2)} pitch {round(m['MZ'][1] - m['MX'][1], 2)}"
            if name in product and "MX" in product[name]:
                row += f" | product text-x {product[name]['MX'][2]} pitch {round(product[name]['MZ'][1] - product[name]['MX'][1], 2)}"
            print(row)


if __name__ == "__main__":
    main()
