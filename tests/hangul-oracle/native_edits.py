"""Measure a resize, or add only Hangul's reading of freshly generated product files to the axes fixtures.

Run with -I and the working directory used for hangul_axes[_2]_write_inputs.
"""
from contextlib import contextmanager
import json
from pathlib import Path
import struct
import sys
import threading
import time
import zlib
import xml.etree.ElementTree as ET
import zipfile

import psutil
import win32com.client
import win32process

sys.path.insert(0, str(Path(__file__).resolve().parent))
import hangul_axes as ha
import hangul_axes2 as hb
import hwp_shape_records as rec


@contextmanager
def app():
    start = time.monotonic()
    before = set(psutil.pids())
    h = win32com.client.DispatchEx("HWPFrame.HwpObject")
    window = h.XHwpWindows.Item(0)
    pid = win32process.GetWindowThreadProcessId(window.WindowHandle)[1]
    process = psutil.Process(pid)
    if pid in before or process.name().lower() != "hwp.exe":
        raise RuntimeError("could not identify a new Hwp.exe for the automation window")
    # psutil checks the process creation time before killing, even if Windows recycles a pid.
    timer = threading.Timer(18 - (time.monotonic() - start), process.kill)
    timer.start()
    try:
        window.Visible = False
        assert any(h.RegisterModule("FilePathCheckDLL", name) for name in ha.registered_modules())
        assert h.Version.replace(" ", "") == "11,0,0,9083"
        h.SetMessageBoxMode(0x10)
        driver = hb.Hangul2.__new__(hb.Hangul2)
        driver.hwp = h
        driver.retries = 0
        yield driver
    finally:
        try:
            h.Clear(1)
            h.Quit()
        finally:
            try:
                process.wait(max(0, 18 - (time.monotonic() - start)))
            finally:
                timer.cancel()
            elapsed = time.monotonic() - start
            print(f"pid {pid}, {elapsed:.2f}s", flush=True)
            assert elapsed < 18


def picture(h):
    c = h.HeadCtrl
    while c and c.CtrlID.strip() != "gso":
        c = c.Next
    return c


def records(path):
    streams = rec._cfb_streams(path.read_bytes())
    data = streams["Section0"]
    if streams["FileHeader"][36] & 1:
        data = zlib.decompress(data, -15)
    return {t: b for t, _, b in rec._records(data) if t in (71, 76, 85)}


def measure(work):
    png = work / "pic.png"
    png.write_bytes(hb.PNG)
    with app() as driver:
        h = driver.hwp
        assert h.InsertPicture(str(png), True, 1, False, False, 0, 30, 20)
        driver.run("Cancel")
        for i, size in enumerate([(8504, 5669), (12345, 4321), (7401, 9342)]):
            c = picture(h)
            if i:
                props = c.Properties
                props.SetItem("Width", size[0])
                props.SetItem("Height", size[1])
                c.Properties = props
            assert h.PageCount == 1
            path = work / f"measure{i}.hwp"
            assert h.SaveAs(str(path), "HWP", "")
            driver.open(str(path))
            assert tuple(picture(h).Properties.Item(k) for k in ("Width", "Height")) == size
            # Reading the frame alone does not force Hangul to update the rendering matrices.
            assert h.PageCount == 1
            saved = work / f"settled{i}.hwp"
            assert h.SaveAs(str(saved), "HWP", "")
            data = records(saved)
            print(struct.unpack_from("<4iIhiiH", data[76], 20), struct.unpack_from("<6d", data[76], 100))
            assert struct.unpack_from("<2I", data[71], 16) == struct.unpack_from("<2I", data[76], 28) == size
            # Hangul can fill in the image extent only after the first reopen.
            assert data[85][12:44] == records(work / "measure0.hwp")[85][12:44]
            assert data[85] == records(work / "settled0.hwp")[85]


