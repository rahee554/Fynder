# Installs, starts, upgrades and uninstalls Fynder for real and checks every trace of it: for one user (the
# normal installation), for all users, and, with -OldSetup, an upgrade of the released 0.1.0. For a
# throwaway machine only: GitHub's runner, or a virtual machine with -Force. Run it as administrator.
#   .\scripts\test-installer.ps1 [-Setup dist\Fynder-Setup.exe] [-Version 0.2.0] [-OldSetup <file>] [-Force]
param(
    [string]$Setup = 'dist\Fynder-Setup.exe',
    [string]$Version = '',
    [string]$OldSetup = '',
    [switch]$Force
)

$ErrorActionPreference = 'Stop'
if (-not ($env:GITHUB_ACTIONS -or $Force)) {
    throw 'This installs and removes Fynder on this computer. Use a virtual machine and add -Force.'
}
$id = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{7E1B3C52-9A4D-4F0E-B6C8-2D5A91F4E37B}_is1'
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$quiet = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
$menu = 'Microsoft\Windows\Start Menu\Programs\Fynder.lnk'
# Where each kind of installation puts things.
$kinds = @{
    user = @{ Dir = "$env:LOCALAPPDATA\Programs\Fynder"; Entry = "HKCU:\$id"
        Menu = Join-Path $env:APPDATA $menu; Desktop = Join-Path ([Environment]::GetFolderPath('Desktop')) 'Fynder.lnk' }
    all = @{ Dir = Join-Path $env:ProgramFiles 'Fynder'; Entry = "HKLM:\$id"
        Menu = Join-Path $env:ProgramData $menu; Desktop = Join-Path $env:PUBLIC 'Desktop\Fynder.lnk' }
}
# The copy the functions below look at.
function Use-Kind([string]$Name) {
    $script:copy = $kinds[$Name]
    $script:other = $kinds[@{ user = 'all'; all = 'user' }[$Name]]
    $script:dir = $copy.Dir
    $script:exe = Join-Path $dir 'fynder.exe'
}

