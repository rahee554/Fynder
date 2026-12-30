# Builds the release files: fynder-setup-v<version>.exe (needs Inno Setup 6), fynder-portable-v<version>.zip,
# the same two as Fynder-Setup.exe and Fynder-Portable.zip, and SHA256SUMS.txt.
#   .\scripts\package.ps1 [-Version 0.1.0] [-SkipBuild] [-OutDir dist]
# Works in Windows PowerShell 5.1 and PowerShell 7. Installs nothing and never elevates.
param(
    # With or without a leading "v". Default: the workspace version in Cargo.toml.
    [string]$Version = '',
    [switch]$SkipBuild,
    # Relative paths are relative to the repository root.
    [string]$OutDir = 'dist'
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent

function Resolve-RepoPath([string]$Path) {
    if ([IO.Path]::IsPathRooted($Path)) { return [IO.Path]::GetFullPath($Path) }
    return [IO.Path]::GetFullPath((Join-Path $repo $Path))
}

if (-not $Version) {
    $manifest = Get-Content -LiteralPath (Join-Path $repo 'Cargo.toml') -Raw
    if ($manifest -notmatch '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') {
        throw 'No workspace version in Cargo.toml; pass -Version.'
    }
    $Version = $Matches[1]
}
$Version = $Version -replace '^v', ''
if ($Version -notmatch '^\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?$') {
    throw "Version '$Version' is not of the form 1.2.3 or 1.2.3-rc1."
}

# A target folder chosen by the caller wins over the one env.ps1 would set.
$callerTarget = $env:CARGO_TARGET_DIR
. (Join-Path $PSScriptRoot 'env.ps1')
if ($callerTarget) { $env:CARGO_TARGET_DIR = $callerTarget }

if (-not $SkipBuild) {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { throw 'cargo was not found on PATH.' }
    Push-Location $repo
    try {
        # cargo reports progress on stderr, which must not count as an error.
        $ErrorActionPreference = 'Continue'
        cargo build --release --locked -p fynder
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = 'Stop'
        Pop-Location
    }
    if ($code -ne 0) { throw "cargo build failed with exit code $code." }
}

$target = if ($env:CARGO_TARGET_DIR) { Resolve-RepoPath $env:CARGO_TARGET_DIR } else { Join-Path $repo 'target' }
$exe = Join-Path $target 'release\fynder.exe'
if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) {
    throw "Executable not found: $exe. Run without -SkipBuild."
}
# RUSTFLAGS in the environment would switch off the linked-in C runtime of .cargo/config.toml.
if ([Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($exe)) -match 'VCRUNTIME140') {
    throw "$exe needs the Visual C++ runtime. Build it with target-feature=+crt-static."
}

$out = Resolve-RepoPath $OutDir
New-Item -ItemType Directory -Force -Path $out | Out-Null

# These two names never change: every installed Fynder downloads its update by them (docs/UPDATE.md).
$zip = Join-Path $out 'Fynder-Portable.zip'
$stage = Join-Path ([IO.Path]::GetTempPath()) "fynder-$([Guid]::NewGuid().ToString('N'))"
# A folder of this name next to the program makes Fynder keep everything in it.
$data = New-Item -ItemType Directory -Path (Join-Path $stage 'fynder-data')
try {
    'Fynder keeps its settings, history and index here. Without this folder it uses %LOCALAPPDATA%\Fynder.',
    'Unpack it in a folder of your own: whoever can open this folder can read the names of your files.' |
        Set-Content -Encoding ascii -LiteralPath (Join-Path $data.FullName 'README.txt')
    $texts = 'LICENSE', 'THIRD-PARTY-LICENSES.txt', 'README.md' | ForEach-Object { Join-Path $repo $_ }
    Copy-Item -LiteralPath (@($exe) + $texts) -Destination $stage
    Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip -Force
} finally {
    Remove-Item -LiteralPath $stage -Recurse -Force
}
$made = @($zip)

$candidates = @(${env:ProgramFiles(x86)}, $env:ProgramFiles, "$env:LOCALAPPDATA\Programs") |
    Where-Object { $_ } | ForEach-Object { Join-Path $_ 'Inno Setup 6\ISCC.exe' }
$iscc = $candidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if (-not $iscc) {
    $iscc = (Get-Command ISCC.exe -ErrorAction SilentlyContinue | Select-Object -First 1).Source
}
if ($iscc) {
    & $iscc /Qp "/O$out" "/DAppVersion=$Version" "/DSourceExe=$exe" (Join-Path $repo 'installer\fynder.iss')
    if ($LASTEXITCODE -ne 0) { throw "Inno Setup failed with exit code $LASTEXITCODE." }
    $made = @(Join-Path $out 'Fynder-Setup.exe') + $made
} else {
    Write-Warning 'ISCC.exe (Inno Setup 6) was not found; only the zip was built.'
}

# The same files with the version in the name, for people. The ones of other versions would only confuse.
Get-ChildItem -LiteralPath $out -File |
    Where-Object { $_.Name -cmatch '^fynder-(setup|portable)-v.+\.(exe|zip)$' } | Remove-Item
$named = $made | ForEach-Object {
    $file = Get-Item -LiteralPath $_
    $copy = Join-Path $out "$($file.BaseName.ToLowerInvariant())-v$Version$($file.Extension)"
    Copy-Item -LiteralPath $_ -Destination $copy
    $copy
}
$made = @($named) + $made

$sums = Join-Path $out 'SHA256SUMS.txt'
$lines = $made | ForEach-Object {
    '{0}  {1}' -f (Get-FileHash -Algorithm SHA256 -LiteralPath $_).Hash.ToLower(), (Split-Path $_ -Leaf)
}
[IO.File]::WriteAllText($sums, ($lines -join "`n") + "`n")
$made += $sums

Get-Item -LiteralPath $made | ForEach-Object { '{0,12:N0} bytes  {1}' -f $_.Length, $_.FullName }
