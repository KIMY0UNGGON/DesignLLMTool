"""Hancom Hangul's rules for character shape (자간, 장평, 상대 크기, 글자 위치) per language class.

    python -I tests/hangul-oracle/character_shape.py build WORK
    python -I tests/hangul-oracle/character_shape.py measure WORK docs/office/hangul-character-shape.jsonl
    python -I tests/hangul-oracle/character_shape.py finish WORK docs/office/hangul-character-shape.jsonl
    python -I tests/hangul-oracle/character_shape.py analyze docs/office/hangul-character-shape.jsonl
    python -I tests/hangul-oracle/character_shape.py extras docs/office/hangul-character-shape.jsonl

`build` writes WORK/character_shape.hwpx from tests/hangul-oracle/shape/base.hwpx (a file Hangul saved). It changes only
hh:charPr (height, fontRef, ratio, spacing, relSz, offset), adds the face 맑은 고딕, adds the paragraph shapes LEFT (21) and
RIGHT (22), and replaces the body. Each charPr is one configuration of one (font, size); each run names one.

`measure` builds, then opens the file in Hangul under the shared lock (DLT_HANGUL_LOCK, or the temp dir `dlt-hangul.lock`),
saves HWPX and PDF, and calls `finish`. `finish` reads WORK without Hangul: it checks that Hangul saved each charPr value
unchanged, reads every glyph origin in the PDF with PyMuPDF, and writes the JSON lines. It can be run again on the same WORK.
The PDF positions are on a 0.12 pt grid (600 dpi), so one origin is good to about +-0.06 pt; step values are medians of
7 or 8 glyph pairs. Glyph pairs with a glyph Hangul did not draw between them are left out.

Run structure (per font x size, all in one file, 280 paragraphs, 212 charPr):
- config paragraphs (LEFT): for each of 21 glyph kinds, a control run 가가 (charPr ctrl) followed by 8 repeats of the kind
  in the configuration (charPr config). Steps between repeats give the advance; the baseline difference to the control run
  gives the vertical offset; the span size gives relSz and the 장평 scale of the glyph.
- natural paragraphs (LEFT, and JUSTIFY for three configurations): one Korean sentence, for line breaks and justified ends.
- tail paragraphs (RIGHT): 가i1。 in each configuration; the right edge of the last glyph shows whether the last glyph's
  spacing is counted.

Not measured: 사용자 class (no glyph used here belongs to it); 외국어 class (Greek and Cyrillic went to 기호); relSz and
offset per class (only all classes at once); spacing combined with relSz or offset; line height when the configured run is
the first run of a paragraph (every config paragraph starts with the control run); glyph ink (only the PDF text matrix and
the advance are read); rounding to HWPUNIT (the 0.12 pt grid is coarser). The 함초롬바탕 advances are not checked against a
font file: the embedded subset has no cmap, and the font file is not on this machine. The self-check uses malgun.ttf.
Needs pywin32, PyMuPDF (usage: pymupdf [-h]
               {show,clean,join,extract,embed-info,embed-add,embed-del,embed-upd,embed-extract,embed-copy,gettext,internal} ...

------------------------- Basic PyMuPDF Functions -------------------------

options:
  -h, --help            show this help message and exit

Subcommands:
  {show,clean,join,extract,embed-info,embed-add,embed-del,embed-upd,embed-extract,embed-copy,gettext,internal}
                        Enter 'command -h' for subcommand specific help) and fontTools. Python: python -I.
"""
import io
import json
import math
import os
import re
import statistics
import sys
import tempfile
import time
import xml.etree.ElementTree as ET
import zipfile
from xml.sax.saxutils import escape

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
BASE = os.path.join(HERE, "shape", "base.hwpx")
LOCK = os.environ.get("DLT_HANGUL_LOCK") or os.path.join(tempfile.gettempdir(), "dlt-hangul.lock")
HH = "http://www.hancom.co.kr/hwpml/2011/head"

# Sheet size in HWPUNIT (1/100 pt). Hangul's PDF page box is whole points; see read_pdf.
SHEET_W, SHEET_H = 59528, 84186
PAGE = {"width": SHEET_W, "height": SHEET_H, "left": 8504, "right": 8504, "top": 5668, "bottom": 4252, "header": 4252, "footer": 4252}

