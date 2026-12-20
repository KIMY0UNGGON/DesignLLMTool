"""The field code and runs Word writes when it deletes a link or a simple field whole with Track Changes on (record 414b), for
the link attributes and run formatting `tracked_object_delete.py` does not vary, and what typing over a selected link or field
writes.

Each case is a synthetic DOCX (or `Document.Add` text) with the paragraph "A" + object + "B" and "Next" (with a bookmark
`mark`). `Document.TrackRevisions` is on (a property of the synthetic document, not an application option). The object is
selected (`Selection.SetRange` from after "A" to before "B") and deleted with Delete (WordBasic `EditClear`), or replaced by
typing "X" (`Selection.TypeText`). The paragraph's text, `Revisions.Count`, `Hyperlinks.Count`, `Fields.Count` and the
cleaned `w:body` are printed after the edit, after `Revisions.RejectAll`, and (on a fresh copy) after `AcceptAll`; the field
codes Word reads are printed too.

Cases:
- linkanchor: `<w:hyperlink w:anchor="mark">` (no relationship);
- linkfull: `r:id` to `http://example.com/a?b=1&c=2`, `w:anchor`, `w:tooltip` with a quote and a backslash, `w:tgtFrame`,
  `w:history`, two runs (`L` plain, `M` bold);
- linknohist: `r:id`, `w:tooltip` and `w:tgtFrame` without `w:history`;
- linkstyled: `L` in the Hyperlink character style and bold, `M` in it and italic;
- linkstrong: both runs in the Strong character style;
- linkpath: `r:id` to `file:///C:\\dir\\x.docx` (a backslash in the target);
- fldsimplebold: `<w:fldSimple w:instr=" PAGE ">` whose run is bold;
- fldsimpledirty: the same with `w:dirty="true"`, plain run;
- fldsimplelock: the same with `w:fldLock="true"`, plain run;
- linktype, fieldtype: `Hyperlinks.Add` link `LM` / `PAGE` field selected, then "X" typed;
- linkboldfirst, linkboldlast: `Hyperlinks.Add` link `LM` with `L` / `M` made bold (`Range.Bold`), then deleted.

Synthetic documents only, opened in Word's own hidden instance (DispatchEx, alerts off); only that instance is closed (its PID
is killed if Quit fails).

Usage: python -I -u tracked_field_forms.py OUT_DIR [case ...]
"""
import os
import subprocess
import sys
import zipfile

import pythoncom
import win32com.client

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from paragraph_range_objects import retry, word_pids, body_of  # noqa: E402
from inline_object_keys import CONTENT_TYPES, RELS  # noqa: E402

NS = ('xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
      'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"')
STYLES_REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles"
STYLES = (
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
    '<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">'
    '<w:style w:type="character" w:styleId="Hyperlink"><w:name w:val="Hyperlink"/><w:rPr><w:color w:val="0563C1"/><w:u w:val="single"/></w:rPr></w:style>'
    '<w:style w:type="character" w:styleId="Strong"><w:name w:val="Strong"/><w:rPr><w:b/></w:rPr></w:style>'
    '</w:styles>'
)
HYPERLINK_REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink"
FIELD_PAGE = 33

OBJECTS = {
    "linkanchor": ('<w:hyperlink w:anchor="mark"><w:r><w:t>LM</w:t></w:r></w:hyperlink>', None),
    "linkfull": (
        '<w:hyperlink r:id="rIdL" w:anchor="mark" w:tooltip="tip &quot;q&quot; \\ x" w:tgtFrame="_blank" w:history="1">'
        '<w:r><w:t>L</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>M</w:t></w:r></w:hyperlink>',
        "http://example.com/a?b=1&amp;c=2",
    ),
    "linknohist": (
        '<w:hyperlink r:id="rIdL" w:tooltip="tip" w:tgtFrame="_blank"><w:r><w:t>LM</w:t></w:r></w:hyperlink>',
        "http://example.com/",
    ),
    "linkstyled": (
        '<w:hyperlink r:id="rIdL" w:history="1"><w:r><w:rPr><w:rStyle w:val="Hyperlink"/><w:b/></w:rPr><w:t>L</w:t></w:r>'
        '<w:r><w:rPr><w:rStyle w:val="Hyperlink"/><w:i/></w:rPr><w:t>M</w:t></w:r></w:hyperlink>',
        "http://example.com/",
    ),
    "linkstrong": (
        '<w:hyperlink r:id="rIdL" w:history="1"><w:r><w:rPr><w:rStyle w:val="Strong"/></w:rPr><w:t>L</w:t></w:r>'
        '<w:r><w:rPr><w:rStyle w:val="Strong"/></w:rPr><w:t>M</w:t></w:r></w:hyperlink>',
        "http://example.com/",
    ),
    "linkpath": ('<w:hyperlink r:id="rIdL"><w:r><w:t>LM</w:t></w:r></w:hyperlink>', "file:///C:\\dir\\x.docx"),
    "fldsimplebold": ('<w:fldSimple w:instr=" PAGE "><w:r><w:rPr><w:b/></w:rPr><w:t>1</w:t></w:r></w:fldSimple>', None),
    "fldsimpledirty": ('<w:fldSimple w:instr=" PAGE " w:dirty="true"><w:r><w:t>1</w:t></w:r></w:fldSimple>', None),
    "fldsimplelock": ('<w:fldSimple w:instr=" PAGE " w:fldLock="true"><w:r><w:t>1</w:t></w:r></w:fldSimple>', None),
}


