"""What Word writes for shading and borders on merged cells, for Insert > Column Break, and for typing over a range that starts
with a link or a field with Track Changes on (records 414, 487).

Usage: python -I merged_cell_and_break_cases.py OUT_FOLDER
"""
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from hidden_word import basic, document_xml, retry, word_instance  # noqa: E402


def clean(xml):
    return re.sub(r' w14:\w+="[^"]*"| w:rsid\w*="[^"]*"| w:author="[^"]*"| w:date="[^"]*"', "", xml)


def main():
    out = os.path.abspath(sys.argv[1])
    os.makedirs(out, exist_ok=True)
    with word_instance() as word:
        def save(name, doc):
            path = os.path.join(out, f"{name}.docx")
            retry(doc.SaveAs2, path, 16)
            doc.Close(0)
            return clean(document_xml(path))

        for merge in ("rows", "columns"):
            for action in ("shade", "BorderBottom", "BorderTop", "BorderRight", "BorderNone", "below"):
                for style in ("plain", "grid"):
                    doc = retry(word.Documents.Add)
                    table = doc.Tables.Add(doc.Range(0, 0), 3, 3, 1 if style == "grid" else 0)
                    table.Cell(1, 1).Merge(table.Cell(2, 1) if merge == "rows" else table.Cell(1, 2))
                    (table.Cell(1, 1) if action != "below" else table.Cell(3 if merge == "rows" else 2, 1)).Select()
                    if action == "shade":
                        word.Selection.Shading.BackgroundPatternColor = 0x00C0FF
                    else:
                        basic(word, "BorderTop" if action == "below" else action)
                    xml = save(f"merged_{merge}_{action}_{style}", doc)
                    print(f"== {merge} {action} {style}")
                    for r, row in enumerate(re.findall(r"<w:tr>.*?</w:tr>|<w:tr .*?</w:tr>", xml, re.S), 1):
                        for c, cell in enumerate(re.findall(r"<w:tcPr>.*?</w:tcPr>", row, re.S), 1):
                            print(f"   {r}.{c}", re.sub(r'<w:tcW[^>]*>|<w:vAlign[^>]*>|</?w:tcPr>| w:space="0" w:color="auto"', "", cell))

        for columns in (1, 2):
            for where in ("middle", "start", "end"):
                doc = retry(word.Documents.Add)
                doc.Content.Text = "one\rtwo\rthree"
                doc.PageSetup.TextColumns.SetCount(columns)
                at = {"middle": 5, "start": 4, "end": 7}[where]
                word.Selection.SetRange(at, at)
                word.Selection.InsertBreak(8)
                xml = save(f"column_{columns}_{where}", doc)
                print(f"== column break {columns} {where}\n  ", re.search(r"<w:body>(.*?)<w:sectPr", xml, re.S).group(1))

        for kind in ("link", "page"):
            doc = retry(word.Documents.Add)
            doc.Content.Text = "one two three  four five six"
            at = doc.Range(14, 14)
            if kind == "link":
                doc.Hyperlinks.Add(at, "http://example.com/", "", "", "LINK")
            else:
                doc.Fields.Add(at, 33, "", False)
            doc.Fields(1).Select()
            start, end = word.Selection.Start, word.Selection.End
            doc.TrackRevisions = True
            word.Selection.SetRange(start, end + 3)
            word.Selection.TypeText("X")
            xml = save(f"replace_{kind}_after", doc)
            print(f"== replace {kind} after\n  ", re.search(r"<w:body>(.*?)<w:sectPr", xml, re.S).group(1))


if __name__ == "__main__":
    main()
