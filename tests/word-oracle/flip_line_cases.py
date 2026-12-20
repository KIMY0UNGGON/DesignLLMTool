# -*- coding: utf-8 -*-
"""Word's line top for two layout questions, by the flip method of table_top_cases.py (144 dpi, 0.5 pt grid).

    python -I tests/word-oracle/flip_line_cases.py super OUT.jsonl [--offsets N]
    python -I tests/word-oracle/flip_line_cases.py after OUT.jsonl [--offsets N]
    python -I tests/word-oracle/flip_line_cases.py pdf OUT.json
    python -I tests/word-oracle/table_top_cases.py analyze OUT.jsonl

super: does a superscript (or raised) run make its line taller in Word? Ten one-line paragraphs P001..P010 in TNR 12 pt,
single spacing, 8 pt after. Only paragraph P005 differs between variants. The notes case notes/la/single/short5 (a real
footnote reference in P005) is included as the last variant, from word_axes.py itself.

after: the line top of the paragraphs after a table, and of the last row's last line, for the table cases of word_axes.py
(same parts, same SHA-256) with the paragraph spacing after changed to 0 as well as kept at 8 pt. The top margin is the only
other change, as in table_top_cases.py. The gap between the two readings does not depend on the margin, so it is exact
even though the table's bottom border is not on the Information grid.

pdf: for the table cases, Word's PDF export gives the exact outer bottom border of the last row (a thin filled rectangle or
a drawn line) and the baseline of the paragraph after the table. Read with PyMuPDF.

Word runs in its own DispatchEx instance, invisible, read-only, quit in `finally`. The user's Word windows are never touched.
"""
import argparse
import copy
import datetime
import json
import os
import re
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import word_axes as wa  # noqa: E402
import table_top_cases as tt  # noqa: E402

WD_EXPORT_PDF = 17
SUP_TEXT = "1"
SUP_VARIANTS = {
    # name: the runs of paragraph P005 after its text run (None: the text run only)
    "plain": None,
    "vertalign": '<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:t>%s</w:t></w:r>',
    "footnote_style": '<w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:t>%s</w:t></w:r>',
    "position_raised": '<w:r><w:rPr><w:position w:val="6"/></w:rPr><w:t>%s</w:t></w:r>',
    "sz26_plain": '<w:r><w:rPr><w:sz w:val="26"/></w:rPr><w:t>%s</w:t></w:r>',
}
SUP_PARAS = 10


def para_run(text):
    return '<w:r><w:t xml:space="preserve">%s</w:t></w:r>' % wa.esc(text)


def sect(top, margin=1440, page=(11906, 16838)):
    return wa.sect_xml({"page": list(page), "margins": [top, margin, margin, margin, 708, 708]}, [])


def parts_for_body(body, top, script="la", size=24, after=160):
    template = wa.document(script, size, "single", after=after, sections=[wa.section("A4", 1440, [])])
    parts = wa.build_parts(template)
    parts["word/document.xml"] = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<w:document xmlns:w="%s" xmlns:r="%s">'
                                  "<w:body>%s%s</w:body></w:document>" % (wa.W, wa.R, body, sect(top))).encode("utf-8")
    return parts


def super_body(variant):
    out = []
    for n in range(1, SUP_PARAS + 1):
        text = "P%03d alpha bravo charlie delta echo foxtrot" % n
        runs = para_run(text)
        if n == 5 and SUP_VARIANTS[variant]:
            runs += SUP_VARIANTS[variant] % SUP_TEXT
        out.append("<w:p>%s</w:p>" % runs)
    return "".join(out)


def read_paragraphs(word, path, wanted):
    doc = wa.open_doc(word, path)
    try:
        found = {}
        for p in doc.Paragraphs:
            key = p.Range.Text.lstrip("\x0c").strip("\r\x07 ")
            m = wa.MARKER.match(key)
            if not m or m.group(1) not in wanted or m.group(1) in found:
                continue
            start = doc.Range(p.Range.Start, p.Range.Start)
            found[m.group(1)] = {"page": start.Information(3), "info_y": start.Information(6)}
        return found
    finally:
        wa.close(doc)


def find_marker(doc, marker):
    """The line top of a marked paragraph, found by Word's own text search (a loop over every paragraph is too slow over COM)."""
    rng = doc.Content
    rng.Find.ClearFormatting()
    if not rng.Find.Execute(marker + " ", True, False, False, False, False, True, 0):
        return None
    pos = rng.Start
    return {"page": doc.Range(pos, pos).Information(3), "info_y": doc.Range(pos, pos).Information(6)}


def read_after(word, path):
    """The marked paragraphs after the table, and the last row's cells (the line of each cell's last character)."""
    doc = wa.open_doc(word, path)
    try:
        found = {}
        for m in ("P011", "P012", "P013", "P028", "R40C1", "R04C1"):
            hit = find_marker(doc, m)
            if hit is not None:
                found[m] = hit
        table = doc.Tables(1)
        last = table.Rows.Count
        for col in range(1, table.Columns.Count + 1):
            end = table.Cell(last, col).Range.End
            pos = end - 2  # before the cell's paragraph mark; the end-of-cell mark is the last character
            found["LASTROW_C%d" % col] = {"page": doc.Range(pos, pos).Information(3), "info_y": doc.Range(pos, pos).Information(6)}
        return found
    finally:
        wa.close(doc)


