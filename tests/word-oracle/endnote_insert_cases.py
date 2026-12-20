"""What Word writes for References > Insert Endnote (record 430).

Builds a synthetic DOCX (two paragraphs, a styles part with only Normal), opens it in Word's own hidden instance (DispatchEx,
alerts off), runs Insert Endnote at a point, saves a copy, and prints the parts Word wrote: the reference run of document.xml,
endnotes.xml, the styles Word added, the settings' endnotePr, the relationship and the content type. Cases, one variable each:

  one     one endnote at the end of paragraph 1
  two     a second endnote inserted before the first (numbering and ids)
  foot    a footnote, then an endnote (separate sequences)
  sect    two sections, an endnote in the first (where Word places it)

Usage: python -I endnote_insert_cases.py OUT_FOLDER
"""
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

DOCUMENT = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n'
    f'<w:document xmlns:w="{W}"><w:body>'
    '<w:p><w:r><w:t>First paragraph text.</w:t></w:r></w:p>'
    '{middle}'
    '<w:p><w:r><w:t>Second paragraph text.</w:t></w:r></w:p>'
    '<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" '
    'w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>'
)
SECTION_BREAK = ('<w:p><w:pPr><w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" '
                 'w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:pPr></w:p>')
STYLES = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n'
    f'<w:styles xmlns:w="{W}"><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults>'
    '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>'
)
CONTENT_TYPES = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n'
    '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
    '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
    '<Default Extension="xml" ContentType="application/xml"/>'
    '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
    '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
    '</Types>'
)
ROOT_RELS = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n'
    '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
    '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>'
    '</Relationships>'
)
DOC_RELS = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n'
    '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
    '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
    '</Relationships>'
)


def word_pids():
    out = subprocess.run(["tasklist", "/FI", "IMAGENAME eq WINWORD.EXE", "/FO", "CSV", "/NH"], capture_output=True, text=True).stdout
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


def synthetic(path, sections):
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", CONTENT_TYPES)
        z.writestr("_rels/.rels", ROOT_RELS)
        z.writestr("word/_rels/document.xml.rels", DOC_RELS)
        z.writestr("word/styles.xml", STYLES)
        z.writestr("word/document.xml", DOCUMENT.replace("{middle}", SECTION_BREAK if sections else ""))


def end_of_paragraph(doc, index):
    paragraph = doc.Paragraphs(index).Range
    return doc.Range(paragraph.End - 1, paragraph.End - 1)


def insert_endnote(word, doc, point, text):
    """Insert Endnote as the ribbon runs it (InsertEndnoteNow at the selection), then the note's text."""
    point.Select()
    count = doc.Endnotes.Count
    try:
        retry(word.CommandBars.ExecuteMso, "EndnoteInsertWord")
    except Exception as error:  # noqa: BLE001 - report and fall back
        print(f"  ExecuteMso(EndnoteInsertWord) failed: {error}")
    # wdEndnotesStory = 3: the command moved the selection into the new note.
    if doc.Endnotes.Count == count + 1 and word.Selection.StoryType == 3:
        word.Selection.TypeText(text)
        return "ExecuteMso(EndnoteInsertWord)"
    retry(lambda: doc.Endnotes.Add(Range=point, Text=text))
    return "Endnotes.Add"


