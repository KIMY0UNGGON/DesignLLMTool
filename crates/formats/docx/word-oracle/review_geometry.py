"""Compare #493 geometry before and after Word reopens the output of review_selection_jobs.py.

Run with the jobs directory after review_one_product.py open. The second-save controls were
measured by opening Word's own first saves in the same instance (word-review-model.md §8.5).
"""
import json
from pathlib import Path
import sys
import xml.etree.ElementTree as ET
from zipfile import ZipFile

sys.path.insert(0, str(Path(__file__).resolve().parents[4] / "tests/word-oracle"))
import review_one_product as review


def geometry(body):
    w = review.W
    root = ET.fromstring(f"<w:body {review.NS}>{body}</w:body>")
    table = root.find(w + "tbl")
    if table is None:
        page = root.find(w + "sectPr/" + w + "pgSz")
        return {"page": [page.get(w + name) for name in ("w", "h", "orient")]}

    def props(node, tags):
        return {n.tag[len(w):]: {k[len(w):]: v for k, v in n.attrib.items()} for n in node.iter() if n.tag in tags}

    rows = []
    for row in table.findall(w + "tr"):
        fields = props(row, {w + t for t in ("gridBefore", "wBefore", "gridAfter", "wAfter")})
        fields["cells"] = [props(cell, {w + "tcW", w + "gridSpan"}) for cell in row.findall(w + "tc")]
        rows.append(fields)
    grid = [n.get(w + "w") for n in table.findall(w + "tblGrid/" + w + "gridCol")]
    return {**props(table, {w + "tblW"}), "grid": grid, "rows": rows}


def check(folder):
    data, results = review.load(folder)
    opened = {r["name"]: r for r in map(json.loads, (folder / "opened.jsonl").read_text(encoding="utf-8").splitlines())}
    jobs = {j["name"]: j for j in data["jobs"]}
    controls = json.loads(Path(__file__).with_name("review_geometry.json").read_text(encoding="utf-8"))
    assert len(controls) == 6
    for name, control in controls.items():
        assert name not in results["errors"], name
        job, actual = jobs[name], opened[name]
        with ZipFile(folder / "out" / (name + ".docx")) as package:
            doc = ET.fromstring(package.read("word/document.xml"))
            body = doc.find(review.W + "body")
            saved = "".join(ET.tostring(n, encoding="unicode") for n in body)
        assert geometry(saved) == geometry(job["after"]), name
        assert actual["post"] == job["post"], name
        assert actual["text"] == control["text"], name
        assert geometry(actual["after"]["body"]) == control["geometry"], name
        print(name, "first save, remaining revisions, text and reopened geometry OK")


if __name__ == "__main__":
    check(Path(sys.argv[1]))