FACES = {"batang": "함초롬바탕", "malgun": "맑은 고딕"}
SIZES = (10, 20)
LANGS = ["HANGUL", "LATIN", "HANJA", "JAPANESE", "OTHER", "SYMBOL", "USER"]
CLASS_KO = {"HANGUL": "한글", "LATIN": "영문", "HANJA": "한자", "JAPANESE": "일어", "OTHER": "외국어", "SYMBOL": "기호", "USER": "사용자"}
MEASURED = ["HANGUL", "LATIN", "HANJA", "JAPANESE", "OTHER", "SYMBOL"]

# One glyph kind per run. The label is the test's name; the text is the unit repeated 8 times.
RUNS = [
    ("ko", "가"), ("ko_sp", "가 "), ("en_i", "i"), ("en_W", "W"), ("en_i_sp", "i "), ("digit", "1"), ("period", "."),
    ("comma", ","), ("paren", "("), ("excl", "!"), ("dquote", '"'), ("ideo_period", "。"), ("hanja", "漢"), ("kana", "あ"),
    ("kata", "ア"), ("dot", "ㆍ"), ("refmark", "※"), ("quote", "“"), ("greek", "α"), ("cyr", "Ж"), ("dash", "—"), ("fullA", "Ａ"),
]
NAT = "한글 문서의 자간과 장평을 비교한다. 가나다라마바사아자차카타파하 갸냐더려묘뵤슈츄 Layout page break 2026년 HWPX 표와 단락이 이어진다."


def cfg(ratio=100, spacing=0, rel=100, off=0):
    def per(v, default):
        if isinstance(v, dict):
            return {c: v.get(c, default) for c in LANGS}
        return {c: v for c in LANGS}
    return {"ratio": per(ratio, 100), "spacing": per(spacing, 0), "relSz": per(rel, 100), "offset": per(off, 0)}


CONFIGS = {"ctrl": cfg()}
for k in MEASURED:
    for v in (-50, -10, 5, 50):
        CONFIGS[f"sp_{k}_{v}"] = cfg(spacing={k: v})
for v in (-50, -10, -5, 5, 50):
    CONFIGS[f"sp_all_{v}"] = cfg(spacing=v)
for r in (50, 95, 200):
    CONFIGS[f"rt_all_{r}"] = cfg(ratio=r)
for k in ("HANGUL", "LATIN"):
    for r in (50, 200):
        CONFIGS[f"rt_{k}_{r}"] = cfg(ratio={k: r})
for r in (50, 200):
    for v in (-50, -10, 5, 50):
        CONFIGS[f"rt{r}_sp{v}"] = cfg(ratio=r, spacing=v)
for s in (10, 50, 250):
    CONFIGS[f"rel_all_{s}"] = cfg(rel=s)
for o in (-100, -50, 50, 100):
    CONFIGS[f"off_all_{o}"] = cfg(off=o)
CONFIGS["rt95_sp-5"] = cfg(ratio=95, spacing=-5)

NAT_CONFIGS = ["ctrl", "sp_all_-5", "rt_all_95", "rt95_sp-5", "sp_all_-50", "rt_all_200", "sp_all_50"]
JUST_CONFIGS = ["ctrl", "sp_all_-5", "sp_all_50"]
TAIL_CONFIGS = ["ctrl", "sp_all_-50", "sp_all_-10", "sp_all_5", "sp_all_50", "rt_all_50", "rt_all_200"]
TAIL_TEXT = "가i1。"


# ---------------------------------------------------------------- build

def charpr_keys():
    """Every (config, font, size) that gets a charPr, in a fixed order; the ids start at 11."""
    keys = []
    for size in SIZES:
        for font in FACES:
            for name in CONFIGS:
                keys.append((name, font, size))
    return keys


def paragraph_specs():
    """Paragraph list. Each: kind, config, font, size, paraPr id, runs [(text, role, rt, inst)]; role is ref, run, nat, tail."""
    specs = []
    inst = 0
    for size in SIZES:
        for font in FACES:
            for name in CONFIGS:
                runs = []
                for rt, unit in RUNS:
                    runs.append(("가가", "ref", rt, inst))
                    runs.append((unit * 8, "run", rt, inst + 1))
                    inst += 2
                specs.append({"kind": "steps", "config": name, "font": font, "size": size, "para": 21, "runs": runs})
            for name in NAT_CONFIGS:
                specs.append({"kind": "nat", "config": name, "font": font, "size": size, "para": 21, "runs": [(NAT, "nat", "", -1)]})
            for name in JUST_CONFIGS:
                specs.append({"kind": "just", "config": name, "font": font, "size": size, "para": 0, "runs": [(NAT, "just", "", -1)]})
            for name in TAIL_CONFIGS:
                specs.append({"kind": "tail", "config": name, "font": font, "size": size, "para": 22, "runs": [(TAIL_TEXT, "tail", "", -1)]})
    return specs


