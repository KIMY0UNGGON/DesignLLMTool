# Windows PowerShell 5.1. Run in a fresh process after building designllm-application.
# powershell.exe -NoProfile -File crates/application/tests/windows_accesskit.ps1
param([string]$Exe = "$env:CARGO_TARGET_DIR/debug/DesignLLMTool.exe", [string]$ProbeDesktop)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,WindowsBase
$savedLib = $env:LIB
$env:LIB = $null
try {
$references = @([Windows.Automation.Automation].Assembly.Location,
                [Windows.Automation.AutomationProperty].Assembly.Location, [Windows.Rect].Assembly.Location)
Add-Type -ReferencedAssemblies $references -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Diagnostics;
using System.Threading;
using System.Windows.Automation;

// The app and Save As can activate their own windows. Run the entire probe on a
// private desktop, never switch the user's desktop, and wait for the child to exit.
public static class TestDesktop {
    [StructLayout(LayoutKind.Sequential,CharSet=CharSet.Unicode)]
    struct Startup {
        public int size;
        public string reserved, desktop, title;
        public int x,y,w,h,cols,rows,fill,flags;
        public short show,bytes;
        public IntPtr data,input,output,error;
    }
    struct ProcessInfo { public IntPtr process, thread; public int pid,tid; }
    [DllImport("user32",CharSet=CharSet.Unicode,SetLastError=true)] static extern IntPtr CreateDesktop(string name,IntPtr device,IntPtr mode,int flags,int access, IntPtr security);
    [DllImport("user32")] static extern bool CloseDesktop(IntPtr desktop);
    [DllImport("user32")] static extern IntPtr GetThreadDesktop(uint threadId);
    [DllImport("kernel32")] static extern uint GetCurrentThreadId();
    [DllImport("user32",CharSet=CharSet.Unicode)] static extern bool GetUserObjectInformation(IntPtr handle,int index,System.Text.StringBuilder name,int bytes,out int needed);
    public static string CurrentName() {
        var name=new System.Text.StringBuilder(256);
        int needed;
        if(!GetUserObjectInformation(GetThreadDesktop(GetCurrentThreadId()),2,name,2*name.Capacity,out needed)) throw new Exception("Cannot check desktop");
        return name.ToString();
    }
    [DllImport("kernel32",CharSet=CharSet.Unicode,SetLastError=true)] static extern bool CreateProcess(string path,System.Text.StringBuilder command,IntPtr processSecurity,IntPtr threadSecurity,bool inherit,int flags,IntPtr env,string dir,ref Startup si,out ProcessInfo pi);
    [DllImport("kernel32")] static extern int WaitForSingleObject(IntPtr handle,int ms);
    [DllImport("kernel32")] static extern bool GetExitCodeProcess(IntPtr process, out int code);
    [DllImport("kernel32")] static extern bool CloseHandle(IntPtr handle);
    public static int Run(string path,string command) {
        var si=new Startup {size=Marshal.SizeOf(typeof(Startup)), desktop="DesignLLMTool-UIA-"+Guid.NewGuid().ToString("N")};
        var desktop=CreateDesktop(si.desktop,IntPtr.Zero,IntPtr.Zero,0,0x01ff,IntPtr.Zero);
        if(desktop==IntPtr.Zero) throw new System.ComponentModel.Win32Exception();
        try {
            ProcessInfo pi;
            var args=new System.Text.StringBuilder(command+" -ProbeDesktop "+si.desktop);
            if(!CreateProcess(path,args,IntPtr.Zero,IntPtr.Zero,true,0,IntPtr.Zero,null,ref si,out pi)) throw new System.ComponentModel.Win32Exception();
            CloseHandle(pi.thread);
            try {
                int code;
                if(WaitForSingleObject(pi.process,-1)!=0 || !GetExitCodeProcess(pi.process,out code)) throw new Exception("Wait failed");
                return code;
            } finally { CloseHandle(pi.process); }
        } finally { CloseDesktop(desktop); }
    }
}

// UIA callbacks run on the CLR's threads, without a PowerShell runspace. Copy only
// event-time data from the cache (a popup or a Find field may already be gone).
public sealed class Announcements {
    public sealed class Entry {
        public DateTime Time;
        public string Name, Control, Property, OldValue, Value;
        public override string ToString() { return Name+" | "+Control+" | "+Property+"="+Value; }
    }
    readonly int pid;
    readonly List<Entry> entries = new List<Entry>();
    public readonly AutomationFocusChangedEventHandler Focus;
    public readonly AutomationPropertyChangedEventHandler Changed;
    public Announcements(int pid) {
        this.pid=pid;
        Focus=(sender,e) => Record(sender,"FocusChanged",null,true);
        Changed=(sender,e) => {
            string property=e.Property==ValuePattern.ValueProperty ? "Value" :
                e.Property==TogglePattern.ToggleStateProperty ? "ToggleState" :
                e.Property==SelectionItemPattern.IsSelectedProperty ? "IsSelected" : "Name";
            Record(sender,property,e.OldValue,e.NewValue);
        };
    }
    void Record(object sender, string property, object before, object after) {
        var entry=new Entry { Time=DateTime.UtcNow, Property=property };
        try {
            var source=((AutomationElement)sender).Cached;
            if(source.ProcessId!=pid) return;
            entry.Name=source.Name;
            entry.Control=source.ControlType.ProgrammaticName.Substring("ControlType.".Length);
            entry.OldValue=Display(property,before);
            entry.Value=Display(property,after);
        } catch(Exception e) {
            // Report a broken callback on the probe thread, where finally can clean up.
            entry.Name=null;
            entry.Value=e.Message;
        }
        lock(entries) entries.Add(entry);
    }
    static string Display(string property, object value) {
        if(property=="ToggleState" && value is int) return ((ToggleState)(int)value).ToString();
        return Convert.ToString(value);
    }
    public int Count { get { lock(entries) return entries.Count; } }
    public Entry[] Since(int index) {
        lock(entries) return entries.GetRange(index,entries.Count-index).ToArray();
    }
}

public static class Probe {
    [DllImport("user32")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out int pid);
    [DllImport("user32", CharSet=CharSet.Unicode)] static extern bool PostMessage(IntPtr hwnd, int message, int key, int data);
    [DllImport("user32", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr hwnd, System.Text.StringBuilder text, int length);
    [DllImport("user32")] public static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int width, int height, int flags);
    [DllImport("user32")] public static extern bool GetWindowRect(IntPtr hwnd, out Rect rect);
    [DllImport("user32")] public static extern bool GetClientRect(IntPtr hwnd, out Rect rect);
    public struct Rect { public int left,top,right,bottom; }
    delegate bool WndEnum(IntPtr hwnd, IntPtr unused);
    [DllImport("user32")] static extern bool EnumWindows(WndEnum callback, IntPtr unused);
    [DllImport("user32", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr hwnd, System.Text.StringBuilder text, int length);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr hwnd);
    public static IntPtr Window(int pid, bool dialog) {
        IntPtr result = IntPtr.Zero;
        EnumWindows((hwnd, unused) => {
            int owner;
            GetWindowThreadProcessId(hwnd, out owner);
            if (owner == pid && IsWindowVisible(hwnd)) {
                var name = new System.Text.StringBuilder(256);
                if (dialog) GetClassName(hwnd,name,name.Capacity);
                else GetWindowText(hwnd,name,name.Capacity);
                if (dialog ? name.ToString()=="#32770" : name.ToString().Contains("DesignLLMTool")) {
                    result = hwnd;
                    return false;
                }
            }
            return true;
        }, IntPtr.Zero);
        return result;
    }
    [DllImport("kernel32")] static extern uint GetCurrentThreadId();
    [DllImport("user32")] static extern bool AttachThreadInput(uint first, uint second, bool attach);
    [DllImport("user32")] static extern bool SetKeyboardState(byte[] state);
    [DllImport("user32")] static extern bool GetKeyboardState(byte[] state);
    [DllImport("user32")] public static extern int GetDpiForWindow(IntPtr hwnd);
    [DllImport("user32")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    static void CheckOwner(IntPtr hwnd, int pid) {
        int owner;
        if(GetWindowThreadProcessId(hwnd,out owner)==0 || owner!=pid)
            throw new Exception("Wrong owner for PID "+pid+" HWND "+hwnd);
    }
    public static void Close(IntPtr hwnd, int pid) {
        CheckOwner(hwnd,pid);
        if(!PostMessage(hwnd,16,0,0)) throw new Exception("Cannot close window");
    }
    public static void Key(IntPtr hwnd, int pid, int key, int scan, int character=0) {
        CheckOwner(hwnd,pid);
        int data=(scan<<16)|1;
        // winit peeks for WM_CHAR during key-down. Queue the VK_PACKET pair together.
        if(!PostMessage(hwnd,0x100,key,data) ||
           (character!=0 && !PostMessage(hwnd,0x102,character,data)) ||
           !PostMessage(hwnd,0x101,key,data|unchecked((int)0xc0000000)))
            throw new Exception("Cannot post key to HWND "+hwnd);
    }
    public static void Escape(IntPtr hwnd, int pid) {
        Key(hwnd,pid,27,1);
    }
    public static void Character(IntPtr hwnd, int pid, int message, int character) {
        CheckOwner(hwnd,pid);
        if(!PostMessage(hwnd,message,character,1)) throw new Exception("Cannot post character");
    }
    [DllImport("imm32")] public static extern IntPtr ImmGetContext(IntPtr hwnd);
    [DllImport("imm32")] public static extern bool ImmReleaseContext(IntPtr hwnd, IntPtr context);
    [DllImport("imm32")] public static extern bool ImmGetOpenStatus(IntPtr context);
    [DllImport("imm32")] public static extern bool ImmSetOpenStatus(IntPtr context, bool open);
    [DllImport("imm32", CharSet=CharSet.Unicode)] public static extern bool ImmSetCompositionStringW(IntPtr context, int index, string text, int bytes, IntPtr read, int readBytes);
    [DllImport("imm32")] public static extern bool ImmNotifyIME(IntPtr context, int action, int index, int value);
    [DllImport("imm32", CharSet=CharSet.Unicode)] public static extern int ImmGetCompositionStringW(IntPtr context, int index, IntPtr buffer, int bytes);
    public static void Attach(IntPtr hwnd, int pid, bool attach) {
        int owner;
        uint target=GetWindowThreadProcessId(hwnd,out owner);
        if(owner!=pid || !AttachThreadInput(GetCurrentThreadId(),target,attach)) throw new Exception("input queue");
    }
    // Use only the spawned HWND's keyboard queue. No global SendKeys or foreground switching.
    public static void Shortcut(IntPtr hwnd, int pid, int key, int scan, bool shift) {
        Attach(hwnd,pid,true);
        var original=new byte[256];
        bool saved=false;
        try {
            saved=GetKeyboardState(original);
            if(!saved) throw new Exception("key state");
            var state=new byte[256];
            state[17]=state[162]=128;
            if(shift) state[16]=state[160]=128;
            if(!SetKeyboardState(state)) throw new Exception("modifiers");
            Key(hwnd,pid,key,scan);
            Thread.Sleep(220);
        } finally {
            if(saved) SetKeyboardState(original);
            Attach(hwnd,pid,false);
        }
    }
    // .NET Framework's AutomationElement predates UIA_FullDescriptionPropertyId (30159).
    [DllImport("UIAutomationCore", PreserveSig=false)]
    static extern void UiaGetPropertyValue(SafeHandle node, int property, [MarshalAs(UnmanagedType.Struct)] out object value);
    public static string Description(object element) {
        var node=element.GetType().GetField("_hnode",System.Reflection.BindingFlags.NonPublic|System.Reflection.BindingFlags.Instance);
        object value;
        UiaGetPropertyValue((SafeHandle)node.GetValue(element),30159,out value);
        return value as string;
    }
    // Track only this run's windows and their descendants, including the managed hosts.
    [DllImport("kernel32")] static extern IntPtr CreateJobObject(IntPtr attributes, string name);
    [DllImport("kernel32")] static extern bool AssignProcessToJobObject(IntPtr job, IntPtr process);
    [DllImport("kernel32")] static extern bool QueryInformationJobObject(IntPtr job, int type, out Accounting info, int size, IntPtr length);
    [DllImport("kernel32")] static extern bool TerminateJobObject(IntPtr job, uint code);
    [DllImport("kernel32")] static extern bool CloseHandle(IntPtr handle);
    [StructLayout(LayoutKind.Sequential)]
    struct Accounting {
        public long User, Kernel, PeriodUser, PeriodKernel;
        public uint Faults, Total, Active, Terminated;
    }
    static readonly IntPtr job=CreateJobObject(IntPtr.Zero,null);
    public static void Drain() {
        try {
            var clock=Stopwatch.StartNew();
            bool forced=false;
            while(true) {
                Accounting info;
                if(!QueryInformationJobObject(job,1,out info,Marshal.SizeOf(typeof(Accounting)),IntPtr.Zero))
                    throw new Exception("Cannot check child processes");
                if(info.Active==0) {
                    if(forced) throw new Exception("Managed host required forced shutdown");
                    return;
                }
                // The managed host normally exits five seconds after its window.
                if(!forced && clock.ElapsedMilliseconds>10000) {
                    if(!TerminateJobObject(job,1)) throw new Exception("Cannot stop probe children");
                    forced=true;
                }
                if(clock.ElapsedMilliseconds>13000) throw new Exception("Probe children still running: "+info.Active);
                Thread.Sleep(150);
            }
        } finally { CloseHandle(job); }
    }
    public static void Track(Process p) {
        if(!AssignProcessToJobObject(job,p.Handle) && !p.HasExited) throw new Exception("Cannot isolate PID "+p.Id);
    }
    public static void Guard(Process p) {
        Track(p);
        // UI Automation calls can block even after the PowerShell polling deadline.
        new Thread(() => {
            if (!p.WaitForExit(90000) && !p.HasExited) {
                try { p.Kill(); } catch (InvalidOperationException) {}
            }
        }) { IsBackground = true }.Start();
    }
    public static void Size(IntPtr hwnd, int pid, int w, int h) {
        CheckOwner(hwnd,pid);
        Rect a, b;
        if (!GetWindowRect(hwnd,out a) || !GetClientRect(hwnd,out b)) throw new Exception("rect");
        // SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE
        if (!SetWindowPos(hwnd,IntPtr.Zero,0,0,w+a.right-a.left-b.right,h+a.bottom-a.top-b.bottom,22)) throw new Exception("resize");
        if (!GetClientRect(hwnd,out b) || b.right!=w || b.bottom!=h) throw new Exception("size: "+b.right+"x"+b.bottom);
    }
}
"@
} finally { $env:LIB = $savedLib }
$exe = (Resolve-Path -LiteralPath $Exe).Path
if (!$ProbeDesktop) {
    $shell = "$PSHOME\powershell.exe"
    $argsLine = '"{0}" -NoProfile -Mta -File "{1}" -Exe "{2}"' -f $shell,$PSCommandPath,$exe
    exit [TestDesktop]::Run($shell,$argsLine)
}
if ($ProbeDesktop -notmatch '^DesignLLMTool-UIA-[a-f0-9]{32}$' -or [TestDesktop]::CurrentName() -cne $ProbeDesktop) {
    throw 'Expected the private probe desktop'
}
$env:DESIGNLLM_NO_UPDATE_CHECK = '1'
$null = [Probe]::SetThreadDpiAwarenessContext([IntPtr](-4))
$cache = New-Object Windows.Automation.CacheRequest
$cache.TreeFilter = [Windows.Automation.Automation]::RawViewCondition
foreach ($property in 'Name','ControlType','IsEnabled','IsKeyboardFocusable','HasKeyboardFocus','HelpText',
                     'IsValuePatternAvailable','IsInvokePatternAvailable','IsSelectionItemPatternAvailable','IsTogglePatternAvailable') {
    $cache.Add([Windows.Automation.AutomationElement]::("${property}Property"))
}

function Check-Process {
    $app.Refresh()
    if($app.HasExited) {throw "Exited $($app.ExitCode) $(Get-Content $ws/stderr.txt -Encoding utf8 -Raw)"}
}
function Check-Window {
    Check-Process
    $owner = 0
    if (![Probe]::GetWindowThreadProcessId($hwnd,[ref]$owner) -or $owner -ne $app.Id) {throw "HWND $hwnd owner mismatch $owner vs $($app.Id)"}
}
function Watch-Events([scriptblock]$actions) {
    Check-Window
    $root = [Windows.Automation.AutomationElement]::FromHandle($hwnd)
    if ($root.Current.ProcessId -ne $app.Id) {throw 'Wrong UIA event root'}
    $stream = [Announcements]::new($app.Id)
    $request = [Windows.Automation.CacheRequest]::new()
    $request.TreeFilter = [Windows.Automation.Automation]::RawViewCondition
    foreach ($property in 'ProcessId','Name','ControlType') {
        $request.Add([Windows.Automation.AutomationElement]::("${property}Property"))
    }
    $request.Push()
    try {
        [Windows.Automation.Automation]::AddAutomationFocusChangedEventHandler($stream.Focus)
        try {
            [Windows.Automation.Automation]::AddAutomationPropertyChangedEventHandler(
                $root, [Windows.Automation.TreeScope]::Subtree, $stream.Changed,
                [Windows.Automation.AutomationElement]::NameProperty, [Windows.Automation.ValuePattern]::ValueProperty,
                [Windows.Automation.TogglePattern]::ToggleStateProperty, [Windows.Automation.SelectionItemPattern]::IsSelectedProperty)
            try { & $actions }
            finally { [Windows.Automation.Automation]::RemoveAutomationPropertyChangedEventHandler($root,$stream.Changed) }
        } finally { [Windows.Automation.Automation]::RemoveAutomationFocusChangedEventHandler($stream.Focus) }
    } finally { $request.Pop() }
    foreach ($entry in $stream.Since(0)) {
        foreach ($text in $entry.Name,$entry.Control,$entry.Value) {
            if ([string]::IsNullOrWhiteSpace($text) -or $text -match '[\p{Cc}\uFFFD]|\?{3}') {
                throw "Invalid UIA announcement at $($entry.Time.ToString('o')) '$entry'"
            }
        }
        $announcements.Add($entry)
    }
}
function Wait-Announcement($since,$expected,$old) {
    $until = [datetime]::UtcNow.AddSeconds(5)
    do {
        Check-Window
        $received = $stream.Since($since)
        foreach ($entry in $received) {
            if ($entry.ToString() -ceq $expected -and ($null -eq $old -or $entry.OldValue -ceq $old)) {return}
        }
        Start-Sleep -Milliseconds 50
    } while ([datetime]::UtcNow -lt $until)
    throw "Missing UIA '$expected' (old='$old') in [$($received -join ', ')]"
}
function Show-Announcements($mode,$entries) {
    $counts = $entries | Group-Object Property | ForEach-Object {"$($_.Name)=$($_.Count)"}
    Write-Host "UIA $mode events=$($entries.Count) $($counts -join ' ') unnamed=0"
    foreach ($entry in ($entries | Group-Object { $_.ToString() } | ForEach-Object { $_.Group[0] })) {
        Write-Host "Narrator sample $($entry.Time.ToString('o')) $entry"
    }
}
function Read-Tree {
    Check-Window
    $root = [Windows.Automation.AutomationElement]::FromHandle($hwnd)
    if ($root.Current.ProcessId -ne $app.Id) {throw 'Wrong UIA root'}
    $cache.Push()
    try {
        $root.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)
    } finally { $cache.Pop() }
}
function Wait-Node($name,$type='Button',[switch]$Focused) {
    $until = [datetime]::UtcNow.AddSeconds(12)
    do {
        foreach ($el in (Read-Tree)) {
            $c=$el.Cached
            if($c.Name -eq $name -and $c.ControlType.ProgrammaticName -eq "ControlType.$type" -and (!$Focused -or $c.HasKeyboardFocus)) {return $el}
        }
        Start-Sleep -Milliseconds 180
    } while ([datetime]::UtcNow -lt $until)
    throw "Missing $type $name (focus required=$Focused) in $((Read-Tree).Cached.Name -join ', ')"
}
function Click-Node($name,$type='Button') {
    $el = Wait-Node $name $type
    if (!$el.Current.IsEnabled -or !$el.Current.IsKeyboardFocusable) {throw "Unavailable $name"}
    $pattern=$null
    if ($el.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)) {$pattern.Invoke()}
    elseif ($el.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern,[ref]$pattern)) {$pattern.Toggle()}
    elseif ($el.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern,[ref]$pattern)) {$pattern.Select()}
    else {throw "No action $name"}
    Start-Sleep -Milliseconds 450
}
function Invoke-TestCommand($method,$params) {
    $file = "$ws/request.json"
    [IO.File]::WriteAllText($file, (@{method=$method;params=$params} | ConvertTo-Json -Depth 9 -Compress))
    $start = New-Object Diagnostics.ProcessStartInfo
    $start.FileName = $exe
    $start.Arguments = '--workspace "{0}" --command-file "{1}"' -f $ws,$file
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $start.RedirectStandardError = $true
    $start.StandardOutputEncoding = $start.StandardErrorEncoding = [Text.Encoding]::UTF8
    $cmd = [Diagnostics.Process]::Start($start)
    try {
        [Probe]::Track($cmd)
        $out = $cmd.StandardOutput.ReadToEndAsync()
        $err = $cmd.StandardError.ReadToEndAsync()
        if (!$cmd.WaitForExit(8000) -or !$out.Wait(1000) -or !$err.Wait(1000)) {throw "Command timeout $method"}
        if ($cmd.ExitCode -or !$out.Result) {throw "$method $($cmd.ExitCode) $($err.Result)"}
        $out.Result | ConvertFrom-Json
    } finally {
        if (!$cmd.HasExited) {$cmd.Kill(); $null = $cmd.WaitForExit(3000)}
        $cmd.Dispose()
    }
}
function Test-Composition {
    $state = Invoke-TestCommand 'ui.state.read' @{}
    if (!$state.state.detail.ui_test_input) {throw 'UI test mode missing'}
    $events = @(
        @{type='ime_enabled'}
        @{type='ime_preedit';text='ㅎ';after_frames=2}
        @{type='ime_preedit';text='하';after_frames=2}
        @{type='ime_commit';text='한';after_frames=3}
        @{type='ime_disabled';after_frames=2}
        @{type='ime_enabled'}
        @{type='ime_preedit';text='ㄱ';after_frames=2}
        @{type='ime_commit';text='글';after_frames=3}
        @{type='ime_disabled';after_frames=2}
    )
    $run = Invoke-TestCommand 'ui.command.run' @{view_id=$state.view_id;command_id='ui.input';actor='agent';permission='agent_start';allowed_intents=@('content','design','data');args=@{events=$events};timeout_ms=10000}
    $until = [datetime]::UtcNow.AddSeconds(12)
    do {
        Check-Window
        Start-Sleep -Milliseconds 400
        $run = Invoke-TestCommand 'ui.command.get' @{run_id=$run.run_id}
    } while($run.status -in 'queued','delivered' -and [datetime]::UtcNow -lt $until)
    if ($run.status -ne 'completed') {throw ($run | ConvertTo-Json -Depth 6)}
}
function Test-Tree($screen) {
    $nodes = @(Read-Tree)
    $interactive = $unnamed = $help = 0
    $tabs = @()
    $errors = @()
    foreach ($el in $nodes) {
        $c = $el.Cached
        $type = $c.ControlType.ProgrammaticName.Substring('ControlType.'.Length)
        if ($type -notin 'Button','TabItem','MenuItem','Edit','CheckBox','ComboBox','RadioButton') {continue}
        $interactive++
        $name = $c.Name
        if ([string]::IsNullOrWhiteSpace($name)) {$unnamed++; $errors += "unnamed $type at $($el.Current.BoundingRectangle)"}
        if ($name -match '[\p{Cc}\uFFFD]|\?{3}') {$errors += "invalid $type '$name'"}
        $description = [Probe]::Description($el)
        foreach ($text in $c.HelpText,$description) {
            if (!$text) {continue}
            $help++
            if (!$text.Trim() -or $text -match '[\p{Cc}\uFFFD]|\?{3}') {$errors += "invalid help for $name '$text'"}
        }
        if ($c.IsEnabled -ne $c.IsKeyboardFocusable) {$errors += "$type '$name' enabled=$($c.IsEnabled) focusable=$($c.IsKeyboardFocusable)"}
        if ($c.HasKeyboardFocus -and !$c.IsKeyboardFocusable) {$errors += "focus on unavailable $name"}
        if ($type -eq 'TabItem') {
            $tabs += $name
            if ($c.IsEnabled -and !$el.GetCachedPropertyValue([Windows.Automation.AutomationElement]::IsSelectionItemPatternAvailableProperty)) {$errors += "no SelectionItem on $name"}
        }
        if ($type -eq 'Edit' -and !$el.GetCachedPropertyValue([Windows.Automation.AutomationElement]::IsValuePatternAvailableProperty)) {$errors += "no Value on $name"}
        if ($type -eq 'Button' -and $c.IsEnabled -and
            !$el.GetCachedPropertyValue([Windows.Automation.AutomationElement]::IsInvokePatternAvailableProperty) -and
            !$el.GetCachedPropertyValue([Windows.Automation.AutomationElement]::IsTogglePatternAvailableProperty)) {$errors += "no Invoke/Toggle on $name"}
        if ($type -eq 'CheckBox' -and !$el.GetCachedPropertyValue([Windows.Automation.AutomationElement]::IsTogglePatternAvailableProperty)) {$errors += "no Toggle on $name"}
        if ($type -eq 'Button' -and $name -in '잘라내기','오려 두기') {
            if ($c.IsEnabled -or $description -notlike '*선택*') {$errors += "Expected disabled $name with selection hint, got '$description'"}
        }
    }
    Write-Host "UIA $Theme $screen nodes=$($nodes.Count) interactive=$interactive tabs=$($tabs.Count) unnamed=$unnamed help=$help [$($tabs -join ', ')]"
    if (!$interactive -or !$tabs.Count -or $errors.Count) {throw "$screen audit failed $($errors -join ', ')"}
}

