"""Word 16's table edit rules: which w:tbl Word writes after each table command (docs/office/word-table-edit-model.md).

Builds synthetic DOCX inputs as raw XML (one table each), opens every input in Word's own hidden instance (DispatchEx,
alerts off), runs one table command per case, saves a copy and records the top-level w:tbl elements before and after as
compact JSON lines. A case is run for every input; the "track" variants run with TrackRevisions on, on the plain input.

Inputs: plain, hspan (gridSpan), vmerge (vMerge), both4 (4x4, gridSpan + vMerge), heights (trHeight exact/atLeast,
shading, cell top border, vAlign), header (tblHeader), style (table style with banding), wauto / wpct / wdxa (tblW
auto, pct, dxa), fixed / autofit (tblLayout), nested (table in a cell), paras (bold run, centre, bullet list), tail (table
directly before the section end).

Output: docs/office/word-table-edit-model.jsonl, one line per case:
  {"input", "cmd", "track", "status" ("ok" | "error"), "error", "before": [w:tbl...], "after": [w:tbl...]}
Cell and row numbers are 1-based. Row/column insert and delete are NOT measured here (the Rows.Add/Columns.Add and
Rows(n) accessors were wrong for the UI commands); they are measured by the "sel" family (see main_sel).

Usage: python -I table_edit_cases.py WORK_FOLDER
"""
import json
import os
import re
import subprocess
import sys
import time
import zipfile

import pythoncom
import win32com.client

RPC_E_CALL_REJECTED = -2147418111
W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n'
BORDERS = (
    '<w:tblBorders>' + "".join(
        f'<w:{side} w:val="single" w:sz="4" w:space="0" w:color="000000"/>'
        for side in ("top", "left", "bottom", "right", "insideH", "insideV")
    ) + '</w:tblBorders>'
)
LOOK = '<w:tblLook w:val="04A0" w:firstRow="1" w:lastRow="0" w:firstColumn="1" w:lastColumn="0" w:noHBand="0" w:noVBand="1"/>'
SECT = ('<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" '
        'w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>')
STYLES = (
    HEAD + f'<w:styles xmlns:w="{W}"><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults>'
    '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
    '<w:style w:type="table" w:styleId="BandedTest"><w:name w:val="BandedTest"/><w:tblPr>' + BORDERS + '</w:tblPr>'
    '<w:tblStylePr w:type="firstRow"><w:rPr><w:b/></w:rPr><w:tcPr><w:shd w:val="clear" w:color="auto" w:fill="D9E2F3"/></w:tcPr></w:tblStylePr>'
    '<w:tblStylePr w:type="band1Horz"><w:tcPr><w:shd w:val="clear" w:color="auto" w:fill="F2F2F2"/></w:tcPr></w:tblStylePr>'
    '</w:style></w:styles>'
)
NUMBERING = (
    HEAD + f'<w:numbering xmlns:w="{W}"><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/>'
    '<w:numFmt w:val="bullet"/><w:lvlText w:val="\u2022"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="360" w:hanging="360"/></w:pPr>'
    '</w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>'
)
CONTENT_TYPES = (
    HEAD + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
    '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
    '<Default Extension="xml" ContentType="application/xml"/>'
    '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
    '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
    '<Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/>'
    '</Types>'
)
ROOT_RELS = (
    HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
    '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>'
    '</Relationships>'
)
DOC_RELS = (
    HEAD + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
    '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
    '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/>'
    '</Relationships>'
)


def para(text="", bold=False, jc=None, num=False):
    ppr = ""
    if num:
        ppr += '<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr>'
    if jc:
        ppr += f'<w:jc w:val="{jc}"/>'
    ppr = f"<w:pPr>{ppr}</w:pPr>" if ppr else ""
    rpr = "<w:rPr><w:b/></w:rPr>" if bold else ""
    run = f'<w:r>{rpr}<w:t xml:space="preserve">{text}</w:t></w:r>' if text else ""
    return f"<w:p>{ppr}{run}</w:p>"


