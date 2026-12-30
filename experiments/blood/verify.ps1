#requires -Version 7
param([Parameter(Mandatory)][string]$Control, [Parameter(Mandatory)][string]$Compact)
$ErrorActionPreference = 'Stop'
$paths = @((Resolve-Path "$Control/verify.exe").Path, (Resolve-Path "$Compact/verify.exe").Path)
if ($paths[0] -eq $paths[1]) { throw 'Provide two different builds.' }
foreach ($mode in '0','1') {
    $baseline = @{}
    foreach ($exe in $paths) {
        $dir = Join-Path (Split-Path $exe) ("frames-" + [guid]::NewGuid().ToString('N'))
        $null = New-Item -ItemType Directory -Path $dir
        $start = [Diagnostics.ProcessStartInfo]::new($exe)
        $start.UseShellExecute = $false
        $start.CreateNoWindow = $true
        $start.WorkingDirectory = $dir
        $start.Environment['BLOOD_UI_CLEARTYPE'] = $mode
        $app = [Diagnostics.Process]::Start($start)
        $app.WaitForExit()
        if ($app.ExitCode) { throw "$exe failed with exit code $($app.ExitCode)" }
        $frames = Get-ChildItem -LiteralPath $dir -Filter '*.png' -File
        if ($frames.Count -ne 120) { throw "Incomplete frames in $dir" }
        foreach ($frame in $frames) {
            $hash = (Get-FileHash $frame.FullName).Hash
            if ($exe -eq $paths[0]) {
                $baseline[$frame.Name] = $hash
            } elseif ($baseline[$frame.Name] -ne $hash) {
                throw "Frame mismatch with BLOOD_UI_CLEARTYPE=$mode at $($frame.FullName)"
            }
        }
        if (($baseline.Values | Sort-Object -Unique).Count -lt 24) { throw 'Unexpected repeated frames' }
    }
    "BLOOD_UI_CLEARTYPE=$mode matched 120 PNGs at 1x and 2x"
}
