"""Where Word writes and places endnotes at the end of each section (record 440).

A synthetic DOCX of two sections (compatibility mode 15; paragraphs "One a.", "One b." | "Two a.", "Two b."), opened in Word's
own hidden instance (DispatchEx, alerts off). Endnotes "Note one" and "Note two" go after "One a" and "Two a" through
Endnotes.Add; Endnotes.Location is set; the copy is saved and the settings' and sections' w:endnotePr are printed with the page
and the top (pt from the page top) of each paragraph of the body and of each endnote. Cases:

  docend     Location = wdEndOfDocument (1), the default, sections apart by a next-page break
  sectnext   Location = wdEndOfSection (0), next-page break
  sectcont   Location = wdEndOfSection (0), continuous break

Usage: python -I endnote_section_cases.py OUT_FOLDER
"""
import os
import re
import subprocess
import sys
import zipfile

import pythoncom
import win32com.client

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from textbox_cases import CONTENT_TYPES, DOC_RELS, ROOT_RELS, SETTINGS, STYLES, W, retry, word_pids  # noqa: E402

SECT = (
    '<w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" '
    'w:footer="720" w:gutter="0"/>'
)


def document(continuous):
    kind = '<w:type w:val="continuous"/>' if continuous else ""
    return (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n'
        f'<w:document xmlns:w="{W}"><w:body>'
        '<w:p><w:r><w:t>One a.</w:t></w:r></w:p>'
        f'<w:p><w:pPr><w:sectPr>{SECT}</w:sectPr></w:pPr><w:r><w:t>One b.</w:t></w:r></w:p>'
        '<w:p><w:r><w:t>Two a.</w:t></w:r></w:p>'
        '<w:p><w:r><w:t>Two b.</w:t></w:r></w:p>'
        f'<w:sectPr>{kind}{SECT}</w:sectPr></w:body></w:document>'
    )


def synthetic(path, continuous):
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", CONTENT_TYPES)
        z.writestr("_rels/.rels", ROOT_RELS)
        z.writestr("word/_rels/document.xml.rels", DOC_RELS)
        z.writestr("word/styles.xml", STYLES)
        z.writestr("word/document.xml", document(continuous))
        z.writestr("word/settings.xml", SETTINGS)


def place(rng):
    # wdActiveEndAdjustedPageNumber = 1, wdVerticalPositionRelativeToPage = 6
    return rng.Information(1), round(rng.Information(6), 2)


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
        for case, location, continuous in (("docend", 1, False), ("sectnext", 0, False), ("sectcont", 0, True)):
            source = os.path.join(out, f"in_{case}.docx")
            synthetic(source, continuous)
            doc = retry(word.Documents.Open, source, False, False, False)
            for paragraph, text in ((3, "Note two"), (1, "Note one")):
                end = doc.Paragraphs(paragraph).Range.End - 1
                retry(lambda: doc.Endnotes.Add(Range=doc.Range(end, end), Text=text))
            doc.Endnotes.Location = location
            doc.Repaginate()
            print(f"== {case}: pages {doc.ComputeStatistics(2)}")
            for i in range(1, doc.Paragraphs.Count + 1):
                rng = doc.Paragraphs(i).Range
                print("   body", repr(rng.Text.strip()), place(rng))
            for i in range(1, doc.Endnotes.Count + 1):
                rng = doc.Endnotes(i).Range
                print("   endnote", i, repr(rng.Text.strip()), place(rng))
            target = os.path.join(out, f"word_{case}.docx")
            retry(doc.SaveAs2, target, 16)
            retry(doc.ExportAsFixedFormat, os.path.join(out, f"word_{case}.pdf"), 17)
            doc.Close(0)
            with zipfile.ZipFile(target) as z:
                xml = z.read("word/document.xml").decode("utf-8")
                settings = z.read("word/settings.xml").decode("utf-8")
            print("   settings:", re.findall(r"<w:endnotePr>.*?</w:endnotePr>", settings))
            print("   sections:", [re.sub(r"<w:pgSz.*?<w:cols[^>]*/>|<w:docGrid[^>]*/>", "…", s) for s in re.findall(r"<w:sectPr[ >].*?</w:sectPr>", xml)])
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
