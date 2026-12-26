"""Measure financial iteration boundaries in an independently owned Excel instance.

Run with Windows Python and pywin32. Never modifies or terminates pre-existing
Excel processes; aborts if DispatchEx returns an already running process.
"""
import csv
import io
import json
import subprocess

import pythoncom
import win32com.client
import win32process


def excel_pids():
    data = subprocess.check_output(
        ["tasklist", "/FI", "IMAGENAME eq EXCEL.EXE", "/FO", "CSV", "/NH"],
        text=True, encoding="utf-8", errors="replace",
    )
    return {int(row[1]) for row in csv.reader(io.StringIO(data))
            if len(row) > 1 and row[0].upper() == "EXCEL.EXE" and row[1].isdigit()}


def formulas():
    for payment in (0, 1, 90, 99, 99.9, 99.99, 100, 100.01, 100.1, 101, 110):
        for sign in (-1, 1):
            yield f"=RATE(10,{-sign * payment},{sign * 1000})"
    for guess in (0, 0.01, 0.1, 0.5, -0.5):
        yield f"=RATE(10,0,-1000,0,0,{guess})"
    for settlement in (45291, 45349, 45350, 45351, 45352):
        for rate in (0, 0.05, 1, 5, 10, 12):
            yield f"=ODDFYIELD({settlement},47361,45275,45535,{rate},98,100,2)"
    for settlement, yield_values in (
        (45291, (0.054043012538429122, 0.05404301243443954)),
        (45350, (0.054162881096671826, 0.05416288099021853)),
    ):
        for yld in yield_values:
            yield f"=ODDFPRICE({settlement},47361,45275,45535,0.05,{yld!r},100,2)"
    for frequency in (1, 2, 4):
        for basis in range(5):
            for rate in (0.05, 1, 5, 12):
                for price in (80, 98, 120):
                    yield f"=ODDFYIELD(45351,47361,45275,45535,{rate},{price},100,{frequency},{basis})"
    for rate, price in ((0, 500), (1, 300)):
        yield f"=ODDFYIELD(45474,46630,45444,45535,{rate},{price},100,2)"
    for issue in (45292, 45444):
        for basis in range(5):
            for rate in (0.05, 1, 5):
                for price in (80, 98, 120):
                    for redemption in (50, 150, 300):
                        yield f"=ODDFYIELD(45474,46630,{issue},45535,{rate},{price},{redemption},2,{basis})"


def main():
    pythoncom.CoInitialize()
    existing = excel_pids()
    xl = win32com.client.DispatchEx("Excel.Application")
    pid = win32process.GetWindowThreadProcessId(xl.Hwnd)[1]
    if pid in existing:
        raise RuntimeError(f"DispatchEx returned pre-existing Excel PID {pid}; aborting")
    wb = None
    try:
        xl.Visible = False
        xl.DisplayAlerts = False
        xl.AutomationSecurity = 3
        wb = xl.Workbooks.Add()
        ws = wb.Worksheets(1)
        rows = []
        for i, formula in enumerate(formulas(), 1):
            cell = ws.Cells(i, 1)
            cell.Formula = formula
            rows.append({"formula": formula, "value2": cell.Value2})
        print(json.dumps({"excel": xl.Version, "build": xl.Build, "pid": pid,
                          "cases": rows}, ensure_ascii=False, indent=2))
    finally:
        if wb is not None:
            wb.Close(False)
        xl.Quit()
        pythoncom.CoUninitialize()


if __name__ == "__main__":
    main()
