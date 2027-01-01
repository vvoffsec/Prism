#requires -Version 7
# Exercise the sampler against deterministic PerfProc snapshots without starting a provider.
$ErrorActionPreference='Stop'
function New-PerfRow($id,$parent,$start,$name,$mib,$cpu=0) {
  [pscustomobject]@{
    IDProcess=$id; CreatingProcessID=$parent; ElapsedTime=$start; Name=$name
    WorkingSetPrivate=$mib*1MB; PrivateBytes=$mib*2MB
    PercentProcessorTime=$cpu; Timestamp_Sys100NS=$start+100
    CommandLine='sensitive'
  }
}
function Assert-Equal($actual,$expected,$label) {
  if($actual -ne $expected){throw "$label expected $expected, got $actual"}
}
$original=$env:LOCALAPPDATA
$temp=Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
try {
  $env:LOCALAPPDATA=$temp
  $profileDir=New-Item -ItemType Directory -Path "$temp/dev.prism.phaseonetest"
  '{"pid":10}' | Set-Content "$profileDir/driver.json"
  '{"jobs":[]}' | Set-Content "$profileDir/state.json"
  function Get-Process($Id) {
    if($Id -eq 10){
      [pscustomobject]@{ProcessName='phaseone';StartTime=[datetime]::FromFileTimeUtc(100);PeakWorkingSet64=80MB}
    }elseif($Id -eq 20){
      # The first UI exited and its PID was reused before Get-Process ran.
      [pscustomobject]@{StartTime=[datetime]::FromFileTimeUtc(400);PeakWorkingSet64=3GB}
    }
  }
  function Start-Sleep($Milliseconds) {}
  $root=New-PerfRow 10 1 100 phaseone 60
  $frames=[Collections.Queue]::new()
  # An unrelated browser outlived its parent. A fresh UI now has that parent's PID.
  $frames.Enqueue(@(
    $root
    New-PerfRow 20 10 300 Prism-UI 5 100
    New-PerfRow 30 20 200 browser 1900
    New-PerfRow 31 30 350 renderer 73
  ))
  $frames.Enqueue(@(
    $root
    New-PerfRow 0 10 100 Idle 13
    New-PerfRow 0 10 100 _Total 55
    New-PerfRow ([uint32]::MaxValue) 10 100 unavailable 72
    New-PerfRow 22 21 600 helper 4
    New-PerfRow 21 20 500 codex 20
    New-PerfRow 21 20 500 codex 20
    New-PerfRow 20 10 400 Prism-UI 2048
    New-PerfRow 23 10 500 llama-server 1024
    New-PerfRow 24 23 501 helper 8
  ))
  # A known child survives its launcher. Its siblings have exited.
  $frames.Enqueue(@($root; New-PerfRow 22 21 600 helper 5; New-PerfRow 25 10 650 'Prism-UI#1' 1))
  $frames.Enqueue(@(New-PerfRow 10 1 700 unrelated 1))
  function Get-CimInstance($ClassName,$Property,$ErrorAction) {
    if($ClassName -eq 'Win32_PerfRawData_PerfProc_Process' -and $frames.Count){$frames.Dequeue()}
  }
  & "$PSScriptRoot/sample.ps1" -Seconds 5
  $load=Import-Csv "$profileDir/load-10.csv"
  Assert-Equal $load[0].appMiB 65 'stale parent PID'
  Assert-Equal $load.Count 3 'reused root ends sampling'
  Assert-Equal $load[1].appMiB 2108 'real peak'
  Assert-Equal $load[1].cliMiB 24 'unique CLI descendants'
  Assert-Equal $load[1].engineMiB 1032 'engine descendants'
  Assert-Equal $load[1].cpu 0 'reused PID does not inherit previous CPU time'
  Assert-Equal $load[2].cliMiB 5 'surviving helper'
  $details=Import-Csv "$profileDir/processes-10.csv"
  Assert-Equal ($details[0].PSObject.Properties.Name -join ',') 'time,name,pid,parentPid,startFileTimeUtc,group,workingSetPrivateBytes,privateBytes,peakWorkingSetBytes' 'evidence columns'
  foreach($sample in $load){
    $rows=@($details | Where-Object time -eq $sample.time)
    Assert-Equal $rows.Count $sample.processes 'process count'
    foreach($category in 'app','cli','engine'){
      $sum=($rows | Where-Object group -eq $category | Measure-Object workingSetPrivateBytes -Sum).Sum
      Assert-Equal ($sum/1MB) $sample."${category}MiB" "$category private working set"
    }
    Assert-Equal (($rows | Measure-Object privateBytes -Sum).Sum/1MB) $sample.privateMiB 'private commit'
  }
  $peak=$details | Where-Object workingSetPrivateBytes -eq 2147483648
  Assert-Equal $peak.name 'Prism-UI' 'peak process name'
  Assert-Equal $peak.pid 20 'peak PID'
  Assert-Equal $peak.parentPid 10 'peak parent'
  Assert-Equal $peak.startFileTimeUtc 400 'peak birth'
  Assert-Equal $peak.peakWorkingSetBytes 3GB 'UI lifetime peak'
  Assert-Equal ($details | Where-Object startFileTimeUtc -eq 300).peakWorkingSetBytes '' 'no stale lifetime peak'
  Assert-Equal ($details | Where-Object pid -eq 25).peakWorkingSetBytes '' 'UI exited before peak lookup'
  Assert-Equal ($details | Where-Object pid -eq 10)[0].peakWorkingSetBytes 80MB 'root lifetime peak'
  $frames.Enqueue(@(New-PerfRow 22 10 600 helper 5))
  & "$PSScriptRoot/sample.ps1" -Seconds 5
  Assert-Equal (Import-Csv "$profileDir/load-10.csv").Count 3 'missing root ends sampling'
  # Windows process counter instance names are shared across the entire snapshot.
  $counters=@{}
  foreach($name in 'ID Process','Creating Process ID','Elapsed Time','Working Set - Private','Private Bytes','% Processor Time'){
    $counters[$name]=@{}
  }
  foreach($row in @($root; New-PerfRow 20 10 300 'prism-ui#1' 5; New-PerfRow 30 20 200 browser 1900)){
    $key=$row.Name
    $counters['ID Process'][$key]=@{RawValue=$row.IDProcess}
    $counters['Creating Process ID'][$key]=@{RawValue=$row.CreatingProcessID}
    $counters['Elapsed Time'][$key]=@{RawValue=$row.ElapsedTime}
    $counters['Working Set - Private'][$key]=@{RawValue=$row.WorkingSetPrivate}
    $counters['Private Bytes'][$key]=@{RawValue=$row.PrivateBytes}
    $counters['% Processor Time'][$key]=@{RawValue=0;Sample=@{TimeStamp100nSec=400}}
  }
  $source=[pscustomobject]@{ Data=$counters; Calls=0 }
  $source|Add-Member ScriptMethod ReadCategory {
    $this.Calls++
    if($this.Calls -gt 2){return @{'ID Process'=@{}}}
    if($this.Calls -eq 2){
      $this.Data['% Processor Time']['phaseone']=@{RawValue=5000000;Sample=@{TimeStamp100nSec=10000400}}
    }
    return $this.Data
  }
  & "$PSScriptRoot/sample.ps1" -Seconds 5 -ProcessCounter $source
  $direct=Import-Csv "$profileDir/load-10.csv"
  Assert-Equal $direct.Count 5 'two direct samples'
  Assert-Equal $direct[-2].time ([datetime]::FromFileTimeUtc(400).ToString('o')) 'snapshot time'
  Assert-Equal $direct[-1].time ([datetime]::FromFileTimeUtc(10000400).ToString('o')) 'second snapshot time'
  Assert-Equal ([Math]::Round([double]$direct[-1].cpu * [Environment]::ProcessorCount, 5)) 50 'half core used'
  Assert-Equal $direct[-1].appMiB 65 'direct snapshot excludes stale child'
  Assert-Equal $direct[-1].privateMiB 130 'direct snapshot private commit'
  $ui=New-PerfRow 20 10 300 'prism-ui#1' 5
  '{"jobs":[],"candidates":{"one":{"intent":null},"two":{"intent":null}}}' | Set-Content "$profileDir/state.json"
  $git=New-PerfRow 40 10 500 git 12
  $console=New-PerfRow 30 20 400 'conhost#7' 1
  $frames.Enqueue(@($root,$ui,$git))
  $frames.Enqueue(@($root,$git))
  $frames.Enqueue(@($root,$ui))
  $frames.Enqueue(@($root,$ui,$console))
  # Finish the hold during the penultimate capture. Require one more complete
  # capture before teardown, even when the in-flight row already looks idle.
  function Invoke-IntegrationSample {
    function Get-CimInstance($ClassName,$Property,$ErrorAction) {
      if($ClassName -eq 'Win32_PerfRawData_PerfProc_Process' -and $frames.Count){
        if($frames.Count -eq 3){Set-Content "$profileDir/integration-end.txt" ''}
        $frames.Dequeue()
      }
    }
    $expected=(Import-Csv "$profileDir/load-10.csv").Count + $frames.Count
    $frames.Enqueue(@($root)) # The window has closed.
    & "$PSScriptRoot/sample.ps1" -Seconds 5 -Integration
    $rows=Import-Csv "$profileDir/load-10.csv"
    Assert-Equal $rows.Count $expected 'keep every row through final capture and stop before teardown'
    Assert-Equal (Get-Content "$profileDir/integration-sampled.txt" -Raw) $rows[-1].time 'acknowledge final capture'
    Remove-Item -LiteralPath "$profileDir/integration-end.txt","$profileDir/integration-sampled.txt"
    $frames.Clear()
  }
  Invoke-IntegrationSample
  $integration=Import-Csv "$profileDir/load-10.csv"
  Assert-Equal $integration[-4].running 1 'Git child still active'
  Assert-Equal $integration[-3].running 1 'missing window'
  Assert-Equal $integration[-2].running 0 'host and window only'
  Assert-Equal $integration[-1].running 0 'host, window and UI console only'
  Assert-Equal $integration[-1].appMiB 66 'window console counts towards memory'
  $frames.Enqueue(@($root,$ui,(New-PerfRow 61 10 450 codex 0)))
  $frames.Enqueue(@($root,$ui,(New-PerfRow 62 10 475 llama-server 0)))
  Invoke-IntegrationSample
  $provider=Import-Csv "$profileDir/load-10.csv"
  Assert-Equal $provider[-2].workers 1 'CLI with zero resident pages'
  Assert-Equal $provider[-1].workers 1 'engine with zero resident pages'
  '{"jobs":[],"candidates":{"one":{"intent":{"op":"Capture"}}}}' | Set-Content "$profileDir/state.json"
  $frames.Enqueue(@($root,$ui))
  $frames.Enqueue(@($root,$ui))
  Invoke-IntegrationSample
  Assert-Equal (Import-Csv "$profileDir/load-10.csv")[-1].running 1 'active integration'
  '{"jobs":[],"candidates":{},"batches":[{"state":"Queued"}]}' | Set-Content "$profileDir/state.json"
  $frames.Enqueue(@($root,$ui))
  $frames.Enqueue(@($root,$ui))
  Invoke-IntegrationSample
  Assert-Equal (Import-Csv "$profileDir/load-10.csv")[-1].running 1 'pending verification without a child'
  '{"jobs":[],"candidates":{}}' | Set-Content "$profileDir/state.json"
  $frames.Enqueue(@($root,$ui,$git))
  $frames.Enqueue(@($root))
  Invoke-IntegrationSample
  $late=Import-Csv "$profileDir/load-10.csv"
  Assert-Equal $late[-2].running 1 'activity during end signal'
  Assert-Equal $late[-1].running 1 'missing window on final capture'
  $failed=$false
  try { & "$PSScriptRoot/sample.ps1" -Seconds 5 -Integration } catch { $failed=$true }
  Assert-Equal $failed $true 'driver exited without end signal'
  Assert-Equal (Test-Path "$profileDir/integration-sampled.txt") $false 'no acknowledgment on failure'
  Write-Host 'Sampler checks passed.'
} finally {
  $env:LOCALAPPDATA=$original
  if($profileDir -and $profileDir.FullName -eq (Join-Path $temp 'dev.prism.phaseonetest')){
    Remove-Item -LiteralPath $temp -Recurse -Force
  }
}