def verify_hwp(work):
    """Outputs of the HWP author_tests with DLT_HWP_AUTHOR_OUT set to work."""
    def sizes(h):
        c = h.HeadCtrl
        result = []
        while c:
            if c.CtrlID.strip() == "gso":
                result.append(tuple(c.Properties.Item(k) for k in ("Width", "Height")))
            c = c.Next
        return result

    def notes(driver, name):
        path = work / f"{name}.hwpx"
        driver.save_hwpx(str(path))
        with zipfile.ZipFile(path) as z:
            root = ET.fromstring(z.read("Contents/section0.xml"))
        return [("".join(t.text or "" for t in n.findall(".//{*}t")).strip(),
                 [(a.get("num"), a.get("numType")) for a in n.findall(".//{*}autoNum")])
                for n in root.iter() if n.tag.endswith(("}footNote", "}endNote"))]

    with app() as driver:
        h = driver.hwp
        driver.open(str(work / "resized.hwp"))
        expected = [(7401, 9342)] + [(15900, 15180)] * 4
        assert sizes(h) == expected and h.PageCount == 5
        saved = work / "resized-again.hwp"
        assert h.SaveAs(str(saved), "HWP", "")
        driver.open(str(saved))
        assert sizes(h) == expected and h.PageCount == 5
        print("pictures", sizes(h), h.PageCount)

    with app() as driver:
        h = driver.hwp
        driver.open(str(work / "resized_new.hwp"))
        saved = work / "inserted-again.hwp"
        assert sizes(h) == [(12345, 4321)] and h.PageCount == 1
        assert h.SaveAs(str(saved), "HWP", "")
        driver.open(str(saved))
        assert sizes(h) == [(12345, 4321)] and h.PageCount == 1
        print("inserted", sizes(h), h.PageCount)

    with app() as driver:
        h = driver.hwp
        for name in ("note_source", "note_edit", "note_again"):
            driver.open(str(work / f"{name}.hwp"))
            assert h.PageCount == 2
            if name == "note_edit":
                assert h.SaveAs(str(work / "note_again.hwp"), "HWP", "")
            got = notes(driver, name)
            print(name, got)
            foot, end = ("FootText", "EndText") if name == "note_source" else ("각주Text", "미주Text")
            assert got == [(foot, [("1", "FOOTNOTE")]), (end, [("1", "ENDNOTE")])]


def refresh(work, fixture, prefix):
    second = fixture.stem == "hangul-axes2"
    outputs = {row["id"]: row for path in work.glob("product-*.jsonl") for row in ha.load_jsonl(path)}
    lines = fixture.read_text(encoding="utf8").splitlines()
    if not outputs or not any(key.startswith(prefix) for key in outputs):
        raise ValueError("no product files match the requested cases")
    for i, line in enumerate(lines[1:], 1):
        case = json.loads(line)
        key = case["id"]
        if key not in outputs or not key.startswith(prefix):
            continue
        product = outputs[key]
        out = product["output_file"]
        assert out, product
        assert case["input_sha"] == product["input_sha"]
        print(key, flush=True)
        with app() as driver:
            driver.open(out)
            pages = driver.hwp.PageCount
            saved = work / "resaved.hwpx"
            got = driver.save_hwpx(str(saved))
            read = {"sha": ha.file_sha(out)}
            assert read["sha"] == product["output_sha"]
            if second:
                obs = hb.observe(out)
                assert obs == case["hangul"]["obs"], hb.first_diff(obs, case["hangul"]["obs"])
                assert hb.observe(saved) == obs, hb.first_diff(hb.observe(saved), obs)
                read.update(obs_sha=hb.obs_sha(obs), obs="same")
                if hb.layout_family(case):
                    driver.open(out)
                    read.update(pages=driver.pages(len(obs["blocks"])), objects=driver.object_pages())
                    assert read["pages"] == case["hangul"]["pages"] and read["objects"] == case["hangul"]["objects"]
            else:
                assert got["tables"] == [case["hangul"]["table"]] and got["paras"] == case["hangul"]["paras"]
                read.update(paras=got["paras"], tables=got["tables"])
            driver.open(str(saved))
            assert driver.hwp.PageCount == pages
        case["hangul"]["product_read"] = read
        lines[i] = json.dumps(case, ensure_ascii=False)
        fixture.write_text("\n".join(lines) + "\n", encoding="utf8", newline="\n")


if __name__ == "__main__":
    folder = Path(sys.argv[1]).resolve()
    if len(sys.argv) == 2:
        measure(folder)
    elif sys.argv[2] == "hwp":
        verify_hwp(folder)
    else:
        refresh(folder, Path(sys.argv[2]), tuple(sys.argv[3:]) or ("",))
