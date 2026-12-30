# Run from a Blood package with a pinned package.lock.
param([string]$work, [int]$Atlas = 1024)
$ErrorActionPreference='Stop'
# Verify the pinned package set before copying it. Never patch the shared cache.
blood check --offline
if ($LASTEXITCODE) { throw 'Run blood pkg fetch with Blood 0.0.27 first.' }
$lock = Get-Content package.lock -Raw
foreach ($dep in [regex]::Matches($lock, 'blake3:([0-9a-f]{64})')) {
    $source = Join-Path $env:BLOOD_CACHE_DIR "v1/pkgs/$($dep.Groups[1].Value)"
    Copy-Item -LiteralPath $source -Destination "$work/pkg/$($dep.Groups[1].Value)" -Recurse
}
$ui = "$work/pkg/9b63e2e72b735391924212712d9264400f9f985aee7670727241412f19fac1b1"
$header = "$ui/win/ui_win.h"
if ((Get-FileHash $header).Hash -ne '3CF0022438702DC58AC6724A9208DC730AD6958F57E6A12BE05C4A0BA5363986') {
    throw 'Unexpected Blood UI header. Review atlas size and texture constraints before updating.'
}
$config = Get-Content $header -Raw
$define = 'UI_ATLAS_DIM         2048u'
if (!$config.Contains($define)) { throw 'Atlas definition changed.' }
$config.Replace($define, "UI_ATLAS_DIM         $($Atlas)u") | Set-Content $header -NoNewline -Force
# The unified host uses one height for painting, hover and hit testing.
$shell = "$ui/win/shell_win.c"
if ((Get-FileHash $shell).Hash -ne 'D914BB3BB34EC90657BF5D605224851BADC9BA132329CBB0354CCDEC8C78FEAD') {
    throw 'Review the unified title bar before upgrading Blood UI.'
}
$code = Get-Content $shell -Raw
$code.Replace('WIN_CAPTION_BTN_H               32.0f','WIN_CAPTION_BTN_H               44.0f') | Set-Content $shell -NoNewline -Force
# The compiler resolves these copies as workspace members. The upstream UI
# test suite references verify, which is not in the application lock.
(Get-Content "$ui/package.blood" | Where-Object { $_ -notmatch '^\s*test_deps:' }) |
    Set-Content "$ui/package.blood" -Force
Copy-Item ../src-tauri/icons/icon.ico "$work/prism/icon.ico"
(Get-Content package.blood -Raw).Replace('source: .Blood, ', '').Replace(', allow_callbacks: ["blood_ui_live_relayout_cb"]', '').Replace('version: "0.1.0"', 'version: "0.1.0", windows: Windows { icon: "icon.ico", product: "Prism", description: "Prism" }') |
    Set-Content "$work/prism/package.blood"
