# Uses Fynder with a real keyboard and mouse: launcher, Explorer bar, dialogs, tray. It types, clicks and
# closes windows, so it is for a throwaway machine only: GitHub's runner, or a virtual machine with -Force.
# The program must be built with the feature live-input, or it ignores the keys sent here:
#   cargo build --release -p fynder --features live-input
#   .\scripts\test-live.ps1 -Exe target\release\fynder.exe [-Group launcher] [-Scenario names] [-Out live] [-Force]
# Every scenario runs in a process of its own with a fresh Fynder, and is ended when it takes too long.
# Writes log.txt and a picture for every step to the folder -Out. Ends with 1 if a check failed.
param(
    [string]$Exe = 'target\release\fynder.exe',
    [string]$Out = 'live',
    [ValidateSet('', 'launcher', 'bar', 'dialogs', 'windows', 'places')][string]$Group = '',
    [string]$Scenario = '',
    [switch]$Child,
    [switch]$Force
)

$ErrorActionPreference = 'Stop'
if (-not ($env:GITHUB_ACTIONS -or $Force)) {
    throw 'This takes over keyboard, mouse and windows of this computer. Use a virtual machine and add -Force.'
}
$groups = [ordered]@{
    launcher = 'open', 'reveal', 'keys', 'actions'
    bar = 'folder', 'elsewhere', 'thispc', 'desktop'
    dialogs = 'dialog-open', 'dialog-old', 'dialog-save', 'dialog-template'
    windows = 'deep', 'settings', 'tray'
    places = 'places-launcher', 'places-bar', 'places-dialog', 'pinyin', 'filter'
}
$secondsEach = 90
$Exe = (Resolve-Path $Exe).Path
$Out = (New-Item -ItemType Directory -Force $Out).FullName
Add-Type -AssemblyName System.Drawing, System.Windows.Forms, UIAutomationClient, UIAutomationTypes
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public class Win {
    public IntPtr Handle;
    public string Class, Title;
    public int Left, Top, Right, Bottom;
    public int Width { get { return Right - Left; } }
    public override string ToString() { return Class + " \"" + Title + "\" " + Left + "," + Top + " " + Width + "x" + (Bottom - Top); }
}

public static class Desk {
    [StructLayout(LayoutKind.Sequential)] struct MouseInput { public int X, Y; public uint Data, Flags, Time; public UIntPtr Extra; }
    [StructLayout(LayoutKind.Sequential)] struct KeyInput { public ushort Vk, Scan; public uint Flags, Time; public UIntPtr Extra; }
    [StructLayout(LayoutKind.Explicit)] struct Union { [FieldOffset(0)] public MouseInput Mouse; [FieldOffset(0)] public KeyInput Key; }
    [StructLayout(LayoutKind.Sequential)] struct Input { public uint Type; public Union Data; }
    [StructLayout(LayoutKind.Sequential)] struct Rect { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] struct GuiInfo { public int Size, Flags; public IntPtr Active, Focus, Capture, Menu, Move, Caret; public Rect R; }
    delegate bool Each(IntPtr window, IntPtr data);
    [DllImport("user32.dll")] static extern uint SendInput(uint count, Input[] inputs, int size);
    [DllImport("user32.dll")] static extern uint MapVirtualKey(uint code, uint type);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern short VkKeyScan(char c);
    [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] static extern bool EnumWindows(Each each, IntPtr data);
    [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr parent, Each each, IntPtr data);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out int process);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr window, StringBuilder name, int size);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll")] static extern bool GetGUIThreadInfo(uint thread, ref GuiInfo info);
    [DllImport("user32.dll")] static extern IntPtr GetParent(IntPtr window);
    [DllImport("user32.dll")] static extern int GetDlgCtrlID(IntPtr window);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr SendMessageTimeout(IntPtr window, uint message, IntPtr w, StringBuilder l, uint flags, uint time, out IntPtr result);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr window, uint message, IntPtr w, IntPtr l);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr window, int attribute, out int value, int size);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr window, int attribute, out Rect value, int size);

    static void Send(Input input) { SendInput(1, new[] { input }, Marshal.SizeOf(typeof(Input))); }
    // With scan codes, as a keyboard sends them: programs look at both.
    public static void Key(ushort vk, bool up) {
        // Ctrl+C in the console of GitHub's agent would end the whole run.
        if (!up && Intruder()) throw new InvalidOperationException("keys would go to " + Front());
        uint scan = MapVirtualKey(vk, 4);
        var input = new Input { Type = 1 };
        input.Data.Key.Vk = vk;
        input.Data.Key.Scan = (ushort)(scan & 0xFF);
        input.Data.Key.Flags = ((scan & 0xFF00) != 0 ? 1u : 0u) | (up ? 2u : 0u);
        Send(input);
    }
    public static void Tap(ushort vk) { Key(vk, false); Thread.Sleep(15); Key(vk, true); }
    public static void Chord(ushort[] mods, ushort vk) {
        foreach (var m in mods) { Key(m, false); Thread.Sleep(15); }
        Tap(vk);
        Thread.Sleep(15);
        Array.Reverse(mods);
        foreach (var m in mods) Key(m, true);
    }
    public static void Type(string text, int pause) {
        foreach (char c in text) {
            short code = VkKeyScan(c);
            bool shift = (code & 0x100) != 0;
            if (shift) Key(0xA0, false);
            Key((ushort)(code & 0xFF), false);
            Thread.Sleep(pause);
            Key((ushort)(code & 0xFF), true);
            if (shift) Key(0xA0, true);
            Thread.Sleep(pause);
        }
    }
    public static void Click(int x, int y, bool right) {
        SetCursorPos(x, y);
        Thread.Sleep(80);
        foreach (uint flag in right ? new uint[] { 8, 16 } : new uint[] { 2, 4 }) {
            var input = new Input { Type = 0 };
            input.Data.Mouse.Flags = flag;
            Send(input);
            Thread.Sleep(40);
        }
    }
    static string ClassOf(IntPtr window) {
        var name = new StringBuilder(256);
        GetClassName(window, name, name.Capacity);
        return name.ToString();
    }
    static string Text(IntPtr window) {
        var text = new StringBuilder(1024);
        IntPtr done;
        SendMessageTimeout(window, 0x0D, (IntPtr)text.Capacity, text, 2, 500, out done);
        return text.ToString();
    }
    static Win Describe(IntPtr window) {
        Rect r;
        if (DwmGetWindowAttribute(window, 9, out r, 16) != 0) GetWindowRect(window, out r);
        return new Win { Handle = window, Class = ClassOf(window), Title = Text(window), Left = r.Left, Top = r.Top, Right = r.Right, Bottom = r.Bottom };
    }
    // Windows that can be seen. Cloaked ones are there but invisible. 0: of all processes.
    public static Win[] Seen(int process) {
        var found = new List<Win>();
        EnumWindows((window, data) => {
            int owner, cloaked;
            GetWindowThreadProcessId(window, out owner);
            if ((process != 0 && owner != process) || !IsWindowVisible(window)) return true;
            if (DwmGetWindowAttribute(window, 14, out cloaked, 4) == 0 && cloaked != 0) return true;
            if (ClassOf(window) != "Winit Thread Event Target") found.Add(Describe(window));
            return true;
        }, IntPtr.Zero);
        return found.ToArray();
    }
    // Also windows that are never shown.
    public static bool Has(int process, string cls) {
        bool found = false;
        EnumWindows((window, data) => {
            int owner;
            GetWindowThreadProcessId(window, out owner);
            found = found || (owner == process && ClassOf(window).StartsWith(cls));
            return !found;
        }, IntPtr.Zero);
        return found;
    }
    // Windows of the runner that must not get keys. They belong to the system, so the hook sees none either.
    public static bool Intruder() {
        var front = Front();
        return front.Class == "CASCADIA_HOSTING_WINDOW_CLASS" || front.Class == "ConsoleWindowClass"
            || front.Class == "PseudoConsoleWindow" || (front.Class == "#32770" && front.Title == "System Properties");
    }
    public static Win Front() { return Describe(GetForegroundWindow()); }
    public static bool ToFront(IntPtr window) {
        // The one who sent the last input may change the foreground.
        Send(new Input { Type = 0 });
        for (int i = 0; i < 20 && GetForegroundWindow() != window; i++) { SetForegroundWindow(window); Thread.Sleep(50); }
        return GetForegroundWindow() == window;
    }
    public static string Focus() {
        int process;
        var info = new GuiInfo { Size = Marshal.SizeOf(typeof(GuiInfo)) };
        if (!GetGUIThreadInfo(GetWindowThreadProcessId(GetForegroundWindow(), out process), ref info)) return "";
        return ClassOf(info.Focus) + " in " + ClassOf(GetParent(info.Focus));
    }
    public static Win Child(IntPtr top, string cls, string parent, int id) {
        Win found = null;
        EnumChildWindows(top, (window, data) => {
            if (ClassOf(window) != cls || !IsWindowVisible(window)) return true;
            if (parent != "" && ClassOf(GetParent(window)) != parent) return true;
            if (id != 0 && GetDlgCtrlID(window) != id) return true;
            Rect r;
            GetWindowRect(window, out r);
            found = Describe(window);
            found.Left = r.Left; found.Top = r.Top; found.Right = r.Right; found.Bottom = r.Bottom;
            return false;
        }, IntPtr.Zero);
        return found;
    }
    public static void Close(IntPtr window) { PostMessage(window, 0x10, IntPtr.Zero, IntPtr.Zero); }
}
'@

