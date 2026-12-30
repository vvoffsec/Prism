param([Parameter(Mandatory=$true)][string]$Preview,[int]$Existing=0)
$ErrorActionPreference="Stop"
$exe=(Resolve-Path -LiteralPath $Preview).Path
if((Split-Path $exe -Leaf) -ne "Prism-Blood.exe"){throw "Run against the preview executable only"}
$start=[System.Diagnostics.ProcessStartInfo]::new()
$start.FileName=$exe
$start.WorkingDirectory=Split-Path $exe
$start.CreateNoWindow=$true
$start.UseShellExecute=$false
$clock=[Diagnostics.Stopwatch]::StartNew()
$app=if($Existing){Get-Process -Id $Existing}else{[System.Diagnostics.Process]::Start($start)}
if($app.Path -ne $exe){throw 'Executable mismatch'}
while(!$app.HasExited -and $clock.Elapsed.TotalSeconds -lt 15){
 $app.Refresh()
 if($app.MainWindowHandle -ne 0){break}
 Start-Sleep -Milliseconds 20
}
if($app.HasExited){throw "Exited during startup $($app.ExitCode)"}
if(!$app.MainWindowHandle){throw "No native window detected"}
"Window detected after $($clock.ElapsedMilliseconds) ms, PID $($app.Id)"
$clock.Restart()
$rows=while($clock.Elapsed.TotalSeconds -lt 75){
 $tree=Get-CimInstance Win32_PerfRawData_PerfProc_Process
 $root=$tree|Where-Object IDProcess -eq $app.Id
 if(!$root -or $app.HasExited){throw 'Preview closed early'}
 $child=@($tree|Where-Object CreatingProcessID -eq $app.Id)
 if($child|Where-Object Name -NotLike 'conhost*'){throw 'Unexpected child'}
 $owned=@($root)+$child
 if($clock.Elapsed.TotalSeconds -ge 15){
   [pscustomobject]@{time=$clock.Elapsed.TotalSeconds;appMiB=($owned|Measure-Object WorkingSetPrivate -Sum).Sum/1MB;commitMiB=($owned|Measure-Object PrivateBytes -Sum).Sum/1MB}
 }
 Start-Sleep -Milliseconds 500
}
if($rows.Count -lt 30){throw 'Incomplete sample'}
$rows|Export-Csv -LiteralPath "$exe.local" -NoTypeInformation
$rows|Measure-Object -Property appMiB,commitMiB -Average -Maximum -Minimum|Format-Table Property,Count,Average,Maximum,Minimum
$app.Refresh()
$app|Select-Object Id,MainWindowTitle,Responding,CPU