function Wait-EditorFocus {
    $until = [datetime]::UtcNow.AddSeconds(6)
    do {
        Start-Sleep -Milliseconds 120
        $names = (Read-Tree).Cached.Name
        if ($names -contains '보기' -and $names -notcontains '찾을 내용' -and $names -notcontains '모두 바꾸기' -and
            $names -notcontains '찾기 닫기' -and [Windows.Automation.AutomationElement]::FromHandle($hwnd).Current.HasKeyboardFocus) {return}
    } while ([datetime]::UtcNow -lt $until)
    throw "Editor focus did not return after Escape ($names)"
}

function Wait-Value($expected) {
    $until = [datetime]::UtcNow.AddSeconds(5)
    do {
        Start-Sleep -Milliseconds 120
        Check-Window
        $value = $pattern.Current.Value
        if ($value -ceq $expected) {return $value}
    } while ([datetime]::UtcNow -lt $until)
    throw "Expected '$expected', got '$value'"
}

function Test-Imm32 {
    Check-Window
    $context = [Probe]::ImmGetContext($hwnd)
    $attached = $context -eq [IntPtr]::Zero
    if ($attached) { [Probe]::Attach($hwnd,$app.Id,$true) }
    try {
        if ($attached) { $context = [Probe]::ImmGetContext($hwnd) }
        if ($context -eq [IntPtr]::Zero) {
            Write-Host 'IMM32 ImmGetContext=NULL (direct and AttachThreadInput), native preedit/commit unavailable'
            return $false
        }
        try {
            $open = [Probe]::ImmGetOpenStatus($context)
            if (!$open -and ![Probe]::ImmSetOpenStatus($context,$true)) {throw 'ImmSetOpenStatus failed'}
            $committed = ''
            foreach ($sequence in @('ㅎ','하','한'),@('ㄱ','글')) {
                foreach ($text in $sequence) {
                    Check-Window
                    $mark = $stream.Count
                    # SCS_SETSTR takes bytes, including for UTF-16.
                    if (![Probe]::ImmSetCompositionStringW($context,9,$text,2*$text.Length,[IntPtr]::Zero,0)) {throw "SCS_SETSTR failed for $text"}
                    $null = Wait-Value "$committed$text"
                    Wait-Announcement $mark "찾을 내용 | Edit | Value=$committed$text"
                }
                # NI_COMPOSITIONSTR / CPS_COMPLETE. The last preedit may already
                # equal the result, so also require the composition to be finished.
                if (![Probe]::ImmNotifyIME($context,0x15,1,0)) {throw 'CPS_COMPLETE failed'}
                $committed += $text
                $null = Wait-Value $committed
                $bytes = [Probe]::ImmGetCompositionStringW($context,8,[IntPtr]::Zero,0)
                if ($bytes -notin 0,-1) {throw "Expected empty GCS_COMPSTR or IMM_ERROR_NODATA, got $bytes"}
            }
            return $true
        } finally {
            try {
                if (!$open -and ![Probe]::ImmSetOpenStatus($context,$false)) {throw 'Cannot restore IME status'}
            } finally {
                if (![Probe]::ImmReleaseContext($hwnd,$context)) {throw 'ImmReleaseContext failed'}
            }
        }
    } finally {
        if ($attached) { [Probe]::Attach($hwnd,$app.Id,$false) }
    }
}
function Test-Tab {
    $mark = $stream.Count
    [Probe]::Key($hwnd,$app.Id,9,15)
    $next = Wait-Node '이전 찾기 · Shift+F3' Button -Focused
    Wait-Announcement $mark '이전 찾기 · Shift+F3 | Button | FocusChanged=True'
    if (!$next.Cached.IsKeyboardFocusable -or !$next.Cached.IsEnabled -or $find.Current.HasKeyboardFocus) {throw 'Tab traversal failed'}
    Write-Host "$Kind Ctrl+F, VK_TAB focus '$($find.Cached.Name)' -> '$($next.Cached.Name)'"
    $find.SetFocus()
    $null = Wait-Node '찾을 내용' Edit -Focused
}
function Test-Input($method='VK_PACKET + WM_CHAR') {
    $mark = $stream.Count
    if ($Compose) {
        Click-Node '찾아 바꾸기'
        $null = Wait-Node '모두 바꾸기'
        (Wait-Node '찾을 내용' Edit).SetFocus()
        $method = 'ui.input IME ㅎ -> 하 -> 한, ㄱ -> 글'
    } else {
        if ($null -ne $env:DESIGNLLM_UI_TEST_INPUT) {throw 'Expected a normal GUI launch'}
        [Probe]::Shortcut($hwnd,$app.Id,70,0x21,$false) # Ctrl+F
    }
    $find = Wait-Node '찾을 내용' Edit -Focused
    Wait-Announcement $mark '찾을 내용 | Edit | FocusChanged=True'
    $pattern = $find.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern)
    if ($pattern.Current.IsReadOnly -or $pattern.Current.Value) {throw 'Expected an empty, writable Find field'}
    $mark = $stream.Count
    $expectText = $true
    if ($Compose) {
        Test-Tree "$Kind Find"
        Test-Composition
    } elseif ($method -eq 'IMM32') {
        $expectText = Test-Imm32
        if ($expectText) {Test-Tab}
    } elseif ($method -in 'WM_IME_CHAR','WM_CHAR') {
        $message = if ($method -eq 'WM_IME_CHAR') {0x0286} else {0x0102}
        [Probe]::Character($hwnd,$app.Id,$message,0xd55c)
        [Probe]::Character($hwnd,$app.Id,$message,0xae00)
        # Keep focus while Windows processes any follow-up WM_CHAR messages.
        $until = [datetime]::UtcNow.AddSeconds(2)
        do {
            Start-Sleep -Milliseconds 100
            Check-Window
            if (!$find.Current.HasKeyboardFocus) {throw "Find lost focus during $method"}
        } while ($pattern.Current.Value -cne '한글' -and [datetime]::UtcNow -lt $until)
        $expectText = $pattern.Current.Value -cne ''
    } else {
        Test-Tab
        Test-Tree "$Kind Find"
        [Probe]::Key($hwnd,$app.Id,0xe7,0,0xd55c)
        $null = Wait-Value '한'
        Wait-Announcement $mark '찾을 내용 | Edit | Value=한'
        [Probe]::Key($hwnd,$app.Id,0xe7,0,0xae00)
    }
    if ($expectText) {
        $value = Wait-Value '한글'
        Wait-Announcement $mark '찾을 내용 | Edit | Value=한글'
        Write-Host "$Kind $method ValuePattern='$value', Value event='$value'"
    } else {
        if ($pattern.Current.Value -cne '' -or ($stream.Since($mark) | Where-Object Property -eq Value)) {throw "Unexpected partial input from $method"}
        Write-Host "$Kind $method ValuePattern='', no Value event"
    }
    $mark = $stream.Count
    [Probe]::Escape($hwnd,$app.Id)
    Wait-EditorFocus
    Wait-Announcement $mark "$($root.Current.Name) | Window | FocusChanged=True"
    Write-Host "$Kind Escape closed Find and restored editor focus"
}
function Test-SaveAs {
    if (Get-ChildItem -LiteralPath $ws -Filter '*.docx' -Recurse) {throw 'Expected a clean Save As workspace'}
    [Probe]::Shortcut($hwnd,$app.Id,83,0x1f,$true)
    $until = [datetime]::UtcNow.AddSeconds(8)
    do {
        Start-Sleep -Milliseconds 200
        Check-Window
        $dialog = [Probe]::Window($app.Id,$true)
    } while ($dialog -eq [IntPtr]::Zero -and [datetime]::UtcNow -lt $until)
    if ($dialog -eq [IntPtr]::Zero) {throw 'Missing Save As dialog'}
    $save = [Windows.Automation.AutomationElement]::FromHandle($dialog)
    if ($save.Current.ProcessId -ne $app.Id -or $save.Current.ClassName -ne '#32770') {throw 'Unexpected dialog'}
    $caption = $save.Current.Name
    if ($caption -notin '다른 이름으로 저장','Save As') {throw "Unexpected #32770 '$caption'"}
    [Probe]::Escape($dialog,$app.Id)
    Wait-EditorFocus
    if ([Probe]::Window($app.Id,$true) -ne [IntPtr]::Zero) {throw 'Save As still open'}
    if (Get-ChildItem -LiteralPath $ws -Filter '*.docx' -Recurse) {throw 'Save As wrote a file'}
    Write-Host "Ctrl+Shift+S opened #32770 '$caption', Escape restored editor focus, no DOCX written"
}
function Set-Viewport($width,$height) {
    [Probe]::Size($hwnd,$app.Id,$width*$scale,$height*$scale)
    Start-Sleep -Milliseconds 500
}