# ---- log and pictures ---------------------------------------------------------------------------------
$log = Join-Path $Out 'log.txt'
$script:number = 0
$script:failed = 0
$script:dialogs = @()

function Say([string]$Text) {
    $Text | Out-Host
    Add-Content $log $Text -Encoding utf8
}
function Shot([string]$Name) {
    $script:number++
    $area = [Windows.Forms.SystemInformation]::VirtualScreen
    $image = New-Object Drawing.Bitmap $area.Width, $area.Height
    $g = [Drawing.Graphics]::FromImage($image)
    $name = $Name -replace '[^A-Za-z0-9]+', '-'
    $file = '{0}-{1:d2}-{2}.png' -f $Scenario, $script:number, $name.Substring(0, [Math]::Min(50, $name.Length))
    try {
        $g.CopyFromScreen($area.Location, [Drawing.Point]::Empty, $area.Size)
        $image.Save((Join-Path $Out $file), [Drawing.Imaging.ImageFormat]::Png)
        Say "        picture $file"
    } catch { Say "        no picture: $_" } finally { $g.Dispose(); $image.Dispose() }
}
# One check. The picture is taken after it.
function Check([string]$What, $Ok, [string]$Seen = '') {
    if ($Ok) { Say "PASS    $What" } else {
        $script:failed++
        Say "FAIL    $What"
        if ($env:GITHUB_ACTIONS) { "::error::$Scenario FAIL $What | $Seen" | Out-Host }
        Say "        front: $([Desk]::Front()), focus: $([Desk]::Focus())"
    }
    if ($Seen) { Say "        $Seen" }
    Shot $What
}
function Wait-Until([double]$Seconds, [scriptblock]$Test) {
    $end = (Get-Date).AddSeconds($Seconds)
    do {
        $value = & $Test
        if ($value) { return $value }
        Start-Sleep -Milliseconds 100
    } while ((Get-Date) -lt $end)
    return $null
}
function Pause-For([int]$Milliseconds) { Start-Sleep -Milliseconds $Milliseconds }

# The part that runs every scenario in its own process.
if (-not $Child) {
    $names = if ($Scenario) { $Scenario -split ',' } elseif ($Group) { $groups[$Group] } else { $groups.Values | ForEach-Object { $_ } }
    $bad = @()
    foreach ($Scenario in $names) {
        Say ''
        Say "=== $Scenario"
        $arguments = '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"", '-Child', '-Force',
            '-Scenario', $Scenario, '-Exe', "`"$Exe`"", '-Out', "`"$Out`""
        $p = Start-Process (Get-Process -Id $PID).Path -ArgumentList $arguments -PassThru -NoNewWindow
        $null = $p.Handle
        if (-not $p.WaitForExit($secondsEach * 1000)) {
            Check "$Scenario ends within $secondsEach s" $false 'was ended, the log shows how far it came'
            taskkill.exe /PID $p.Id /T /F | Out-Null
            $bad += $Scenario
        } elseif ($p.ExitCode -ne 0) { $bad += $Scenario }
    }
    Say ''
    Say "$(@(Select-String -Path $log -Pattern '^PASS').Count) checks passed, $(@(Select-String -Path $log -Pattern '^FAIL').Count) failed. Scenarios that failed: $(if ($bad) { $bad -join ', ' } else { 'none' })"
    exit [int]($bad.Count -gt 0)
}

# ---- keys ---------------------------------------------------------------------------------------------
$vk = @{ Enter = 0x0D; Esc = 0x1B; Tab = 0x09; Right = 0x27; Left = 0x25; Down = 0x28; Up = 0x26; F2 = 0x71; Backspace = 0x08
    Ctrl = 0xA2; Alt = 0xA4; Shift = 0xA0; Comma = 0xBC }
# A window of our own that may get stray keys.
function Use-Stage { if (-not [Desk]::ToFront($stage)) { Say "        the stage is not in front, but $([Desk]::Front())" } }
function Avoid-Intruder {
    if ([Desk]::Intruder()) {
        Say "        in the way: $([Desk]::Front())"
        Use-Stage
        Pause-For 300
    }
}
function Press([string]$Keys) {
    Avoid-Intruder
    $parts = $Keys -split '\+'
    $codes = @($parts | ForEach-Object { if ($vk.ContainsKey($_)) { $vk[$_] } else { [int][char]$_.ToUpper() } })
    [uint16[]]$mods = @($codes | Select-Object -SkipLast 1)
    if ($mods) { [Desk]::Chord($mods, $codes[-1]) } else { [Desk]::Tap($codes[-1]) }
    Pause-For 60
}
function Write-Keys([string]$Text, [int]$Pause = 25) { Avoid-Intruder; [Desk]::Type($Text, $Pause) }
function Double-Ctrl {
    Avoid-Intruder
    $before = "$([Desk]::Seen($fynder.Id))"
    foreach ($try in 1..3) {
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $times = foreach ($i in 1, 2) {
            [Desk]::Key(0xA2, $false); Pause-For 40; $clock.ElapsedMilliseconds
            [Desk]::Key(0xA2, $true); Pause-For 80; $clock.ElapsedMilliseconds
        }
        # A tap may take 300 ms and the pause 350 ms. A busy machine can make this script slower than that.
        if ($times[0] -lt 250 -and $times[2] - $times[0] -lt 300 -and $times[3] - $times[1] -lt 300) { return }
        Say "        taps too slow, ms: $times"
        Pause-For 700
        if ("$([Desk]::Seen($fynder.Id))" -ne $before) { return }
    }
}