def build_header(h):
    """Adds the face 맑은 고딕 to every language, the charPr entries and the LEFT and RIGHT paragraph shapes."""
    face_ids = {}
    for lang in LANGS:
        m = re.search(r'(<hh:fontface lang="%s" fontCnt=")(\d+)(">)(.*?)(</hh:fontface>)' % lang, h, re.S)
        ids = {f: int(i) for i, f in re.findall(r'<hh:font id="(\d+)" face="([^"]+)"', m.group(4))}
        body = m.group(4)
        if "맑은 고딕" not in ids:
            new_id = max(ids.values()) + 1
            tmpl = re.search(r'<hh:font id="\d+" face="[^"]+".*?</hh:font>', body, re.S).group(0)
            elem = re.sub(r'<hh:font id="\d+" face="[^"]+"', '<hh:font id="%d" face="맑은 고딕"' % new_id, tmpl, count=1)
            body = body + elem
            ids["맑은 고딕"] = new_id
        count = len(re.findall(r'<hh:font id=', body))
        h = h[:m.start()] + m.group(1) + str(count) + m.group(3) + body + m.group(5) + h[m.end():]
        face_ids[lang] = ids

    tmpl = re.search(r'<hh:charPr id="0".*?</hh:charPr>', h, re.S).group(0)
    base_count = int(re.search(r'<hh:charProperties itemCnt="(\d+)"', h).group(1))
    ids = {}
    chunks = []
    for n, key in enumerate(charpr_keys()):
        name, font, size = key
        cid = base_count + n
        ids[key] = cid
        c = cfg_of(name)
        face = FACES[font]
        t = re.sub(r'<hh:charPr id="0"', '<hh:charPr id="%d"' % cid, tmpl, count=1)
        t = re.sub(r'height="\d+"', 'height="%d"' % (size * 100), t, count=1)
        fr = " ".join('%s="%d"' % (lang.lower(), face_ids[lang][face]) for lang in LANGS)
        t = re.sub(r'<hh:fontRef [^>]*/>', '<hh:fontRef %s/>' % fr, t)
        for tag, field in (("ratio", "ratio"), ("spacing", "spacing"), ("relSz", "relSz"), ("offset", "offset")):
            attrs = " ".join('%s="%d"' % (lang.lower(), c[field][lang]) for lang in LANGS)
            t = re.sub(r'<hh:%s [^>]*/>' % tag, '<hh:%s %s/>' % (tag, attrs), t)
        chunks.append(t)
    h = re.sub(r'<hh:charProperties itemCnt="\d+"', '<hh:charProperties itemCnt="%d"' % (base_count + len(chunks)), h, count=1)
    h = h.replace("</hh:charProperties>", "".join(chunks) + "</hh:charProperties>", 1)

    ptmpl = re.search(r'<hh:paraPr id="0".*?</hh:paraPr>', h, re.S).group(0)
    pcount = int(re.search(r'<hh:paraProperties itemCnt="(\d+)"', h).group(1))
    assert pcount == 21, pcount
    extra = []
    for pid, horiz in ((21, "LEFT"), (22, "RIGHT")):
        p = re.sub(r'<hh:paraPr id="0"', '<hh:paraPr id="%d"' % pid, ptmpl, count=1)
        p = re.sub(r'horizontal="JUSTIFY"', 'horizontal="%s"' % horiz, p, count=1)
        extra.append(p)
    h = re.sub(r'<hh:paraProperties itemCnt="\d+"', '<hh:paraProperties itemCnt="23"', h, count=1)
    h = h.replace("</hh:paraProperties>", "".join(extra) + "</hh:paraProperties>", 1)
    return h, ids


def cfg_of(name):
    return CONFIGS[name]


def build_section(base_section, ids):
    """Keeps the first paragraph of the base (section properties); drops its 머리 text; appends the test paragraphs."""
    first_end = base_section.index("</hp:p>") + len("</hp:p>")
    head = base_section[:first_end].replace('<hp:run charPrIDRef="0"><hp:t>머리</hp:t></hp:run>', "", 1)
    assert "머리" not in head
    specs = paragraph_specs()
    out = []
    for n, s in enumerate(specs):
        s["index"] = n
        body = []
        for text, role, rt, inst in s["runs"]:
            cname = "ctrl" if role == "ref" else s["config"]
            cid = ids[(cname, s["font"], s["size"])]
            body.append('<hp:run charPrIDRef="%d"><hp:t>%s</hp:t></hp:run>' % (cid, escape(text)))
        out.append('<hp:p id="%d" paraPrIDRef="%d" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0">%s</hp:p>' % (n + 1, s["para"], "".join(body)))
    return head + "".join(out) + "</hs:sec>", specs


