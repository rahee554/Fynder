# Makes every picture in assets/screenshots and site/img/shots:   .\scripts\screenshots.ps1
#
# The windows are drawn off screen by crates/app/examples/render_ui.rs with made-up files. Nothing on
# your desktop is captured. The Explorer window behind the search bar is a drawing made here.
#   -From <folder>   use pictures that render_ui already wrote instead of running it
#   -Lane <name>     build in its own target folder (only with a shared Rust root, see env.ps1)
param([string]$From, [string]$Lane)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot
Add-Type -AssemblyName System.Drawing

if (-not $From) {
    if ($Lane) { . "$PSScriptRoot\env.ps1" $Lane } else { . "$PSScriptRoot\env.ps1" }
    $From = Join-Path ([IO.Path]::GetTempPath()) 'fynder-screenshots'
    Push-Location $repo
    try {
        cargo run -p fynder --example render_ui -- $From
        if ($LASTEXITCODE -ne 0) { throw 'render_ui failed' }
    } finally { Pop-Location }
}

# Name here, file name of render_ui, its scale. {t} is light or dark.
$shots = @(
    @('launcher-{t}',            'launcher-matches-{t}@2', 2),
    @('launcher-start-{t}',      'launcher-blank-{t}',     1),
    @('launcher-actions-{t}',    'launcher-actions-{t}',   1),
    @('launcher-preview-{t}',    'launcher-preview-{t}',   1),
    @('deep-search-{t}',         'deep-preview-{t}@2',     2),
    @('settings-indexing-{t}',   'settings-indexing-{t}',  1),
    @('settings-hotkeys-{t}',    'settings-hotkeys-{t}',   1),
    @('settings-appearance-{t}', 'settings-appearance-{t}', 1)
)
# Only for the website, mostly the docs page.
$docs = @(
    @('launcher-keys-{t}',       'launcher-ctrl-{t}',      1),
    @('launcher-hidden-{t}',     'launcher-hidden-{t}',    1),
    @('launcher-marked-{t}',     'launcher-marked-{t}',    1),
    @('launcher-ticked-{t}',     'launcher-ticked-{t}',    1),
    @('launcher-glass-{t}',      'glass-launcher-{t}',     1),
    @('places-{t}',              'places-{t}@2',           2),
    @('deep-search-dates-{t}',   'deep-dates-{t}',         1),
    @('copy-to-{t}',             'deep-copy-to-{t}',       1),
    @('gather-{t}',              'deep-gather-{t}',        1),
    @('this-folder-{t}',         'bar-here-actions-{t}',   1),
    @('not-found-{t}',           'deep-why-{t}',           1),
    @('deep-start-{t}',          'deep-start-{t}',         1),
    @('duplicates-{t}',          'deep-copies-{t}',        1),
    @('folder-copies-{t}',       'deep-folder-copies-{t}', 1),
    @('chart-{t}',               'deep-chart-{t}-1000',    1),
    @('basket-{t}',              'deep-basket-{t}',        1),
    @('rename-{t}',              'deep-rename-{t}',        1),
    @('tags-{t}',                'deep-tags-{t}',          1),
    @('settings-search-{t}',     'settings-search-{t}',    1),
    @('update-message-{t}',      'update-message-{t}@2',   2)
)
$single = @(
    @('calculator-dark', 'launcher-calculator', 1, $true),
    @('contrast-theme',  'launcher-high-contrast', 1, $true)
)

function Get-Outline([float]$x, [float]$y, [float]$w, [float]$h, [float]$r) {
    $p = New-Object Drawing.Drawing2D.GraphicsPath
    $d = 2 * $r
    $p.AddArc($x, $y, $d, $d, 180, 90)
    $p.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
    $p.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90)
    $p.AddArc($x, $y + $h - $d, $d, $d, 90, 90)
    $p.CloseFigure()
    $p
}

function Get-Color([string]$hex, [int]$alpha = 255) {
    [Drawing.Color]::FromArgb($alpha, [Drawing.ColorTranslator]::FromHtml($hex))
}

# Rounded corners and the thin border that Windows puts around a window.
function Add-Window($g, $image, [float]$x, [float]$y, [float]$scale, [bool]$dark) {
    $g.SmoothingMode = 'AntiAlias'
    $brush = New-Object Drawing.TextureBrush $image
    $brush.TranslateTransform($x, $y)
    $g.FillPath($brush, (Get-Outline $x $y $image.Width $image.Height (8 * $scale)))
    $edge = if ($dark) { Get-Color '#ffffff' 48 } else { Get-Color '#1a1e24' 56 }
    $half = $scale / 2
    $pen = New-Object Drawing.Pen $edge, $scale
    $g.DrawPath($pen, (Get-Outline ($x + $half) ($y + $half) ($image.Width - $scale) ($image.Height - $scale) (8 * $scale - $half)))
}