# ---- Fynder -------------------------------------------------------------------------------------------
# launcher, bar, deep or settings, if it can be seen.
function Get-Panel([string]$Which) {
    foreach ($w in [Desk]::Seen($fynder.Id)) {
        $kind = if ($w.Title -eq 'Fynder settings') { 'settings' }
        elseif ($w.Class -eq '#32768') { 'menu' }
        elseif ($w.Width -lt 500) { 'bar' }
        elseif ($w.Width -lt 700) { 'launcher' }
        else { 'deep' }
        if ($kind -eq $Which) { return $w }
    }
}
function Wait-Panel([string]$Which, [double]$Seconds = 4) { Wait-Until $Seconds { Get-Panel $Which } }
function Wait-NoPanel([string]$Which, [double]$Seconds = 4) { Wait-Until $Seconds { -not (Get-Panel $Which) } }
function Has-Keyboard($Panel) { $Panel -and (Wait-Until 2 { [Desk]::Front().Handle -eq $Panel.Handle }) }

$ui = [Windows.Automation.AutomationElement]
function Find-Elements($Root, [string]$Type) {
    $kind = [Windows.Automation.ControlType]::$Type
    $is = New-Object Windows.Automation.PropertyCondition $ui::ControlTypeProperty, $kind
    @($Root.FindAll([Windows.Automation.TreeScope]::Descendants, $is))
}
# What a screen reader gets: the text field, the rows and the selected row with its path.
function Read-Panel($Panel) {
    $r = [pscustomobject]@{ Query = $null; Rows = @(); Selected = ''; Texts = @() }
    try {
        $root = $ui::FromHandle($Panel.Handle)
        $edit = Find-Elements $root 'Edit' | Select-Object -First 1
        if ($edit) { $r.Query = $edit.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).Current.Value }
        $r.Rows = @(Find-Elements $root 'ListItem' | ForEach-Object { $_.Current.Name })
        $r.Texts = @(Find-Elements $root 'Text' | ForEach-Object { $_.Current.Name } | Where-Object { $_ })
        $r.Selected = [string]($r.Texts | Where-Object { $_ -match ', \d+ of \d+$' } | Select-Object -Last 1)
    } catch { Say "        reading the window: $_" }
    $r
}
function Show-Read($r) { "query '$($r.Query)', selected '$($r.Selected)', rows: $(($r.Rows | Select-Object -First 8) -join ' | ')" }
# Waits until the selected row matches.
function Wait-Selected([string]$Which, [string]$Like, [double]$Seconds = 5) {
    $end = (Get-Date).AddSeconds($Seconds)
    do {
        $panel = Get-Panel $Which
        $r = if ($panel) { Read-Panel $panel } else { [pscustomobject]@{ Query = $null; Rows = @(); Selected = ''; Texts = @() } }
        if ($r.Selected -like $Like) { break }
        Pause-For 150
    } while ((Get-Date) -lt $end)
    $r
}
function Open-Launcher {
    if (-not (Get-Panel 'launcher')) { Double-Ctrl }
    $w = Wait-Panel 'launcher'
    if (-not (Has-Keyboard $w)) { throw 'the launcher did not open' }
    Pause-For 200
}

# ---- other windows ------------------------------------------------------------------------------------
$shell = New-Object -ComObject Shell.Application
function Get-Explorer([string]$Folder) {
    foreach ($w in @($shell.Windows())) {
        try { if ($w.Document.Folder.Self.Path -eq $Folder) { return $w } } catch { }
    }
}
# A window on this folder with the keyboard in its file list and nothing selected.
function Open-Explorer([string]$Folder) {
    if (-not (Get-Explorer $Folder)) { Start-Process explorer.exe $Folder }
    $w = Wait-Until 20 { Get-Explorer $Folder }
    if (-not $w) { throw "Explorer did not open $Folder" }
    Pause-For 1500
    Focus-List ([IntPtr]$w.HWND)
    $w
}
function Focus-List([IntPtr]$Top) {
    if (-not [Desk]::ToFront($Top)) { Say "        could not bring the window to the front: $([Desk]::Front())" }
    $view = Wait-Until 5 { [Desk]::Child($Top, 'SHELLDLL_DefView', '', 0) }
    if (-not $view) { throw 'no file list' }
    # Below the last file there is nothing.
    [Desk]::Click([int](($view.Left + $view.Right) / 2), $view.Bottom - 30, $false)
    Pause-For 400
    Say "        focus: $([Desk]::Focus())"
}
function Wait-Window([string]$Like, [double]$Seconds = 10) {
    Wait-Until $Seconds { [Desk]::Seen(0) | Where-Object { $_.Title -like $Like -and $_.Class -notin 'CabinetWClass', '#32770' } | Select-Object -First 1 }
}
function Close-Editors { Get-Process notepad -ErrorAction SilentlyContinue | Stop-Process -Force }
function Clear-Desk {
    Close-Editors
    foreach ($d in $script:dialogs) { if (-not $d.HasExited) { $d.Kill() } }
    $script:dialogs = @()
    foreach ($w in @($shell.Windows())) { try { $w.Quit() } catch { } }
    if ($fynder) {
        foreach ($w in 'launcher', 'bar', 'menu') {
            for ($i = 0; $i -lt 4 -and (Get-Panel $w); $i++) { Press 'Esc'; Pause-For 200 }
        }
        foreach ($w in 'deep', 'settings') { $p = Get-Panel $w; if ($p) { [Desk]::Close($p.Handle) } }
    }
    Pause-For 700
}

$dialogScript = Join-Path $Out 'dialog.ps1'
@'
param([string]$Kind, [string]$Folder, [string]$Answer)
Add-Type -AssemblyName System.Windows.Forms
Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices;
public static class Old {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct Ofn {
        public int Size; public IntPtr Owner, Instance; public string Filter, Custom; public int MaxCustom, Index;
        public IntPtr File; public int MaxFile; public string Title; public int MaxTitle; public string Folder, Caption;
        public int Flags; public short Offset, Extension; public string DefExt; public IntPtr Data, Hook; public string Template;
        public IntPtr Reserved; public int Reserved2, FlagsEx; }
    [DllImport("comdlg32.dll", CharSet = CharSet.Unicode)] static extern bool GetOpenFileNameW(ref Ofn o);
    public static string Open(string folder) {
        var o = new Ofn(); o.Size = Marshal.SizeOf(typeof(Ofn)); o.Folder = folder; o.Caption = "live-old"; o.Filter = "All\0*.*\0";
        o.File = Marshal.AllocHGlobal(2048); Marshal.WriteInt16(o.File, 0); o.MaxFile = 1024; o.Flags = 0x80000;
        return GetOpenFileNameW(ref o) ? Marshal.PtrToStringUni(o.File) : ""; } }