def build(work):
    os.makedirs(work, exist_ok=True)
    with zipfile.ZipFile(BASE) as z:
        header = z.read("Contents/header.xml").decode("utf8")
        section = z.read("Contents/section0.xml").decode("utf8")
        items = [(i, z.read(i.filename)) for i in z.infolist()]
    header, ids = build_header(header)
    section, specs = build_section(section, ids)
    path = os.path.join(work, "character_shape.hwpx")
    with zipfile.ZipFile(path, "w") as out:
        for info, data in items:
            if info.filename == "Contents/header.xml":
                data = header.encode("utf8")
            elif info.filename == "Contents/section0.xml":
                data = section.encode("utf8")
            elif info.filename == "Contents/content.hpf":
                # The base was saved under an account name; the test file names no person.
                data = re.sub(r'(name="creator" content="text">)[^<]*(</opf:meta>)', r"\1oracle\2", data.decode("utf8")).encode("utf8")
            out.writestr(info.filename, data, compress_type=info.compress_type)
    # Both XML parts must parse.
    with zipfile.ZipFile(path) as z:
        ET.fromstring(z.read("Contents/header.xml"))
        ET.fromstring(z.read("Contents/section0.xml"))
    with open(os.path.join(work, "character_shape.spec.json"), "w", encoding="utf-8") as f:
        json.dump({"specs": specs, "charpr": [[k[0], k[1], k[2], v] for k, v in ids.items()]}, f, ensure_ascii=False)
    return path, specs, ids


# ---------------------------------------------------------------- Hangul

def acquire_lock(timeout=2400):
    end = time.time() + timeout
    while True:
        try:
            os.mkdir(LOCK)
            with open(os.path.join(LOCK, "owner.txt"), "w", encoding="utf-8") as f:
                f.write(f"pid {os.getpid()} {time.ctime()}\n")
            return
        except FileExistsError:
            if time.time() - os.path.getmtime(LOCK) > 2400:
                release_lock()
                continue
            if time.time() > end:
                raise RuntimeError("Hangul lock held")
            time.sleep(20)


def release_lock():
    try:
        if os.path.exists(os.path.join(LOCK, "owner.txt")):
            os.remove(os.path.join(LOCK, "owner.txt"))
        os.rmdir(LOCK)
    except OSError:
        pass


def hangul_export(hwpx, pdf, readback):
    from hangul_axes import Hangul
    h = Hangul()
    try:
        h.deadline = time.time() + 900
        h.open(hwpx)
        if not h.hwp.SaveAs(os.path.abspath(readback), "HWPX", ""):
            raise RuntimeError("Hangul did not save HWPX")
        if not h.hwp.SaveAs(os.path.abspath(pdf), "PDF", ""):
            raise RuntimeError("Hangul did not save PDF")
    finally:
        h.deadline = None
        h.close()


def read_back_check(path, expected_ids):
    """Each charPr we wrote must come back with the same height, ratio, spacing, relSz and offset (Hangul's own save)."""
    with zipfile.ZipFile(path) as z:
        root = ET.fromstring(z.read("Contents/header.xml"))
    saved = set()
    for cp in root.iter("{%s}charPr" % HH):
        key = [int(cp.get("height"))]
        for tag in ("ratio", "spacing", "relSz", "offset"):
            el = cp.find("{%s}%s" % (HH, tag))
            key.append(tuple(int(el.get(l.lower())) for l in LANGS))
        saved.add(tuple(key))
    missing = []
    for (name, font, size), cid in expected_ids.items():
        c = CONFIGS[name]
        want = (size * 100,) + tuple(tuple(c[f][l] for l in LANGS) for f in ("ratio", "spacing", "relSz", "offset"))
        if want not in saved:
            missing.append([name, font, size])
    return {"charpr_written": len(expected_ids), "charpr_missing_after_hangul_save": missing}


# ---------------------------------------------------------------- PDF