def synthetic(path, object_xml, target):
    document = (
        f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {NS}><w:body>'
        f'<w:p><w:r><w:t>A</w:t></w:r>{object_xml}<w:r><w:t>B</w:t></w:r></w:p>'
        '<w:p><w:bookmarkStart w:id="0" w:name="mark"/><w:r><w:t>Next</w:t></w:r><w:bookmarkEnd w:id="0"/></w:p>'
        '<w:sectPr/></w:body></w:document>'
    )
    with zipfile.ZipFile(path, "w") as z:
        styles_type = '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
        z.writestr("[Content_Types].xml", CONTENT_TYPES.replace("</Types>", styles_type + "</Types>") if target else CONTENT_TYPES)
        z.writestr("_rels/.rels", RELS)
        z.writestr("word/document.xml", document)
        if target:
            # The styles part (Hyperlink and Strong character styles) comes with every linked case.
            z.writestr("word/styles.xml", STYLES)
            z.writestr(
                "word/_rels/document.xml.rels",
                '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                f'<Relationship Id="rIdL" Type="{HYPERLINK_REL}" Target="{target}" TargetMode="External"/>'
                f'<Relationship Id="rIdS" Type="{STYLES_REL}" Target="styles.xml"/></Relationships>',
            )


def main():
    out_dir = os.path.abspath(sys.argv[1])
    os.makedirs(out_dir, exist_ok=True)
    only = set(sys.argv[2:])
    sources = {}
    for name, (object_xml, target) in OBJECTS.items():
        path = os.path.join(out_dir, f"{name}_source.docx")
        synthetic(path, object_xml, target)
        sources[name] = path
    pythoncom.CoInitialize()
    before = word_pids()
    word = win32com.client.DispatchEx("Word.Application")
    mine = word_pids() - before
    pid = mine.pop() if len(mine) == 1 else None
    word.Visible = False
    word.DisplayAlerts = 0

    def edit_clear():
        basic = word.WordBasic._oleobj_
        retry(basic.Invoke, basic.GetIDsOfNames("EditClear"), 0, pythoncom.DISPATCH_METHOD, False)

    def made(kind):
        doc = retry(word.Documents.Add)
        doc.Content.Text = "AB\rNext"
        r = doc.Range(1, 1)
        if kind in ("linktype", "linkboldfirst", "linkboldlast"):
            doc.Hyperlinks.Add(r, "http://example.com/", "", "", "LM")
            shown = doc.Hyperlinks(1).Range
            if kind == "linkboldfirst":
                shown.Characters(1).Bold = True
            elif kind == "linkboldlast":
                shown.Characters(shown.Characters.Count).Bold = True
        else:
            doc.Fields.Add(r, FIELD_PAGE, "", False)
        return doc

    def open_case(name):
        if name in sources:
            return retry(word.Documents.Open, sources[name], False, False)
        return made(name)

    def save(doc, label):
        path = os.path.join(out_dir, f"{label}.docx")
        codes = [doc.Fields(i).Code.Text for i in range(1, doc.Fields.Count + 1)]
        state = (f"text={doc.Paragraphs(1).Range.Text!r} revisions={doc.Revisions.Count} links={doc.Hyperlinks.Count} "
                 f"fields={doc.Fields.Count} codes={codes}")
        retry(doc.SaveAs2, path, 16)
        print(f"{label}: {state}\n  {body_of(path)}")

    def edited(name):
        doc = open_case(name)
        p = doc.Paragraphs(1).Range
        doc.TrackRevisions = True
        word.Selection.SetRange(p.Start + 1, p.End - 2)
        if name.endswith("type"):
            word.Selection.TypeText("X")
        else:
            edit_clear()
        return doc

    try:
        for name in list(OBJECTS) + ["linktype", "fieldtype", "linkboldfirst", "linkboldlast"]:
            if only and name not in only:
                continue
            doc = open_case(name)
            save(doc, f"{name}_original")
            doc.Close(0)
            doc = edited(name)
            save(doc, f"{name}_edited")
            doc.Revisions.RejectAll()
            save(doc, f"{name}_rejected")
            doc.Close(0)
            doc = edited(name)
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