"@
if ($Kind -eq 'old') { $name = [Old]::Open($Folder) } else {
    $d = if ($Kind -eq 'save') { New-Object Windows.Forms.SaveFileDialog } else { New-Object Windows.Forms.OpenFileDialog }
    $d.InitialDirectory = $Folder
    $d.Title = "live-$Kind"
    if ($Kind -eq 'save') { $d.FileName = 'my draft.txt' }
    if ($Kind -eq 'template') { $d.AutoUpgradeEnabled = $false }
    $name = if ($d.ShowDialog() -eq 'OK') { $d.FileName } else { '' }
}
Set-Content $Answer $name -Encoding utf8
'@ | Set-Content $dialogScript -Encoding utf8
function Open-Dialog([string]$Kind, [string]$Folder) {
    $answer = Join-Path $Out "answer-$Kind.txt"
    Remove-Item $answer -ErrorAction SilentlyContinue
    $p = Start-Process powershell.exe -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile', '-STA', '-ExecutionPolicy', 'Bypass',
        '-File', "`"$dialogScript`"", $Kind, $Folder, "`"$answer`""
    $script:dialogs += $p
    $w = Wait-Until 30 { [Desk]::Seen($p.Id) | Where-Object Title -EQ "live-$Kind" | Select-Object -First 1 }
    if (-not $w) { throw "the $Kind dialog did not open" }
    Pause-For 1200
    if (-not [Desk]::ToFront($w.Handle)) { Say '        the dialog is not in front' }
    Pause-For 800
    [pscustomobject]@{ Handle = $w.Handle; Answer = $answer; Kind = $Kind }
}
function Get-DialogFolder($Dialog) {
    $crumb = [Desk]::Child($Dialog.Handle, 'ToolbarWindow32', 'Breadcrumb Parent', 0)
    if ($crumb) { $crumb.Title -replace '^[^:]*: ', '' }
}
function Get-DialogName($Dialog) {
    $edit = [Desk]::Child($Dialog.Handle, 'Edit', 'ComboBox', $(if ($Dialog.Kind -eq 'save') { 0x3E9 } else { 0x47C }))
    if ($edit) { $edit.Title }
}

# ---- preparation --------------------------------------------------------------------------------------
$tree = 'C:\FynderLive'
$files = 'Apples\aardvark.txt', 'Apples\kumquat.txt', 'Apples\zebra.txt', 'Berries\aardvark.txt', 'Berries\kumquat.txt',
    'Berries\durianfruit one.txt', 'Berries\durianfruit two.txt', 'Berries\Lycheebox\inside lychee.txt', 'quokkanote.txt',
    'Apples\tamarind.lvl', 'Apples\tamarind.txt', 'Berries\tamarind.lvl'
# Bei jing shui guo, "Beijing fruit". As codes, so that Windows PowerShell reads this file right.
$chinese = -join [char[]](0x5317, 0x4EAC, 0x6C34, 0x679C)
$files += "Berries\$chinese.txt"
if (Test-Path $tree) { Remove-Item $tree -Recurse -Force }
foreach ($f in $files) {
    $path = Join-Path $tree $f
    New-Item -ItemType Directory -Force (Split-Path $path) | Out-Null
    Set-Content $path "This is $f"
}
$apples = "$tree\Apples"
$berries = "$tree\Berries"
$data = Join-Path $env:TEMP "fynder-live-$Scenario"
if (Test-Path $data) { Remove-Item $data -Recurse -Force }
New-Item -ItemType Directory $data | Out-Null
$env:FYNDER_DATA = $data
# Only the test folder: a first index of the whole runner takes too long. The folder is on the system
# drive, which is not indexed by default, so that drive is switched on here, and the personal folders and
# the folders the user stays in are left out.
$others = @([IO.DriveInfo]::GetDrives() | Where-Object { $_.IsReady } | ForEach-Object {
        Get-ChildItem $_.RootDirectory.FullName -Directory -Force -ErrorAction SilentlyContinue | ForEach-Object FullName
    } | Where-Object { $_ -ne $tree })
$filters = @(
    @{ keyword = 'livelog'; exts = @('lvl'); dirs = $null; folders = @() }
    @{ keyword = 'applelog'; exts = @('lvl'); dirs = $null; folders = @($apples) }
)
@{ version = 1; index = @{ system_drive = $true; personal_folders = @{ downloads = $false; desktop = $false; documents = $false; pictures = $false; music = $false; videos = $false }; visited_folders = $false; exclusions = @{ paths = $others; names = @() } }; search = @{ custom_filters = $filters } } | ConvertTo-Json -Depth 5 |
    ForEach-Object { [IO.File]::WriteAllText("$data\settings.json", $_) }

Get-Process fynder, ServerManager, notepad -ErrorAction SilentlyContinue | Stop-Process -Force
if (-not (Test-Path (Join-Path $Out 'machine.txt'))) {
    try { Set-DisplayResolution -Width 1600 -Height 900 -Force | Out-Null } catch { Say "resolution stays: $_" }
    $os = Get-CimInstance Win32_OperatingSystem
    $line = "$($os.Caption) $($os.Version), screen $([Windows.Forms.SystemInformation]::VirtualScreen.Size), PowerShell $($PSVersionTable.PSVersion)"
    Set-Content (Join-Path $Out 'machine.txt') $line
    Say $line
    [Desk]::Seen(0) | ForEach-Object { Say "        window $_" }
}
$fynder = $null
Clear-Desk
$shell.MinimizeAll()
Pause-For 1000
$form = 'Add-Type -AssemblyName System.Windows.Forms; $f = New-Object Windows.Forms.Form; $f.Text = "live-stage"; $f.StartPosition = "Manual"; $f.Left = 40; $f.Top = 560; $t = New-Object Windows.Forms.TextBox; $t.Dock = "Top"; $f.Controls.Add($t); [void]$f.ShowDialog()'
$stageProcess = Start-Process powershell.exe -PassThru -NoNewWindow -ArgumentList '-NoProfile', '-STA', '-EncodedCommand', ([Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($form)))
$stage = (Wait-Until 20 { [Desk]::Seen($stageProcess.Id) | Where-Object Title -EQ 'live-stage' }).Handle
if (-not $stage) { throw 'no stage window' }
Use-Stage
Shot 'before'
$fynder = Start-Process $Exe -ArgumentList '--background' -PassThru -RedirectStandardError (Join-Path $Out "$Scenario-stderr.txt")
$null = $fynder.Handle
# The first start on a fresh machine can take long, until it is scanned for malware.
$clock = [Diagnostics.Stopwatch]::StartNew()
$ready = Wait-Until 60 { $fynder.HasExited -or [Desk]::Has($fynder.Id, 'FynderInput-') }
Say "        ready for keys after $($clock.ElapsedMilliseconds) ms$(if (-not $ready) { ': NOT READY' })"
Pause-For 5000

