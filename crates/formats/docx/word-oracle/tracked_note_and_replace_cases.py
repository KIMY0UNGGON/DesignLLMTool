"""What Word writes when a footnote or endnote reference is deleted, and when a link or field is typed over, with Track Changes
on (record 414).

Notes: the paragraph `A` + reference + `B`; `sel` selects the reference and deletes it, `text` selects `A` + reference, `styled`
deletes a note whose text has a bold word, `two` a note of two paragraphs, `x` types X over the reference. The paragraph and
the note element are printed, then what Reject All and Accept All leave.

Replace: paragraphs with bold words, a picture-free second run and another field around the object that is typed over
(`Selection.TypeText`), with `Options.ReplaceSelection` as it is and smart cut and paste off.

Usage: python -I tracked_note_and_replace_cases.py OUT_FOLDER
"""
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from hidden_word import basic, document_xml, part, retry, word_instance  # noqa: E402


def clean(xml):
    xml = re.sub(r' w14:\w+="[^"]*"| w:rsid\w*="[^"]*"| w:author="[^"]*"| w:date="[^"]*"', "", xml)
    return re.sub(r"<w:sectPr.*?</w:sectPr>", "", xml)


def show(path, kind=None):
    body = clean(re.search(r"<w:body>(.*)</w:body>", document_xml(path), re.S).group(1))
    print("  body", body)
    if kind:
        for note in re.findall(rf"<w:{kind} .*?</w:{kind}>", part(path, f"word/{kind}s.xml"), re.S):
            if "w:type=" not in note.split(">")[0]:
                print("  note", clean(note))


def main():
    out = os.path.abspath(sys.argv[1])
    os.makedirs(out, exist_ok=True)
    with word_instance() as word:
        def finish(name, doc, kind=None, resolve=True):
            path = os.path.join(out, f"{name}.docx")
            print(f"== {name} revisions={doc.Revisions.Count}")
            retry(doc.SaveAs2, path, 16)
            show(path, kind)
            doc.Close(0)
            for how in ("RejectAll", "AcceptAll") if resolve else ():
                doc = retry(word.Documents.Open, path, False, False, False)
                retry(getattr(doc.Revisions, how))
                done = os.path.join(out, f"{name}_{how}.docx")
                retry(doc.SaveAs2, done, 16)
                doc.Close(0)
                print(f"  -- {how}")
                show(done, kind)

        for kind in ("footnote", "endnote"):
            for case in ("sel", "text", "styled", "two", "x"):
                doc = retry(word.Documents.Add)
                doc.Content.Text = "AB"
                notes = doc.Footnotes if kind == "footnote" else doc.Endnotes
                note = notes.Add(Range=doc.Range(1, 1), Text="note one\rsecond" if case == "two" else "note one")
                if case == "styled":
                    note.Range.Words(1).Font.Bold = True
                doc.TrackRevisions = True
                word.Selection.SetRange(0 if case == "text" else 1, 2)
                if case == "x":
                    word.Selection.TypeText("X")
                else:
                    basic(word, "EditClear")
                finish(f"{kind}_{case}", doc, kind, resolve=kind == "footnote" and case in ("sel", "two"))

        def around(object_kind):
            doc = retry(word.Documents.Add)
            doc.Content.Text = "one two three  four five six"
            doc.Range(4, 7).Font.Bold = True
            doc.Range(20, 24).Font.Italic = True
            at = doc.Range(14, 14)
            if object_kind == "link":
                doc.Hyperlinks.Add(at, "http://example.com/", "", "", "LINK")
            elif object_kind == "page":
                doc.Fields.Add(at, 33, "", False)
            doc.Range(0, 0).InsertBefore("start ")
            return doc

        for kind in ("link", "page"):
            for extra in ("alone", "before"):
                doc = around(kind)
                field = doc.Fields(1)
                field.Select()
                start, end = word.Selection.Start, word.Selection.End
                doc.TrackRevisions = True
                word.Selection.SetRange(start - (3 if extra == "before" else 0), end)
                word.Selection.TypeText("X")
                finish(f"replace_{kind}_{extra}", doc, resolve=False)


if __name__ == "__main__":
    main()
