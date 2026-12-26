# Lets Fynder update itself for real, installed for one user and for all users, and portable, and checks
# what it must refuse (docs/UPDATE.md). It installs and removes Fynder, so it is for a throwaway machine
# only: GitHub's runner, or a virtual machine with -Force. Run it as administrator, with Python 3 and
# Inno Setup 6.7 or later. The program must be built with the feature live-input:
#   cargo build --release -p fynder --features live-input
#   .\scripts\test-update.ps1 -Exe target\release\fynder.exe [-Out live] [-Force]
# The "new version" 0.9.0 is the same program with a few bytes added, so it still reports its old version.
# That also shows that a version which does not get newer is installed by itself only once.
# Not covered: the question of Windows before an update for all users. GitHub's account is an
# administrator that Windows never asks.
param(
    [string]$Exe = 'target\release\fynder.exe',
    [string]$Out = 'live',
    [switch]$Force
)

$ErrorActionPreference = 'Stop'
if (-not ($env:GITHUB_ACTIONS -or $Force)) {
    throw 'This installs and removes Fynder on this computer. Use a virtual machine and add -Force.'
}
$Exe = (Resolve-Path $Exe).Path
$Out = (New-Item -ItemType Directory -Force $Out).FullName
$log = Join-Path $Out 'log.txt'
$new = '0.9.0'
$old = (Get-Item $Exe).VersionInfo.ProductVersion
if ([version]$old -ge [version]$new) { throw "The program is $old; the test needs one below $new." }

$id = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{7E1B3C52-9A4D-4F0E-B6C8-2D5A91F4E37B}_is1'
$quiet = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
# Not $env:TEMP: on the runner that is a short name, and processes are found by their path.
$work = Join-Path $env:LOCALAPPDATA 'Temp\fynder-update-test'
if (Test-Path $work) { Remove-Item $work -Recurse -Force }
$serve = (New-Item -ItemType Directory "$work\serve").FullName
$requests = Join-Path $Out 'requests.txt'

# The launcher and the Explorer bar exist from the start, cloaked. See test-installer.ps1.
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class Desktop {
    delegate bool Each(IntPtr window, IntPtr data);
    [DllImport("user32.dll")] static extern bool EnumWindows(Each each, IntPtr data);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out int process);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr window, StringBuilder text, int size);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr window, StringBuilder name, int size);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr window, int attribute, out int value, int size);
    public static string[] OnScreen(int process) {
        var found = new List<string>();
        EnumWindows((window, data) => {
            int owner, cloaked;
            GetWindowThreadProcessId(window, out owner);
            if (owner != process || !IsWindowVisible(window)) return true;
            if (DwmGetWindowAttribute(window, 14, out cloaked, 4) == 0 && cloaked != 0) return true;
            var name = new StringBuilder(128);
            GetClassName(window, name, name.Capacity);
            var title = new StringBuilder(128);
            GetWindowText(window, title, title.Capacity);
            // The message about a new version comes by itself.
            if (name.ToString() != "Winit Thread Event Target" && title.ToString() != "Fynder update") found.Add(name.ToString());
            return true;
        }, IntPtr.Zero);
        return found.ToArray();
    }
}
'@

function Say([string]$Text) {
    $Text | Out-Host
    Add-Content $log $Text -Encoding utf8
}
function Assert([string]$What, [bool]$Ok) {
    if (-not $Ok) {
        if ($env:GITHUB_ACTIONS) { "::error::FAILED: $What" | Out-Host }
        Say "FAIL    $What"
        Get-CimInstance Win32_Process | Where-Object Name -Match 'fynder' | ForEach-Object { Say "        process $($_.ProcessId): $($_.CommandLine)" }
        if ($script:data) { Get-ChildItem "$script:data\update" -Recurse -ErrorAction SilentlyContinue | ForEach-Object { Say "        $($_.FullName) $($_.Length)" } }
        Get-Content $requests -ErrorAction SilentlyContinue | Select-Object -Last 20 | ForEach-Object { Say "        request $_" }
        throw "FAILED: $What"
    }
    Say "ok      $What"
}
function Wait-Until([int]$Seconds, [scriptblock]$Test) {
    for ($i = 0; $i -lt $Seconds * 4; $i++) {
        if (& $Test) { return $true }
        Start-Sleep -Milliseconds 250
    }
    return $false
}

