param([Parameter(Mandatory=$true)][string]$Preview,[int]$Existing=0,
      [switch]$CheckBudget, [switch]$CloseAfter)
$ErrorActionPreference="Stop"
if($CloseAfter -and $Existing){throw 'CloseAfter applies only to previews started by this script'}
$exe=(Resolve-Path -LiteralPath $Preview).Path
if((Split-Path $exe -Leaf) -ne "Prism-Blood.exe"){throw "Run against the preview executable only"}
$start=[System.Diagnostics.ProcessStartInfo]::new()
$start.FileName=$exe
$start.WorkingDirectory=Split-Path $exe
$start.CreateNoWindow=$true
$start.UseShellExecute=$false
$clock=[Diagnostics.Stopwatch]::StartNew()
$app=if($Existing){Get-Process -Id $Existing}else{[System.Diagnostics.Process]::Start($start)}
try {
 while(!$app.HasExited -and $clock.Elapsed.TotalSeconds -lt 15){
  $app.Refresh()
  if($app.MainWindowHandle -ne 0){break}
  Start-Sleep -Milliseconds 20
 }
 if($app.HasExited){throw "Exited during startup $($app.ExitCode)"}
 if(!$app.MainWindowHandle){throw "No native window detected"}
 if($app.Path -ne $exe){throw 'Executable mismatch'}
 "Window detected after $($clock.ElapsedMilliseconds) ms, PID $($app.Id)"
 $clock.Restart()
 $rows=while($clock.Elapsed.TotalSeconds -lt 75){
  $tree=Get-CimInstance Win32_PerfRawData_PerfProc_Process
  $root=$tree|Where-Object IDProcess -eq $app.Id
  if(!$root -or $app.HasExited){throw 'Preview closed early'}
  $child=@($tree|Where-Object CreatingProcessID -eq $app.Id)
  if($child|Where-Object Name -NotLike 'conhost*'){throw 'Unexpected child'}
  $owned=@($root)+$child
  $elapsed=$clock.Elapsed.TotalSeconds
  if($elapsed -ge 15 -and $elapsed -lt 75){
    if($root.WorkingSetPrivate -le 0 -or $root.PrivateBytes -le 0){throw 'Missing memory counters'}
    $gpu=Get-CimInstance Win32_PerfRawData_GPUPerformanceCounters_GPUProcessMemory -Filter "Name LIKE 'pid_$($app.Id)_%'" -ErrorAction SilentlyContinue |
      Where-Object { $_.Name.StartsWith("pid_$($app.Id)_") }
    [pscustomobject]@{
      time=$elapsed
      appMiB=($owned|Measure-Object WorkingSetPrivate -Sum).Sum/1MB
      commitMiB=($owned|Measure-Object PrivateBytes -Sum).Sum/1MB
      gpuMiB=if($gpu){(($gpu|Measure-Object DedicatedUsage -Sum).Sum+($gpu|Measure-Object SharedUsage -Sum).Sum)/1MB}
    }
  }
  Start-Sleep -Milliseconds 500
 }
 if($rows.Count -lt 30 -or $rows[0].time -gt 18 -or $rows[-1].time -lt 72){throw 'Incomplete sample'}
 for($i=1; $i -lt $rows.Count; $i++){
  if($rows[$i].time - $rows[$i-1].time -gt 3){throw 'Gap in idle sampling'}
 }
 $rows|Export-Csv -LiteralPath "$exe.local"
 $rows|Measure-Object -Property appMiB,commitMiB,gpuMiB -Average -Maximum -Minimum|Format-Table Property,Count,Average,Maximum,Minimum
 $app.Refresh()
 $app|Select-Object Id,MainWindowTitle,Responding,CPU
 if($CheckBudget){
  $usage=$rows|Measure-Object appMiB -Average -Maximum
  if(!$app.Responding -or $usage.Average -gt 100 -or $usage.Maximum -ge 200){
    throw "Idle budget failed, average $($usage.Average) MiB, peak $($usage.Maximum) MiB"
  }
 }
} finally {
 if($CloseAfter -and !$app.HasExited){
   $null=$app.CloseMainWindow()
   if(!$app.WaitForExit(5000)){throw "Preview $($app.Id) did not close"}
 }
}