def read_pdf(path):
    """Glyphs in content order: page, char, origin x and y, bbox x0 and x1, span size, all in pt on the sheet.

    Hangul draws in 600 dpi dots (12 HWPUNIT) and scales the sheet to a page box of whole points; the scale is undone here."""
    import pymupdf
    glyphs = []
    fonts = []
    kx0 = math.ceil(SHEET_W / 12) * 0.12
    ky0 = math.ceil(SHEET_H / 12) * 0.12
    with pymupdf.open(path) as doc:
        fonts = [list(map(str, f[:4])) for f in doc.get_page_fonts(0)]
        for pno, page in enumerate(doc):
            kx = kx0 / page.rect.width
            ky = ky0 / page.rect.height
            for block in page.get_text("rawdict")["blocks"]:
                for line in block.get("lines", ()):
                    for span in line["spans"]:
                        for c in span["chars"]:
                            glyphs.append({"p": pno, "c": c["c"], "x": c["origin"][0] * kx, "y": c["origin"][1] * ky,
                                           "x0": c["bbox"][0] * kx, "x1": c["bbox"][2] * kx, "s": span["size"] * ky})
    return glyphs, fonts


def sequence_of(specs):
    """Expected characters in document order, each with its paragraph index, role, run kind and instance."""
    seq = []
    for s in specs:
        for text, role, rt, inst in s["runs"]:
            for ch in text:
                seq.append({"c": ch, "para": s["index"], "role": role, "rt": rt, "inst": inst})
    return seq


def align(exp, pdf):
    """Pairs each expected non-space character with the PDF glyph that draws it; None when Hangul draws no glyph.

    Hangul leaves some glyphs out of the PDF (seen for narrow glyphs under a negative 자간). A gap is taken only when the
    next three expected characters match the next three PDF glyphs. Returns (pairs, extra PDF glyphs skipped)."""
    out = []
    extra = 0
    i = j = 0
    ec = [e["c"] for e in exp]
    pc = [g["c"] for g in pdf]
    while i < len(exp):
        if j >= len(pdf):
            out.append((exp[i], None))
            i += 1
            continue
        if ec[i] == pc[j]:
            out.append((exp[i], pdf[j]))
            i += 1
            j += 1
            continue
        for k in range(1, 9):
            if i + k < len(exp) and ec[i + k:i + k + 3] == pc[j:j + 3]:
                for m in range(k):
                    out.append((exp[i + m], None))
                i += k
                break
        else:
            extra += 1
            j += 1
    return out, extra


