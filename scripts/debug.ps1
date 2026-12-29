# Builds Fynder and runs it in place of the installed one:   .\scripts\debug.ps1 [-Release] [arguments]
#
# It uses the index, settings and history of the installed Fynder, so nothing is indexed again. The
# installed one quits when the new one starts; if the build fails, it goes on running. To go back, choose
# Exit in the menu of the tray icon and start the installed Fynder from the start menu.
param([switch]$Release, [Parameter(ValueFromRemainingArguments)][string[]]$Arguments = @())
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot
$target = (cargo metadata --no-deps --format-version 1 --manifest-path "$repo\Cargo.toml" | ConvertFrom-Json).target_directory
$exe = Join-Path $target "$(if ($Release) { 'release' } else { 'debug' })\fynder.exe"

# A build can not replace the program while it runs. Only this one is asked, not the installed one.
$old = Get-Process fynder -ErrorAction SilentlyContinue | Where-Object Path -eq $exe
if ($old) {
    Start-Process $exe -ArgumentList '--quit' -Wait
    if (-not $old.WaitForExit(20000)) { throw 'The last build is still running and did not quit' }
}
$options = @('run', '--manifest-path', "$repo\Cargo.toml", '-p', 'fynder')
if ($Release) { $options += '--release' }
cargo @options -- @Arguments
exit $LASTEXITCODE
