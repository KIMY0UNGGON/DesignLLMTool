"""Keep Word's All Markup positions for review_one_product.py ribbon selections (493)."""
import json
from pathlib import Path
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[4] / "tests/word-oracle"))
import review_one_product as review
from review_edit_cases import read_parts


def jobs(folder):
    review.jobs(folder)
    path = folder / "jobs.json"
    data = json.loads(path.read_text(encoding="utf-8"))
    bodies = {case["id"]: case["body"] for case in review.build_cases()}
    bodies.update({cid: body for cid, _, body in review.cases()})
    selections = {(r["case"], r["act"], "sel%d-%d" % tuple(r["sel"])): r["sel"]
                  for r in review.raw("word-review-one") if r["kind"] == "ribbon"}
    for job in data["jobs"]:
        if not job.get("ranges"):
            continue
        case, tag, action = job["name"].split("_")
        start, end = selections[case, action, tag]
        # Count deleted characters as ordinary text only in the coordinate projection.
        # Reuse the oracle's paragraph, cell and row boundaries. Inputs and expected results stay untouched.
        body = bodies[case].replace("w:delText", "w:t").replace("w:del ", "w:ins ").replace("</w:del>", "</w:ins>")
        job["ranges"] = review.ranges(body, start, end)
        assert job["ranges"], job["name"]
        job["markup_positions"] = True
    path.write_text(json.dumps(data, ensure_ascii=False), encoding="utf-8")


def check_fields(folder):
    """Compare the product's first save and Word's resave to independent Word saves at both stages."""
    data, results = review.load(folder)
    opened = {r["name"]: r for r in map(json.loads, (folder / "opened.jsonl").read_text(encoding="utf-8").splitlines())}
    by_name = {job["name"]: job for job in data["jobs"]}
    session = review.Steady()
    try:
        with tempfile.TemporaryDirectory(prefix="word-fields-") as scratch:
            for name in ("H04_item1_reject", "T16_item0_accept", "T17_item0_reject"):
                job = by_name[name]
                assert name not in results["errors"], name
                path = str(Path(scratch) / (name + ".docx"))
                doc = review.open_doc(session.word, str(folder / "in" / (job["case"] + ".docx")))
                try:
                    review.all_markup(doc)
                    change = doc.Revisions.Item(job["k"] + 1)
                    change.Range.Select()
                    change.Accept() if job["accept"] else change.Reject()
                    doc.SaveAs2(FileName=path, FileFormat=16)
                finally:
                    doc.Close(0)
                expected = review.canon(job["after"])
                assert review.canon(read_parts(path)["body"]) == expected, name
                # These three single-paragraph inputs omit sectPr. Only Word adds its default page setup.
                first = review.canon(read_parts(folder / "out" / (name + ".docx"))["body"])
                assert [n[0] for n in expected] == ["p", "sectPr"] and first == expected[:1], name
                reference = review.opened(session.word, path, scratch, name, False)
                got = opened[name]
                assert got["post"] == reference["post"] == job["post"], name
                assert got["text"] == reference["text"], name
                assert review.canon(got["after"]["body"]) == review.canon(reference["after"]["body"]), name
                print(name, "first save, remaining revisions, text and resaved body OK")
    finally:
        session.close()


if __name__ == "__main__":
    folder = Path(sys.argv[1]).resolve()
    if sys.argv[2:] == ["--check-fields"]:
        check_fields(folder)
    else:
        jobs(folder)
