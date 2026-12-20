"""Word 16: SmartArt (`a:graphicData uri=".../diagram"`) as Word lays it out and draws it (docs/office/word-layout-model.md §4.35,
record 406).

Each case is made by Word itself through COM (a new document, Letter, 1 in margins, Normal 12 pt with no space after): a paragraph
"Before", then the SmartArt, then "After". `inline` puts it in the line of an empty paragraph (`InlineShapes.AddSmartArt`);
`anchor` floats it with square wrap at a page offset beside three paragraphs of text (`Shapes.AddSmartArt`). The nodes are named
"Item 1".. so their text can be found. Word saves the document (`.docx`, with its cached drawing) and exports a PDF; the result is
every text line (page, baseline, x, size, text) and every vector drawing's rectangle on the page.

    python -I tests/word-oracle/smartart_cases.py run DIR [CASE ...]
"""
import json
import os
import sys

FILLER = ("Wrap text " * 60).strip()

# name: (placement, layout name, node count, left pt, top pt, width pt, height pt)
CASES = {
    "inline": ("inline", "Basic Block List", 3, 0, 0, 300, 150),
    "inline_list": ("inline", "Vertical Box List", 3, 0, 0, 432, 252),
    "anchor": ("anchor", "Basic Block List", 3, 200, 150, 250, 150),
}


def layout(app, name):
    for k in range(1, app.SmartArtLayouts.Count + 1):
        item = app.SmartArtLayouts(k)
        if item.Name == name:
            return item
    return app.SmartArtLayouts(1)


def make(word, path, case):
    from corpus_roundtrip import retry
    placement, name, count, left, top, width, height = CASES[case]
    app = word.app
    doc = retry(lambda: app.Documents.Add())
    setup = doc.PageSetup
    setup.PageWidth, setup.PageHeight = 612, 792
    setup.TopMargin = setup.BottomMargin = setup.LeftMargin = setup.RightMargin = 72
    normal = doc.Styles(-1)
    normal.Font.Name = "Times New Roman"
    normal.Font.Size = 12
    normal.ParagraphFormat.SpaceAfter = 0
    normal.ParagraphFormat.SpaceBefore = 0
    normal.ParagraphFormat.LineSpacingRule = 0
    if placement == "inline":
        doc.Content.Text = "Before\r\rAfter"
        target = doc.Paragraphs(2).Range
        shape = doc.InlineShapes.AddSmartArt(layout(app, name), target)
        shape.Width, shape.Height = width, height
        art = shape.SmartArt
    else:
        doc.Content.Text = "Before\r" + FILLER + "\r" + FILLER + "\rAfter"
        anchor = doc.Paragraphs(2).Range
        shape = doc.Shapes.AddSmartArt(layout(app, name), left, top, width, height, anchor)
        shape.RelativeHorizontalPosition = 1  # page
        shape.RelativeVerticalPosition = 1
        shape.Left, shape.Top = left, top
        shape.WrapFormat.Type = 0  # square
        art = shape.SmartArt
    nodes = art.AllNodes
    while nodes.Count > count:
        nodes(nodes.Count).Delete()
    while nodes.Count < count:
        art.Nodes.Add()
    for k in range(1, count + 1):
        nodes(k).TextFrame2.TextRange.Text = f"Item {k}"
    doc.SaveAs2(path, 16)
    doc.ExportAsFixedFormat(OutputFileName=path[:-5] + ".pdf", ExportFormat=17, OpenAfterExport=False)
    doc.Close(False)


def read_pdf(pdf):
    import pymupdf
    lines, drawings = [], []
    with pymupdf.open(pdf) as d:
        for n, page in enumerate(d):
            for block in page.get_text("dict")["blocks"]:
                for line in block.get("lines", []):
                    text = "".join(s["text"] for s in line["spans"]).strip()
                    if text:
                        span = line["spans"][0]
                        lines.append([n + 1, round(span["origin"][1], 2), round(span["origin"][0], 2), round(span["size"], 2), span["font"], text[:30]])
            for dr in page.get_drawings():
                r = dr["rect"]
                drawings.append([n + 1, round(r.x0, 2), round(r.y0, 2), round(r.x1, 2), round(r.y1, 2), dr.get("fill"), dr.get("color"), dr.get("width")])
    return {"lines": lines, "drawings": drawings}


def run_cases(directory, only=None):
    import threading
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    from corpus_roundtrip import Word
    os.makedirs(directory, exist_ok=True)
    out_path = os.path.join(directory, "result.json")
    out = json.load(open(out_path, encoding="utf-8")) if os.path.exists(out_path) else {}
    for case in CASES:
        if only and case not in only:
            continue
        path = os.path.abspath(os.path.join(directory, case + ".docx"))
        word = Word()
        timer = threading.Timer(120, word.kill)
        timer.start()
        try:
            make(word, path, case)
        finally:
            timer.cancel()
            word.quit()
        out[case] = read_pdf(path[:-5] + ".pdf")
        print(case, len(out[case]["lines"]), len(out[case]["drawings"]), flush=True)
        with open(out_path, "w", encoding="utf-8") as f:
            json.dump(out, f, ensure_ascii=False)


if __name__ == "__main__":
    if sys.argv[1] == "run":
        run_cases(sys.argv[2], sys.argv[3:] or None)