def open_word_and_run(out, cases_fn, offsets, base, meta_extra):
    word = wa.start_word()
    try:
        dpi, grid = wa.display_grid()
        with open(out, "w", encoding="utf-8", newline="\n") as f:
            meta = {"meta": dict({"word": word.Version, "build": word.Build, "measured": datetime.date.today().isoformat(),
                                  "generator": "tests/word-oracle/flip_line_cases.py", "dpi": dpi, "grid_pt": round(grid, 4),
                                  "base_twips": base, "offsets": offsets}, **meta_extra)}
            f.write(json.dumps(meta, ensure_ascii=False) + "\n")
            with tempfile.TemporaryDirectory() as scratch:
                for cid, make, reader in cases_fn():
                    for d in range(offsets):
                        twips = base + d
                        path = os.path.join(scratch, "case.docx")
                        wa.write_docx(make(twips), path)
                        found = reader(word, path)
                        f.write(json.dumps({"case": cid, "twips": twips, "found": found}, ensure_ascii=False) + "\n")
                    print(cid, "done", flush=True)
    finally:
        wa.stop_word(word)


def super_cases():
    for variant in SUP_VARIANTS:
        body = super_body(variant)
        yield ("super/%s" % variant,
               lambda top, body=body: parts_for_body(body, top),
               lambda word, path: read_paragraphs(word, path, {"P005", "P006", "P010"}))
    notes = [c for c in wa.all_cases() if c["id"] == "notes/la/single/short5"][0]

    def notes_parts(top, notes=notes):
        case = copy.deepcopy(notes)
        for sec in case["doc"]["sections"]:
            sec["margins"][0] = top
        return wa.build_parts(case["doc"])
    yield ("super/notes_footnote_ref", notes_parts,
           lambda word, path: read_paragraphs(word, path, {"P005", "P006", "P010"}))


def after_case_list():
    wanted = ["table/%s/%s/%s/%s/%d" % (script, shape, cs, hd, before)
              for script in ("la", "ko") for shape in ("many_rows", "long_rows")
              for cs in ("split", "cantsplit") for hd in ("noheader", "header") for before in (10,)]
    return wanted


def after_cases():
    cases = {c["id"]: c for c in wa.all_cases()}
    for cid in after_case_list():
        for after in (160, 0):
            def make(top, cid=cid, after=after):
                case = tt.with_top(cases[cid], top)
                case["doc"]["spacing"][1] = after
                return wa.build_parts(case["doc"])
            yield ("%s/after%d" % (cid, after), make, read_after)


def run_super(args):
    open_word_and_run(args.out, super_cases, args.offsets, 1440, {"cases": list(SUP_VARIANTS) + ["notes_footnote_ref"]})


def run_after(args):
    open_word_and_run(args.out, after_cases, args.offsets, 1440, {"cases": after_case_list()})


def run_pdf(args):
    import pymupdf
    cases = {c["id"]: c for c in wa.all_cases()}
    word = wa.start_word()
    result = {}
    try:
        with tempfile.TemporaryDirectory() as scratch:
            for cid in after_case_list():
                for after in (160, 0):
                    case = copy.deepcopy(cases[cid])
                    case["doc"]["spacing"][1] = after
                    path = os.path.join(scratch, "case.docx")
                    wa.write_docx(wa.build_parts(case["doc"]), path)
                    pdf = os.path.join(scratch, "case.pdf")
                    doc = wa.open_doc(word, path)
                    try:
                        doc.ExportAsFixedFormat(OutputFileName=pdf, ExportFormat=WD_EXPORT_PDF, OpenAfterExport=False,
                                                OptimizeFor=0, Range=0, Item=0, IncludeDocProps=False, KeepIRM=True,
                                                CreateBookmarks=0, DocStructureTags=False, BitmapMissingFonts=True,
                                                UseISO19005_1=False)
                    finally:
                        wa.close(doc)
                    pdf_doc = pymupdf.open(pdf)
                    page = pdf_doc[0]
                    rules = sorted(round(d["rect"].y1, 3) for d in page.get_drawings()
                                   if d["rect"].height < 2 and d["rect"].width > 50)
                    spans = {}
                    for b in page.get_text("dict")["blocks"]:
                        for line in b.get("lines", []):
                            for s in line["spans"]:
                                t = s["text"].strip()
                                if re.match(r"^(P\d{3}|R\d{2}C\d)\b", t):
                                    spans.setdefault(t.split()[0], round(s["origin"][1], 3))
                    result["%s/after%d" % (cid, after)] = {"pages": len(pdf_doc), "rules_bottom": rules, "baselines": spans}
                    pdf_doc.close()
                    print(cid, after, flush=True)
    finally:
        wa.stop_word(word)
    with open(args.out, "w", encoding="utf-8", newline="\n") as f:
        json.dump(result, f, ensure_ascii=False, indent=1)
    print("->", args.out)


def main(argv):
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in ("super", "after", "pdf"):
        s = sub.add_parser(name)
        s.add_argument("out")
        s.add_argument("--offsets", type=int, default=40)
    args = ap.parse_args(argv)
    {"super": run_super, "after": run_after, "pdf": run_pdf}[args.cmd](args)


if __name__ == "__main__":
    main(sys.argv[1:])
