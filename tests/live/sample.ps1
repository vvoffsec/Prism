param([int] $Seconds = 600, [switch]$Blood, [switch]$Native,[string]$Acceptance,[switch]$Probe,[switch]$Cleanup,[switch]$Retention,[switch]$ProjectFiles,[switch]$FileExpiry,[switch]$Panel,$ProcessCounter,[switch]$Integration)
$ErrorActionPreference='Stop'
$profileName = if($Native){"dev.prism.nativebatch"}elseif($Blood){'dev.prism.bloodtest'}else{'dev.prism.phaseonetest'}
$expected = if($Native){"prism"}elseif($Blood){'prism-fixture'}else{'phaseone'}
$dir = Join-Path $env:LOCALAPPDATA $profileName
if($Acceptance){
  if($Acceptance -notmatch '^[0-9a-f]{32}$'){throw 'Expected an acceptance run ID'}
  $dir = Join-Path $env:LOCALAPPDATA "PrismHybridQA/$Acceptance"
}
$rootId = [int](Get-Content -Raw -LiteralPath (Join-Path $dir 'driver.json') | ConvertFrom-Json).pid
$rootProcess=Get-Process -Id $rootId
$rootStart=$rootProcess.StartTime.ToFileTimeUtc()
if ($Acceptance){
  $hostPath=$rootProcess.Path
  $release=(Resolve-Path "$PSScriptRoot/../../src-tauri/target/release").Path
  $relative=[IO.Path]::GetRelativePath($release,$hostPath)
  # Cargo 1.101 places this test in build/prism/<hash>/out instead of deps.
  if($relative -notmatch '^deps\\prism-[0-9a-f]+\.exe$' -and
     $relative -notmatch '^build\\prism\\([0-9a-f]{16})\\out\\prism-\1\.exe$'){throw 'Release test binary required'}
}elseif ($rootProcess.ProcessName -ne $expected) {throw 'Test build required'}
if ($Native -and $rootProcess.Path -ne (Resolve-Path "$PSScriptRoot/../../src-tauri/target/fixture/prism.exe").Path){throw 'Native fixture required'}
$path = Join-Path $dir "load-$rootId.csv"
$detailsPath = Join-Path $dir "processes-$rootId.csv"
$previous=@{}
$clock=[Diagnostics.Stopwatch]::StartNew()
while($clock.Elapsed.TotalSeconds -lt $Seconds){
  # A signal arriving during this capture still needs a fresh snapshot.
  $finalCapture=$Integration -and [IO.File]::Exists("$dir/integration-end.txt")
  # Raw PerfProc ElapsedTime is the process start FILETIME, not its age.
  if($ProcessCounter){
    # Read all counters at once so instance suffixes refer to the same process.
    $snapshot=$ProcessCounter.ReadCategory()
    $tree=foreach($key in $snapshot['ID Process'].Keys){
      $birth=$snapshot['Elapsed Time'][$key].RawValue
      if($birth -lt $rootStart){continue}
      $cpu=$snapshot['% Processor Time'][$key]
      [pscustomobject]@{
        Name=$key; IDProcess=$snapshot['ID Process'][$key].RawValue
        CreatingProcessID=$snapshot['Creating Process ID'][$key].RawValue
        ElapsedTime=$birth; WorkingSetPrivate=$snapshot['Working Set - Private'][$key].RawValue
        PrivateBytes=$snapshot['Private Bytes'][$key].RawValue
        Timestamp_Sys100NS=$cpu.Sample.TimeStamp100nSec; PercentProcessorTime=$cpu.RawValue
      }
    }
  }else{
    $tree=Get-CimInstance Win32_PerfRawData_PerfProc_Process -Property Name,IDProcess,CreatingProcessID,ElapsedTime,WorkingSetPrivate,PrivateBytes,Timestamp_Sys100NS,PercentProcessorTime
  }
  $byId=@{}
  foreach($proc in $tree){
    if($proc.IDProcess -le 0 -or $proc.IDProcess -gt [int]::MaxValue -or $proc.ElapsedTime -lt $rootStart){continue}
    $id=[int]$proc.IDProcess
    if(!$byId.ContainsKey($id) -or $proc.ElapsedTime -gt $byId[$id].ElapsedTime){$byId[$id]=$proc}
  }
  if($byId[$rootId].ElapsedTime -ne $rootStart){break}
  $groups=@{$rootId='app'}
  # Keep observed descendants if their launcher exited between samples.
  foreach($id in $previous.Keys){
    if($byId[$id].ElapsedTime -eq $previous[$id].ElapsedTime){$groups[$id]=$previousGroups[$id]}
  }
  do {
    $n=$groups.Count
    foreach($id in $byId.Keys){
      if($groups.ContainsKey($id)){continue}
      $proc=$byId[$id]
      if($proc.CreatingProcessID -gt [int]::MaxValue){continue}
      $parent=[int]$proc.CreatingProcessID
      # A child may outlive its parent. Windows can then reuse the parent's PID.
      if($groups.ContainsKey($parent) -and $proc.ElapsedTime -ge $byId[$parent].ElapsedTime){
        $groups[$id]=if($proc.Name -match '^(llama-server|prism-kev)'){'engine'}elseif($proc.Name -match '^(codex|agy|claude)'){'cli'}else{$groups[$parent]}
      }
    }
  } while($groups.Count -gt $n)
  $previousGroups=$groups
  $time=if($ProcessCounter){[DateTime]::FromFileTimeUtc([long]$byId[$rootId].Timestamp_Sys100NS)}else{[DateTime]::UtcNow}
  $sample=[ordered]@{time=$time.ToString('o');processes=$groups.Count;appMiB=0;cliMiB=0;engineMiB=0;privateMiB=0;cpu=0;gpuMiB=0;dedicatedMiB=0;workers=0;running=0}
  $current=@{}
  $details=foreach($id in $groups.Keys){
    $proc=$byId[$id]
    $sample[$groups[$id]+'MiB']+=$proc.WorkingSetPrivate/1MB
    $sample.privateMiB+=$proc.PrivateBytes/1MB
    if($previous[$id].ElapsedTime -eq $proc.ElapsedTime){
      $prev=$previous[$id]
      $dt=[double]$proc.Timestamp_Sys100NS-$prev.Timestamp_Sys100NS
      if($dt -gt 0){$sample.cpu+=100*([double]$proc.PercentProcessorTime-$prev.PercentProcessorTime)/$dt/[Environment]::ProcessorCount}
    }
    $current[$id]=$proc
    # Lifetime peak includes shared pages and is never used for the private memory gate.
    $peak=$null
    if($id -eq $rootId -or $proc.Name -match '^Prism-UI(?:#\d+)?$'){
      $live=Get-Process -Id $id -ErrorAction SilentlyContinue
      # Either property can be unavailable if it exits during the lookup.
      $residentPeak=$live.PeakWorkingSet64
      $started=$live.StartTime
      if($started -and $started.ToFileTimeUtc() -eq $proc.ElapsedTime){$peak=$residentPeak}
    }
    [pscustomobject]@{
      time=$sample.time; name=$proc.Name; pid=$id; parentPid=$proc.CreatingProcessID
      startFileTimeUtc=$proc.ElapsedTime; group=$groups[$id]
      workingSetPrivateBytes=$proc.WorkingSetPrivate; privateBytes=$proc.PrivateBytes; peakWorkingSetBytes=$peak
    }
  }
  $previous=$current
  $gpu=Get-CimInstance Win32_PerfRawData_GPUPerformanceCounters_GPUProcessMemory -ErrorAction SilentlyContinue
  if(!$gpu){$sample.gpuMiB=$null;$sample.dedicatedMiB=$null}
  foreach($g in $gpu){
    if($g.Name -match '^pid_(\d+)_' -and $groups.ContainsKey([int]$Matches[1])){
      $sample.gpuMiB+=($g.DedicatedUsage+$g.SharedUsage)/1MB
      $sample.dedicatedMiB+=$g.DedicatedUsage/1MB
    }
  }
  $db=Get-Content -LiteralPath (Join-Path $dir 'state.json') -Raw | ConvertFrom-Json
  $sample.running=@($db.jobs|Where-Object state -in 'Starting','Checking','Approval','Running','Testing').Count
  $sample.workers=@($db.jobs|Where-Object {$_.state -in 'Approval','Running' -and !$_.planner}).Count
  if($Integration){
    # Idle permits the release host, its window and the window's console.
    # Git and project tests can still be running with no provider jobs.
    $ui=@($details | Where-Object name -Match '^Prism-UI(?:#\d+)?$')
    $pending=$db.candidates.PSObject.Properties.Value | Where-Object intent
    $console=@($details | Where-Object {$_.name -match '^conhost(?:#\d+)?$' -and $_.parentPid -eq $ui[0].pid})
    if($groups.Count -ne (2 + $console.Count) -or $ui.Count -ne 1 -or $pending -or $db.batches.Count){
      $sample.running=[Math]::Max(1,$sample.running)
    }
    # A just-started CLI or engine may have zero resident pages.
    if($details.group -contains 'cli' -or $details.group -contains 'engine'){
      $sample.workers=[Math]::Max(1,$sample.workers)
    }
  }
  if($Panel){
    # Two concurrent reviewer processes alone do not establish parallel repairs.
    $fixes=@($db.jobs | Where-Object { $_.fix_paths -and $_.session -and $_.state -eq 'Running' })
    $codex=@($details | Where-Object Name -Match '^codex(?:#\d+)?$')
    $sample.repairs=[Math]::Min($fixes.Count,$codex.Count)
  }
  # Acceptance and restore are part of the workload even after all CLIs exit.
  if($FileExpiry -and @($db.jobs | Where-Object {
    $_.observations -and @($_.observations[0].outputs | Where-Object location -eq 'Reclaimed').Count -eq 1 -and
      @($_.observations[0].outputs | Where-Object location -eq 'Restored').Count -eq 1
  }).Count -lt 4){
    $sample.running=[Math]::Max(1,$sample.running)
  }
  if($ProjectFiles -and @($db.jobs | Where-Object { $_.observations -and @($_.observations[0].outputs | Where-Object location -eq 'Restored').Count -eq 2 }).Count -lt 4){
    $sample.running=[Math]::Max(1,$sample.running)
  }
  if($Retention -and @($db.jobs | Where-Object { $_.observations -and $_.observations[0].cleanup.location -eq 'Reclaimed' }).Count -lt 4){
    $sample.running=[Math]::Max(1,$sample.running)
  }
  if($Cleanup -and @($db.jobs | Where-Object { $_.observations -and $_.observations[0].cleanup.location -eq 'Restored' }).Count -lt 4){
    $sample.running=[Math]::Max(1,$sample.running)
  }
  # The disposable test worker has its own private state, outside the main job list.
  if($Probe -and $sample.engineMiB -gt 0){$sample.workers=1; $sample.running=1}
  $details|Export-Csv -LiteralPath $detailsPath -Append
  [pscustomobject]$sample|Export-Csv -LiteralPath $path -Append
  if($finalCapture){
    [IO.File]::WriteAllText("$dir/integration-sampled.txt",$sample.time)
    return
  }
  Start-Sleep -Milliseconds 450
}
if($Integration){throw "Driver exited or sampling timed out before the final integration sample in $dir"}
