# -*- coding: utf-8 -*-
"""Word's line top of table rows, from the Information(6) flip points (docs/office/word-y-drift.md, section 10).

    python -I tests/word-oracle/table_top_cases.py measure OUT.jsonl CASE_ID[,CASE_ID...] [--base TWIPS] [--offsets N]
    python -I tests/word-oracle/table_top_cases.py analyze FILE.jsonl

The documents are the cases of word_axes.py (same parts, same SHA-256), with only the top margin changed. The top margin
moves every line of the page by the same amount, and Word's Information(6) reading of a line is the line top rounded half up
to the device grid (info_position_cases.py, section 9). Stepping the top margin by 1 twip (0.05 pt) therefore moves each
reading from one grid value to the next at one point. That point gives the line top to 0.05 pt:

    reading flips from a to a + g at margin m  <=>  line top + m/20 crosses a + g/2

so the line top at margin 0 lies in ((a + g/2) - m/20 - 0.05, (a + g/2) - m/20].

The display grid is the one of this PC (144 dpi, 0.5 pt); the flips do not depend on the grid used by the replays.
Word runs in its own DispatchEx instance, invisible, read-only, quit in finally. The user's Word windows are never touched.
"""
import argparse
import copy
import datetime
import json
import math
import os
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import word_axes as wa  # noqa: E402  (the case builder of the replay, same parts as the oracle)


def with_top(case, twips):
    case = copy.deepcopy(case)
    for sec in case["doc"]["sections"]:
        sec["margins"][0] = twips
    return case


def read_case(word, case, twips, scratch, wanted):
    path = os.path.join(scratch, "case.docx")
    wa.write_docx(wa.build_parts(with_top(case, twips)["doc"]), path)
    doc = wa.open_doc(word, path)
    try:
        found = {}
        for p in doc.Paragraphs:
            text = p.Range.Text
            key = text.lstrip("\x0c").strip("\r\x07 ")
            name = None
            if key in wanted:
                name = key
            else:
                for w in wanted:
                    if key.startswith(w + " ") or key == w:
                        name = w
                        break
            if name is None or name in found:
                continue
            start = doc.Range(p.Range.Start, p.Range.Start)
            found[name] = {"page": start.Information(3), "info_y": start.Information(6)}
        return found
    finally:
        wa.close(doc)


def measure(out, case_ids, base, offsets, markers):
    import pythoncom  # noqa: F401
    cases = {c["id"]: c for c in wa.all_cases()}
    word = wa.start_word()
    try:
        dpi = None
        try:
            import ctypes
            ctypes.windll.shcore.SetProcessDpiAwareness(2)
            dpi = ctypes.windll.user32.GetDpiForSystem()
        except Exception:
            pass
        with open(out, "w", encoding="utf-8", newline="\n") as f:
            meta = {"meta": {"word": word.Version, "build": word.Build, "measured": datetime.date.today().isoformat(),
                             "generator": "tests/word-oracle/table_top_cases.py", "dpi": dpi,
                             "grid_pt": round(72 / dpi, 4) if dpi else None, "base_twips": base, "offsets": offsets,
                             "cases": case_ids}}
            f.write(json.dumps(meta, ensure_ascii=False) + "\n")
            with tempfile.TemporaryDirectory() as scratch:
                for cid in case_ids:
                    case = cases[cid]
                    present = set(case["markers"])
                    wanted = [m for m in markers if m in present]
                    for d in range(offsets):
                        twips = base + d
                        found = read_case(word, case, twips, scratch, wanted)
                        f.write(json.dumps({"case": cid, "twips": twips, "found": found}, ensure_ascii=False) + "\n")
                    print(cid, "done", flush=True)
    finally:
        wa.stop_word(word)


def analyze(path):
    lines = [json.loads(x) for x in open(path, encoding="utf-8")]
    meta = lines[0]["meta"]
    grid = meta["grid_pt"]
    rows = lines[1:]
    by_case = {}
    for r in rows:
        by_case.setdefault(r["case"], []).append(r)
    for cid, rs in by_case.items():
        rs.sort(key=lambda r: r["twips"])
        names = sorted({n for r in rs for n in r["found"]}, key=lambda n: (n != "AFTER", n))
        print("\n%s  (grid %s pt, margins %d..%d twips)" % (cid, grid, rs[0]["twips"], rs[-1]["twips"]))
        for name in names:
            seq = [(r["twips"], r["found"][name]["info_y"]) for r in rs if name in r["found"]]
            flips = []
            for (m0, y0), (m1, y1) in zip(seq, seq[1:]):
                if abs(y1 - y0 - grid) < 1e-6:
                    boundary = y0 + grid / 2
                    lo = boundary - m1 / 20
                    hi = boundary - m0 / 20
                    flips.append((m1, round(lo, 3), round(hi, 3)))
            if not flips:
                print("  %-8s no flip in range; readings %s..%s" % (name, seq[0][1], seq[-1][1]))
                continue
            # The line top at margin 0 (pt) lies in (lo, hi]; the flips of one marker must agree.
            lo = max(f[1] for f in flips)
            hi = min(f[2] for f in flips)
            print("  %-8s line top at margin 0 in (%.3f, %.3f]  (flips at twips %s)" % (
                name, lo, hi, [f[0] for f in flips]))


def main(argv):
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    m = sub.add_parser("measure")
    m.add_argument("out")
    m.add_argument("cases")
    m.add_argument("--base", type=int, default=1440)
    m.add_argument("--offsets", type=int, default=40)
    m.add_argument("--markers", default="P001,R01C1,R02C1,R10C1,R20C1,R30C1,R40C1,P010,P011,P012,P013,P014,P015,P028,P006",
                   help="marked paragraphs to read, kept when the case has them")
    a = sub.add_parser("analyze")
    a.add_argument("path")
    args = ap.parse_args(argv)
    if args.cmd == "measure":
        measure(args.out, [c for c in args.cases.split(",") if c], args.base, args.offsets,
                [m for m in args.markers.split(",") if m])
    else:
        analyze(args.path)


if __name__ == "__main__":
    main(sys.argv[1:])