function Select-Tab($tab) {
    $mark = $stream.Count
    Click-Node $tab TabItem
    Wait-Announcement $mark "$tab | TabItem | IsSelected=True" 'False'
    if (!(Wait-Node $tab TabItem).GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern).Current.IsSelected) {throw "Tab $tab did not activate"}
}
function Test-Ribbon {
    if (!(Wait-Node '홈' TabItem).GetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern).Current.IsSelected) {throw 'Expected Home tab'}
    Select-Tab '보기'
    if ($Kind -in 'hwp','hwpx') {
        Select-Tab '입력'
        foreach ($label in '그림 크기','기호') {
            $button = Wait-Node $label
            if ($button.Cached.IsEnabled -or ![Probe]::Description($button)) {throw "Missing disabled hint for $Kind $label"}
        }
        Test-Tree "$Kind 입력"
        Select-Tab '쪽'
        $button = Wait-Node '구역 나누기'
        if ($button.Cached.IsEnabled -or ![Probe]::Description($button)) {throw "Expected $Kind section break to require a body caret"}
        foreach ($menu in '머리말','꼬리말') {
            Click-Node $menu
            $item = Wait-Node '첫 쪽 감추기'
            $toggle = $item.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern)
            if ($toggle.Current.ToggleState -ne 'Off') {throw "Unexpected $Kind $menu visibility"}
            Test-Tree "$Kind $menu"
            [Probe]::Escape($hwnd,$app.Id)
            Start-Sleep -Milliseconds 350
        }
    }
    if ($Kind -eq 'slides') {
        Select-Tab '삽입'
        Test-Tree 'Slides 삽입'
        Click-Node '표'
        $null = Wait-Node '셀 병합'
        Test-Tree 'Slides 차트·표 편집'
    }
    Select-Tab '홈'
    if ($Kind -in 'hwp','hwpx') {
        $defaults = @{ '장평'='100'; '자간'='0'; '상대 크기'='100'; '글자 위치'='0' }
        foreach ($label in $defaults.Keys) {
            $edit = Wait-Node $label Edit
            $value = $edit.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).Current.Value
            if ($edit.Cached.IsEnabled -or $edit.Cached.IsKeyboardFocusable -or $value -cne $defaults[$label]) {throw "Invalid $Kind $label '$value'"}
            Write-Host "$Kind $label ValuePattern='$value'"
        }
        $null = (Wait-Node '찾기').GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern)
    }
    if ($Kind -in 'docx','hwpx','hwp') {
        $cut = Wait-Node $(if ($Kind -eq 'docx') {'잘라내기'} else {'오려 두기'})
        if ($cut.Current.IsEnabled -or $cut.Current.IsKeyboardFocusable) {throw 'Cut available without selection'}
    }
}