def analyse_pdf(glyphs, specs, fonts):
    seq = sequence_of(specs)
    exp_ns = [e for e in seq if e["c"] != " "]
    pdf_ns = [g for g in glyphs if g["c"] != " "]
    for k, g in enumerate(pdf_ns):
        g["k"] = k
    pairs, extra = align(exp_ns, pdf_ns)
    undrawn = sum(1 for _, g in pairs if g is None)
    spec_by_index = {s["index"]: s for s in specs}

    def same_line(a, b):
        return a["p"] == b["p"] and abs(a["y"] - b["y"]) < 0.5

    steps = {}
    dys = {}
    sizes = {}
    widths = {}
    drawn_counts = {}
    # Test runs have odd instance numbers; the control run before each one has the even number.
    for k in range(len(pairs) - 1):
        (e1, g1), (e2, g2) = pairs[k], pairs[k + 1]
        if g1 is None or g2 is None or g2["k"] != g1["k"] + 1:
            continue  # a glyph between them is not drawn, so the gap is not one advance
        if e1["inst"] > 0 and e1["inst"] % 2 == 1 and e1["inst"] == e2["inst"] and same_line(g1, g2):
            s = spec_by_index[e1["para"]]
            key = (s["font"], s["size"], s["config"], e1["rt"])
            steps.setdefault(key, []).append(round(g2["x"] - g1["x"], 4))
    inst_glyphs = {}
    for (e, g) in pairs:
        if e["inst"] >= 0:
            inst_glyphs.setdefault(e["inst"], []).append((e, g))
    for inst, all_items in inst_glyphs.items():
        if inst % 2 == 0 or inst == 0:
            continue
        e0 = all_items[0][0]
        s = spec_by_index[e0["para"]]
        key = (s["font"], s["size"], s["config"], e0["rt"])
        drawn_counts.setdefault(key, []).append([sum(1 for _, g in all_items if g is not None), len(all_items)])
        items = [(e, g) for e, g in all_items if g is not None]
        ref = [(e, g) for e, g in inst_glyphs[inst - 1] if g is not None]
        if not items or not ref:
            continue
        ys_run = [g["y"] for _, g in items]
        ys_ref = [g["y"] for _, g in ref]
        same_page = len({g["p"] for _, g in items + ref}) == 1
        # Offset is taken only when the control run and the test run share a line.
        if same_page and max(ys_run) - min(ys_run) < 0.5 and max(ys_ref) - min(ys_ref) < 0.5 and \
                abs(ys_run[0] - ys_ref[0]) < 40:
            dys.setdefault(key, []).append(round(ys_run[0] - ys_ref[0], 4))
        sizes.setdefault(key, []).append(statistics.median(g["s"] for _, g in items))
        widths.setdefault(key, []).append(statistics.median(g["x1"] - g["x0"] for _, g in items))
    out = {"steps": {}, "dy": {}, "size": {}, "bbox_w": {}, "drawn": {}}
    for key in steps:
        out["steps"][key] = steps[key]
    for key in dys:
        out["dy"][key] = dys[key]
    for key in sizes:
        out["size"][key] = sizes[key]
    for key in widths:
        out["bbox_w"][key] = widths[key]
    for key in drawn_counts:
        out["drawn"][key] = drawn_counts[key]
    out["undrawn"] = undrawn
    out["pdf_extra"] = extra

    # Paragraph-level records: tail (right edge of the last glyph) and natural/justified lines.
    paras = {}
    for (e, g) in pairs:
        if g is not None:
            paras.setdefault(e["para"], []).append((e, g))
    records = []
    for pidx, items in sorted(paras.items()):
        s = spec_by_index[pidx]
        if s["kind"] == "steps":
            # Baselines of the configuration paragraph: the line pitch under this configuration.
            # Baselines of the control runs (the offset does not move them), per page.
            ys = []
            for (e, g) in items:
                if e["role"] == "ref" and not any(q == g["p"] and abs(y - g["y"]) < 0.5 for q, y in ys):
                    ys.append((g["p"], g["y"]))
            records.append({"kind": "steps_lines", "font": s["font"], "size": s["size"], "config": s["config"],
                            "baselines_pt": [[q, round(y, 3)] for q, y in sorted(ys)]})
        if s["kind"] in ("nat", "just", "tail"):
            # Lines from the non-space glyphs (Hangul may not draw spaces, so spaces are not in these lines).
            lines = []
            for (e, g) in items:
                if lines and abs(lines[-1][0] - g["y"]) < 0.5 and lines[-1][1][-1][1]["p"] == g["p"]:
                    lines[-1][1].append((e, g))
                else:
                    lines.append([g["y"], [(e, g)]])
            rows = []
            for y, its in lines:
                rows.append({"y": round(y, 3), "n": len(its), "x_first": round(its[0][1]["x"], 3),
                             "x1_last": round(its[-1][1]["x1"], 3), "text": "".join(e["c"] for e, _ in its)})
            records.append({"kind": s["kind"], "font": s["font"], "size": s["size"], "config": s["config"], "lines": rows})
    return out, records, fonts


def self_check(out, fonts):
    """Control steps against the font's advance. malgun.ttf for 맑은 고딕; the PDF's embedded font is not read here."""
    from fontTools.ttLib import TTFont
    rows = []
    font = TTFont("C:/Windows/Fonts/malgun.ttf")
    cmap = font.getBestCmap()
    upem = font["head"].unitsPerEm
    hmtx = font["hmtx"]
    for rt, unit in RUNS:
        ch = unit[0]
        if ch not in " " and ord(ch) in cmap:
            adv = hmtx[cmap[ord(ch)]][0] / upem
        else:
            adv = None
        for size in SIZES:
            key = ("malgun", size, "ctrl", rt)
            st = out["steps"].get(key)
            if st:
                rows.append({"kind": "check", "check": "advance", "font": "malgun", "size": size, "rt": rt, "char": ch,
                             "measured_pt": round(statistics.median(st), 4), "font_pt": round(adv * size, 4) if adv is not None else None})
    return rows


# ---------------------------------------------------------------- measure / analyze

def measure(work, out_path):
    """Opens Hangul once (export), then analyses the PDF and the HWPX Hangul saved (finish)."""
    hwpx, specs, ids = build(work)
    pdf = os.path.join(work, "character_shape.pdf")
    readback = os.path.join(work, "character_shape.readback.hwpx")
    for p in (pdf, readback):
        if os.path.exists(p):
            os.remove(p)
    acquire_lock()
    try:
        hangul_export(hwpx, pdf, readback)
    finally:
        release_lock()
    finish(work, out_path)


