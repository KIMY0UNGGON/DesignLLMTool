"""Compare Word's measured line baselines with the product's, case by case.

Usage:
  python layout_model_compare.py PRODUCT.jsonl WORD.jsonl [WORD2.jsonl ...] [--families SPLIT,HBLK] [--tol 0.1] [--detail OUT.txt]

PRODUCT.jsonl is written by the Rust helper `product_layout_lines` (crates/formats/docx/src/layout_model_tests.rs) from the
documents `layout_model_cases.py` builds; its ids are the case ids with "/" replaced by "_". WORD.jsonl are the measurement
records (docs/office/word-layout-model*.jsonl). Every occurrence of a token is matched in order: the n-th `H01L001` of Word with
the n-th of the product. A case passes when the page count, every occurrence's page and every baseline (within `--tol` pt) match.
"""
import argparse
import collections
import json
import re


# Tokens read from records that keep every PDF word (`measure8` and later: lines are {p, dir, w: [[word, x, y, ...]]}).
TOKEN = re.compile(r"^([A-Z]\d{3}|HIGH|TAIL|BIG|LAST)$")


def token_lines(lines):
    """`[token, page, baseline]` of every horizontal word that is a case token, from a record of `measure8` or later."""
    return [[w[0], x["p"], w[2]] for x in lines if x.get("dir", [1.0, 0.0]) == [1.0, 0.0] for w in x["w"] if TOKEN.match(w[0])]


def load_word(paths, families):
    out = {}
    for path in paths:
        for line in open(path, encoding="utf-8"):
            row = json.loads(line)
            if "meta" in row or "error" in row or (families and row.get("family") not in families):
                continue
            if row["lines"] and isinstance(row["lines"][0], dict):
                row = dict(row, lines=token_lines(row["lines"]))
            out[row["id"].replace("/", "_")] = row
    return out


def load_product(path):
    return {row["id"]: row for row in map(json.loads, open(path, encoding="utf-8"))}


def occurrences(lines):
    seen = collections.defaultdict(list)
    for item in lines:
        seen[item[0]].append((item[1], item[2]))
    return seen


def compare(word, product, tol):
    """Differences of one case: a list of (kind, token, text)."""
    out = []
    if word["pages"] != product["pages"]:
        out.append(("pages", "", f"pages Word {word['pages']} product {product['pages']}"))
    w, p = occurrences(word["lines"]), occurrences(product["lines"])
    for token, places in w.items():
        got = p.get(token, [])
        for n, (page, y) in enumerate(places):
            if n >= len(got):
                out.append(("missing", token, f"{token}#{n + 1} Word p{page} {y:.2f}, product none"))
                continue
            gp, gy = got[n]
            if gp != page:
                out.append(("page", token, f"{token}#{n + 1} Word p{page} {y:.2f}, product p{gp} {gy:.2f}"))
            elif abs(gy - y) > tol:
                out.append(("y", token, f"{token}#{n + 1} p{page} Word {y:.2f}, product {gy:.2f} ({gy - y:+.2f})"))
        if len(got) > len(places):
            extra = ", ".join(f"p{gp} {gy:.2f}" for gp, gy in got[len(places):])
            out.append(("extra", token, f"{token} product has {len(got) - len(places)} more: {extra}"))
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("product")
    ap.add_argument("word", nargs="+")
    ap.add_argument("--families", default="")
    ap.add_argument("--tol", type=float, default=0.1)
    ap.add_argument("--detail")
    args = ap.parse_args()
    families = set(filter(None, args.families.split(",")))
    word = load_word(args.word, families)
    product = load_product(args.product)
    summary = collections.defaultdict(lambda: [0, 0])
    kinds = collections.defaultdict(collections.Counter)
    detail = []
    for cid, row in sorted(word.items()):
        if cid not in product:
            continue
        diffs = compare(row, product[cid], args.tol)
        fam = row["family"]
        summary[fam][0] += 1
        if not diffs:
            summary[fam][1] += 1
            continue
        for kind, _, _ in diffs:
            kinds[fam][kind] += 1
        detail.append(f"{row['id']}  ({len(diffs)})")
        detail.extend("    " + text for _, _, text in diffs)
    for fam, (total, ok) in sorted(summary.items()):
        print(f"{fam:6} {ok:4}/{total:<4} pass   differences: {dict(kinds[fam])}")
    if args.detail:
        with open(args.detail, "w", encoding="utf-8") as f:
            f.write("\n".join(detail) + "\n")


if __name__ == "__main__":
    main()
