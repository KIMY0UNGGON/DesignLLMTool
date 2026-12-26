"""Create and reopen an Excel financial sample in owned Excel instances.

Run `make` and `check` with the same new scratch directory; between them run
`cargo run -p designllm-xlsx --example excel_financial_reopen` on its input
and output paths. Existing Excel processes are never modified or terminated.
"""
import csv, glob, io, json, os, subprocess, sys, threading
import pythoncom, win32com.client, win32process, win32gui

base = os.path.abspath(sys.argv[2])
input_path = os.path.join(base, 'input.xlsx')
output_path = os.path.join(base, 'output.xlsx')
formulas = [
 '=RATE(10,-100,1000)',
 '=ODDFYIELD(DATE(2024,2,28),47361,45275,45535,0.05,98,100,2)',
 '=ODDFYIELD(45351,47361,45275,45535,12,98,100,2)',
 '=YIELD(45351,45535,0.05,98,100,2)',
 '=VDB(2400,300,10,1.5,3.5)',
 '=BITLSHIFT(5,3)', '=BITRSHIFT(128,3)', '=BIN2DEC("1011")',
 '=HEX2DEC("FF")', '=OCT2BIN("17")', '=DEC2HEX(255)',
 '=AMORDEGRC(2400,DATE(2020,1,1),DATE(2020,12,31),300,1,0.15,1)',
 '=AMORLINC(2400,DATE(2020,1,1),DATE(2020,12,31),300,1,0.15,1)',
 '=Z.TEST(C1:C6,3)', '=PROB(C1:C3,D1:D3,1,2)',
 '=INDEX(C1:C6,3)', '=OFFSET(C1,2,0)',
]
def pids():
    data=subprocess.check_output(['tasklist','/FI','IMAGENAME eq EXCEL.EXE','/FO','CSV','/NH'],text=True,encoding='utf-8',errors='replace')
    return {int(r[1]) for r in csv.reader(io.StringIO(data)) if len(r)>1 and r[0].upper()=='EXCEL.EXE' and r[1].isdigit()}

def main():
    old=pids(); pythoncom.CoInitialize(); xl=win32com.client.DispatchEx('Excel.Application')
    pid=win32process.GetWindowThreadProcessId(xl.Hwnd)[1]
    if pid in old: raise RuntimeError('Refusing to use pre-existing Excel PID '+str(pid))
    dialogs=[]; stop=threading.Event()
    def monitor():
        while not stop.is_set():
            def visit(hwnd,_):
                if win32process.GetWindowThreadProcessId(hwnd)[1]==pid and win32gui.IsWindowVisible(hwnd) and win32gui.GetClassName(hwnd)=='#32770':
                    dialogs.append(win32gui.GetWindowText(hwnd))
            win32gui.EnumWindows(visit,None); stop.wait(0.05)
    t=threading.Thread(target=monitor,daemon=True); t.start(); wb=None
    try:
        xl.Visible=False; xl.DisplayAlerts=False; xl.AutomationSecurity=3; xl.EnableEvents=False; xl.AskToUpdateLinks=False
        if sys.argv[1]=='make':
            os.makedirs(base, exist_ok=True)
            if os.path.exists(input_path) or os.path.exists(output_path):
                raise RuntimeError('Scratch workbook already exists; choose a new directory')
            wb=xl.Workbooks.Add(); ws=wb.Worksheets(1); ws.Name='Main'
            for i,v in enumerate([1,2,2,3,3,4],1): ws.Cells(i,3).Value=v
            for i,v in enumerate([0.2,0.3,0.5],1): ws.Cells(i,4).Value=v
            for i,f in enumerate(formulas,1): ws.Cells(i,1).Formula=f
            ws.Range('A18:A20').FormulaArray='=FREQUENCY(C1:C6,{2;3})'
            ws.Range('A21:A23').FormulaArray='=MODE.MULT(C1:C6)'
            wb.SaveAs(input_path,51)
            print(json.dumps({'pid':pid,'version':xl.Version,'build':xl.Build,'input':input_path,'dialogs':dialogs}))
        else:
            before=set(glob.glob(os.path.join(os.environ['TEMP'],'error*.xml')))
            holder=xl.Workbooks.Add(); xl.Calculation=-4135
            E=pythoncom.Empty
            wb=xl.Workbooks.Open(output_path,0,True,E,E,E,True,E,E,False,False,E,False,E,0)
            ws=wb.Worksheets('Main')
            stored=[ws.Cells(i,1).Value2 for i in range(1,24)]
            xl.CalculateFull()
            calculated=[ws.Cells(i,1).Value2 for i in range(1,24)]
            def same(a,b):
                if isinstance(a,float) and isinstance(b,float): return abs(a-b)<=1e-10*max(1,abs(a),abs(b))
                return a==b and type(a)==type(b)
            differences=[{'cell':f'A{i}','stored':a,'excel':b} for i,(a,b) in enumerate(zip(stored,calculated),1) if not same(a,b)]
            print(json.dumps({'pid':pid,'version':xl.Version,'build':xl.Build,'compared':len(stored),'matched':len(stored)-len(differences),'differences':differences,'dialogs':dialogs,'new_recovery_logs':list(set(glob.glob(os.path.join(os.environ['TEMP'],'error*.xml')))-before)},indent=2))
            holder.Close(False)
    finally:
        if wb is not None: wb.Close(False)
        xl.Quit(); stop.set(); t.join(); pythoncom.CoUninitialize()
if __name__=='__main__': main()