def finish(work, out_path):
    """Reads the PDF and Hangul's saved HWPX from WORK; no Hangul. The spec is rebuilt from the same code."""
    _, specs, ids = build(work)
    pdf = os.path.join(work, "character_shape.pdf")
    readback = os.path.join(work, "character_shape.readback.hwpx")
    check = read_back_check(readback, ids)
    glyphs, fonts = read_pdf(pdf)
    out, records, fonts = analyse_pdf(glyphs, specs, fonts)
    rows = [{"kind": "meta", "hwpx_paragraphs": len(specs), "glyphs_in_pdf": len(glyphs), "pdf_fonts": fonts,
             "undrawn_expected_glyphs": out["undrawn"], "pdf_glyphs_not_expected": out["pdf_extra"]},
            {"kind": "setup", **check}]
    keys = sorted(set(out["steps"]) | set(out["dy"]) | set(out["size"]) | set(out["bbox_w"]) | set(out["drawn"]))
    for key in keys:
        font, size, cname, rt = key
        rows.append({"kind": "run", "font": font, "size": size, "config": cname, "rt": rt,
                     "steps_pt": out["steps"].get(key, []), "dy_pt": out["dy"].get(key, []),
                     "span_size_pt": out["size"].get(key, []), "bbox_w_pt": out["bbox_w"].get(key, []),
                     "drawn_of_expected": out["drawn"].get(key, [])})
    rows += records
    rows += self_check(out, fonts)
    with open(out_path, "w", encoding="utf-8") as f:
        for r in rows:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")
    print("wrote", out_path, len(rows), "records;", "charPr missing after Hangul save:", len(check["charpr_missing_after_hangul_save"]))


def load(path):
    with open(path, encoding="utf-8") as f:
        return [json.loads(l) for l in f if l.strip()]


def mean(xs):
    return statistics.mean(xs) if xs else float("nan")


def analyze(path):
    """Compact tables for the rules document: per (font, size), each glyph kind's control advance and the effect of each change."""
    rows = load(path)
    runs = {(r["font"], r["size"], r["config"], r["rt"]): r for r in rows if r.get("kind") == "run"}
    for font in FACES:
        for size in SIZES:
            print(f"== {font} {size}pt  adv = control step (pt); class columns = spacing -50 change as % of own advance")
            head = ["kind", "adv"] + [CLASS_KO[k] for k in MEASURED] + ["rt50/adv", "rt200/adv", "rel250/adv", "bboxW rt50", "size rel250", "dy off+50 pt", "dy off-100 pt"]
            print(" | ".join(head))
            for rt, _ in RUNS:
                c = runs.get((font, size, "ctrl", rt))
                if not c:
                    continue
                adv = mean(c["steps_pt"])
                cells = [rt, f"{adv:.3f}"]
                for k in MEASURED:
                    r = runs.get((font, size, f"sp_{k}_-50", rt))
                    cells.append(f"{(mean(r['steps_pt']) - adv) / adv * 100:+.0f}" if r and r["steps_pt"] else "-")
                def ratio(cn):
                    r = runs.get((font, size, cn, rt))
                    return f"{mean(r['steps_pt']) / adv:.3f}" if r and r["steps_pt"] else "-"
                cells += [ratio("rt_all_50"), ratio("rt_all_200"), ratio("rel_all_250")]
                r50 = runs.get((font, size, "rt_all_50", rt))
                bw = mean(c["bbox_w_pt"])
                cells.append(f"{mean(r50['bbox_w_pt']) / bw:.3f}" if r50 and r50["bbox_w_pt"] else "-")
                r250 = runs.get((font, size, "rel_all_250", rt))
                cells.append(f"{mean(r250['span_size_pt']) / mean(c['span_size_pt']):.3f}" if r250 else "-")
                for cn in ("off_all_50", "off_all_-100"):
                    r = runs.get((font, size, cn, rt))
                    cells.append(f"{mean(r['dy_pt']):+.3f}" if r and r["dy_pt"] else "-")
                print(" | ".join(cells))
    print("== setup and records")
    for r in rows:
        if r.get("kind") in ("setup", "meta"):
            print(json.dumps({k: v for k, v in r.items() if k != "pdf_fonts"}, ensure_ascii=False)[:300])
    for r in rows:
        if r.get("kind") == "check":
            print(json.dumps(r, ensure_ascii=False))


