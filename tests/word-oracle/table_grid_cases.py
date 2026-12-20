# -*- coding: utf-8 -*-
"""The grid Word 16 builds for a table without w:tblGrid, and whether it keeps a cell-level content control
(bugs/docx-table-without-grid.md, bugs/docx-table-cell-content-control.md).

    python -I tests/word-oracle/table_grid_cases.py OUT_DIR

Writes one minimal .docx per case to OUT_DIR/in, opens each in its own invisible Word (DispatchEx, alerts off), resaves it to
OUT_DIR/word and prints Word's cell widths (pt), the w:tblGrid and w:tcW Word writes, and the number of w:sdt kept.
Measured 2026-12-19: rows differ -> per-column maximum (3000 3000); a spanning cell does not widen a grid its row below
covers (2000 3000); cells without a width share a w:tblW in twips (6000 -> 2000 x3); in an auto-width table cells without
a twips width (none, pct) are fitted to their content; a row shorter than the others stays short; a cell-level w:sdt is kept.
K, L (a grid shorter than its rows): see the result in bugs/docx-table-short-grid.md.
"""
import sys, os, zipfile, re, time, subprocess
out = os.path.join(sys.argv[1], "in")
CT = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>'
RELS = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>'
NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
SECT = '<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>'
def tc(w=None, span=None, text="x", typ="dxa"):
    pr = ""
    if w is not None: pr += f'<w:tcW w:w="{w}" w:type="{typ}"/>'
    if span: pr += f'<w:gridSpan w:val="{span}"/>'
    return f'<w:tc>{"<w:tcPr>"+pr+"</w:tcPr>" if pr else ""}<w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>'
def tbl(rows, tblw='<w:tblW w:w="0" w:type="auto"/>', extra=""):
    return f'<w:tbl><w:tblPr>{tblw}{extra}</w:tblPr>' + "".join("<w:tr>"+"".join(r)+"</w:tr>" for r in rows) + '</w:tbl>'
B = '<w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:left w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:right w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="auto"/></w:tblBorders>'
cases = {
 "A_nowidth": tbl([[tc(), tc()]], extra=B),
 "A2_nowidth_long": tbl([[tc(text="short"), tc(text="a much longer cell text here")]], extra=B),
 "B_dxa": tbl([[tc(2000), tc(3000)], [tc(2000), tc(3000)]], extra=B),
 "C_rows_differ": tbl([[tc(2000), tc(3000)], [tc(3000), tc(2000)]], extra=B),
 "D_span": tbl([[tc(5000, 2)], [tc(2000), tc(3000)]], extra=B),
 "E_pct": tbl([[tc(1000, typ="pct"), tc(4000, typ="pct")]], extra=B),
 "F_short_row": tbl([[tc(2000), tc(3000)], [tc(2000)]], extra=B),
 "G_tblw_fixed": tbl([[tc(), tc(), tc()]], tblw='<w:tblW w:w="6000" w:type="dxa"/>', extra=B),
 "H_partial": tbl([[tc(2000), tc()], [tc(), tc(3000)]], extra=B),
 "I_sdt_row": '<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:sdt><w:sdtPr><w:id w:val="1001"/></w:sdtPr><w:sdtContent><w:tr><w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>b</w:t></w:r></w:p></w:tc></w:tr></w:sdtContent></w:sdt></w:tbl>',
 # A w:tblGrid with fewer columns than a row covers (lo_core__n780645, bug record 307). H1: Word derives the grid from the cells as
 # without a grid (K 2029 3589 1530 989 1361; L 1000 x3); H2: it keeps the given columns and appends (K 2029 7469 ...; L 2000 3000 1000).
 "K_short_grid": tbl([[tc(2029, text="a1"), tc(7469, 4, text="b1")], [tc(2029, text="a2"), tc(3589, text="b2"), tc(1530, text="c2"), tc(989, text="d2"), tc(1361, text="e2")]],
                     extra=B + '<w:tblLayout w:type="fixed"/>').replace("</w:tblPr>", '</w:tblPr><w:tblGrid><w:gridCol w:w="2029"/><w:gridCol w:w="7469"/></w:tblGrid>'),
 "L_short_grid": tbl([[tc(1000), tc(1000), tc(1000)]], extra=B).replace("</w:tblPr>", '</w:tblPr><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="3000"/></w:tblGrid>'),
 "J_cell_sdt": '<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid><w:tr><w:sdt><w:sdtPr><w:id w:val="77"/><w:alias w:val="CellCtl"/></w:sdtPr><w:sdtContent><w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>inside</w:t></w:r></w:p></w:tc></w:sdtContent></w:sdt><w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>plain</w:t></w:r></w:p></w:tc></w:tr></w:tbl>',
}
os.makedirs(out, exist_ok=True)
for name, t in cases.items():
    doc = f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {NS}><w:body>{t}<w:p/>{SECT}</w:body></w:document>'
    with zipfile.ZipFile(os.path.join(out, name + ".docx"), "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", CT); z.writestr("_rels/.rels", RELS); z.writestr("word/document.xml", doc)


import pythoncom, win32com.client as wc
src, dst = out, os.path.join(sys.argv[1], "word")
os.makedirs(dst, exist_ok=True)
def call(f, *a):
    for i in range(60):
        try: return f(*a)
        except pythoncom.com_error as e:
            if e.hresult in (-2147418111, -2147417846): time.sleep(0.5); continue
            raise
def pids():
    o = subprocess.run(["tasklist","/FI","IMAGENAME eq WINWORD.EXE","/FO","CSV","/NH"],capture_output=True,text=True).stdout
    return {int(l.split('","')[1]) for l in o.splitlines() if l.startswith('"WINWORD')}
pythoncom.CoInitialize()
before = pids()
app = wc.DispatchEx("Word.Application"); app.Visible = False; app.DisplayAlerts = 0
mine = pids() - before
print("word pid", mine)
try:
    for f in sorted(os.listdir(src)):
        if not f.endswith(".docx"): continue
        doc = call(app.Documents.Open, os.path.join(src, f), False, True, False)
        info = []
        try:
            for ti in range(1, doc.Tables.Count + 1):
                t = doc.Tables(ti)
                for c in t.Range.Cells:
                    info.append(f"r{c.RowIndex}c{c.ColumnIndex}:{c.Width:.1f}")
        except Exception as e: info.append("ERR " + str(e)[:80])
        txt = doc.Content.Text.replace("\r", "|").replace("\x07", "¤")
        out = os.path.join(dst, f)
        call(doc.SaveAs2, out, 16)
        call(doc.Close, 0)
        x = zipfile.ZipFile(out).read("word/document.xml").decode()
        grid = re.findall(r"<w:tblGrid>.*?</w:tblGrid>", x)
        tcw = re.findall(r'<w:tcW [^>]*/>', x)
        tw = re.findall(r'<w:tblW [^>]*/>', x)
        sdt = len(re.findall(r'<w:sdt>', x))
        print(f, "|", " ".join(info), "|", txt[:60])
        print("   grid", [re.findall(r'w:w="(\d+)"', g) for g in grid], "tcW", [re.search(r'w:w="(\d+)" w:type="(\w+)"', t).groups() for t in tcw], tw, "sdt", sdt)
finally:
    try: app.Quit(0)
    except Exception as e: print("quit", e)