function Assert([string]$What, [bool]$Ok) {
    if (-not $Ok) {
        if ($env:GITHUB_ACTIONS) { "::error::FAILED: $What" | Out-Host }
        throw "FAILED: $What"
    }
    "ok      $What"
}
function Wait-Until([int]$Seconds, [scriptblock]$Test) {
    for ($i = 0; $i -lt $Seconds * 4; $i++) {
        if (& $Test) { return $true }
        Start-Sleep -Milliseconds 250
    }
    return $false
}
function Invoke-Setup([string]$File, [string[]]$Switches, [string]$Log) {
    $p = Start-Process (Resolve-Path $File) -ArgumentList ($quiet + $Switches + "/LOG=`"$env:TEMP\$Log`"") -Wait -PassThru
    $p.ExitCode
}
function Install([string]$Log, [string[]]$Switches = @(), [string]$File = $Setup) {
    $code = Invoke-Setup $File $Switches $Log
    if ($code -ne 0) { Get-Content "$env:TEMP\$Log" -Tail 60 }
    Assert "setup ends with 0 ($Log)" ($code -eq 0)
}
# The launcher and the Explorer bar exist from the start, cloaked, so that they can appear at once. Windows
# calls them visible. winit has an empty message window of its own.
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
            if (name.ToString() != "Winit Thread Event Target") found.Add(name.ToString());
            return true;
        }, IntPtr.Zero);
        return found.ToArray();
    }
}
'@
function Get-RunEntry { (Get-ItemProperty $run -ErrorAction SilentlyContinue).Fynder }
function Get-Fynder { Get-Process fynder -ErrorAction SilentlyContinue | Where-Object Path -EQ $exe }
# The way Windows does it at sign-in.
function Start-Quietly {
    Start-Process $exe -ArgumentList '--background'
    Assert 'starts in the background' (Wait-Until 20 { Get-Fynder })
    Start-Sleep -Seconds 8
    $p = Get-Fynder
    Assert 'keeps running' ($null -ne $p)
    $windows = [Desktop]::OnScreen($p.Id)
    Assert "shows no window $windows" ($windows.Count -eq 0)
    'memory: {0:N1} MB private' -f ($p.PrivateMemorySize64 / 1MB)
}

'--- refuses a folder that programs of the user can write to, when it installs for all users'
$code = Invoke-Setup $Setup '/ALLUSERS', '/DIR=C:\FynderElsewhere' 'elsewhere.log'
Assert "setup ends with $code" ($code -ne 0 -and -not (Test-Path 'C:\FynderElsewhere\fynder.exe'))

# Everything from the first installation to the last trace. No switch: what Setup does by itself.
function Test-Kind([string]$Name, [string[]]$Switches, [string]$OtherSwitch) {
    Use-Kind $Name
    "--- ${Name}: first installation"
    Install "install-$Name.log" $Switches
    Assert $exe (Test-Path $exe)
    $info = (Get-Item $exe).VersionInfo
    Assert "program version $($info.ProductVersion), $($info.CompanyName)" (-not $Version -or $info.ProductVersion -like "$Version*")
    Assert 'licence texts' ((Test-Path "$dir\LICENSE") -and (Test-Path "$dir\THIRD-PARTY-LICENSES.txt"))
    Assert 'uninstaller' (Test-Path "$dir\unins000.exe")
    $shell = New-Object -ComObject WScript.Shell
    foreach ($link in $copy.Menu, $copy.Desktop) {
        Assert "shortcut $link" ((Test-Path $link) -and $shell.CreateShortcut($link).TargetPath -eq $exe)
    }
    $app = Get-ItemProperty $copy.Entry
    Assert "installed apps: $($app.DisplayName) $($app.DisplayVersion), $($app.Publisher)" ($app.DisplayName -eq 'Fynder')
    Assert 'installed apps: icon' ($app.DisplayIcon -like "$exe*")
    Assert 'nothing of the other kind' (-not (Test-Path $other.Entry) -and -not (Test-Path $other.Dir) -and
        -not (Test-Path $other.Menu))
    Assert "starts with Windows: $(Get-RunEntry)" ((Get-RunEntry) -eq "`"$exe`" --background")
    Start-Quietly

    "--- ${Name}: no second copy of the other kind"
    $code = Invoke-Setup $Setup $OtherSwitch "other-$Name.log"
    Assert "setup with $OtherSwitch ends with $code" ($code -ne 0 -and -not (Test-Path $other.Dir) -and -not (Test-Path $other.Entry))

    "--- ${Name}: upgrade while it runs, after start with Windows was turned off"
    Remove-ItemProperty $run -Name Fynder
    Remove-Item $copy.Desktop
    # Without a switch: an upgrade stays what it was.
    Install "upgrade-$Name.log"
    Assert 'the running program was closed' (-not (Get-Fynder))
    Assert 'program is there' (Test-Path $exe)
    Assert 'still one copy of the same kind' ((Test-Path $copy.Entry) -and -not (Test-Path $other.Entry) -and -not (Test-Path $other.Dir))
    Assert 'start with Windows stays off' ($null -eq (Get-RunEntry))
    Assert 'the deleted desktop shortcut stays away' (-not (Test-Path $copy.Desktop))

    "--- ${Name}: quit with nothing running"
    $data = "$env:LOCALAPPDATA\Fynder"
    if (Test-Path "$data.away") { Remove-Item "$data.away" -Recurse }
    Move-Item $data "$data.away"
    Start-Process $exe -ArgumentList '--quit' -Wait
    Assert 'touches no data folder' (-not (Test-Path $data))
    Move-Item "$data.away" $data

    "--- ${Name}: uninstall while it runs"
    Start-Process $exe -ArgumentList '--start-with-windows' -Wait
    Assert 'start with Windows is on again' ($null -ne (Get-RunEntry))
    Start-Quietly
    Uninstall
}
function Uninstall {
    Start-Process "$dir\unins000.exe" -ArgumentList $quiet -Wait
    Assert 'program folder is gone' (Wait-Until 60 { -not (Test-Path $dir) })
    Assert 'process is gone' (-not (Get-Fynder))
    Assert 'start menu shortcut is gone' (-not (Test-Path $copy.Menu))
    Assert 'desktop shortcut is gone' (-not (Test-Path $copy.Desktop))
    Assert 'installed apps entry is gone' (Wait-Until 30 { -not (Test-Path $copy.Entry) })
    Assert 'start with Windows entry is gone' ($null -eq (Get-RunEntry))
    Assert 'settings and index were kept' (Test-Path "$env:LOCALAPPDATA\Fynder")
}

Test-Kind 'user' @() '/ALLUSERS'
Test-Kind 'all' '/ALLUSERS' '/CURRENTUSER'

if ($OldSetup) {
    '--- the released 0.1.0, installed for all users, stays where it is'
    Use-Kind 'all'
    Install 'old.log' @() $OldSetup
    Assert $exe (Test-Path $exe)
    $before = (Get-FileHash $exe).Hash
    Start-Quietly
    # As a double click would: no switch that names the kind.
    Install 'from-old.log'
    Assert 'the program was replaced in Program Files' ((Get-FileHash $exe).Hash -ne $before)
    Assert 'one copy, for all users' ((Test-Path $copy.Entry) -and -not (Test-Path $other.Entry) -and -not (Test-Path $other.Dir))
    Uninstall
}
'Installer test passed.'
