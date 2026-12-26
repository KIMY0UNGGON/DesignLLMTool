"""Checks the size and line rules of Hangul tables (docs/office/hangul-table-model.md §8) against HWPX files that Hangul saved.

    python -I table_line_rules.py FILE_OR_FOLDER...

It reads what Hangul wrote: the size of each table (`hp:sz`), of its cells (`hp:cellSz`, `hp:cellMargin`) and the line cache of the
paragraphs (`hp:lineseg`). It needs no Hangul. Prints one JSON object with the number of cases per result, and with --cases the cases
that differ. Files are untrusted: only XML parts are parsed, nothing is written.
"""
import argparse
import collections
import json
import pathlib
import re
import sys
import xml.etree.ElementTree as ET
import zipfile

NEAR = 20  # HWPUNIT (0.2 pt)


def local(element):
    return element.tag.split("}")[-1]


def child(element, name):
    return next((c for c in element if local(c) == name), None)


def number(element, name):
    value = element.get(name) if element is not None else None
    return int(value) if value is not None else 0


def lines(paragraph):
    return [line for c in paragraph if local(c) == "linesegarray" for line in c]


def inline(element):
    position = child(element, "pos")
    return position is not None and position.get("treatAsChar") == "1"


def outer(element):
    margin = child(element, "outMargin")
    return number(margin, "top") + number(margin, "bottom")


def row_sizes(cells, rows):
    """The least row heights that satisfy every cell: single-row cells first, then the merged ones on their last row."""
    sizes = [0] * rows
    for row, span, height in sorted(cells, key=lambda c: c[1]):
        rest = height - sum(sizes[row:row + span])
        if rest > 0:
            sizes[row + span - 1] += rest
    return sizes


def check_table(table, count, note):
    """§8.1 and §8.2: the height of a table is the sum over its rows of max(cell height, text and cell margins)."""
    inner = child(table, "inMargin")
    size = number(child(table, "sz"), "height")
    cells = []
    for row in (r for r in table if local(r) == "tr"):
        for cell in (c for c in row if local(c) == "tc"):
            margin = child(cell, "cellMargin") if cell.get("hasMargin") == "1" else inner
            paragraphs = cell.findall("{*}subList/{*}p")
            last = lines(paragraphs[-1]) if paragraphs else []
            text = number(last[-1], "vertpos") + number(last[-1], "vertsize") if last else 0
            need = text + number(margin, "top") + number(margin, "bottom")
            address, span = child(cell, "cellAddr"), child(cell, "cellSpan")
            cells.append((number(address, "rowAddr"), max(number(span, "rowSpan"), 1), max(number(child(cell, "cellSz"), "height"), need)))
    if not cells or not size:
        return
    total = sum(row_sizes(cells, max(row + span for row, span, _ in cells)))
    result = "same" if abs(total - size) <= NEAR else "other"
    count["table_height", result] += 1
    if result == "other":
        note("table_height", size, total)


def check_line(paragraph, spacings, sizes, count, note):
    """§8.3: the line of an object that is alone in its paragraph."""
    runs = [r for r in paragraph if local(r) == "run"]
    objects = [(o, r) for r in runs for o in r if o.get("zOrder") and inline(o)]
    text = "".join(t for r in runs for x in r if local(x) == "t" for t in x.itertext()).strip()
    cache = lines(paragraph)
    if len(objects) != 1 or text or len(cache) != 1:
        return
    element, run = objects[0]
    kind, percent = spacings.get(paragraph.get("paraPrIDRef"), (None, 0))
    height = number(child(element, "sz"), "height") + outer(element)
    captioned = child(element, "caption") is not None
    result = "same" if abs(number(cache[0], "vertsize") - height) <= NEAR else "caption" if captioned else "other"
    count["line_height", result] += 1
    if kind == "PERCENT":
        spacing = sizes.get(run.get("charPrIDRef"), 0) * (percent - 100) / 100
        same = abs(number(cache[0], "spacing") - spacing) <= NEAR
        count["line_spacing", "same" if same else "other"] += 1
        if not same:
            note("line_spacing", number(cache[0], "spacing"), spacing)
    else:
        count["line_spacing", "not percent"] += 1


def check_file(path, count, cases):
    with zipfile.ZipFile(path) as package:
        header = ET.fromstring(package.read("Contents/header.xml"))
        sizes = {c.get("id"): number(c, "height") for c in header.iter() if local(c) == "charPr"}
        spacings = {}
        for shape in (p for p in header.iter() if local(p) == "paraPr"):
            line = next((c for c in shape.iter() if local(c) == "lineSpacing"), None)
            if line is not None:
                spacings[shape.get("id")] = (line.get("type"), float(line.get("value")))
        for part in package.namelist():
            if not re.fullmatch(r"Contents/section\d+\.xml", part):
                continue
            section = ET.fromstring(package.read(part))

            def note(rule, hangul, rule_value):
                cases.append({"file": path.name, "part": part, "rule": rule, "hangul": hangul, "expected": rule_value})

            for element in section.iter():
                if local(element) == "tbl":
                    check_table(element, count, note)
                elif local(element) == "p":
                    check_line(element, spacings, sizes, count, note)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("paths", nargs="+", type=pathlib.Path)
    parser.add_argument("--cases", action="store_true")
    options = parser.parse_args()
    count, cases, skipped = collections.Counter(), [], 0
    files = [f for path in options.paths for f in (sorted(path.rglob("*.hwpx")) if path.is_dir() else [path])]
    for path in files:
        try:
            check_file(path, count, cases)
        except (zipfile.BadZipFile, KeyError, ET.ParseError):
            skipped += 1
    result = {"files": len(files), "skipped": skipped}
    for (rule, outcome), n in sorted(count.items()):
        result.setdefault(rule, {})[outcome] = n
    if options.cases:
        result["cases"] = cases
    sys.stdout.reconfigure(encoding="utf-8")
    print(json.dumps(result, ensure_ascii=False, indent=1))


if __name__ == "__main__":
    main()
