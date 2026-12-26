"""What Word writes for more shapes of Insert > Shapes (record 470), one 144 x 72 pt shape each, added with `Shapes.AddShape`.

Prints the run Word wrote (Choice and Fallback, without o:gfxdata) and saves a PDF of each to compare outlines with.

Usage: python -I preset_shape_cases.py OUT_FOLDER
"""
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from hidden_word import document_xml, retry, word_instance  # noqa: E402

# MsoAutoShapeType
SHAPES = {
    "rect": 1, "ellipse": 9, "roundRect": 5, "triangle": 7, "rtTriangle": 8, "diamond": 4, "parallelogram": 2, "trapezoid": 3,
    "hexagon": 10, "pentagon": 12, "rightArrow": 33, "leftArrow": 34, "upArrow": 35, "downArrow": 36, "leftRightArrow": 37,
    "star5": 92, "wedgeRectCallout": 105, "wedgeRoundRectCallout": 106, "wedgeEllipseCallout": 107,
}


def clean(xml):
    xml = re.sub(r' o:gfxdata="[^"]*"', "", xml)
    return re.sub(r' w14:\w+="[^"]*"| w:rsid\w*="[^"]*"| wp14:\w+="[^"]*"', "", xml)


def main():
    out = os.path.abspath(sys.argv[1])
    os.makedirs(out, exist_ok=True)
    with word_instance() as word:
        for name, kind in SHAPES.items():
            doc = retry(word.Documents.Add)
            doc.Content.Text = "Alpha beta.\rEnd."
            retry(lambda: doc.Shapes.AddShape(kind, 72, 72, 144, 72, doc.Paragraphs(1).Range))
            path = os.path.join(out, f"word_{name}.docx")
            retry(doc.SaveAs2, path, 16)
            retry(doc.ExportAsFixedFormat, path.replace(".docx", ".pdf"), 17)
            doc.Close(0)
            run = re.search(r"<mc:AlternateContent>.*?</mc:AlternateContent>", document_xml(path), re.S).group(0)
            print(f"== {name}\n{clean(run)}")


if __name__ == "__main__":
    main()