function Test-Editor($Theme, $Kind, $Tile, $Title, [switch]$Compose) {
    $ws = Join-Path $PSScriptRoot ('gui-' + [guid]::NewGuid().ToString('N'))
    $null = New-Item -ItemType Directory -Path "$ws/.gui" -Force
    $workspaces.Add($ws)
    [IO.File]::WriteAllText("$ws/.gui/settings.json", (@{theme=$Theme; language='ko'} | ConvertTo-Json))
    $env:DESIGNLLM_UI_TEST_INPUT = if ($Compose) {'1'} else {$null}
    $hwnd = [IntPtr]::Zero
    $app = Start-Process -PassThru -FilePath $exe -WorkingDirectory $ws -WindowStyle Hidden -ArgumentList ('--workspace "{0}"' -f $ws) -RedirectStandardError "$ws/stderr.txt"
    try {
        [Probe]::Guard($app)
        $until = [datetime]::UtcNow.AddSeconds(25)
        do {
            Start-Sleep -Milliseconds 200
            Check-Process
            $hwnd = [Probe]::Window($app.Id,$false)
        } while ($hwnd -eq [IntPtr]::Zero -and [datetime]::UtcNow -lt $until)
        Check-Window
        Write-Host "$Theme $Kind PID $($app.Id) HWND $hwnd DESIGNLLM_UI_TEST_INPUT='$env:DESIGNLLM_UI_TEST_INPUT'"
        $scale = [Probe]::GetDpiForWindow($hwnd) / 96
        Set-Viewport 1280 800
        $null = Wait-Node '만들기'
        Test-Tree 'Home 1280x800'
        Click-Node (Split-Path $ws -Leaf)
        Test-Tree 'Home menu'
        $selected = if ($Theme -eq 'light') {'밝게'} else {'어둡게'}
        foreach ($label in '시스템','밝게','어둡게') {
            $themeNode = Wait-Node $label MenuItem
            $toggle = $themeNode.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern)
            $expected = if ($label -eq $selected) {'On'} else {'Off'}
            if (!$themeNode.Cached.IsEnabled -or !$themeNode.Cached.IsKeyboardFocusable -or
                $toggle.Current.ToggleState -ne $expected) {throw "Unexpected $Theme toggle for $label"}
        }
        if (!$Compose -and $Kind -eq 'hwpx') {
            Watch-Events {
                $other = if ($Theme -eq 'light') {'어둡게'} else {'밝게'}
                foreach ($label in $other,$selected) {
                    $mark = $stream.Count
                    Click-Node $label MenuItem
                    Wait-Announcement $mark "$label | MenuItem | ToggleState=On" 'Off'
                }
            }
        }
        [Probe]::Escape($hwnd,$app.Id)
        Start-Sleep -Milliseconds 350

        Click-Node $Tile
        if ($Kind -in 'hwpx','hwp') {Click-Node "한글 ($($Kind.ToUpperInvariant()))"}
        Click-Node '만들기'
        $null = Wait-Node $Title
        $null = Wait-Node '보기' TabItem
        Start-Sleep -Milliseconds 900
        Test-Tree "$Title 1280x800"
        Watch-Events {Test-Ribbon}
        if ($Kind -eq 'docx' -and !$Compose) {
            Click-Node '삽입' TabItem
            Click-Node '표'
            Click-Node '표 삽입'
            $null = Wait-Node '취소'
            [Probe]::Escape($hwnd,$app.Id)
            Start-Sleep -Milliseconds 550
            if ((Read-Tree).Cached.Name -contains '취소') {throw 'Table dialog still open'}
            Write-Host 'Table dimensions dismissed via Escape'
            Click-Node '홈' TabItem
        }
        if ($Kind -in 'docx','hwpx','hwp') {
            Watch-Events {
                # Reopen an empty Find for each path so no input or event can carry over.
                if (!$Compose -and $Kind -eq 'hwpx') {
                    Test-Input 'IMM32'
                    Test-Input 'WM_IME_CHAR'
                    Test-Input 'WM_CHAR'
                }
                Test-Input
            }
        }
        if ($Kind -eq 'docx' -and !$Compose) {Test-SaveAs}
        if ($Kind -in 'hwp','hwpx' -and !$Compose) {
            [Probe]::Shortcut($hwnd,$app.Id,65,0x1e,$false) # Ctrl+A, select the blank paragraph
            Start-Sleep -Milliseconds 450
            [Probe]::Shortcut($hwnd,$app.Id,121,0x44,$false) # Ctrl+F10
            $null = Wait-Node '※' Button -Focused
            $null = Wait-Node '☎'
            Test-Tree "$Kind Ctrl+F10"
            [Probe]::Escape($hwnd,$app.Id)
            Start-Sleep -Milliseconds 350
            Click-Node '홈' TabItem
            Set-Viewport 1800 800
            Click-Node '문단 간격·첫 줄'
            $null = Wait-Node '왼쪽 여백 넣기'
            $null = Wait-Node '오른쪽 여백 넣기'
            Test-Tree "$Kind 문단 여백"
            [Probe]::Escape($hwnd,$app.Id)
            Start-Sleep -Milliseconds 350
        }
        Set-Viewport 800 560
        $null = Wait-Node '보기' TabItem
        Test-Tree "$Title 800x560"
        Click-Node '홈'
        $null=Wait-Node '프로젝트' TabItem
        Test-Tree 'Home 800x560'
        $until = [datetime]::UtcNow.AddSeconds(10)
        do {
            # The project and tile share a name. Only the project exposes Invoke.
            $item = @(Read-Tree | Where-Object {
                $_.Cached.Name -eq $Tile -and $_.Cached.ControlType -eq [Windows.Automation.ControlType]::Button -and
                    $_.GetCachedPropertyValue([Windows.Automation.AutomationElement]::IsInvokePatternAvailableProperty)
            })
            Start-Sleep -Milliseconds 180
        } while (!$item.Count -and [datetime]::UtcNow -lt $until)
        if ($item.Count -ne 1) { throw "Missing project '$Tile' in $((Read-Tree).Cached.Name -join ', ')" }
        $item[0].GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
        $null = Wait-Node '보기' TabItem
        $null = Wait-Node $Title
        Write-Host "Reopened $Theme $Title PID $($app.Id)"
    } finally {
        if (!$app.HasExited) {
            try {
                if ($hwnd -ne [IntPtr]::Zero) { [Probe]::Close($hwnd,$app.Id) }
            } finally {
                if (!$app.WaitForExit(6000) -and !$app.HasExited) { $app.Kill(); $null = $app.WaitForExit(3000); throw 'GUI close timeout' }
            }
        }
    }
    if ($app.ExitCode -or (Select-String -LiteralPath "$ws/stderr.txt" -Pattern 'panicked|fatal error')) {throw "Shutdown failure $(Get-Content "$ws/stderr.txt" -Raw -Encoding utf8)"}
}