# ---- scenarios ----------------------------------------------------------------------------------------
function Test-Open {
    Check 'starts in the background without a window' (-not $fynder.HasExited -and @([Desk]::Seen($fynder.Id)).Count -eq 0) "$([Desk]::Seen($fynder.Id))"

    [Desk]::Key(0xA2, $false); Pause-For 40; [Desk]::Key(0xA2, $true); Pause-For 40
    Write-Keys 'x'
    Pause-For 20
    [Desk]::Key(0xA2, $false); Pause-For 40; [Desk]::Key(0xA2, $true)
    Pause-For 900
    Check 'Ctrl, a letter, Ctrl opens nothing' (-not (Get-Panel 'launcher'))
    Press 'Ctrl+C'; Press 'Ctrl+C'
    Pause-For 900
    Check 'Ctrl+C twice opens nothing' (-not (Get-Panel 'launcher'))

    Double-Ctrl
    $w = Wait-Panel 'launcher'
    Check 'double Ctrl shows the launcher' $w "$w"
    Check 'launcher has the keyboard' (Has-Keyboard $w)
    Press 'Esc'
    Check 'Esc hides it' (Wait-NoPanel 'launcher')

    Open-Launcher
    Write-Keys 'quokkanote'
    $r = Wait-Selected 'launcher' 'quokkanote.txt*'
    Check 'typing a name finds the file' ($r.Query -eq 'quokkanote' -and $r.Selected -like 'quokkanote.txt*') (Show-Read $r)
    Press 'Enter'
    $editor = Wait-Window 'quokkanote*'
    Check 'Enter opens the file' $editor "$editor"
    Check 'launcher hides' (Wait-NoPanel 'launcher')
    Pause-For 1500
    Check 'the opened program has the keyboard' ([Desk]::Front().Title -like 'quokkanote*') "$([Desk]::Front())"
    Double-Ctrl
    [void](Wait-Panel 'launcher')
    Press 'Esc'
    $gone = Wait-NoPanel 'launcher'
    Check 'Esc gives the keyboard back to the editor' ($gone -and (Wait-Until 2 { [Desk]::Front().Title -like 'quokkanote*' })) "$([Desk]::Front())"
    Double-Ctrl
    [Desk]::Type('quokka', 4)
    $r = Wait-Selected 'launcher' 'quokkanote.txt*' 4
    Say "        typed at once after double Ctrl, for information: $(Show-Read $r)"
}

function Test-Reveal {
    Open-Launcher
    Write-Keys 'inside lychee'
    $r = Wait-Selected 'launcher' 'inside lychee.txt*'
    Check 'finds the file' ($r.Selected -like 'inside lychee.txt*') (Show-Read $r)
    Press 'Shift+Enter'
    $w = Wait-Until 15 { Get-Explorer "$berries\Lycheebox" }
    Check 'Shift+Enter opens its folder in Explorer' $w
    $names = Wait-Until 5 { @($w.Document.SelectedItems() | ForEach-Object { $_.Path }) }
    Check 'the file is selected' ($names -contains "$berries\Lycheebox\inside lychee.txt") "selected: $names"
    Check 'Explorer is in front, launcher is gone' ([Desk]::Front().Class -eq 'CabinetWClass' -and -not (Get-Panel 'launcher'))
}

function Test-Folder {
    $w = Open-Explorer $apples
    $top = [IntPtr]$w.HWND
    $first = $w.Document.Folder.Items() | Where-Object { $_.Path -like '*aardvark*' }
    $w.Document.SelectItem($first, 1 -bor 4 -bor 8 -bor 16)
    Pause-For 300
    [Desk]::Type('kumquat', 5)
    $bar = Wait-Panel 'bar'
    Check 'typing in the file list shows the bar' $bar "$bar"
    $r = Wait-Selected 'bar' 'kumquat.txt*'
    $frame = [Desk]::Seen(0) | Where-Object Handle -EQ $top
    Check 'at the bottom right of the window' ([Math]::Abs($frame.Right - $bar.Right) -lt 30 -and [Math]::Abs($frame.Bottom - $bar.Bottom) -lt 30) "window $frame, bar $bar"
    Check 'has every letter, also when typed fast' ($r.Query -eq 'kumquat') (Show-Read $r)
    Check 'the file of this folder comes first' ($r.Selected -like 'kumquat.txt*Apples*, 1 of*') (Show-Read $r)
    Check 'bar has the keyboard' (Has-Keyboard $bar)
    Check 'the Explorer list did not move' ($w.Document.FocusedItem.Path -like '*aardvark.txt' -and $w.Document.SelectedItems().Count -eq 1) "focused: $($w.Document.FocusedItem.Path)"
    Press 'Down'
    $r = Wait-Selected 'bar' '*, 2 of*'
    Check 'arrow down moves' ($r.Selected -like 'kumquat.txt*Berries*, 2 of*') (Show-Read $r)
    Press 'Up'
    $r = Wait-Selected 'bar' '*, 1 of*'
    Check 'arrow up moves back' ($r.Selected -like '*, 1 of*') (Show-Read $r)
    Press 'Esc'
    Check 'Esc closes and Explorer has the keyboard' ((Wait-NoPanel 'bar') -and (Wait-Until 2 { [Desk]::Front().Handle -eq $top }))
    Pause-For 300
    Write-Keys 'zeb'
    $r = Wait-Selected 'bar' 'zebra.txt*'
    Check 'the next letters start fresh' ($r.Query -eq 'zeb' -and $r.Selected -like 'zebra.txt*') (Show-Read $r)
    Press 'Enter'
    $editor = Wait-Window 'zebra*'
    Check 'Enter opens the file' $editor "$editor"
    Check 'bar hides' (Wait-NoPanel 'bar')
    Close-Editors

    Focus-List $top
    [Desk]::Type("durianfruit tw", 5)
    Press 'Enter'
    $editor = Wait-Window 'durianfruit two*'
    Check 'fast typing and Enter opens the right file' $editor "$editor"
    Close-Editors

    Focus-List $top
    Write-Keys 'lycheebox'
    $r = Wait-Selected 'bar' 'Lycheebox*'
    Press 'Enter'
    Check 'Enter on a folder goes there in the same window' (Wait-Until 5 { $w.Document.Folder.Self.Path -eq "$berries\Lycheebox" }) "$(Show-Read $r), now $($w.Document.Folder.Self.Path)"
}

function Test-Elsewhere {
    $w = Open-Explorer $apples
    Press 'Ctrl+L'
    Pause-For 500
    Say "        focus: $([Desk]::Focus())"
    Write-Keys 'kum'
    Pause-For 900
    Check 'address bar keeps the letters' (-not (Get-Panel 'bar'))
    Press 'Esc'; Press 'Esc'
    Focus-List ([IntPtr]$w.HWND)
    Press 'Ctrl+E'
    Pause-For 700
    Say "        focus: $([Desk]::Focus())"
    Write-Keys 'kum'
    Pause-For 900
    Check 'search box keeps the letters' (-not (Get-Panel 'bar'))
    Clear-Desk
    $w = Open-Explorer $apples
    $first = $w.Document.Folder.Items() | Where-Object { $_.Path -like '*zebra*' }
    $w.Document.SelectItem($first, 1 -bor 4 -bor 8 -bor 16)
    Pause-For 300
    Press 'F2'
    Pause-For 500
    Say "        focus: $([Desk]::Focus())"
    $editing = [Desk]::Focus() -like 'Edit*'
    Write-Keys 'kumrenamed'
    Pause-For 900
    Check 'rename field keeps the letters' ($editing -and -not (Get-Panel 'bar'))
    Press 'Enter'
    Check 'and the file gets that name' (Wait-Until 3 { Test-Path "$apples\kumrenamed.txt" }) "$(Get-ChildItem $apples -Name)"
    if (Test-Path "$apples\kumrenamed.txt") { Rename-Item "$apples\kumrenamed.txt" 'zebra.txt' }
}