def cell(content, w=2880, span=1, vm=None, shd=None, top=False, valign=None):
    pr = f'<w:tcW w:w="{w}" w:type="dxa"/>'
    if span > 1:
        pr += f'<w:gridSpan w:val="{span}"/>'
    if vm == "restart":
        pr += '<w:vMerge w:val="restart"/>'
    elif vm == "continue":
        pr += "<w:vMerge/>"
    if top:
        pr += '<w:tcBorders><w:top w:val="single" w:sz="12" w:space="0" w:color="FF0000"/></w:tcBorders>'
    if shd:
        pr += f'<w:shd w:val="clear" w:color="auto" w:fill="{shd}"/>'
    if valign:
        pr += f'<w:vAlign w:val="{valign}"/>'
    return f"<w:tc><w:tcPr>{pr}</w:tcPr>{content}</w:tc>"


def row(cells, height=None, rule=None, header=False):
    trpr = ""
    if height:
        trpr += f'<w:trHeight w:val="{height}" w:hRule="{rule}"/>'
    if header:
        trpr += "<w:tblHeader/>"
    trpr = f"<w:trPr>{trpr}</w:trPr>" if trpr else ""
    return f"<w:tr>{trpr}{''.join(cells)}</w:tr>"


def table(rows, grid, tblpr):
    return (f"<w:tbl><w:tblPr>{tblpr}</w:tblPr><w:tblGrid>"
            + "".join(f'<w:gridCol w:w="{g}"/>' for g in grid) + "</w:tblGrid>" + "".join(rows) + "</w:tbl>")


def grid_rows(n, w, text=None):
    return [row([cell(para(f"r{i}c{j}" if text is None else text), w) for j in range(1, n + 1)]) for i in range(1, n + 1)]


PLAIN_PR = f'<w:tblW w:w="8640" w:type="dxa"/>{BORDERS}{LOOK}'