$announcements = [Collections.Generic.List[object]]::new()
$workspaces = New-Object 'Collections.Generic.List[string]'
try {
    foreach ($style in 'light','dark') {
        Test-Editor $style docx '문서' '문서.docx'
        Test-Editor $style hwpx '문서' '문서.hwpx'
        Test-Editor $style hwp '문서' '문서.hwp'
        Test-Editor $style canvas '빈 화면' '빈 화면'
        Test-Editor $style slides '슬라이드' '슬라이드.pptx'
        Test-Editor $style web '웹 코드' '웹 코드'
    }
    Show-Announcements 'normal' $announcements
    $normalCount = $announcements.Count
    Test-Editor light docx '문서' '문서.docx' -Compose
    Test-Editor dark hwpx '문서' '문서.hwpx' -Compose
    Show-Announcements 'ui.input' $announcements.GetRange($normalCount,$announcements.Count-$normalCount)
    Write-Host "Total UIA events=$($announcements.Count) unnamed=0"
} finally {
    try {
        [Probe]::Drain()
        Write-Host 'Probe processes remaining=0'
    } finally {
        $failures = @()
        foreach ($ws in $workspaces) {
            $until = [datetime]::UtcNow.AddSeconds(4)
            while (Test-Path -LiteralPath $ws) {
                try {
                    $dir = Get-Item -LiteralPath $ws
                    if ($dir.Parent.FullName -ne $PSScriptRoot -or $dir.Name -notmatch '^gui-[a-f0-9]{32}$') {throw "Unexpected workspace $ws"}
                    Remove-Item -LiteralPath $dir.FullName -Recurse -Force
                } catch {
                    if ([datetime]::UtcNow -ge $until) {$failures += "$ws $_"; break}
                    Start-Sleep -Milliseconds 200
                }
            }
        }
        if ($failures.Count) {throw "Cleanup failed $failures"}
        Write-Host "Removed $($workspaces.Count) temporary workspaces"
    }
}