def extras(path):
    """Interaction of 장평 with 자간 (which model fits), the right edge of a right-aligned line, line breaks, line pitch."""
    rows = load(path)
    runs = {(r["font"], r["size"], r["config"], r["rt"]): r for r in rows if r.get("kind") == "run"}
    lines_of = {(r["font"], r["size"], r["config"]): r for r in rows if r.get("kind") == "steps_lines"}
    paras = [r for r in rows if r.get("kind") in ("nat", "just", "tail")]
    print("== ratio x spacing on the advance: measured step, and the model it fits (A: p*adv after ratio, B: p*scaled adv, C: p*font size after ratio, D: p*size before ratio)")
    for font in FACES:
        for size in SIZES:
            for rt in ("ko", "en_i", "digit"):
                c = runs.get((font, size, "ctrl", rt))
                if not c:
                    continue
                adv = mean(c["steps_pt"])
                for r in (50, 200):
                    for v in (-50, -10, 5, 50):
                        x = runs.get((font, size, f"rt{r}_sp{v}", rt))
                        if not x or not x["steps_pt"]:
                            continue
                        m = mean(x["steps_pt"])
                        p, R = v / 100, r / 100
                        pred = {"A": adv * R + p * adv, "B": adv * R * (1 + p), "C": adv * R + p * size, "D": (adv + p * size) * R}
                        best = min(pred, key=lambda k: abs(pred[k] - m))
                        print(f"{font} {size}pt {rt:>5} rt{r} sp{v:+4d}: step {m:7.3f} | A {pred['A']:7.3f} B {pred['B']:7.3f} C {pred['C']:7.3f} D {pred['D']:7.3f} -> {best}")
    print("== tail: right-aligned 가i1。 (last glyph 。 is 기호), change against control in pt")
    for font in FACES:
        for size in SIZES:
            base = next((r for r in paras if r["kind"] == "tail" and r["font"] == font and r["size"] == size and r["config"] == "ctrl"), None)
            for r in paras:
                if r["kind"] != "tail" or r["font"] != font or r["size"] != size:
                    continue
                ln = r["lines"][-1]
                b = base["lines"][-1]
                print(f"{font} {size}pt {r['config']:>12}: last x1 {ln['x1_last']:8.3f} (d {ln['x1_last'] - b['x1_last']:+7.3f})  first x {ln['x_first']:8.3f} (d {ln['x_first'] - b['x_first']:+7.3f})")
    print("== natural and justified paragraphs: lines and characters per line")
    for r in paras:
        if r["kind"] in ("nat", "just"):
            ns = [ln["n"] for ln in r["lines"]]
            ends = [round(ln["x1_last"], 2) for ln in r["lines"][:-1]]
            print(f"{r['kind']} {r['font']} {r['size']}pt {r['config']:>12}: lines {len(ns)} chars {ns} line-end x {ends[:4]}")
    print("== glyphs not drawn by Hangul (test runs; drawn of 8 per run kind), by configuration, batang 10 and 20pt")
    for font in ("batang",):
        for size in SIZES:
            for name in CONFIGS:
                drawn = total = runs_short = 0
                for (f, sz, cn, rt), r in runs.items():
                    if (f, sz, cn) == (font, size, name):
                        for n_d, n_e in r.get("drawn_of_expected", []):
                            drawn += n_d
                            total += n_e
                            runs_short += n_d < n_e
                if total and drawn < total:
                    print(f"{font} {size}pt {name:>12}: undrawn {total - drawn} of {total}; runs with a gap {runs_short}")
    print("== line pitch (pt) from the configuration paragraphs (control-run baselines, same page)")
    for font in FACES:
        for size in SIZES:
            for name in CONFIGS:
                r = lines_of.get((font, size, name))
                if not r:
                    continue
                ys = [y for _, y in r["baselines_pt"]]
                d = [b - a for (pa, a), (pb, b) in zip(r["baselines_pt"], r["baselines_pt"][1:]) if pa == pb]
                if d:
                    print(f"{font} {size}pt {name:>12}: lines {len(ys)} pitch median {statistics.median(d):.3f} min {min(d):.3f} max {max(d):.3f}")


if __name__ == "__main__":
    cmd = sys.argv[1]
    if cmd == "build":
        p, specs, ids = build(sys.argv[2])
        print(p, len(specs), "paragraphs", len(ids), "charPr")
    elif cmd == "measure":
        measure(sys.argv[2], sys.argv[3])
    elif cmd == "finish":
        finish(sys.argv[2], sys.argv[3])
    elif cmd == "analyze":
        analyze(sys.argv[2])
    elif cmd == "extras":
        extras(sys.argv[2])
    else:
        raise SystemExit(__doc__)