function Test-ThisPc {
    $pc = '::{20D04FE0-3AEA-1069-A2D8-08002B30309D}'
    Start-Process explorer.exe 'shell:MyComputerFolder'
    $w = Wait-Until 20 { Get-Explorer $pc }
    if (-not $w) { throw 'This PC did not open' }
    Pause-For 1500
    Focus-List ([IntPtr]$w.HWND)
    Write-Keys 'quokkanote'
    $r = Wait-Selected 'bar' 'quokkanote.txt*'
    Check 'typing searches all drives' ($r.Query -eq 'quokkanote' -and $r.Selected -like 'quokkanote.txt*FynderLive*') (Show-Read $r)
    Press 'Enter'
    $editor = Wait-Window 'quokkanote*'
    Check 'Enter opens the file' $editor "$editor"
}

function Test-Desktop {
    $shell.MinimizeAll()
    Pause-For 1200
    $screen = [Windows.Forms.Screen]::PrimaryScreen.WorkingArea
    [Desk]::Click([int]($screen.Width * 0.6), [int]($screen.Height * 0.6), $false)
    Pause-For 500
    Say "        front: $([Desk]::Front()), focus: $([Desk]::Focus())"
    Write-Keys 'quokkanote'
    $r = Wait-Selected 'bar' 'quokkanote.txt*'
    Check 'typing on the desktop shows the bar with the file' ($r.Query -eq 'quokkanote' -and $r.Selected -like 'quokkanote.txt*') (Show-Read $r)
    Press 'Esc'
    Check 'Esc closes it, the desktop has the keyboard' ((Wait-NoPanel 'bar') -and (Wait-Until 2 { [Desk]::Front().Class -in 'Progman', 'WorkerW' }))
}

function Test-Dialog([string]$kind) {
    [void](Open-Explorer $apples)
    $d = Open-Dialog $kind $berries
    Say "        starts on $(Get-DialogFolder $d), name '$(Get-DialogName $d)', focus $([Desk]::Focus())"
    $before = Get-DialogFolder $d
    if ($kind -eq 'save') { Write-Keys 'typed name' }
    Press 'Ctrl+G'
    $moved = Wait-Until 6 { (Get-DialogFolder $d) -eq $apples }
    Check 'Ctrl+G goes to the folder in Explorer' ($moved -and $before -ne $apples) "from $before to $(Get-DialogFolder $d)"
    if ($kind -eq 'save') { Pause-For 500; Check 'the typed name stays' ((Get-DialogName $d) -like 'typed name*') "name '$(Get-DialogName $d)'" }
    Focus-List $d.Handle
    Write-Keys 'lycheebox'
    $r = Wait-Selected 'bar' 'Lycheebox*'
    Check 'typing in the file list shows the bar' ($r.Query -eq 'lycheebox' -and $r.Selected -like 'Lycheebox*') (Show-Read $r)
    Press 'Enter'
    Check 'Enter on a folder goes there' (Wait-Until 6 { (Get-DialogFolder $d) -eq "$berries\Lycheebox" }) "now $(Get-DialogFolder $d)"
    Pause-For 800
    Focus-List $d.Handle
    Write-Keys 'kumquat'
    $r = Wait-Selected 'bar' 'kumquat.txt*'
    $wanted = if ($r.Selected -like '*Apples*') { $apples } else { $berries }
    Press 'Enter'
    $picked = Wait-Until 6 { (Get-DialogFolder $d) -eq $wanted -and (Get-DialogName $d) -eq 'kumquat.txt' }
    Check 'Enter on a file picks it and leaves the dialog open' ($picked -and -not (Test-Path $d.Answer)) "now $(Get-DialogFolder $d), name '$(Get-DialogName $d)', $(Show-Read $r)"
    Check 'the dialog has the keyboard' (Wait-Until 2 { [Desk]::Front().Handle -eq $d.Handle }) "$([Desk]::Front())"
    if ($kind -ne 'save') {
        $button = [Desk]::Child($d.Handle, 'Button', '', 1)
        [Desk]::Click([int](($button.Left + $button.Right) / 2), [int](($button.Top + $button.Bottom) / 2), $false)
        $answer = Wait-Until 10 { if (Test-Path $d.Answer) { (Get-Content $d.Answer -Raw).Trim() } }
        Check 'the Open button returns that file' ($answer -eq "$wanted\kumquat.txt") "returned '$answer'"
    }
}

function Test-Template {
    [void](Open-Explorer $apples)
    $d = Open-Dialog 'template' $berries
    Press 'Ctrl+G'
    Pause-For 3000
    Say '        such dialogs have no address bar. Known limit, so nothing is checked but that it survives.'
    Check 'the dialog is still open' (-not $script:dialogs[-1].HasExited -and -not (Test-Path $d.Answer))
}

function Test-Deep {
    Open-Launcher
    Write-Keys 'kumquat'
    [void](Wait-Selected 'launcher' 'kumquat*')
    Press 'Ctrl+F'
    $w = Wait-Panel 'deep' 8
    Check 'Ctrl+F opens deep search' ($w -and (Has-Keyboard $w)) "$w"
    $r = Wait-Until 5 { $r = Read-Panel $w; if ($r.Rows -contains 'kumquat.txt') { $r } }
    Check 'with the same text and its files' ($r.Query -eq 'kumquat') (Show-Read $r)
    Check 'launcher is gone' (-not (Get-Panel 'launcher'))
    Press 'Esc'; Press 'Esc'
    Check 'Esc closes deep search' (Wait-NoPanel 'deep')

    Double-Ctrl
    $l = Wait-Panel 'launcher'
    Check 'double Ctrl shows the launcher' (Has-Keyboard $l) "$l"
    Write-Keys 'kum quat'
    Press 'Ctrl+C'; Press 'Ctrl+C'
    Pause-For 500
    Press 'Ctrl+Backspace'; Press 'Ctrl+Backspace'
    Pause-For 900
    Check 'Ctrl+C and Ctrl+Backspace twice in the launcher stay there' ((Get-Panel 'launcher') -and -not (Get-Panel 'deep')) (Show-Read (Read-Panel $l))
    Double-Ctrl
    $w = Wait-Panel 'deep' 8
    Check 'double Ctrl again opens deep search' ($w -and (Has-Keyboard $w)) "$w"
    if ($w) { [Desk]::Close($w.Handle) }
    Check 'closing it by its button' (Wait-NoPanel 'deep')

    Open-Launcher
    Press 'Ctrl+F'
    $w = Wait-Panel 'deep' 8
    if (-not (Has-Keyboard $w)) { throw 'deep search did not open again' }
    Write-Keys 'zebra'
    Pause-For 700
    $r = Read-Panel $w
    Check 'typing in deep search stays there' ($r.Query -eq 'zebra' -and -not (Get-Panel 'bar')) (Show-Read $r)
    Double-Ctrl
    $l = Wait-Panel 'launcher'
    Check 'double Ctrl shows the launcher over it' (Has-Keyboard $l) "$l"
    Press 'Esc'
    Check 'Esc gives the keyboard back to deep search' ((Wait-NoPanel 'launcher') -and (Has-Keyboard $w)) "$([Desk]::Front())"

}

function Test-Settings {
    Open-Launcher
    Press 'Ctrl+Comma'
    $w = Wait-Panel 'settings' 8
    Check 'Ctrl+, opens the settings' ($w -and (Has-Keyboard $w)) "$w"
    Press 'Esc'
    Check 'Esc closes the settings' (Wait-NoPanel 'settings')
}

