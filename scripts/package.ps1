# Builds the release files: portable zip, the installer when Inno Setup 6 is present, and their SHA-256 files.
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
        cargo build --release -p fynder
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

$out = Resolve-RepoPath $OutDir
New-Item -ItemType Directory -Force -Path $out | Out-Null

# Same file names as .github/workflows/release.yml, where the version is the tag (v1.2.3).
$name = "fynder-v$Version-windows-x64"
$zip = Join-Path $out "$name.zip"
$stage = Join-Path ([IO.Path]::GetTempPath()) "$name-$([Guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Path $stage | Out-Null
try {
    $texts = 'LICENSE', 'THIRD-PARTY-LICENSES.txt', 'README.md' | ForEach-Object { Join-Path $repo $_ }
    Copy-Item -LiteralPath (@($exe) + $texts) -Destination $stage
    Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip -Force
} finally {
    Remove-Item -LiteralPath $stage -Recurse -Force
}
function Write-Checksum([string]$File) {
    $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $File).Hash.ToLower()
    "$hash  $(Split-Path $File -Leaf)" | Set-Content -Encoding ascii -LiteralPath "$File.sha256"
    "$File.sha256"
}
$made = @($zip, (Write-Checksum $zip))

$candidates = @(${env:ProgramFiles(x86)}, $env:ProgramFiles, "$env:LOCALAPPDATA\Programs") |
    Where-Object { $_ } | ForEach-Object { Join-Path $_ 'Inno Setup 6\ISCC.exe' }
$iscc = $candidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if (-not $iscc) {
    $iscc = (Get-Command ISCC.exe -ErrorAction SilentlyContinue | Select-Object -First 1).Source
}
if ($iscc) {
    & $iscc /Qp "/O$out" "/DAppVersion=$Version" "/DSourceExe=$exe" (Join-Path $repo 'installer\fynder.iss')
    if ($LASTEXITCODE -ne 0) { throw "Inno Setup failed with exit code $LASTEXITCODE." }
    $setup = Join-Path $out "fynder-$Version-windows-x64-setup.exe"
    $made += $setup, (Write-Checksum $setup)
} else {
    Write-Warning 'ISCC.exe (Inno Setup 6) was not found; only the zip and its checksum were built.'
}

Get-Item -LiteralPath $made | ForEach-Object { '{0,12:N0} bytes  {1}' -f $_.Length, $_.FullName }
