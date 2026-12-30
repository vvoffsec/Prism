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
    & ../../desktop/prepare.ps1 -work $work -Atlas $Atlas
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