function Test-Tray {
    function Find-Tray {
        foreach ($type in 'Button', 'ListItem') {
            foreach ($e in Find-Elements $ui::RootElement $type) { try { if ($e.Current.Name -like 'Fynder*') { return $e } } catch { } }
        }
    }
    function Click-Element($Element, [bool]$Right) {
        $r = $Element.Current.BoundingRectangle
        [Desk]::Click([int]($r.Left + $r.Width / 2), [int]($r.Top + $r.Height / 2), $Right)
    }
    $bar = $ui::FromHandle(([Desk]::Seen(0) | Where-Object Class -EQ 'Shell_TrayWnd').Handle)
    $icon = Find-Tray
    if (-not $icon) {
        $more = Find-Elements $bar 'Button' | Where-Object { $_.Current.Name -match 'Hidden|Chevron|overflow' } | Select-Object -First 1
        if ($more) { Click-Element $more $false; Pause-For 1200; $icon = Find-Tray }
    }
    if (-not $icon) { Say "        taskbar buttons: $((Find-Elements $bar 'Button' | ForEach-Object { $_.Current.Name }) -join ' | ')" }
    Check 'the icon is in the tray' $icon "$($icon.Current.Name)"
    Click-Element $icon $true
    $menu = Wait-Panel 'menu'
    Check 'right click shows the menu' $menu "$menu"
    Press 'S'
    $w = Wait-Panel 'settings' 8
    Check 'Settings opens from it, in front' ($w -and (Has-Keyboard $w)) "$w"
    if ($w) { [Desk]::Close($w.Handle) }
    Check 'closing it by its button' (Wait-NoPanel 'settings')
}

function Test-Keys {
    Open-Launcher
    Write-Keys 'durianfruit'
    $r = Wait-Selected 'launcher' 'durianfruit*, 1 of*'
    $second = $r.Rows | Select-Object -Skip 1 -First 1
    Press 'Ctrl+2'
    $editor = Wait-Window "$($second -replace '\.txt$')*"
    Check 'Ctrl+2 opens the second row' ($second -like 'durianfruit*' -and $editor) "$(Show-Read $r) -> $editor"
    Close-Editors
    Pause-For 1500

    Open-Launcher
    Write-Keys 'lycheebox'
    [void](Wait-Selected 'launcher' 'Lycheebox*')
    Press 'Tab'
    $r = Wait-Selected 'launcher' 'inside lychee.txt*'
    Check 'Tab goes into the folder' ($r.Query -eq '' -and $r.Selected -like 'inside lychee.txt*') (Show-Read $r)
    Press 'Backspace'
    $r = Wait-Until 3 { $r = Read-Panel (Get-Panel 'launcher'); if ($r.Rows -notcontains 'inside lychee.txt' -or $r.Rows.Count -ne 1) { $r } }
    Say "        after Backspace: $(Show-Read $r)"
    Write-Keys 'quokka'
    [void](Wait-Selected 'launcher' 'quokkanote*')
    Press 'Tab'
    $r = Wait-Until 3 { $r = Read-Panel (Get-Panel 'launcher'); if ($r.Query -eq 'quokkanote.txt') { $r } }
    Check 'Tab completes the name of a file' $r (Show-Read $r)

}

function Test-Actions {
    Open-Launcher
    Write-Keys 'quokkanote'
    [void](Wait-Selected 'launcher' 'quokkanote*')
    Press 'Alt+P'
    $seen = Wait-Until 4 {
        $all = $ui::FromHandle((Get-Panel 'launcher').Handle).FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)
        @($all | ForEach-Object { $_.Current.Name }) -like 'Preview of quokkanote*'
    }
    Pause-For 700
    Check 'Alt+P shows the preview' $seen "$seen"
    Press 'Alt+P'
    Pause-For 400
    Check 'launcher is still there after Alt' (Has-Keyboard (Get-Panel 'launcher'))

    Press 'Right'
    $r = Wait-Until 3 { $r = Read-Panel (Get-Panel 'launcher'); if ($r.Rows -contains 'Copy path') { $r } }
    Check 'arrow right shows the actions' $r (Show-Read $r)
    Press 'Left'
    Pause-For 400
    Press 'Right'
    Pause-For 400
    Press 'Down'
    Pause-For 200
    Press 'Enter'
    $w = Wait-Until 15 { Get-Explorer $tree }
    $names = if ($w) { Wait-Until 5 { @($w.Document.SelectedItems() | ForEach-Object { $_.Path }) } }
    Check 'the second action shows the file in its folder' ($names -contains "$tree\quokkanote.txt") "selected: $names"
}

# Favorites through the launcher, as a user makes them.
function Add-Favorite([string]$Name) {
    Open-Launcher
    Write-Keys $Name
    [void](Wait-Selected 'launcher' "$Name, *")
    Press 'Ctrl+D'
    $r = Wait-Selected 'launcher' "$Name, *, favorite*"
    Check "Ctrl+D makes $Name a favorite" ($r.Query -eq $Name -and $r.Selected -like "$Name, *, favorite*") (Show-Read $r)
    for ($i = 0; $i -lt 3 -and (Get-Panel 'launcher'); $i++) { Press 'Esc'; Pause-For 300 }
}

function Test-PlacesLauncher {
    Open-Launcher
    Write-Keys 'quokka'
    [void](Wait-Selected 'launcher' 'quokkanote*')
    Press 'Ctrl+B'
    $r = Wait-Selected 'launcher' '*, Drives, * of *'
    Check 'Ctrl+B shows the places with the drives' ($r.Query -eq '' -and $r.Rows -like '*(C:)') (Show-Read $r)
    Press 'Ctrl+B'
    $r = Wait-Selected 'launcher' 'quokkanote*'
    Check 'Ctrl+B again brings the search back' ($r.Query -eq 'quokka' -and $r.Selected -like 'quokkanote*') (Show-Read $r)
    Press 'Esc'
    [void](Wait-NoPanel 'launcher' 1)
    Add-Favorite 'Apples'
    Add-Favorite 'Berries'

    Open-Launcher
    Press 'Ctrl+B'
    $r = Wait-Selected 'launcher' 'Apples, *Favorites, 1 of *'
    Check 'both are in the places, the first one first' ($r.Selected -like 'Apples, *Favorites, 1 of *' -and ($r.Rows[0..1] -join ' ') -eq 'Apples Berries') (Show-Read $r)
    Press 'Alt+Down'
    $r = Wait-Selected 'launcher' 'Apples, *Favorites, 2 of *'
    Check 'Alt+Down moves it down' (($r.Rows[0..1] -join ' ') -eq 'Berries Apples' -and $r.Selected -like 'Apples, *, 2 of *') (Show-Read $r)
    Press 'Alt+Up'
    $r = Wait-Selected 'launcher' 'Apples, *Favorites, 1 of *'
    Check 'Alt+Up moves it back' (($r.Rows[0..1] -join ' ') -eq 'Apples Berries' -and $r.Selected -like 'Apples, *, 1 of *') (Show-Read $r)
    Press 'Alt+Down'
    [void](Wait-Selected 'launcher' 'Apples, *Favorites, 2 of *')
    Press 'Esc'
    Check 'Esc leaves' (Wait-NoPanel 'launcher')

    Open-Launcher
    Press 'Ctrl+B'
    $r = Wait-Selected 'launcher' 'Berries, *Favorites, 1 of *'
    Check 'the order stays' ($r.Selected -like 'Berries, *Favorites, 1 of *') (Show-Read $r)
    Press 'Enter'
    $w = Wait-Until 15 { Get-Explorer $berries }
    Check 'Enter on a favorite opens it in Explorer' ($w -and (Wait-NoPanel 'launcher'))
}

