#requires -Version 7
param(
    [Parameter(Mandatory)][ValidateSet('local','hosted','routing','profiles','capability_check','memory','phase3','local_review','blind_review','observation','artifact_ui','completion_ui','verification','cleanup_ui','cleanup','retention_ui','retention','project_files_ui','project_files','ownership_ui','auto_files_ui','file_expiry_ui','panel_ui','panel_idle','integration_ui','integration_idle','panel_saved','panel_live','ownership','sources','toolchains','auto_files','file_expiry')][string]$Case,
    [switch]$Live, [ValidatePattern('^[a-f0-9]{32}$')][string]$ContinueHosted, [ValidatePattern('^[a-f0-9]{32}$')][string]$SavedPanel,
    [string]$SecondWeights, [string]$Engine, [string]$Weights, [string]$Kev, [string]$Evidence, [switch]$Stress, [switch]$Opposed, [switch]$Recovery, [switch]$LocalBallot
)
$ErrorActionPreference='Stop'
$Case=$Case.ToLowerInvariant()
if($Case -in 'integration_ui','integration_idle' -and $PSBoundParameters.Count -gt 1){
    throw 'Integration fixtures are offline. Supply only -Case.'
}
if($Case -in 'hosted','blind_review','observation','verification','cleanup','retention','project_files','ownership','sources','toolchains','auto_files','file_expiry','panel_live' -and !$Live){throw 'The hosted run uses allowance. Pass -Live to opt in.'}
if($Opposed -and !$Stress){throw '-Opposed requires -Stress.'}
if($LocalBallot -and ($Case -ne 'panel_live' -or $Stress -or $Recovery)){throw '-LocalBallot requires -Case panel_live -Live without other panel modes.'}
if($Stress -and $Case -ne 'panel_live'){throw '-Stress requires -Case panel_live -Live.'}
if($Recovery -and ($Case -ne 'panel_live' -or $Stress)){throw '-Recovery requires -Case panel_live -Live without -Stress or -Opposed.'}
$root=(Resolve-Path "$PSScriptRoot/../..").Path
Push-Location $root
try{
    if(!(Test-Path src-tauri/target/fixture/Prism-UI.exe)){throw 'Build ./desktop/build.ps1 -Fixture -UIOnly first.'}
    if($Case -in 'toolchains','auto_files','file_expiry'){
        $env:Path="$root/node_modules/@esbuild/win32-x64;$root/node_modules/.bin;$env:Path"
        $env:DOTNET_CLI_TELEMETRY_OPTOUT='1'
        $env:DOTNET_NOLOGO='1'
        foreach($name in 'esbuild.exe','tsc.cmd','dotnet.exe','cmake.exe','ninja.exe'){
            $null=Get-Command $name -CommandType Application -ErrorAction Stop
        }
    }
    $run=[guid]::NewGuid().ToString('N')
    if($ContinueHosted){
        if($Case -ne 'hosted'){throw 'Only a hosted fixture can continue.'}
        $run=$ContinueHosted
    }
    if(($Case -eq 'panel_saved') -ne [bool]$SavedPanel){throw 'Use -Case panel_saved -SavedPanel <recovery run id>.'}
    if($SavedPanel){$run=$SavedPanel}
    $dir="$env:LOCALAPPDATA/PrismHybridQA/$run"
    Write-Host "Run $run"
    $s=[Diagnostics.ProcessStartInfo]::new('cargo')
    $s.WorkingDirectory=$root
    $s.UseShellExecute=$false
    $s.CreateNoWindow=$true
    $s.Environment['PRISM_QA_RUN']=$run
    if($Case -in 'integration_ui','integration_idle'){
        # Both the legacy suite and the project profile run real Node tests.
        $null=Get-Command node.exe -CommandType Application -ErrorAction Stop
        # The local receive-pack drops command overrides. Keep inherited hook
        # settings and templates out of both sides of the disposable push.
        $null=$s.Environment.Remove('GIT_CONFIG_PARAMETERS')
        $s.Environment['GIT_CONFIG_GLOBAL']='NUL'
        $s.Environment['GIT_CONFIG_NOSYSTEM']='1'
        $s.Environment['GIT_TEMPLATE_DIR']=''
        $s.Environment['GIT_CONFIG_COUNT']='1'
        $s.Environment['GIT_CONFIG_KEY_0']='core.hooksPath'
        $s.Environment['GIT_CONFIG_VALUE_0']='NUL'
    }
    if($Engine){$s.Environment['PRISM_LLAMA']=(Resolve-Path -LiteralPath $Engine).Path}
    if($SecondWeights){$s.Environment['PRISM_SECOND_GGUF']=(Resolve-Path -LiteralPath $SecondWeights).Path}
    if($Weights){$s.Environment['PRISM_GGUF']=(Resolve-Path -LiteralPath $Weights).Path}
    if($Kev){$s.Environment['PRISM_KEV_DIR']=(Resolve-Path -LiteralPath $Kev).Path}
    if($Case -eq 'panel_live'){
        if(!$Engine -or !$Weights -or !$Evidence){throw 'Supply -Engine, -Weights and -Evidence for a qualified local model.'}
        # A standalone fixture has no parent desktop provisioning connection.
        # Keep the CLI's own sandbox, permission profile and approvals intact.
        if($s.Environment.Remove('CODEX_WINDOWS_REGISTERED_CORE')){
            Write-Host 'Starting the panel fixture without the parent Codex desktop registration.'
        }
        $s.Environment['PRISM_PANEL_EVIDENCE']=(Resolve-Path -LiteralPath $Evidence).Path
        $s.Environment['PRISM_PANEL_LIVE']=if($LocalBallot){'local'}elseif($Recovery){'recovery'}elseif($Opposed){'opposed'}elseif($Stress){'stress'}else{'1'}
    }
    $old=0
    $null=$s.Environment.Remove('PRISM_QA_SAVED_PANEL')
    if($SavedPanel){$s.Environment['PRISM_QA_SAVED_PANEL']='1'}
    if($ContinueHosted -or $SavedPanel){
        $s.Environment['PRISM_QA_CONTINUE']='1'
        $old=(Get-Content "$dir/driver.json" -Raw|ConvertFrom-Json).pid
    }else{$null=$s.Environment.Remove("PRISM_QA_CONTINUE")}
    $features=if($Case -in 'hosted','blind_review','verification','sources','panel_live','panel_saved','integration_ui','integration_idle'){'--features economy-tests'}else{''}
    $s.Arguments="test --offline --locked --release $features --manifest-path src-tauri/Cargo.toml --bin prism native::acceptance::$Case -- --ignored --exact --nocapture"
    $counter=$null
    if($Recovery -or $Case -in 'panel_saved','integration_idle'){
        # Warm up before starting Prism. Localized counters can use the CIM path.
        try{
            $counter=[Diagnostics.PerformanceCounterCategory]::new('Process')
            $snapshot=$counter.ReadCategory()
            foreach($name in 'ID Process','Creating Process ID','Elapsed Time','Working Set - Private','Private Bytes','% Processor Time'){
                if(!$snapshot[$name]){throw "Missing $name"}
            }
        }catch{
            Write-Warning 'Direct Windows process counters unavailable. Using CIM.'
            $counter=$null
        }
    }
    $p=[Diagnostics.Process]::Start($s)
    if ($LocalBallot -or $Case -in 'artifact_ui','completion_ui','cleanup_ui','retention_ui','project_files_ui','ownership_ui','auto_files_ui','file_expiry_ui','panel_ui','integration_ui') {
        $p.WaitForExit()
        if($p.ExitCode -or !(Test-Path -LiteralPath "$dir/driver.json")){throw "Desktop test failed or did not start, review $dir"}
        if($Case -eq 'integration_ui'){
            foreach($view in 'trust','failed-light','failed-dark','unsent','decision','passed','recent'){
                $capture=Get-Item -LiteralPath "$dir/verification-$view.png"
                if(!$capture.Length){throw "Empty verification capture, review $dir"}
            }
        }
        return
    }
    while(!$p.HasExited){
        Start-Sleep -Milliseconds 250
        if((Test-Path "$dir/driver.json") -and (Get-Content "$dir/driver.json" -Raw|ConvertFrom-Json).pid -ne $old){break}
    }
    if($p.HasExited -or !(Test-Path "$dir/driver.json")){throw 'The integration test did not start.'}
    $seconds=if($Case -eq 'panel_live'){2400}else{1500}
    & "$PSScriptRoot/sample.ps1" -ProcessCounter $counter -Acceptance $run -Seconds $seconds -Panel:($Case -eq 'panel_live') -Probe:($Case -eq 'capability_check') -Cleanup:($Case -eq 'cleanup') -Retention:($Case -eq 'retention') -ProjectFiles:($Case -in 'project_files','ownership','sources','toolchains','auto_files') -FileExpiry:($Case -eq 'file_expiry') -Integration:($Case -eq 'integration_idle')
    $p.WaitForExit()
    $failed=$p.ExitCode
    $driver=Get-Content "$dir/driver.json" -Raw|ConvertFrom-Json
    if($Case -ne 'routing'){
        # Recovery runs one request at a time through local inference and synthesis, with no repairs.
        $mode=if($Recovery){'--recovery'}elseif($Case -in 'profiles','capability_check','local_review'){'--local'}elseif($Case -in 'memory','phase3','panel_idle','panel_saved'){'--ui-only'}elseif($Case -eq 'blind_review'){'--hosted'}else{"--$Case"}
        if($Case -eq 'integration_idle'){
            $marker=(Get-Content -LiteralPath "$dir/integration-idle.txt" -Raw).Trim()
            node tests/live/report.mjs "$dir/load-$($driver.pid).csv" --integration $marker
        }else{
            node tests/live/report.mjs "$dir/load-$($driver.pid).csv" $mode
        }
        if(!$failed -and $LASTEXITCODE){throw 'Memory gate failed.'}
    }
    if($failed){throw "Test failed, review $dir"}
}finally{Pop-Location}