# ---- the two versions and the website -----------------------------------------------------------------
# package.ps1 takes release\fynder.exe below CARGO_TARGET_DIR: the real Setup and zip, of this build.
function Build-Release([string]$Version, [byte[]]$Extra) {
    $release = (New-Item -ItemType Directory "$work\$Version\release").FullName
    Copy-Item $Exe "$release\fynder.exe"
    if ($Extra) {
        $file = [IO.File]::Open("$release\fynder.exe", 'Append')
        try { $file.Write($Extra, 0, $Extra.Length) } finally { $file.Dispose() }
    }
    $target = $env:CARGO_TARGET_DIR
    $env:CARGO_TARGET_DIR = "$work\$Version"
    try { & "$PSScriptRoot\package.ps1" -SkipBuild -Version $Version -OutDir "$work\$Version\dist" | Out-Host }
    finally { $env:CARGO_TARGET_DIR = $target }
    Assert "packaged $Version" ((Test-Path "$work\$Version\dist\Fynder-Setup.exe") -and (Test-Path "$work\$Version\dist\Fynder-Portable.zip"))
}
Build-Release $old $null
Build-Release $new ([Text.Encoding]::ASCII.GetBytes("fynder update test $new"))
$oldSetup = "$work\$old\dist\Fynder-Setup.exe"
$oldZip = "$work\$old\dist\Fynder-Portable.zip"
$oldHash = (Get-FileHash $Exe).Hash
$newHash = (Get-FileHash "$work\$new\release\fynder.exe").Hash
Copy-Item "$work\$new\dist\Fynder-Setup.exe", "$work\$new\dist\Fynder-Portable.zip" $serve

# latest.json for a version. -Hash and -Cut make it wrong on purpose: another hash, or fewer bytes than
# the file that is served.
function Publish([string]$Version, [string]$Hash = '', [int]$Cut = 0) {
    $content = [ordered]@{ version = $Version }
    foreach ($kind in @{ setup = 'Fynder-Setup.exe'; portable = 'Fynder-Portable.zip' }.GetEnumerator()) {
        $file = Get-Item (Join-Path $serve $kind.Value)
        $sha = if ($Hash) { $Hash } else { (Get-FileHash $file).Hash.ToLower() }
        $content[$kind.Key] = @{ size = $file.Length - $Cut; sha256 = $sha }
    }
    [IO.File]::WriteAllText("$serve\latest.json", ($content | ConvertTo-Json -Compress))
}
# By file name, whatever the path before it.
@'
import http.server, os, sys
root, port_file, log = sys.argv[1:]
NAMES = {"latest.json", "Fynder-Setup.exe", "Fynder-Portable.zip"}

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        name = self.path.split("?")[0].rsplit("/", 1)[-1]
        with open(log, "a", encoding="utf-8") as f:
            f.write(self.path + "\n")
        if name not in NAMES or not os.path.isfile(os.path.join(root, name)):
            self.send_error(404)
            return
        with open(os.path.join(root, name), "rb") as f:
            body = f.read()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        try:
            self.wfile.write(body)
        except ConnectionError:
            pass

server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
with open(port_file + ".new", "w") as f:
    f.write(str(server.server_port))
os.replace(port_file + ".new", port_file)
server.serve_forever()
'@ | Set-Content "$work\serve.py" -Encoding ascii
function Count-Requests([string]$Name) {
    @(Get-Content $requests -ErrorAction SilentlyContinue | Where-Object { ($_ -split '\?')[0] -like "*/$Name" }).Count
}

# ---- Fynder -------------------------------------------------------------------------------------------
# Only a small tree is indexed: a first index of the whole runner takes too long. The tree is on the
# system drive, which is not indexed by default, so that drive is switched on, and the personal folders and
# the folders the user stays in are left out.
$tree = 'C:\FynderUpdate'
New-Item -ItemType Directory -Force $tree | Out-Null
'kept' | Set-Content "$tree\kumquat.txt"
$others = @([IO.DriveInfo]::GetDrives() | Where-Object { $_.IsReady } | ForEach-Object {
        Get-ChildItem $_.RootDirectory.FullName -Directory -Force -ErrorAction SilentlyContinue | ForEach-Object FullName
    } | Where-Object { $_ -ne $tree })