function Test-PlacesBar {
    Add-Favorite 'Apples'
    Add-Favorite 'Berries'
    $w = Open-Explorer $apples
    $top = [IntPtr]$w.HWND
    # Still this window, still the only one, on this folder.
    function Went-To([string]$Folder) {
        $there = Wait-Until 6 { $w.Document.Folder.Self.Path -eq $Folder }
        Pause-For 700
        $there -and @($shell.Windows()).Count -eq 1 -and [Desk]::Front().Handle -eq $top
    }
    function Show-Windows { "windows: $((@($shell.Windows()) | ForEach-Object { $_.Document.Folder.Self.Path }) -join ' | '), front $([Desk]::Front())" }
    Write-Keys 'zeb'
    [void](Wait-Selected 'bar' 'zebra*')
    Press 'Ctrl+B'
    $r = Wait-Selected 'bar' 'Apples, *Favorites, 1 of *'
    Check 'Ctrl+B in the bar shows the places' ($r.Query -eq '' -and $r.Selected -like 'Apples, *Favorites, 1 of *') (Show-Read $r)
    Press 'Down'
    $r = Wait-Selected 'bar' 'Berries, *Favorites, 2 of *'
    Press 'Enter'
    Check 'Enter on a favorite goes there in the same window' (Went-To $berries) "$(Show-Read $r), $(Show-Windows)"
    Check 'the bar is gone' (Wait-NoPanel 'bar')

    Focus-List $top
    Write-Keys 'kum'
    [void](Wait-Selected 'bar' 'kumquat*')
    Press 'Ctrl+B'
    [void](Wait-Selected 'bar' '*Favorites, 1 of *')
    Write-Keys 'c'
    $r = Wait-Selected 'bar' '*(C:), *Drives, 1 of *'
    Check 'the letter of a drive puts it first' ($r.Selected -like '*(C:), *Drives, 1 of *') (Show-Read $r)
    Press 'Enter'
    Check 'Enter goes to the drive in the same window' (Went-To 'C:\') (Show-Windows)

    Double-Ctrl
    [void](Has-Keyboard (Wait-Panel 'launcher'))
    Press 'Ctrl+B'
    [void](Wait-Selected 'launcher' '*Favorites, 1 of *')
    Write-Keys 'appl'
    $r = Wait-Selected 'launcher' 'Apples, *Favorites, 1 of *'
    Press 'Enter'
    Check 'the places of the launcher act on this window too' (Went-To $apples) "$(Show-Read $r), $(Show-Windows)"
}

function Test-PlacesDialog {
    Add-Favorite 'Apples'
    Add-Favorite 'Berries'
    $d = Open-Dialog 'open' $apples
    function Went-To([string]$Folder) {
        $there = Wait-Until 6 { (Get-DialogFolder $d) -eq $Folder }
        Pause-For 700
        $there -and [Desk]::Front().Handle -eq $d.Handle -and -not (Test-Path $d.Answer)
    }
    Focus-List $d.Handle
    Write-Keys 'zeb'
    [void](Wait-Selected 'bar' 'zebra*')
    Press 'Ctrl+B'
    [void](Wait-Selected 'bar' 'Apples, *Favorites, 1 of *')
    Press 'Down'
    $r = Wait-Selected 'bar' 'Berries, *Favorites, 2 of *'
    Check 'Ctrl+B in the bar shows the favorites' ($r.Selected -like 'Berries, *Favorites, 2 of *') (Show-Read $r)
    Press 'Enter'
    Check 'the dialog goes there and stays open' (Went-To $berries) "now $(Get-DialogFolder $d), front $([Desk]::Front())"

    # The usual way in a dialog: the name field has the keyboard, so there is no bar.
    $edit = [Desk]::Child($d.Handle, 'Edit', 'ComboBox', 0x47C)
    [Desk]::Click([int](($edit.Left + $edit.Right) / 2), [int](($edit.Top + $edit.Bottom) / 2), $false)
    Pause-For 300
    Say "        focus: $([Desk]::Focus())"
    Open-Launcher
    Press 'Ctrl+B'
    $r = Wait-Selected 'launcher' 'Apples, *Favorites, 1 of *'
    Press 'Enter'
    Check 'the places of the launcher act on the dialog too' (Went-To $apples) "$(Show-Read $r), now $(Get-DialogFolder $d), front $([Desk]::Front())"
    Check 'no Explorer window opened' (@($shell.Windows()).Count -eq 0)
}

function Test-Pinyin {
    foreach ($text in 'beijingshuiguo', 'bjsg', 'beijshui') {
        Open-Launcher
        Press 'Ctrl+A'
        Write-Keys $text
        $r = Wait-Selected 'launcher' "$chinese.txt*"
        Check "$text finds the Chinese name" ($r.Query -eq $text -and $r.Selected -like "$chinese.txt*, 1 of *") (Show-Read $r)
    }
    Press 'Enter'
    $editor = Wait-Window "$chinese*"
    Check 'Enter opens it' $editor "$editor"
}

function Test-Filter {
    Open-Launcher
    foreach ($case in @(@('tamarind', 3), @('livelog: tamarind', 2), @('applelog: tamarind', 1))) {
        Press 'Ctrl+A'
        Write-Keys $case[0]
        $r = Wait-Selected 'launcher' "tamarind*, 1 of $($case[1])"
        $files = @($r.Rows -like 'tamarind*')
        $right = $files.Count -eq $case[1] -and ($case[1] -eq 3 -or -not ($files -like '*.txt'))
        Check "$($case[0]) shows $($case[1])" ($r.Query -eq $case[0] -and $right) (Show-Read $r)
    }
    Check 'the filter with a folder keeps to it' ($r.Selected -like 'tamarind.lvl*Apples*') (Show-Read $r)
}

try {
    switch -Wildcard ($Scenario) {
        'open' { Test-Open }
        'reveal' { Test-Reveal }
        'keys' { Test-Keys }
        'actions' { Test-Actions }
        'folder' { Test-Folder }
        'elsewhere' { Test-Elsewhere }
        'thispc' { Test-ThisPc }
        'desktop' { Test-Desktop }
        'dialog-template' { Test-Template }
        'dialog-*' { if ($Scenario -ne 'dialog-template') { Test-Dialog ($Scenario -replace '^dialog-') } }
        'deep' { Test-Deep }
        'settings' { Test-Settings }
        'tray' { Test-Tray }
        'places-launcher' { Test-PlacesLauncher }
        'places-bar' { Test-PlacesBar }
        'places-dialog' { Test-PlacesDialog }
        'pinyin' { Test-Pinyin }
        'filter' { Test-Filter }
        default { throw "no scenario $Scenario" }
    }
} catch {
    Check "runs to the end: $_ (line $($_.InvocationInfo.ScriptLineNumber))" $false
}
Clear-Desk
$fynder.Refresh()
if ($fynder.HasExited) { Check 'Fynder still runs' $false "ended with $($fynder.ExitCode)" } else {
    Say ('        memory {0:N1} MB private, processor {1:N1} s' -f ($fynder.PrivateMemorySize64 / 1MB), $fynder.TotalProcessorTime.TotalSeconds)
    Start-Process $Exe -ArgumentList '--quit'
    if (-not $fynder.WaitForExit(10000)) { Check 'ends when asked to' $false; $fynder.Kill() }
}
$stageProcess.Kill()
if ($script:failed) { exit 1 }
