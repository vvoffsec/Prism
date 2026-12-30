param([int] $Seconds = 600, [switch]$Blood, [switch]$Native,[string]$Acceptance,[switch]$Probe,[switch]$Cleanup,[switch]$Retention,[switch]$ProjectFiles,[switch]$FileExpiry,[switch]$Panel)
$ErrorActionPreference='Stop'
$profileName = if($Native){"dev.prism.nativebatch"}elseif($Blood){'dev.prism.bloodtest'}else{'dev.prism.phaseonetest'}
$expected = if($Native){"prism"}elseif($Blood){'prism-fixture'}else{'phaseone'}
$dir = Join-Path $env:LOCALAPPDATA $profileName
if($Acceptance){
  if($Acceptance -notmatch '^[0-9a-f]{32}$'){throw 'Expected an acceptance run ID'}
  $dir = Join-Path $env:LOCALAPPDATA "PrismHybridQA/$Acceptance"
}
$rootId = [int](Get-Content -Raw -LiteralPath (Join-Path $dir 'driver.json') | ConvertFrom-Json).pid
if ($Acceptance){
  $hostPath=(Get-Process -Id $rootId).Path
  if((Split-Path $hostPath) -ne (Resolve-Path "$PSScriptRoot/../../src-tauri/target/release/deps").Path -or
     (Split-Path $hostPath -Leaf) -notmatch '^prism-[0-9a-f]+\.exe$'){throw 'Release test binary required'}
}elseif ((Get-Process -Id $rootId).ProcessName -ne $expected) {throw 'Test build required'}
if ($Native -and (Get-Process -Id $rootId).Path -ne (Resolve-Path "$PSScriptRoot/../../src-tauri/target/fixture/prism.exe").Path){throw 'Native fixture required'}
$path = Join-Path $dir "load-$rootId.csv"
$previous=@{}
$clock=[Diagnostics.Stopwatch]::StartNew()
while($clock.Elapsed.TotalSeconds -lt $Seconds){
  $tree=Get-CimInstance Win32_PerfRawData_PerfProc_Process
  $groups=@{$rootId='app'}
  for($level=0;$level -lt 14;$level++){
    $n=$groups.Count
    foreach($proc in $tree){
      $id=[int]$proc.IDProcess
      $parent=[int]$proc.CreatingProcessID
      if($id -gt 0 -and !$groups.ContainsKey($id) -and $groups.ContainsKey($parent)){
        $groups[$id]=if($proc.Name -match '^(llama-server|prism-kev)'){'engine'}elseif($proc.Name -match '^(codex|agy|claude)'){'cli'}else{$groups[$parent]}
      }
    }
    if($groups.Count -eq $n){break}
  }
  $owned=$tree|Where-Object {$groups.ContainsKey([int]$_.IDProcess)}
  if(!$owned){break}
  $sample=[ordered]@{time=[DateTime]::UtcNow.ToString('o');processes=$groups.Count;appMiB=0;cliMiB=0;engineMiB=0;privateMiB=0;cpu=0;gpuMiB=0;dedicatedMiB=0;workers=0;running=0}
  $current=@{}
  foreach($proc in $owned){
    $id=[int]$proc.IDProcess
    $sample[$groups[$id]+'MiB']+=$proc.WorkingSetPrivate/1MB
    $sample.privateMiB+=$proc.PrivateBytes/1MB
    if($previous.ContainsKey($id)){
      $prev=$previous[$id]
      $dt=[double]$proc.Timestamp_Sys100NS-$prev.Timestamp_Sys100NS
      if($dt -gt 0){$sample.cpu+=100*([double]$proc.PercentProcessorTime-$prev.PercentProcessorTime)/$dt/[Environment]::ProcessorCount}
    }
    $current[$id]=$proc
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
  if($Panel){
    # Two concurrent reviewer processes alone do not establish parallel repairs.
    $fixes=@($db.jobs | Where-Object { $_.fix_paths -and $_.session -and $_.state -eq 'Running' })
    $codex=@($owned | Where-Object Name -Match '^codex(?:#\d+)?$')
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
  [pscustomobject]$sample|Export-Csv -LiteralPath $path -Append
  Start-Sleep -Milliseconds 450
}