# A path of our own in the settings, to see that they survive an update.
$marker = 'C:\FynderUpdateMarker'
function New-Data([string]$Path) {
    $script:data = $Path
    New-Item -ItemType Directory -Force $Path | Out-Null
    foreach ($name in 'update', 'index', 'settings.json', 'history.json') {
        if (Test-Path "$Path\$name") { Remove-Item "$Path\$name" -Recurse -Force }
    }
    $settings = @{ version = 1; index = @{ system_drive = $true; personal_folders = @{ downloads = $false; desktop = $false; documents = $false; pictures = $false; music = $false; videos = $false }; visited_folders = $false; exclusions = @{ paths = @($others + $marker); names = @() } } }
    [IO.File]::WriteAllText("$Path\settings.json", ($settings | ConvertTo-Json -Depth 5))
}
function Get-Processes {
    Get-CimInstance Win32_Process -Filter "Name='fynder.exe'" | Where-Object ExecutablePath -EQ $script:exe
}
# The one in the tray, not the short-lived one that looks for an update.
function Get-Main { Get-Processes | Where-Object CommandLine -NotLike '*--look-for-update*' }
function Start-Fynder {
    Start-Process $script:exe -ArgumentList '--background'
    Assert 'Fynder starts' (Wait-Until 30 { Get-Main })
}
function Stop-Fynder {
    Start-Process $script:exe -ArgumentList '--quit' -Wait
    Assert 'Fynder quits' (Wait-Until 30 { -not (Get-Processes) })
}
function Get-Index {
    Get-ChildItem "$script:data\index" -Filter *.idx -ErrorAction SilentlyContinue | Sort-Object Name |
        ForEach-Object { '{0} {1} {2}' -f $_.Name, $_.CreationTimeUtc.Ticks, $_.Length }
}
# The first index, made while nothing newer is published.
function Initialize-Index {
    Publish $old
    Start-Fynder
    Assert 'the first index is written' (Wait-Until 120 { Get-Index })
    Start-Sleep -Seconds 10
    Stop-Fynder
    "$(Get-Index)"
}
function Assert-Quiet {
    Start-Sleep -Seconds 8
    $p = Get-Main
    Assert 'the new Fynder keeps running' (@($p).Count -eq 1)
    $windows = [Desktop]::OnScreen($p.ProcessId)
    Assert "shows no window $windows" ($windows.Count -eq 0)
    $modules = @((Get-Process -Id $p.ProcessId).Modules.ModuleName)
    Assert "has loaded no network code ($($modules.Count) modules)" ($modules.Count -gt 5 -and $modules -notcontains 'winhttp.dll')
}
# The version did not get newer, so the program sees 0.9.0 again. It must leave it alone.
function Assert-OnlyOnce([int]$Looks, [int]$Installed) {
    Assert 'the new program looks again' (Wait-Until 30 { (Count-Requests 'latest.json') -gt $Looks })
    Start-Sleep -Seconds 30
    Assert 'and does not install the same version again' ((Get-Main).ProcessId -eq $Installed)
    Assert "remembers that it tried $new" ((Get-Content "$script:data\update\tried.txt" -Raw).Trim() -eq $new)
}