def build_inputs():
    """name -> (body parts before the trailing paragraph, table xml, trailing paragraph or None)."""
    inputs = {}
    inputs["plain"] = table(grid_rows(3, 2880), [2880] * 3, PLAIN_PR)
    inputs["hspan"] = table([
        row([cell(para("r1c1"), 5760, span=2), cell(para("r1c3"))]),
        row([cell(para(f"r2c{j}")) for j in (1, 2, 3)]),
        row([cell(para(f"r3c{j}")) for j in (1, 2, 3)]),
    ], [2880] * 3, PLAIN_PR)
    inputs["vmerge"] = table([
        row([cell(para("r1c1"), vm="restart"), cell(para("r1c2")), cell(para("r1c3"))]),
        row([cell(para(), vm="continue"), cell(para("r2c2")), cell(para("r2c3"))]),
        row([cell(para("r3c1")), cell(para("r3c2")), cell(para("r3c3"))]),
    ], [2880] * 3, PLAIN_PR)
    inputs["both4"] = table([
        row([cell(para("r1c1"), 4320, span=2), cell(para("r1c3"), 2160), cell(para("r1c4"), 2160)]),
        row([cell(para("r2c1"), 2160, vm="restart"), cell(para("r2c2"), 2160), cell(para("r2c3"), 2160), cell(para("r2c4"), 2160)]),
        row([cell(para(), 2160, vm="continue"), cell(para("r3c2"), 2160), cell(para("r3c3"), 2160), cell(para("r3c4"), 2160)]),
        row([cell(para(f"r4c{j}"), 2160) for j in (1, 2, 3, 4)]),
    ], [2160] * 4, PLAIN_PR)
    inputs["heights"] = table([
        row([cell(para("r1c1"), shd="FFCC00"), cell(para("r1c2"), top=True), cell(para("r1c3"))], height=720, rule="exact"),
        row([cell(para("r2c1")), cell(para("r2c2"), valign="center"), cell(para("r2c3"))], height=720, rule="atLeast"),
        row([cell(para("r3c1")), cell(para("r3c2")), cell(para("r3c3"), valign="bottom")]),
    ], [2880] * 3, PLAIN_PR)
    inputs["header"] = table([
        row([cell(para(f"r1c{j}")) for j in (1, 2, 3)], header=True),
        row([cell(para(f"r2c{j}")) for j in (1, 2, 3)]),
        row([cell(para(f"r3c{j}")) for j in (1, 2, 3)]),
    ], [2880] * 3, PLAIN_PR)
    inputs["style"] = table(grid_rows(3, 2880), [2880] * 3,
                            '<w:tblStyle w:val="BandedTest"/><w:tblW w:w="8640" w:type="dxa"/>'
                            '<w:tblLook w:val="0420" w:firstRow="1" w:lastRow="0" w:firstColumn="0" w:lastColumn="0" '
                            'w:noHBand="0" w:noVBand="1"/>')
    inputs["wauto"] = table(grid_rows(3, 2880), [2880] * 3, f'<w:tblW w:w="0" w:type="auto"/>{BORDERS}{LOOK}')
    inputs["wpct"] = table(grid_rows(3, 2880), [2880] * 3, f'<w:tblW w:w="5000" w:type="pct"/>{BORDERS}{LOOK}')
    inputs["wdxa"] = table(grid_rows(3, 2880), [2880] * 3, f'<w:tblW w:w="8640" w:type="dxa"/>{BORDERS}{LOOK}')
    inputs["fixed"] = table(grid_rows(3, 2880), [2880] * 3,
                            f'<w:tblW w:w="8640" w:type="dxa"/>{BORDERS}<w:tblLayout w:type="fixed"/>{LOOK}')
    inputs["autofit"] = table(grid_rows(3, 2880), [2880] * 3,
                              f'<w:tblW w:w="8640" w:type="dxa"/>{BORDERS}<w:tblLayout w:type="autofit"/>{LOOK}')
    inner = table([row([cell(para("n11"), 1440), cell(para("n12"), 1440)]),
                   row([cell(para("n21"), 1440), cell(para("n22"), 1440)])], [1440] * 2, BORDERS)
    inputs["nested"] = table([
        row([cell(inner + para(), 2880), cell(para("r1c2")), cell(para("r1c3"))]),
        row([cell(para(f"r2c{j}")) for j in (1, 2, 3)]),
        row([cell(para(f"r3c{j}")) for j in (1, 2, 3)]),
    ], [2880] * 3, PLAIN_PR)
    inputs["paras"] = table([
        row([cell(para("Bold", bold=True) + para(" text")), cell(para("centre", jc="center")), cell(para("r1c3"))]),
        row([cell(para("item", num=True)), cell(para("r2c2")), cell(para("r2c3"))]),
        row([cell(para("r3c1")), cell(para("r3c2")), cell(para("r3c3"))]),
    ], [2880] * 3, PLAIN_PR)
    return inputs


def document(name, tbl):
    if name == "tail":  # table is the last body element before sectPr
        body = para("Intro") + tbl
    else:
        body = tbl + para("After table")
    return HEAD + f'<w:document xmlns:w="{W}"><w:body>{body}{SECT}</w:body></w:document>'


def synthetic(path, name, tbl):
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", CONTENT_TYPES)
        z.writestr("_rels/.rels", ROOT_RELS)
        z.writestr("word/_rels/document.xml.rels", DOC_RELS)
        z.writestr("word/styles.xml", STYLES)
        z.writestr("word/numbering.xml", NUMBERING)
        z.writestr("word/document.xml", document(name, tbl))


def top_tables(path):
    """Top-level w:tbl elements of document.xml, rsid attributes and inter-tag whitespace removed."""
    with zipfile.ZipFile(path) as z:
        xml = z.read("word/document.xml").decode("utf-8")
    xml = xml[xml.find("<w:body>"):]
    out, depth, start = [], 0, None
    for m in re.finditer(r"<w:tbl>|</w:tbl>", xml):
        if m.group(0) == "<w:tbl>":
            if depth == 0:
                start = m.start()
            depth += 1
        else:
            depth -= 1
            if depth == 0:
                out.append(xml[start:m.end()])
    return [re.sub(r">\s+<", "><", re.sub(r' w:rsid\w*="[0-9A-F]+"', "", t)) for t in out]


def word_pids():
    out = subprocess.run(["tasklist", "/FI", "IMAGENAME eq WINWORD.EXE", "/FO", "CSV", "/NH"],
                         capture_output=True, text=True).stdout
    return {int(line.split('","')[1]) for line in out.splitlines() if line.startswith('"WINWORD')}