def dump(path):
    with zipfile.ZipFile(path) as z:
        names = z.namelist()
        read = lambda n: z.read(n).decode("utf-8") if n in names else ""  # noqa: E731
        document = read("word/document.xml")
        print("  parts:", sorted(n for n in names if n.startswith("word/") and not n.startswith("word/theme")))
        print("  body refs:", re.findall(r"<w:r>(?:(?!</w:r>).)*?<w:(?:endnote|footnote)Reference[^>]*/></w:r>", document))
        print("  endnotes.xml:", read("word/endnotes.xml")[read("word/endnotes.xml").find("<w:endnote "):])
        styles = read("word/styles.xml")
        for name in ("endnote text", "endnote reference", "footnote text", "footnote reference", "endnote text Char", "Endnote Text Char"):
            for m in re.finditer(r"<w:style [^>]*>(?:(?!</w:style>).)*</w:style>", styles):
                if f'<w:name w:val="{name}"/>' in m.group(0):
                    print(f"  style {name!r}:", m.group(0))
        settings = read("word/settings.xml")
        print("  settings notePr:", re.findall(r"<w:(?:endnotePr|footnotePr)>.*?</w:(?:endnotePr|footnotePr)>", settings))
        print("  sectPr notePr:", re.findall(r"<w:(?:endnotePr|footnotePr)>.*?</w:(?:endnotePr|footnotePr)>", document))
        print("  rels:", re.findall(r'Type="[^"]*/(endnotes|footnotes)" Target="([^"]*)"', read("word/_rels/document.xml.rels")))
        print("  content types:", re.findall(r'PartName="/word/(?:end|foot)notes.xml" ContentType="[^"]*"', read("[Content_Types].xml")))


def main():
    out = os.path.abspath(sys.argv[1])
    os.makedirs(out, exist_ok=True)
    pythoncom.CoInitialize()
    before = word_pids()
    word = win32com.client.DispatchEx("Word.Application")
    mine = word_pids() - before
    pid = mine.pop() if len(mine) == 1 else None
    word.Visible = False
    word.DisplayAlerts = 0
    try:
        for case in ("one", "two", "foot", "sect"):
            source = os.path.join(out, f"in_{case}.docx")
            synthetic(source, case == "sect")
            doc = retry(word.Documents.Open, source, False, False, False)
            how = insert_endnote(word, doc, end_of_paragraph(doc, 1), "Endnote one.")
            if case == "two":
                insert_endnote(word, doc, doc.Range(5, 5), "Endnote before.")
            if case == "foot":
                retry(lambda: doc.Footnotes.Add(Range=end_of_paragraph(doc, 2), Text="Footnote one."))
                insert_endnote(word, doc, end_of_paragraph(doc, 2), "Endnote two.")
            target = os.path.join(out, f"word_{case}.docx")
            retry(doc.SaveAs2, target, 16)
            notes = doc.Endnotes
            print(f"{case}: via {how}; endnotes={notes.Count} footnotes={doc.Footnotes.Count} location={notes.Location} "
                  f"style={notes.NumberStyle} start={notes.StartingNumber} numbering={notes.NumberingRule}")
            for i in range(1, notes.Count + 1):
                note = notes(i)
                print(f"  endnote {i}: mark={note.Reference.Text!r} text={note.Range.Text!r} "
                      f"page={note.Range.Information(3)} ref_page={note.Reference.Information(3)} "
                      f"y={note.Range.Information(6):.2f} ref_y={note.Reference.Information(6):.2f}")
            last = doc.Paragraphs(doc.Paragraphs.Count).Range
            print(f"  body last paragraph page={last.Information(3)} y={last.Information(6):.2f} pages={doc.ComputeStatistics(2)}")
            # The page and top of each line as Word prints it (wdExportFormatPDF = 17; no printer is involved).
            pdf = os.path.join(out, f"word_{case}.pdf")
            retry(doc.ExportAsFixedFormat, pdf, 17)
            import fitz  # noqa: PLC0415 - PyMuPDF, only for this read-back
            with fitz.open(pdf) as printed:
                for number, page in enumerate(printed, 1):
                    lines = [(round(b[1], 1), b[4].strip().replace("\n", " ")) for b in page.get_text("blocks")]
                    drawings = [(round(d["rect"].y0, 1), round(d["rect"].width, 1)) for d in page.get_drawings()]
                    print(f"  pdf page {number}: lines={lines} rules={drawings}")
            doc.Close(0)
            dump(target)
    finally:
        try:
            word.Quit(0)
        except Exception:  # noqa: BLE001
            if pid:
                subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
        pythoncom.CoUninitialize()
        if pid and pid in word_pids():
            subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)


if __name__ == "__main__":
    sys.exit(main())
