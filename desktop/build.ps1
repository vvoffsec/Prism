#requires -Version 7
param([switch]$Fixture,[switch]$Run,[switch]$UIOnly,[switch]$HostOnly,[switch]$Offline)
$ErrorActionPreference='Stop'
if(!$IsWindows){throw 'Prism requires Windows x64.'}
if($Offline -and (!$UIOnly -or $Run -or $Fixture -or $HostOnly)){throw 'Offline verification requires UI-only mode without launch.'}
$root=Split-Path $PSScriptRoot
$target="$root/src-tauri/target"
$tool="$root/blood.local"
if(Test-Path "$tool/bin/blood.exe"){$env:PATH="$tool/bin;$tool/llvm;$env:PATH"}
if(!$env:BLOOD_CACHE_DIR){$env:BLOOD_CACHE_DIR="$env:TEMP/prism-blood-027"}
Push-Location $PSScriptRoot
try {
    $out="$target/release"
    if($Fixture){$out="$target/fixture"}
    $null=New-Item -ItemType Directory -Force -Path $out
    if(!$HostOnly){
        if(!(Test-Path "$env:BLOOD_CACHE_DIR/v1/pkgs/9b63e2e72b735391924212712d9264400f9f985aee7670727241412f19fac1b1")){
            if($Offline){throw 'Missing Blood packages in the offline cache.'}
            blood pkg fetch
            if($LASTEXITCODE){throw 'Blood dependencies unavailable.'}
        }
        $scratch=New-Item -ItemType Directory -Path "$target/native-build" -Force
        $work=Join-Path $scratch.FullName ([guid]::NewGuid().ToString('N'))
        $null=New-Item -ItemType Directory -Path "$work/prism", "$work/pkg"
        ./prepare.ps1 -work $work
        Copy-Item main.blood,pipe.c "$work/prism/"
        if($Fixture){
            $source=Get-Content main.blood -Raw
            $source.Replace('// FIXTURE_DRIVER',(Get-Content ../tests/live/driver.blood.inc -Raw)) | Set-Content "$work/prism/main.blood"
        }
        'Workspace { members: ["prism", "pkg/*"] }'|Set-Content "$work/workspace.blood"
        Push-Location $work
        try{
            blood build prism.main --release --offline -o "$out/Prism-UI.exe"
            if($LASTEXITCODE){throw 'Native window build failed.'}
        }finally{Pop-Location}
        # Remove only this build's private copies. Leave failed builds for diagnosis.
        $finished=Get-Item -LiteralPath $work
        if($finished.Parent.FullName -eq $scratch.FullName -and
           $finished.FullName -eq $work -and $finished.Name -match '^[0-9a-f]{32}$' -and
           !$finished.LinkType -and !$scratch.LinkType){
            Remove-Item -LiteralPath $finished.FullName -Recurse -Force
        }
    }
    if(!$UIOnly){
        $options=@()
        if($Fixture){$options=@('--features','live-fixtures','--profile','fixture')}
        else{$options=@('--release')}
        cargo build --manifest-path ../src-tauri/Cargo.toml --locked --bin prism @options
        if($LASTEXITCODE){throw 'Rust host build failed.'}
    }
    if($Run -and !$Fixture){& "$out/prism.exe"}
}finally{Pop-Location}