def retry(call, *args):
    for _ in range(100):
        try:
            return call(*args)
        except pythoncom.com_error as error:
            if error.hresult != RPC_E_CALL_REJECTED:
                raise
            time.sleep(0.1)
    raise RuntimeError("Word kept rejecting the call")


# (id, function(table, word)). Rows and columns are 1-based Word indices.
COMMANDS = [
    ("del_table", lambda t, w: t.Delete()),
    ("split_1x2", lambda t, w: t.Cell(2, 2).Split(1, 2)),
    ("split_2x1", lambda t, w: t.Cell(2, 2).Split(2, 1)),
    ("split_2x2", lambda t, w: t.Cell(2, 2).Split(2, 2)),
    ("split_1_1_h", lambda t, w: t.Cell(1, 1).Split(1, 2)),
    ("split_2_1_v", lambda t, w: t.Cell(2, 1).Split(2, 1)),
    ("merge_h", lambda t, w: t.Cell(2, 1).Merge(t.Cell(2, 2))),
    ("merge_v", lambda t, w: t.Cell(2, 2).Merge(t.Cell(3, 2))),
    ("merge_2x2", lambda t, w: t.Cell(2, 1).Merge(t.Cell(3, 2))),
    ("header_on", lambda t, w: setattr(t.Rows(1), "HeadingFormat", True)),
    ("header_off", lambda t, w: setattr(t.Rows(1), "HeadingFormat", False)),
    ("height_exact", lambda t, w: (setattr(t.Rows(2), "HeightRule", 2), setattr(t.Rows(2), "Height", 36))),
    ("height_atleast", lambda t, w: (setattr(t.Rows(2), "HeightRule", 1), setattr(t.Rows(2), "Height", 36))),
    ("col_width", lambda t, w: t.Columns(2).SetWidth(100, 0)),
    ("dist_rows", lambda t, w: t.Rows.DistributeHeight()),
    ("dist_cols", lambda t, w: t.Columns.DistributeWidth()),
    ("valign_center", lambda t, w: setattr(t.Cell(2, 2), "VerticalAlignment", 1)),
    ("valign_bottom", lambda t, w: setattr(t.Cell(2, 2), "VerticalAlignment", 3)),
    ("autofit_content", lambda t, w: t.AutoFitBehavior(1)),
    ("autofit_window", lambda t, w: t.AutoFitBehavior(2)),
    ("autofit_fixed", lambda t, w: t.AutoFitBehavior(0)),
    ("shade_cell", lambda t, w: setattr(t.Cell(2, 2).Shading, "BackgroundPatternColor", 52479)),
    ("borders_all", lambda t, w: setattr(t.Borders, "Enable", True)),
    ("borders_outside", lambda t, w: (setattr(t.Borders, "Enable", False), setattr(t.Borders, "OutsideLineStyle", 1),
                                      setattr(t.Borders, "InsideLineStyle", 0))),
    ("borders_inside", lambda t, w: (setattr(t.Borders, "Enable", False), setattr(t.Borders, "OutsideLineStyle", 0),
                                     setattr(t.Borders, "InsideLineStyle", 1))),
    ("borders_none", lambda t, w: setattr(t.Borders, "Enable", False)),
    ("table_align_center", lambda t, w: setattr(t.Rows, "Alignment", 1)),
]


# ---- family "sel": Selection commands, caret in each distinct cell (see docs/office/word-table-edit-select.md) ----
SEL_OUT = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "docs", "office",
                                        "word-table-edit-select.jsonl"))
PAL = ["C00000", "FF0000", "FFC000", "FFFF00", "92D050", "00B050", "00B0F0", "0070C0",
       "002060", "7030A0", "FF66CC", "996633", "808080", "CCCCCC", "FFE699", "A9D18E"]
WIDTH3 = [1500, 2500, 3500]
WIDTH4 = [1200, 1900, 2600, 3300]
HEIGHTS3 = [(500, "exact"), (600, "atLeast"), (700, "exact")]
HEIGHTS4 = [(500, "exact"), (600, "atLeast"), (700, "exact"), (800, "atLeast")]


