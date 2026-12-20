"""What Word writes when text copied from a link is pasted with Track Changes on (record 413), and what Reject All and Accept
All leave.

Each case is a synthetic DOCX with the paragraph "A" + link + "B" and the paragraph "Next" (with a bookmark `mark`).
`Document.TrackRevisions` is on (a property of the synthetic document, not an application option). The copy is pasted at the
end of "Next" (the clipboard is not used) two ways: `text`, `Range.FormattedText = source.FormattedText` (as in
`paragraph_copy_objects.py`), and `xml`, `Range.InsertXML(source.WordOpenXML)` (the flat package a copy puts on the clipboard).
For the second paragraph the text, and for the document `Revisions.Count`, `Hyperlinks.Count` and the field codes, are printed
with the paragraph's cleaned XML: after the paste, after `Revisions.RejectAll`, and (on a fresh copy) after `AcceptAll`.

Links: `anchor` (`w:anchor="mark"`, runs `LMN`) and `external` (`r:id` to `http://example.com/`, `w:history`, `L` plain, `MN`
bold). Copies: `part` (`LM`), `whole` (`LMN`), `around` (`ALMNB`), `edge` (`AL`). Word holds the link as a `HYPERLINK` field whose
code takes character positions too: `whole` is `Hyperlinks(1).Range` (begin to end), and the positions inside the link come from
`Fields(1).Result`.

Synthetic documents only, opened in Word's own hidden instance (DispatchEx, alerts off); only that instance is closed (its PID
is killed if Quit fails).

Usage: python -I -u tracked_paste_link.py OUT_DIR [case ...]
"""
import os
import re
import subprocess
import sys
import zipfile

import pythoncom
import win32com.client

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from paragraph_range_objects import retry, word_pids  # noqa: E402
from inline_object_keys import CONTENT_TYPES, RELS  # noqa: E402

NS = ('xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
      'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"')
HYPERLINK_REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink"

LINKS = {
    "anchor": ('<w:hyperlink w:anchor="mark"><w:r><w:t>LMN</w:t></w:r></w:hyperlink>', None),
    "external": (
        '<w:hyperlink r:id="rIdL" w:history="1"><w:r><w:t>L</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>MN</w:t></w:r></w:hyperlink>',
        "http://example.com/",
    ),
}
COPIES = ("part", "whole", "around", "edge")


def synthetic(path, link_xml, target):
    document = (
        f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {NS}><w:body>'
        f'<w:p><w:r><w:t>A</w:t></w:r>{link_xml}<w:r><w:t>B</w:t></w:r></w:p>'
        '<w:p><w:bookmarkStart w:id="0" w:name="mark"/><w:r><w:t>Next</w:t></w:r><w:bookmarkEnd w:id="0"/></w:p>'
        '<w:sectPr/></w:body></w:document>'
    )
    with zipfile.ZipFile(path, "w") as z:
        z.writestr("[Content_Types].xml", CONTENT_TYPES)
        z.writestr("_rels/.rels", RELS)
        z.writestr("word/document.xml", document)
        if target:
            z.writestr(
                "word/_rels/document.xml.rels",
                '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                f'<Relationship Id="rIdL" Type="{HYPERLINK_REL}" Target="{target}" TargetMode="External"/></Relationships>',
            )


def second_paragraph(path):
    with zipfile.ZipFile(path) as z:
        xml = z.read("word/document.xml").decode("utf-8")
        rels = z.read("word/_rels/document.xml.rels").decode("utf-8") if "word/_rels/document.xml.rels" in z.namelist() else ""
    body = xml[xml.index("<w:body>"):]
    paragraphs = re.findall(r"<w:p[ >].*?</w:p>", body, re.S)
    p = paragraphs[1] if len(paragraphs) > 1 else ""
    p = re.sub(r' w:rsid\w*="[^"]*"| w14:\w+Id="[^"]*"| w:date="[^"]*"| w:author="[^"]*"', "", p)
    p = re.sub(r"<w:proofErr[^>]*/>|<w:lang [^>]*/>", "", p)
    links = re.findall(r'<Relationship [^>]*hyperlink"[^>]*/>', rels)
    return p, len(links)


def main():
    out_dir = os.path.abspath(sys.argv[1])
    os.makedirs(out_dir, exist_ok=True)
    only = set(sys.argv[2:])
    sources = {}
    for name, (link_xml, target) in LINKS.items():
        path = os.path.join(out_dir, f"{name}_source.docx")
        synthetic(path, link_xml, target)
        sources[name] = path
    pythoncom.CoInitialize()
    before = word_pids()
    word = win32com.client.DispatchEx("Word.Application")
    mine = word_pids() - before
    pid = mine.pop() if len(mine) == 1 else None
    word.Visible = False
    word.DisplayAlerts = 0

    def save(doc, label):
        path = os.path.join(out_dir, f"{label}.docx")
        codes = [doc.Fields(i).Code.Text for i in range(1, doc.Fields.Count + 1)]
        state = (f"text={doc.Paragraphs(2).Range.Text!r} revisions={doc.Revisions.Count} links={doc.Hyperlinks.Count} "
                 f"codes={codes}")
        retry(doc.SaveAs2, path, 16)
        p, rels = second_paragraph(path)
        print(f"{label}: {state} link_rels={rels}\n  {p}")

    def pasted(link, copy, method):
        doc = retry(word.Documents.Open, sources[link], False, False)
        doc.TrackRevisions = True
        first = doc.Paragraphs(1).Range
        shown = doc.Hyperlinks(1).Range
        result = doc.Fields(1).Result
        start, end = {
            "part": (result.Start, result.Start + 2),
            "whole": (shown.Start, shown.End),
            "around": (first.Start, first.End - 1),
            "edge": (first.Start, result.Start + 1),
        }[copy]
        at = doc.Paragraphs(2).Range.End - 1
        if method == "xml":
            doc.Range(at, at).InsertXML(doc.Range(start, end).WordOpenXML)
        else:
            doc.Range(at, at).FormattedText = doc.Range(start, end).FormattedText
        return doc

    try:
        for method in ("text", "xml"):
            for link in LINKS:
                for copy in COPIES:
                    name = f"{method}_{link}_{copy}"
                    if only and not only & {name, method, link, copy}:
                        continue
                    doc = pasted(link, copy, method)
                    save(doc, f"{name}_pasted")
                    doc.Revisions.RejectAll()
                    save(doc, f"{name}_rejected")
                    doc.Close(0)
                    doc = pasted(link, copy, method)
                    doc.Revisions.AcceptAll()
                    save(doc, f"{name}_accepted")
                    doc.Close(0)
    finally:
        try:
            word.Quit(0)
        except Exception:
            if pid:
                subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
        pythoncom.CoUninitialize()
        if pid and pid in word_pids():
            subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)


if __name__ == "__main__":
    sys.exit(main())
