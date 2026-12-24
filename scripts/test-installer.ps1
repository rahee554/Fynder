# Installs, starts, upgrades and uninstalls Fynder for real and checks every trace of it. For a throwaway
# machine only: GitHub's runner, or a virtual machine with -Force. Run it as administrator.
#   .\scripts\test-installer.ps1 [-Setup dist\Fynder-Setup.exe] [-Version 0.1.0] [-Force]
param(
    [string]$Setup = 'dist\Fynder-Setup.exe',
    [string]$Version = '',
    [switch]$Force
)

$ErrorActionPreference = 'Stop'
if (-not ($env:GITHUB_ACTIONS -or $Force)) {
    throw 'This installs and removes Fynder on this computer. Use a virtual machine and add -Force.'
}
$dir = Join-Path $env:ProgramFiles 'Fynder'
$exe = Join-Path $dir 'fynder.exe'
$startMenu = Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\Fynder.lnk'
$desktop = Join-Path $env:PUBLIC 'Desktop\Fynder.lnk'
$entry = 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{7E1B3C52-9A4D-4F0E-B6C8-2D5A91F4E37B}_is1'
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$quiet = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'

function Assert([string]$What, [bool]$Ok) {
    if (-not $Ok) { throw "FAILED: $What" }
    "ok      $What"
}
function Wait-Until([int]$Seconds, [scriptblock]$Test) {
    for ($i = 0; $i -lt $Seconds * 4; $i++) {
        if (& $Test) { return $true }
        Start-Sleep -Milliseconds 250
    }
    return $false
}
function Install([string]$Log) {
    $p = Start-Process (Resolve-Path $Setup) -ArgumentList ($quiet + "/LOG=`"$env:TEMP\$Log`"") -Wait -PassThru
    if ($p.ExitCode -ne 0) { Get-Content "$env:TEMP\$Log" -Tail 60 }
    Assert "setup ends with 0 ($Log)" ($p.ExitCode -eq 0)
}
function Get-RunEntry { (Get-ItemProperty $run -ErrorAction SilentlyContinue).Fynder }
function Get-Fynder { Get-Process fynder -ErrorAction SilentlyContinue | Where-Object Path -EQ $exe }
# The way Windows does it at sign-in.
function Start-Quietly {
    Start-Process $exe -ArgumentList '--background'
    Assert 'starts in the background' (Wait-Until 20 { Get-Fynder })
    Start-Sleep -Seconds 8
    $p = Get-Fynder
    Assert 'keeps running' ($null -ne $p)
    Assert 'shows no window' ($p.MainWindowHandle -eq 0)
}

'--- first installation'
Install 'install.log'
Assert $exe (Test-Path $exe)
$info = (Get-Item $exe).VersionInfo
Assert "program version $($info.ProductVersion), $($info.CompanyName)" (-not $Version -or $info.ProductVersion -like "$Version*")
Assert 'licence texts' ((Test-Path "$dir\LICENSE") -and (Test-Path "$dir\THIRD-PARTY-LICENSES.txt"))
Assert 'uninstaller' (Test-Path "$dir\unins000.exe")
$shell = New-Object -ComObject WScript.Shell
foreach ($link in $startMenu, $desktop) {
    Assert "shortcut $link" ((Test-Path $link) -and $shell.CreateShortcut($link).TargetPath -eq $exe)
}
$app = Get-ItemProperty $entry
Assert "installed apps: $($app.DisplayName) $($app.DisplayVersion), $($app.Publisher)" ($app.DisplayName -eq 'Fynder')
Assert 'installed apps: icon' ($app.DisplayIcon -like "$exe*")
Assert "starts with Windows: $(Get-RunEntry)" ((Get-RunEntry) -eq "`"$exe`" --background")
Start-Quietly

'--- upgrade while it runs, after start with Windows was turned off'
Remove-ItemProperty $run -Name Fynder
Remove-Item $desktop
Install 'upgrade.log'
Assert 'the running program was closed' (-not (Get-Fynder))
Assert 'program is there' (Test-Path $exe)
Assert 'start with Windows stays off' ($null -eq (Get-RunEntry))
Assert 'the deleted desktop shortcut stays away' (-not (Test-Path $desktop))

'--- uninstall while it runs'
Start-Process $exe -ArgumentList '--start-with-windows' -Wait
Assert 'start with Windows is on again' ($null -ne (Get-RunEntry))
Start-Quietly
Start-Process "$dir\unins000.exe" -ArgumentList $quiet -Wait
Assert 'program folder is gone' (Wait-Until 60 { -not (Test-Path $dir) })
Assert 'process is gone' (-not (Get-Fynder))
Assert 'start menu shortcut is gone' (-not (Test-Path $startMenu))
Assert 'installed apps entry is gone' (-not (Test-Path $entry))
Assert 'start with Windows entry is gone' ($null -eq (Get-RunEntry))
Assert 'settings and index were kept' (Test-Path "$env:LOCALAPPDATA\Fynder")
'Installer test passed.'
