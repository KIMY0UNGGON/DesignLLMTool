# Word 16 oracle for paragraph borders and shading and character borders and shading (docs/office/word-borders-model.md).
#
# Builds the cases `bdr/one`, `bdr/two` and `bdr/three` by hand (Letter, 1 in margins, Arial 11 pt, compatibility mode 15, no
# styles part), opens each in a fresh hidden Word (DispatchEx, Visible=False, DisplayAlerts=0), exports PDF and writes every
# rectangle Word drew and every character origin to OUT/<case>.json.
#
#   python -I tests/word-oracle/borders_model.py OUT
import json
import os
import subprocess
import sys
import time
import zipfile

import pythoncom
import pymupdf
import win32com.client as wc

OUT = sys.argv[1]
os.makedirs(OUT, exist_ok=True)
RPC = (-2147418111, -2147417846)
W = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
FONT = '<w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Arial"/>'
RPR = f'<w:rPr>{FONT}<w:sz w:val="22"/></w:rPr>'
YEL = '<w:shd w:val="clear" w:color="auto" w:fill="FFFF00"/>'
GRY = '<w:shd w:val="clear" w:color="auto" w:fill="D9D9D9"/>'
IND = '<w:ind w:left="720" w:right="360"/>'


def side(name, sz, space):
    return f'<w:{name} w:val="single" w:sz="{sz}" w:space="{space}" w:color="000000"/>'


def box(sz=4, tb=1, lr=4, between=None):
    s = side("top", sz, tb) + side("left", sz, lr) + side("bottom", sz, tb) + side("right", sz, lr)
    return f"<w:pBdr>{s}{side('between', between, 1) if between else ''}</w:pBdr>"


def run(text, extra="", size=22):
    return f'<w:r><w:rPr>{FONT}{extra}<w:sz w:val="{size}"/></w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>'


def para(text, pbdr="", shd="", ind="", before=0, after=0, line=240, runs=None):
    ppr = f'<w:pPr>{pbdr}{shd}<w:spacing w:before="{before}" w:after="{after}" w:line="{line}" w:lineRule="auto"/>{ind}{RPR}</w:pPr>'
    return f"<w:p>{ppr}{runs if runs is not None else run(text)}</w:p>"


BDR1 = '<w:bdr w:val="single" w:sz="4" w:space="0" w:color="000000"/>'
BDR2 = '<w:bdr w:val="single" w:sz="12" w:space="4" w:color="000000"/>'
BET = f"<w:pBdr>{side('top', 4, 2)}{side('bottom', 4, 3)}{side('between', 4, 6)}</w:pBdr>"
CASES = {
    "one": [
        para("plain0"), para("bottom1", pbdr=f"<w:pBdr>{side('bottom', 4, 1)}</w:pBdr>"), para("plain1"),
        para("boxtwo", pbdr=box(8), ind=IND), para("plain2"),
        para("joinA", pbdr=box(), after=200), para("joinB", pbdr=box(), after=200), para("plain3"),
        para("betA", pbdr=box(between=4)), para("betB", pbdr=box(between=4)), para("plain4"),
        para("shadeA", shd=YEL, ind=IND, after=200), para("shadeB", shd=YEL, ind=IND, after=200), para("plain5"),
        para("thick", pbdr=box(24, 10, 10), shd=GRY), para("plain6"),
        para("", line=360, runs=run("aaa ") + run("SHADE", GRY) + run(" bbb ") + run("BORD", BDR1) + run(" ccc")), para("plain7"),
        para("", runs=run("ddd ") + run("SHADE2", GRY) + run(" eee ") + run("BORD2", BDR2) + run(" fff")), para("plain8"),
    ],
    "two": [
        para("boxtop", pbdr=box()), para("plain0"), para("bigshade", shd=YEL, runs=run("bigshade", size=44)), para("plain1"),
        para("leftonly", pbdr=f"<w:pBdr>{side('left', 4, 0)}</w:pBdr>"), para("plain2"),
        para("betA", pbdr=BET), para("betB", pbdr=BET), para("plain3"),
        para("joinC", pbdr=box()), para("joinD", pbdr=box(), ind='<w:ind w:left="360"/>'), para("plain4"),
        para("shA", shd=YEL), para("shB", shd=GRY), para("plain5"),
        para("", runs=run("ddd ") + run("SHADE2", GRY) + run(" eee ") + run("BORD2", BDR2) + run(" fff")), para("plain6"),
        para("", runs=run("ggg ") + run("BORD3", BDR1) + run(" hhh")), para("plain7"),
    ],
    "three": [
        para("plain0"), para("betA", pbdr=BET, after=200), para("betB", pbdr=BET, after=200), para("plain1"),
        para("shbef", shd=YEL, before=200, after=200), para("plain2"),
        para("boxbef", pbdr=box(), shd=GRY, before=200, after=200), para("plain3"),
    ],
}
SECT = '<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>'
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
CT = HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/></Types>'
RELS = HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>'
DOC_RELS = HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/></Relationships>'
SETTINGS = HEAD + f'<w:settings {W}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>'


def build(name, paragraphs):
    path = os.path.abspath(os.path.join(OUT, f"{name}.docx"))
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", CT)
        z.writestr("_rels/.rels", RELS)
        z.writestr("word/_rels/document.xml.rels", DOC_RELS)
        z.writestr("word/settings.xml", SETTINGS)
        z.writestr("word/document.xml", f'{HEAD}<w:document {W}><w:body>{"".join(paragraphs)}{SECT}</w:body></w:document>')
    return path


def retry(f, tries=40):
    for i in range(tries):
        try:
            return f()
        except Exception as e:
            if getattr(e, "hresult", None) in RPC and i < tries - 1:
                time.sleep(0.5)
                continue
            raise


def word_pids():
    out = subprocess.run(["tasklist", "/FI", "IMAGENAME eq WINWORD.EXE", "/FO", "CSV", "/NH"], capture_output=True, text=True).stdout
    return {int(line.split('","')[1]) for line in out.splitlines() if line.startswith('"WINWORD')}


def read_pdf(pdf):
    page = pymupdf.open(pdf)[0]
    rects, chars = [], []
    for drawing in page.get_drawings():
        for item in drawing["items"]:
            if item[0] == "re":
                r = item[1]
                rects.append([round(r.x0, 3), round(r.y0, 3), round(r.x1, 3), round(r.y1, 3), drawing.get("fill")])
    for block in page.get_text("rawdict")["blocks"]:
        for line in block.get("lines", []):
            for span in line["spans"]:
                chars.append({"text": "".join(c["c"] for c in span["chars"]), "baseline": round(span["origin"][1], 3), "x": [round(c["origin"][0], 3) for c in span["chars"]]})
    return {"rects": rects, "text": chars}


pythoncom.CoInitialize()
before = word_pids()
app = wc.DispatchEx("Word.Application")
app.Visible = False
app.DisplayAlerts = 0
mine = word_pids() - before
pid = mine.pop() if len(mine) == 1 else None
try:
    for name, paragraphs in CASES.items():
        src = build(name, paragraphs)
        pdf = src[:-5] + ".pdf"
        d = retry(lambda: app.Documents.Open(src, False, True))
        retry(lambda: d.ExportAsFixedFormat(pdf, 17))
        d.Close(0)
        with open(os.path.join(OUT, f"{name}.json"), "w") as f:
            json.dump(read_pdf(pdf), f, indent=0)
        print(name, "ok")
finally:
    try:
        app.Quit(0)
    except Exception:
        pass
    time.sleep(1)
    if pid and pid in word_pids():
        subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