function Read-Image([string]$name) {
    # A copy, so that the file is not locked and has 96 dpi.
    $file = [Drawing.Image]::FromFile((Join-Path $From "$name.png"))
    $copy = New-Object Drawing.Bitmap $file.Width, $file.Height, ([Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $copy.SetResolution(96, 96)
    $g = [Drawing.Graphics]::FromImage($copy)
    $g.DrawImage($file, 0, 0, $file.Width, $file.Height)
    $g.Dispose(); $file.Dispose()
    $copy
}

function New-Canvas([int]$w, [int]$h) {
    $b = New-Object Drawing.Bitmap $w, $h, ([Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $b.SetResolution(96, 96)
    $b
}

$out = Join-Path $repo 'assets\screenshots'
$site = Join-Path $repo 'site\img\shots'
New-Item -ItemType Directory -Force $out, $site | Out-Null
Get-ChildItem $out, $site -Filter *.png | Remove-Item

function Save-Shot($bitmap, [string]$name, [bool]$siteOnly) {
    $path = Join-Path $(if ($siteOnly) { $site } else { $out }) "$name.png"
    $bitmap.Save($path, [Drawing.Imaging.ImageFormat]::Png)
    if (-not $siteOnly) { Copy-Item $path $site }
    '{0,-28} {1}x{2}  {3:N0} KB' -f $name, $bitmap.Width, $bitmap.Height, ((Get-Item $path).Length / 1KB)
    $bitmap.Dispose()
}

function Save-Window([string]$name, [string]$source, [float]$scale, [bool]$dark, [bool]$siteOnly) {
    $image = Read-Image $source
    $canvas = New-Canvas $image.Width $image.Height
    $g = [Drawing.Graphics]::FromImage($canvas)
    Add-Window $g $image 0 0 $scale $dark
    $g.Dispose(); $image.Dispose()
    Save-Shot $canvas $name $siteOnly
}

# A plain file manager window, 900x560 at double size, with the real search bar in its corner.
function Save-Explorer([string]$theme) {
    $dark = $theme -eq 'dark'
    $c = if ($dark) {
        @{ bg = '#1b1e23'; base = '#14161a'; line = '#2e333b'; text = '#eceef1'; dim = '#a9b1bc'; pick = '#262a31'; folder = '#dea83a' }
    } else {
        @{ bg = '#ffffff'; base = '#f1f3f6'; line = '#e1e5ea'; text = '#1a1e24'; dim = '#566070'; pick = '#e9edf3'; folder = '#f0bb4b' }
    }
    $s = 2; $w = 900; $h = 560
    $window = New-Canvas ($w * $s) ($h * $s)
    $g = [Drawing.Graphics]::FromImage($window)
    $g.SmoothingMode = 'AntiAlias'
    $g.TextRenderingHint = 'AntiAliasGridFit'
    $g.ScaleTransform($s, $s)
    $fill = { param($color, $x, $y, $fw, $fh) $b = New-Object Drawing.SolidBrush (Get-Color $color); $g.FillRectangle($b, $x, $y, $fw, $fh) }
    $font = New-Object Drawing.Font 'Segoe UI', 13, ([Drawing.FontStyle]::Regular), ([Drawing.GraphicsUnit]::Pixel)
    $small = New-Object Drawing.Font 'Segoe UI', 12, ([Drawing.FontStyle]::Regular), ([Drawing.GraphicsUnit]::Pixel)
    $write = { param($text, $x, $y, $color, $f) $g.DrawString($text, $f, (New-Object Drawing.SolidBrush (Get-Color $color)), [float]$x, [float]$y) }
    $folderIcon = { param($x, $y)
        $b = New-Object Drawing.SolidBrush (Get-Color $c.folder)
        $g.FillRectangle($b, $x, ($y + 1), 7, 4); $g.FillRectangle($b, $x, ($y + 3), 16, 10) }
    $fileIcon = { param($x, $y)
        $pen = New-Object Drawing.Pen (Get-Color $c.dim), 1
        $g.DrawRectangle($pen, ($x + 2.5), ($y + 0.5), 11, 14)
        $g.DrawLine($pen, ($x + 5), ($y + 6), ($x + 11), ($y + 6)); $g.DrawLine($pen, ($x + 5), ($y + 9), ($x + 11), ($y + 9)) }

    & $fill $c.bg 0 0 $w $h
    & $fill $c.base 0 0 $w 40
    & $folderIcon 14 13
    & $write 'Northwind' 36 11 $c.text $font
    $pen = New-Object Drawing.Pen (Get-Color $c.dim), 1
    $g.DrawLine($pen, 782, 20, 792, 20); $g.DrawRectangle($pen, 822, 15, 10, 10)
    $g.DrawLine($pen, 864, 15, 874, 25); $g.DrawLine($pen, 874, 15, 864, 25)
    & $write "This PC   $([char]0x203A)   Work (D:)   $([char]0x203A)   Clients   $([char]0x203A)   Northwind" 14 53 $c.text $font
    & $fill $c.line 0 84 $w 1
    & $fill $c.line 180 85 1 451
    $y = 98
    foreach ($place in 'Desktop', 'Documents', 'Downloads', 'Pictures', 'System (C:)', 'Work (D:)', 'Media (E:)') {
        if ($place -eq 'Work (D:)') { & $fill $c.pick 8 ($y - 5) 164 28 }
        & $folderIcon 20 ($y + 2); & $write $place 44 $y $c.text $font
        $y += 30
    }
    & $write 'Name' 196 94 $c.dim $small; & $write 'Date modified' 520 94 $c.dim $small
    & $write 'Type' 660 94 $c.dim $small; & $write 'Size' 830 94 $c.dim $small
    & $fill $c.line 181 118 ($w - 181) 1
    $y = 127
    $rows = @(
        @('Contracts', '3 Dec 2026', 'Folder', ''), @('Correspondence', '15 Dec 2026', 'Folder', ''),
        @('Photos', '2 Nov 2026', 'Folder', ''), @('Reports', '18 Dec 2026', 'Folder', ''),
        @('agenda.txt', '14 Dec 2026', 'Text document', '2 KB'), @('budget 2027.xlsx', '11 Dec 2026', 'Spreadsheet', '86 KB'),
        @('floor plan.pdf', '29 Nov 2026', 'PDF document', '3.1 MB'), @('kick-off notes.md', '4 Nov 2026', 'Markdown file', '6 KB'),
        @('logo.svg', '4 Nov 2026', 'SVG image', '4 KB'), @('offer.docx', '30 Oct 2026', 'Document', '58 KB'),
        @('replacement parts.csv', '22 Oct 2026', 'CSV file', '19 KB'), @('schedule.xlsx', '20 Oct 2026', 'Spreadsheet', '41 KB'),
        @('site visit.mp4', '12 Oct 2026', 'Video', '212 MB'))
    foreach ($r in $rows) {
        if ($r[0] -eq 'Contracts') { & $fill $c.pick 186 ($y - 4) ($w - 192) 28 }
        if ($r[2] -eq 'Folder') { & $folderIcon 198 ($y + 2) } else { & $fileIcon 198 ($y + 2) }
        & $write $r[0] 224 $y $c.text $font; & $write $r[1] 520 $y $c.dim $font; & $write $r[2] 660 $y $c.dim $font; & $write $r[3] 830 $y $c.dim $font
        $y += 31
    }
    & $fill $c.base 0 536 $w 24; & $fill $c.line 0 536 $w 1
    & $write '13 items' 14 540 $c.dim $small
    $g.ResetTransform()

    $bar = Read-Image "bar-8-$theme@2"
    $margin = 10 * $s
    $x = $w * $s - $bar.Width - $margin; $y = $h * $s - $bar.Height - $margin
    for ($i = 20; $i -ge 1; $i--) {
        $soft = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb($(if ($dark) { 8 } else { 2 }), 0, 0, 0))
        $g.FillPath($soft, (Get-Outline ($x - 2 * $i) ($y - 2 * $i + 8) ($bar.Width + 4 * $i) ($bar.Height + 4 * $i) (16 + 2 * $i)))
    }
    Add-Window $g $bar $x $y $s $dark
    $g.Dispose(); $bar.Dispose()
    $canvas = New-Canvas ($w * $s) ($h * $s)
    $g = [Drawing.Graphics]::FromImage($canvas)
    Add-Window $g $window 0 0 $s $dark
    $g.Dispose(); $window.Dispose()
    Save-Shot $canvas "explorer-$theme"
}

foreach ($theme in 'light', 'dark') {
    Save-Explorer $theme
    foreach ($shot in $docs) {
        Save-Window ($shot[0] -replace '\{t\}', $theme) ($shot[1] -replace '\{t\}', $theme) $shot[2] ($theme -eq 'dark') $true
    }
    foreach ($shot in $shots) {
        Save-Window ($shot[0] -replace '\{t\}', $theme) ($shot[1] -replace '\{t\}', $theme) $shot[2] ($theme -eq 'dark')
    }
}
foreach ($shot in $single) { Save-Window $shot[0] $shot[1] $shot[2] $shot[3] }