def sig_tc(idx, w, span, vm, text):
    """A cell whose properties differ from every other cell: shading, vAlign, top border, paragraph jc,
    run and paragraph-mark rPr (bold, colour, size)."""
    bold = idx % 2 == 0
    size = 18 + 2 * idx
    rc = PAL[(idx + 3) % 16]
    rpr = ("<w:rPr>" + ("<w:b/>" if bold else "") + f'<w:color w:val="{rc}"/><w:sz w:val="{size}"/>'
           f'<w:szCs w:val="{size}"/></w:rPr>')
    pr = f'<w:tcW w:w="{w}" w:type="dxa"/>'
    if span > 1:
        pr += f'<w:gridSpan w:val="{span}"/>'
    if vm == "restart":
        pr += '<w:vMerge w:val="restart"/>'
    elif vm == "continue":
        pr += "<w:vMerge/>"
    pr += (f'<w:tcBorders><w:top w:val="single" w:sz="{4 + 2 * (idx % 4)}" w:space="0" '
           f'w:color="{PAL[(idx + 5) % 16]}"/></w:tcBorders>')
    pr += f'<w:shd w:val="clear" w:color="auto" w:fill="{PAL[idx % 16]}"/>'
    pr += f'<w:vAlign w:val="{["top", "center", "bottom"][idx % 3]}"/>'
    ppr = f'<w:pPr><w:jc w:val="{["left", "center", "right", "both"][idx % 4]}"/>{rpr}</w:pPr>'
    run = f'<w:r>{rpr}<w:t xml:space="preserve">{text}</w:t></w:r>' if text else ""
    return f"<w:tc><w:tcPr>{pr}</w:tcPr><w:p>{ppr}{run}</w:p></w:tc>"


def sel_table(rowspecs, widths, heights, tblw, layout=None, header=False):
    rows, idx = [], 0
    for i, spec in enumerate(rowspecs):
        pos, cells = 0, []
        for span, vm in spec:
            w = sum(widths[pos:pos + span])
            text = "" if vm == "continue" else f"r{i + 1}c{pos + 1}"
            cells.append(sig_tc(idx, w, span, vm, text))
            idx += 1
            pos += span
        h, rule = heights[i]
        trpr = f'<w:trHeight w:val="{h}" w:hRule="{rule}"/>' + ("<w:tblHeader/>" if header and i == 0 else "")
        rows.append(f"<w:tr><w:trPr>{trpr}</w:trPr>" + "".join(cells) + "</w:tr>")
    tblpr = f"{tblw}{BORDERS}{layout or ''}{LOOK}"
    return table(rows, widths, tblpr)


def _rows(n, ncols, overrides=None):
    rows = [[(1, None)] * ncols for _ in range(n)]
    for i, spec in (overrides or {}).items():
        rows[i] = spec
    return rows


