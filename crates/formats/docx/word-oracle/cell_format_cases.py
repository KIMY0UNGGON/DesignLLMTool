"""What Word writes for cell shading and cell borders (records 414, 470, 487; ticket T8).

A 3 x 3 table in a synthetic document, once in the style Table Grid (`grid`) and once with no borders (`plain`). Cells are
selected (`Selection`), then:

  shade / unshade         Selection.Shading.BackgroundPatternColor = FFC000, then automatic
  top, left, bottom, right, outside, none
                          the buttons of Home > Borders (WordBasic BorderTop, BorderLeft, BorderBottom, BorderRight,
                          BorderOutside, BorderNone) on the cell (2, 2), on (1, 1):(2, 2) for `block`, twice for `twice`
  tracked                 the same with Track Changes on

Word runs in its own hidden instance (DispatchEx, alerts off); only that instance is closed. Prints each `w:tbl` row's `w:tcPr`.

Usage: python -I cell_format_cases.py OUT_FOLDER [CASE...]
"""
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from hidden_word import basic, document_xml, retry, word_instance  # noqa: E402

BUTTONS = {"top": "BorderTop", "left": "BorderLeft", "bottom": "BorderBottom", "right": "BorderRight", "outside": "BorderOutside", "none": "BorderNone"}


def clean(xml):
    return re.sub(r' w14:\w+="[^"]*"| w:rsid\w*="[^"]*"', "", xml)


def main():
    out = os.path.abspath(sys.argv[1])
    os.makedirs(out, exist_ok=True)
    with word_instance() as word:
        only = set(sys.argv[2:])

        def run(name, style, block, actions, tracked=False):
            if only and name not in only:
                return
            doc = retry(word.Documents.Add)
            table = doc.Tables.Add(doc.Range(0, 0), 3, 3, 1 if style == "grid" else 0)
            for r in range(1, 4):
                for c in range(1, 4):
                    table.Cell(r, c).Range.Text = f"{r}{c}"
            first, last = ((1, 1), (2, 2)) if block else ((2, 2), (2, 2))
            doc.TrackRevisions = tracked
            for action in actions:
                if block:
                    doc.Range(table.Cell(*first).Range.Start, table.Cell(*last).Range.End).Select()
                    table.Cell(*first).Select()
                    word.Selection.MoveRight(12, 1, 1)
                    word.Selection.MoveDown(5, 1, 1)
                else:
                    table.Cell(*first).Select()
                if action == "shade":
                    word.Selection.Shading.BackgroundPatternColor = 0x00C0FF
                elif action == "unshade":
                    word.Selection.Shading.BackgroundPatternColor = -16777216
                else:
                    basic(word, BUTTONS[action])
            path = os.path.join(out, f"{name}.docx")
            cells = word.Selection.Cells.Count
            retry(doc.SaveAs2, path, 16)
            doc.Close(0)
            xml = clean(document_xml(path))
            print(f"== {name} (cells selected {cells})")
            table_xml = re.search(r"<w:tbl>.*?</w:tbl>", xml, re.S).group(0)
            print("  ", re.search(r"<w:tblPr>.*?</w:tblGrid>", table_xml, re.S).group(0))
            for r, row in enumerate(re.findall(r"<w:tr>.*?</w:tr>|<w:tr .*?</w:tr>", table_xml, re.S), 1):
                exceptions = re.search(r"<w:tblPrEx>.*?</w:tblPrEx>", row, re.S)
                if exceptions:
                    print("   ex", exceptions.group(0))
                for c, cell in enumerate(re.findall(r"<w:tc>.*?</w:tc>", row, re.S), 1):
                    print(f"   {r}{c}", re.sub(r"</?w:tc>", "", re.sub(r"<w:r>.*?</w:r>", "", cell)))

        for style in ("grid", "plain"):
            for action in ("shade", "top", "left", "bottom", "right", "outside", "none"):
                run(f"{style}_{action}", style, False, [action])
                run(f"{style}_{action}_block", style, True, [action])
            run(f"{style}_unshade", style, False, ["shade", "unshade"])
            for action in ("top", "right", "outside"):
                run(f"{style}_{action}_twice", style, False, [action, action])
        run("grid_shade_tracked", "grid", False, ["shade"], True)
        run("plain_bottom_tracked", "plain", False, ["bottom"], True)


if __name__ == "__main__":
    main()
