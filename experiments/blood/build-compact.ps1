#requires -Version 7
param(
    [Parameter(Mandatory)][string]$Output,
    [ValidateSet(1024,2048)][int]$Atlas = 1024,
    [switch]$Verify,
    [switch]$Live
)
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or !$env:BLOOD_CACHE_DIR) {
    throw 'Use PowerShell 7 on Windows with BLOOD_CACHE_DIR set to the cache used for blood pkg fetch.'
}
$out = [IO.Path]::GetFullPath($Output, $PWD.Path)
$work = Join-Path $out ("build-" + [guid]::NewGuid().ToString('N'))
$null = New-Item -ItemType Directory -Path "$work/prism", "$work/pkg"
Push-Location $PSScriptRoot
try {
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
    # The compiler resolves these copies as workspace members. The upstream UI
    # test suite references verify, which is not in the application lock.
    (Get-Content "$ui/package.blood" | Where-Object { $_ -notmatch '^\s*test_deps:' }) |
        Set-Content "$ui/package.blood" -Force
    (Get-Content package.blood -Raw).Replace('source: .Blood, ', '').Replace(', allow_callbacks: ["blood_ui_live_relayout_cb"]', '') |
        Set-Content "$work/prism/package.blood"
    Copy-Item main.blood,verify.blood "$work/prism/"
    'Workspace { members: ["prism", "pkg/*"] }' | Set-Content "$work/workspace.blood"
    if ($Live) {
        Copy-Item ../blood-live/live.blood,../blood-live/pipe.c "$work/prism/"
        $manifest = "$work/prism/package.blood"
        (Get-Content $manifest -Raw).Replace('entry: "prism.main"', @'
entry: "prism.live.main"
    ffi: .Some { value: Ffi {
        symbols: ["prism_poll", "prism_action"]
        windows: Link { c_sources: ["pipe.c"], c_flags: ["-std=c23"] }
    } }
'@) | Set-Content $manifest
        Set-Location $work
        blood build prism.live.main --release --offline -o "$out/Prism-Live.exe"
        if ($LASTEXITCODE) { throw 'Live UI build failed.' }
        return
    }
    Set-Location $work
    blood build prism.main --release --offline -o "$out/Prism-Blood.exe"
    if ($LASTEXITCODE) { throw 'Window build failed.' }
    blood build prism.preview.main --release --offline -o "$out/render.exe"
    if ($LASTEXITCODE) { throw 'Renderer build failed.' }
    if ($Verify) {
        blood build prism.verify.main --release --offline -o "$out/verify.exe"
        if ($LASTEXITCODE) { throw 'Verification build failed.' }
    }
} finally {
    Pop-Location
}