DXA3 = f'<w:tblW w:w="{sum(WIDTH3)}" w:type="dxa"/>'
DXA4 = f'<w:tblW w:w="{sum(WIDTH4)}" w:type="dxa"/>'
SEL_INPUTS = {
    "plain3": lambda: sel_table(_rows(3, 3), WIDTH3, HEIGHTS3, DXA3),
    "header3": lambda: sel_table(_rows(3, 3), WIDTH3, HEIGHTS3, DXA3, header=True),
    "tblw_pct": lambda: sel_table(_rows(3, 3), WIDTH3, HEIGHTS3, '<w:tblW w:w="5000" w:type="pct"/>'),
    "tblw_auto": lambda: sel_table(_rows(3, 3), WIDTH3, HEIGHTS3, '<w:tblW w:w="0" w:type="auto"/>'),
    "fixed3": lambda: sel_table(_rows(3, 3), WIDTH3, HEIGHTS3, DXA3, layout='<w:tblLayout w:type="fixed"/>'),
    "autofit3": lambda: sel_table(_rows(3, 3), WIDTH3, HEIGHTS3, DXA3, layout='<w:tblLayout w:type="autofit"/>'),
    "gs_first": lambda: sel_table(_rows(4, 4, {1: [(2, None), (1, None), (1, None)]}), WIDTH4, HEIGHTS4, DXA4),
    "gs_mid": lambda: sel_table(_rows(4, 4, {1: [(1, None), (2, None), (1, None)]}), WIDTH4, HEIGHTS4, DXA4),
    "gs_last": lambda: sel_table(_rows(4, 4, {1: [(1, None), (1, None), (2, None)]}), WIDTH4, HEIGHTS4, DXA4),
    "vm_first": lambda: sel_table(_rows(4, 4, {0: [(1, None), (1, "restart"), (1, None), (1, None)],
                                               1: [(1, None), (1, "continue"), (1, None), (1, None)]}),
                                  WIDTH4, HEIGHTS4, DXA4),
    "vm_mid": lambda: sel_table(_rows(4, 4, {1: [(1, None), (1, "restart"), (1, None), (1, None)],
                                             2: [(1, None), (1, "continue"), (1, None), (1, None)]}),
                                WIDTH4, HEIGHTS4, DXA4),
    "vm_last": lambda: sel_table(_rows(4, 4, {2: [(1, None), (1, "restart"), (1, None), (1, None)],
                                              3: [(1, None), (1, "continue"), (1, None), (1, None)]}),
                                 WIDTH4, HEIGHTS4, DXA4),
    "m2x2": lambda: sel_table(_rows(4, 4, {1: [(1, None), (2, "restart"), (1, None)],
                                           2: [(1, None), (2, "continue"), (1, None)]}),
                              WIDTH4, HEIGHTS4, DXA4),
}
SEL_COMMANDS = [
    ("ins_above", lambda w: w.Selection.InsertRowsAbove(1)),
    ("ins_below", lambda w: w.Selection.InsertRowsBelow(1)),
    ("ins_left", lambda w: w.Selection.InsertColumns()),
    ("ins_right", lambda w: w.Selection.InsertColumnsRight()),
    ("del_row", lambda w: w.Selection.Rows.Delete()),
    ("del_col", lambda w: w.Selection.Columns.Delete()),
    ("cell_del_left", lambda w: w.Selection.Cells.Delete(0)),
    ("cell_del_up", lambda w: w.Selection.Cells.Delete(1)),
    ("tab_next", lambda w: w.Selection.MoveRight(12, 1)),  # wdCell; only from the last cell
]


def main_sel(work, only=None):
    os.makedirs(work, exist_ok=True)
    pythoncom.CoInitialize()
    before_pids = word_pids()
    word = win32com.client.DispatchEx("Word.Application")
    mine = word_pids() - before_pids
    pid = mine.pop() if len(mine) == 1 else None
    word.Visible = False
    word.DisplayAlerts = 0
    lines = []
    try:
        for name, build in SEL_INPUTS.items():
            if only and name != only:
                continue
            tbl = build()
            source = os.path.join(work, f"sel_in_{name}.docx")
            synthetic(source, name, tbl)
            doc = retry(word.Documents.Open, source, False, False, False)
            cells = doc.Tables(1).Range.Cells
            positions = []
            for k in range(1, cells.Count + 1):
                c = cells.Item(k)
                positions.append((k, c.RowIndex, c.ColumnIndex))
            saved = os.path.join(work, f"sel_before_{name}.docx")
            retry(doc.SaveAs2, saved, 16)
            doc.Close(0)
            lines.append({"kind": "before", "input": name, "tbl": top_tables(saved)})
            last = max((r, c) for _, r, c in positions)
            variants = [(cmd, fn, 0) for cmd, fn in SEL_COMMANDS]
            if name == "plain3":
                variants += [(cmd, fn, 1) for cmd, fn in SEL_COMMANDS]
            for k, row, col in positions:
                for cmd, fn, track in variants:
                    if cmd == "tab_next" and (row, col) != last:
                        continue
                    doc = retry(word.Documents.Open, source, False, False, False)
                    status, error, after = "ok", None, []
                    try:
                        doc.TrackRevisions = bool(track)
                        doc.Tables(1).Range.Cells.Item(k).Select()
                        word.Selection.Collapse(1)
                        fn(word)
                    except Exception as exc:  # noqa: BLE001 - refusals are data
                        status = "error"
                        info = getattr(exc, "excepinfo", None)
                        error = (info[2] if info and len(info) > 2 and info[2] else str(exc)).strip()
                    target = os.path.join(work, f"sel_after_{name}_{k}_{cmd}_{track}.docx")
                    retry(doc.SaveAs2, target, 16)
                    doc.Close(0)
                    after = top_tables(target)
                    lines.append({"kind": "case", "input": name, "pos": k, "row": row, "col": col, "cmd": cmd,
                                  "track": track, "status": status, "error": error, "after": after})
                    print(f"{name} pos{k}({row},{col}) {cmd} t{track} {status} {error or ''}", flush=True)
    finally:
        try:
            word.Quit(0)
        except Exception:  # noqa: BLE001
            if pid:
                subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
        pythoncom.CoUninitialize()
        if pid and pid in word_pids():
            subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
    if not only:
        with open(SEL_OUT, "w", encoding="utf-8", newline="\n") as f:
            for line in lines:
                f.write(json.dumps(line, ensure_ascii=False) + "\n")
        print("wrote", len(lines), "lines to", SEL_OUT, flush=True)
    else:
        print("dry run", only, len(lines), flush=True)