function Install([string[]]$Switches) {
    $p = Start-Process $oldSetup -ArgumentList ($quiet + $Switches + "/LOG=`"$Out\setup.log`"") -Wait -PassThru
    Assert "setup of $old ends with 0 $Switches" ($p.ExitCode -eq 0)
}
function Uninstall {
    $dir = Split-Path $script:exe
    Start-Process "$dir\unins000.exe" -ArgumentList $quiet -Wait
    Assert 'uninstalled' (Wait-Until 60 { -not (Test-Path $dir) -and -not (Get-Processes) })
}

# One installed copy, from the start of 0.1.x until the new version waits in the tray.
function Test-Installed([string]$Dir, [string]$Entry, [string[]]$Switches, [bool]$Asks) {
    Install $Switches
    $script:exe = Join-Path $Dir 'fynder.exe'
    Assert $script:exe (Test-Path $script:exe)
    New-Data "$env:LOCALAPPDATA\Fynder"
    $index = Initialize-Index
    Publish $new
    $downloads = Count-Requests 'Fynder-Setup.exe'
    $looks = Count-Requests 'latest.json'
    Start-Fynder
    $first = (Get-Main).ProcessId
    if ($Asks) {
        $file = "$script:data\update\$new\Fynder-Setup.exe"
        Assert 'downloads by itself' (Wait-Until 60 {
                (Test-Path $file) -and (Get-Item $file).Length -eq (Get-Item "$serve\Fynder-Setup.exe").Length -and
                -not (Get-Processes | Where-Object CommandLine -Like '*--look-for-update*') })
        Start-Sleep -Seconds 10
        Assert 'only offers it' ((Get-ItemProperty $Entry).DisplayVersion -eq $old -and (Get-Main).ProcessId -eq $first)
        # The click on "Update now". Only a live-input build takes this.
        Start-Process $script:exe -ArgumentList '--install-update'
    }
    Assert "installed apps say $new" (Wait-Until 120 { (Get-ItemProperty $Entry -ErrorAction SilentlyContinue).DisplayVersion -eq $new })
    Assert 'Setup ends' (Wait-Until 60 { -not (Get-Process Fynder-Setup* -ErrorAction SilentlyContinue) })
    Assert 'the program was replaced' ((Get-FileHash $script:exe).Hash -eq $newHash)
    Assert 'a new Fynder runs' (Wait-Until 30 { $p = Get-Main; $p -and $p.ProcessId -ne $first })
    Assert "started with --updated: $((Get-Main).CommandLine)" ((Get-Main).CommandLine -like '*--updated*')
    $installed = (Get-Main).ProcessId
    Assert 'downloaded once' ((Count-Requests 'Fynder-Setup.exe') -eq $downloads + 1)
    Assert-Quiet
    if (-not $Asks) { Assert-OnlyOnce ($looks + 1) $installed }
    Assert "the index was not written again: $index" ("$(Get-Index)" -eq $index)
    Stop-Fynder
    Uninstall
}

# A portable copy of the old version in a folder of its own.
function New-Portable([string]$Name) {
    $dir = "$work\portable-$Name"
    Expand-Archive $oldZip $dir
    $script:exe = "$dir\fynder.exe"
    New-Data "$dir\fynder-data"
}

$env:FYNDER_DATA = $null
$script:data = $null
$server = $null
try {
    Publish $old
    Remove-Item $requests -ErrorAction SilentlyContinue
    $server = Start-Process python -PassThru -NoNewWindow -ArgumentList '-I', "`"$work\serve.py`"", "`"$serve`"", "`"$work\port`"", "`"$requests`""
    Assert 'the server listens' (Wait-Until 30 { Test-Path "$work\port" })
    # Inherited by Fynder, by Setup and so by the Fynder that Setup starts.
    $env:FYNDER_UPDATE_URL = "http://127.0.0.1:$(Get-Content "$work\port")/"

    Say '--- installed for one user: everything by itself'
    Test-Installed "$env:LOCALAPPDATA\Programs\Fynder" "HKCU:\$id" @() $false

    Say '--- installed for all users: downloads, then waits for the click'
    Test-Installed "$env:ProgramFiles\Fynder" "HKLM:\$id" @('/ALLUSERS') $true

    Say '--- portable: everything by itself'
    New-Portable 'update'
    $index = Initialize-Index
    Publish $new
    $looks = Count-Requests 'latest.json'
    Start-Fynder
    $first = (Get-Main).ProcessId
    Assert 'fynder.exe is replaced' (Wait-Until 90 { (Test-Path $script:exe) -and (Get-FileHash $script:exe -ErrorAction SilentlyContinue).Hash -eq $newHash })
    Assert 'a new Fynder runs' (Wait-Until 30 { $p = Get-Main; $p -and $p.ProcessId -ne $first })
    $installed = (Get-Main).ProcessId
    Assert 'fynder-old.exe is deleted' (Wait-Until 30 { -not (Test-Path (Join-Path (Split-Path $script:exe) 'fynder-old.exe')) })
    Assert-Quiet
    Assert-OnlyOnce ($looks + 1) $installed
    Assert 'the settings are kept' (@((Get-Content "$script:data\settings.json" -Raw | ConvertFrom-Json).index.exclusions.paths) -contains $marker)
    Assert "the index was not written again: $index" ("$(Get-Index)" -eq $index)
    Stop-Fynder

    $refused = @(
        @{ Name = 'hash'; What = 'a wrong hash'; Latest = { Publish $new -Hash ('0' * 64) }; Downloads = $true }
        @{ Name = 'long'; What = 'a file longer than named'; Latest = { Publish $new -Cut 1000 }; Downloads = $true }
        @{ Name = 'version'; What = 'the version "../x"'; Latest = { Publish '../x' }; Downloads = $false }
    )
    foreach ($case in $refused) {
        Say "--- refused: $($case.What)"
        New-Portable $case.Name
        & $case.Latest
        $looks = Count-Requests 'latest.json'
        $downloads = Count-Requests 'Fynder-Portable.zip'
        Start-Fynder
        $first = (Get-Main).ProcessId
        Assert 'looks' (Wait-Until 30 { (Count-Requests 'latest.json') -gt $looks })
        if ($case.Downloads) { Assert 'downloads' (Wait-Until 30 { (Count-Requests 'Fynder-Portable.zip') -gt $downloads }) }
        Assert 'the look ends' (Wait-Until 60 { -not (Get-Processes | Where-Object CommandLine -Like '*--look-for-update*') })
        Start-Sleep -Seconds 10
        if (-not $case.Downloads) { Assert 'nothing is downloaded' ((Count-Requests 'Fynder-Portable.zip') -eq $downloads) }
        Assert 'nothing is installed' ((Get-FileHash $script:exe).Hash -eq $oldHash -and
            -not (Test-Path (Join-Path (Split-Path $script:exe) 'fynder-old.exe')))
        Assert 'Fynder keeps running' ((Get-Main).ProcessId -eq $first)
        $left = @(Get-ChildItem "$script:data\update" -Recurse -Force -ErrorAction SilentlyContinue)
        Assert "nothing is left in the update folder $($left.FullName)" ($left.Count -eq 0)
        Stop-Fynder
    }
    Say 'Update test passed.'
} finally {
    $env:FYNDER_UPDATE_URL = $null
    if ($server -and -not $server.HasExited) { $server.Kill() }
}