def main():
    work = os.path.abspath(sys.argv[1])
    os.makedirs(work, exist_ok=True)
    here = os.path.dirname(os.path.abspath(__file__))
    out_path = os.path.normpath(os.path.join(here, "..", "..", "docs", "office", "word-table-edit-model.jsonl"))
    inputs = build_inputs()
    inputs["tail"] = inputs["plain"]
    pythoncom.CoInitialize()
    before_pids = word_pids()
    word = win32com.client.DispatchEx("Word.Application")
    mine = word_pids() - before_pids
    pid = mine.pop() if len(mine) == 1 else None
    word.Visible = False
    word.DisplayAlerts = 0
    lines = []
    try:
        print("Word", word.Version, "build", word.Build)
        for name, tbl in inputs.items():
            source = os.path.join(work, f"in_{name}.docx")
            synthetic(source, name, tbl)
            doc = retry(word.Documents.Open, source, False, False, False)
            saved = os.path.join(work, f"before_{name}.docx")
            retry(doc.SaveAs2, saved, 16)
            doc.Close(0)
            before = top_tables(saved)
            variants = [(cmd, False) for cmd, _ in COMMANDS]
            if name == "plain":
                variants += [(cmd, True) for cmd, _ in COMMANDS]
            for cmd_id, track in variants:
                fn = dict(COMMANDS)[cmd_id]
                doc = retry(word.Documents.Open, source, False, False, False)
                status, error, after = "ok", None, None
                try:
                    doc.TrackRevisions = track
                    fn(doc.Tables(1), word)
                except Exception as exc:  # noqa: BLE001 - Word refusals are data here
                    status = "error"
                    info = getattr(exc, "excepinfo", None)
                    error = (info[2] if info and len(info) > 2 and info[2] else str(exc)).strip()
                target = os.path.join(work, f"after_{name}_{cmd_id}_{int(track)}.docx")
                retry(doc.SaveAs2, target, 16)
                doc.Close(0)
                after = top_tables(target)
                lines.append({"input": name, "cmd": cmd_id, "track": int(track), "status": status,
                              "error": error, "before": before, "after": after})
                print(f"{name:8s} {cmd_id:20s} track={int(track)} {status} {error or ''} tbl={len(after)}")
    finally:
        try:
            word.Quit(0)
        except Exception:  # noqa: BLE001
            if pid:
                subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
        pythoncom.CoUninitialize()
        if pid and pid in word_pids():
            subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
    with open(out_path, "w", encoding="utf-8", newline="\n") as f:
        for line in lines:
            f.write(json.dumps(line, ensure_ascii=False) + "\n")
    print("wrote", len(lines), "cases to", out_path)


if __name__ == "__main__":
    if len(sys.argv) > 2 and sys.argv[2] == "sel":
        main_sel(sys.argv[1], sys.argv[3] if len(sys.argv) > 3 else None)
    else:
        main()
