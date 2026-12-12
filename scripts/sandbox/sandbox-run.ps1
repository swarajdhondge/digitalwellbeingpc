# Runs INSIDE Windows Sandbox. Started by the LogonCommand of the .wsb file that run-release-check.ps1 writes.
# Reads in\job.json, runs the chosen checks, writes out\RESULTS.txt and out\done.txt, then shuts the sandbox down.
# Every check writes lines "PASS <check>: ..." or "FAIL <check>: ..." with Write-Result.

$desk = 'C:\Users\WDAGUtilityAccount\Desktop'
. "$desk\scripts\lib.ps1"
New-Item -ItemType Directory -Force $outRoot | Out-Null
$job = Get-Content "$inRoot\job.json" -Raw | ConvertFrom-Json
Log "job: checks=$($job.Checks -join ',') screen=$($scr.Width)x$($scr.Height) os=$([Environment]::OSVersion.Version)"

# One alert, shown at once with --test-notify, then clicked in the Notification Center. Pulse is on the Settings page
# when the item is clicked, so a click that opens another page is a real change.
function Test-AlertClick([string]$kind, [string]$expect, [scriptblock]$verify, [bool]$exitBeforeClick = $false) {
  $name = "alert-$kind$(if ($exitBeforeClick) { '-exited' })"
  Fresh-State
  $w = Wait-Toast 45 { Start-Pulse $kind -NoWait }
  Shot "$name-toast"
  if ($w -lt 0) { Write-Result 'FAIL' $name 'no toast within 45 s'; return }
  $null = Wait-Pulse-Window 30
  Place-Pulse; $null = Go-Page 'NavSettings'
  Start-Sleep 12                                   # let the banner leave; the item stays in the Notification Center
  if ($exitBeforeClick) { Kill-Pulse }
  Click-NotificationCenter
  if ($exitBeforeClick) { for ($i = 0; $i -lt 40; $i++) { if (Get-Process DigitalWellbeing -ErrorAction SilentlyContinue) { break }; Start-Sleep 1 }; Start-Sleep 8 }
  Shot "$name-after-click"
  Close-NotificationCenter
  $front = Pulse-Front; $title = Pulse-Title
  $ok = (& $verify $front $title)
  Write-Result $(if ($ok) { 'PASS' } else { 'FAIL' }) $name "toast after ${w}s; expected [$expect]; pulseInFront=$front title='$title'"
}

function Check-Smoke {
  $v = Install-Pulse "$inRoot\new\Setup.exe"
  if (-not $v) { Write-Result 'FAIL' 'smoke-install' 'Setup.exe did not install Pulse'; return }
  $want = $job.ExpectedVersion
  $okV = (-not $want) -or ($v -like "$want*")
  Write-Result $(if ($okV) { 'PASS' } else { 'FAIL' }) 'smoke-install' "installed version $v (expected '$want')"

  Fresh-State
  $p = Start-Pulse
  if (-not $p) { Write-Result 'FAIL' 'smoke-start' 'no Pulse window'; return }
  Place-Pulse
  Write-Result 'PASS' 'smoke-start' 'Pulse window up'

  $bad = @()
  foreach ($pg in @(@('NavDashboard', 'Good '), @('NavScreen', 'Screen Time'), @('NavApps', 'App Usage'), @('NavSound', 'Hearing'), @('NavFocus', 'Focus'),
                    @('NavLimits', 'Limits'), @('NavReports', 'Insights'), @('NavSettings', 'Settings'), @('NavHelp', 'Help'))) {
    if (-not (Go-Page $pg[0] $pg[1])) { $bad += "$($pg[0]) did not show '$($pg[1])' (title '$(Pulse-Title)')" }
  }
  Shot 'smoke-pages'
  Write-Result $(if ($bad.Count -eq 0) { 'PASS' } else { 'FAIL' }) 'smoke-pages' "9 pages$(if ($bad) { ': ' + ($bad -join '; ') })"

  $ver = Run-Cli @('--version'); $st = Run-Cli @('status'); $td = Run-Cli @('today')
  $okC = ($ver.Code -eq 0 -and $ver.Text -and $st.Code -eq 0 -and $td.Code -eq 0)
  Set-Content "$script:dir\cli-smoke.txt" @("--version => $($ver.Code)", $ver.Text, "status => $($st.Code)", $st.Text, "today => $($td.Code)", $td.Text)
  Write-Result $(if ($okC) { 'PASS' } else { 'FAIL' }) 'smoke-cli' "--version=$($ver.Code) status=$($st.Code) today=$($td.Code) text='$($ver.Text)'"

  Test-AlertClick 'goal' 'Pulse in front on the Dashboard' { param($front, $title) $front -and $title.StartsWith('Good ') }

  Kill-Pulse
  $u = Join-Path $appDir 'Update.exe'
  # Without --silent the uninstaller waits for a click on a confirmation dialog.
  $pr = Start-Process $u -ArgumentList 'uninstall', '--silent' -PassThru
  if (-not $pr.WaitForExit(120000)) { Shot 'uninstall-hung'; $pr.Kill() }
  Start-Sleep 10
  $gone = -not (Test-Path (Join-Path $appDir 'current'))
  Write-Result $(if ($gone) { 'PASS' } else { 'FAIL' }) 'smoke-uninstall' "Update.exe uninstall --silent exit $($pr.ExitCode); install folder gone=$gone"
}

function Check-Alerts {
  if (-not (Test-Path $appExe)) { $null = Install-Pulse "$inRoot\new\Setup.exe" }
  Test-AlertClick 'goal'     'Dashboard'               { param($f, $t) $f -and $t.StartsWith('Good ') }
  Test-AlertClick 'goal'     'Pulse started, Dashboard' { param($f, $t) $f -and $t.StartsWith('Good ') } $true
  Test-AlertClick 'limit'    'Limits page'             { param($f, $t) $f -and $t -eq 'Limits' }
  Test-AlertClick 'break'    'break overlay'           { param($f, $t) $f -and (Exists-El 'OverlaySnoozeButton') }
  Test-AlertClick 'winddown' 'Settings page'           { param($f, $t) $f -and $t -eq 'Settings' }
  Test-AlertClick 'focus'    'focus warning overlay'   { param($f, $t) $f -and (Exists-El 'BackToWorkButton') }
  Test-AlertClick 'hearing'  'Hearing page'            { param($f, $t) $f -and $t -eq 'Hearing' }
  Test-AlertClick 'hint'     'Pulse window in front'   { param($f, $t) $f }
  Test-AlertClick 'update'   'Settings page'           { param($f, $t) $f -and $t -eq 'Settings' }
}

# Screen time in whole minutes from the "Screen Time: 1h 5m" line of 'pulse today'; -1 when the line is missing.
function Get-ScreenMinutes {
  $line = ((Run-Cli @('today')).Text -split "`n" | Where-Object { $_ -match ':\s*(\d+\s*h\s*)?\d+\s*m\b' } | Select-Object -First 1)
  if (-not $line) { return -1 }
  $h = 0; $m = 0
  if ($line -match '(\d+)\s*h') { $h = [int]$Matches[1] }
  if ($line -match '(\d+)\s*m\b') { $m = [int]$Matches[1] }
  return $h * 60 + $m
}
function Keep-Input([int]$seconds) { $t0 = Get-Date; while (((Get-Date) - $t0).TotalSeconds -lt $seconds) { Nudge; Start-Sleep 5 } }

function Check-Tracking {
  if (-not (Test-Path $appExe)) { $null = Install-Pulse "$inRoot\new\Setup.exe" }
  Fresh-State; $null = Start-Pulse; Place-Pulse
  $m0 = Get-ScreenMinutes
  Keep-Input 300
  Start-Sleep 35                                   # the running app saves its live count every 30 s
  $m1 = Get-ScreenMinutes
  $okIn = ($m0 -ge 0 -and $m1 -ge 0 -and ($m1 - $m0) -ge 4 -and ($m1 - $m0) -le 6)
  Write-Result $(if ($okIn) { 'PASS' } else { 'FAIL' }) 'tracking-input' "5 min of input counted $($m1 - $m0) min (before $m0, after $m1; expected 4 to 6)"
  # Idle time below the 5 minute threshold still counts, so wait past the threshold, then check that the count stands still.
  Start-Sleep 360; $m2 = Get-ScreenMinutes
  Start-Sleep 180; $m3 = Get-ScreenMinutes
  $okIdle = ($m2 -ge 0 -and $m3 -eq $m2 -and ($m2 - $m1) -le 5)
  Write-Result $(if ($okIdle) { 'PASS' } else { 'FAIL' }) 'tracking-idle' "after 6 min idle $m2 min (+$($m2 - $m1) over the input run, at most 5 allowed); 3 min later $m3 min (must be equal)"
  Set-Content "$script:dir\tracking-minutes.txt" @("start=$m0", "after input=$m1", "after 6 min idle=$m2", "after 9 min idle=$m3")
  Keep-Input 20
  $held = Jump-Clock ([TimeSpan]::FromHours(26))
  Start-Sleep 20; Nudge
  $day = (Run-Cli @('today')).Text; $week = (Run-Cli @('week')).Text
  Set-Content "$script:dir\tracking-after-jump.txt" @('today', $day, 'week', $week)
  $mJump = Get-ScreenMinutes
  $errors = @(Pulse-Log | Select-String -Pattern ' ERROR ').Count
  Restore-Clock
  $okDay = ($held -and $errors -eq 0 -and (Get-Process DigitalWellbeing -ErrorAction SilentlyContinue) -and $mJump -le 2)
  Write-Result $(if ($okDay) { 'PASS' } else { 'FAIL' }) 'tracking-day-change' "clock jump held=$held, Pulse running, error lines in log=$errors, today after the jump=$mJump min (a new day starts near 0)"
}

function Check-Ui {
  if (-not (Test-Path $appExe)) { $null = Install-Pulse "$inRoot\new\Setup.exe" }
  Fresh-State; Kill-Pulse
  $env:DOTNET_ROOT = "$desk\dotnet"; $env:DOTNET_CLI_HOME = "$env:TEMP\dn"; $env:DOTNET_NOLOGO = '1'; $env:DOTNET_SKIP_FIRST_TIME_EXPERIENCE = '1'
  $env:DW_APP_EXE = $appExe; $env:DW_SHOT_DIR = "$script:dir\shots"
  $a = @('vstest', "$inRoot\uit\UITests.dll", '/TestCaseFilter:FullyQualifiedName~ShellTests', '/Logger:trx;LogFileName=uitests.trx', "/ResultsDirectory:$script:dir\trx", '/Logger:console;verbosity=normal')
  $p = Start-Process "$desk\dotnet\dotnet.exe" -ArgumentList $a -RedirectStandardOutput "$script:dir\vstest.out" -RedirectStandardError "$script:dir\vstest.err" -PassThru -WindowStyle Minimized
  $null = $p.Handle                                # keeps the exit code readable after WaitForExit with a timeout
  if (-not $p.WaitForExit(900000)) { Log 'vstest timeout, killing'; $p.Kill() }
  Write-Result $(if ($p.ExitCode -eq 0) { 'PASS' } else { 'FAIL' }) 'ui' "ShellTests, vstest exit $($p.ExitCode)"
}

function Check-Msix {
  $m = Get-ChildItem "$inRoot\msix" -Filter *.msix | Select-Object -First 1
  # The package is unsigned and carries the Store publisher, so -AllowUnsigned is refused (0x80073D2C). Inside this
  # sandbox only: make a self-signed certificate with the manifest's publisher, trust it, and sign a copy.
  try {
    $cert = New-SelfSignedCertificate -Type Custom -Subject $job.MsixPublisher -KeyUsage DigitalSignature -FriendlyName 'pulse-release-check' `
      -CertStoreLocation 'Cert:\CurrentUser\My' -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}')
    $cer = Join-Path $env:TEMP 'pulse-check.cer'; Export-Certificate -Cert $cert -FilePath $cer | Out-Null
    Import-Certificate -FilePath $cer -CertStoreLocation 'Cert:\LocalMachine\TrustedPeople' | Out-Null
    $signed = Join-Path $env:TEMP 'pulse-signed.msix'; Copy-Item $m.FullName $signed -Force
    $st = Get-ChildItem "$desk\sdk" -Recurse -Filter signtool.exe | Where-Object { $_.FullName -match '\\x64\\' } | Select-Object -First 1
    $o = & $st.FullName sign /fd SHA256 /sha1 $cert.Thumbprint /s My $signed 2>&1; Log "signtool: $($o -join ' | ')"
    if ($LASTEXITCODE -ne 0) { throw "signtool exit $LASTEXITCODE" }
    Add-AppxPackage -Path $signed -ErrorAction Stop
  } catch { Write-Result 'FAIL' 'msix-install' "$_"; return }
  $pk = Get-AppxPackage -Name $job.MsixName
  Write-Result $(if ($pk) { 'PASS' } else { 'FAIL' }) 'msix-install' "package $($pk.PackageFullName) signature=$($pk.SignatureKind)"
  if (-not $pk) { return }
  $appId = (Get-AppxPackageManifest $pk).Package.Applications.Application.Id
  # An MSIX app cannot take the test variable from the script that starts it, so set it for the whole machine.
  [Environment]::SetEnvironmentVariable('PULSE_TEST_MODE', '1', 'Machine'); Start-Sleep 2
  New-Item -ItemType Directory -Force $pdir | Out-Null; Write-Settings @{ FirstRunCompleted = $true }
  $w = Wait-Toast 60 {
    $mgr = [IApplicationActivationManager](New-Object ApplicationActivationManager); $procId = [uint32]0
    [void]$mgr.ActivateApplication("$($pk.PackageFamilyName)!$appId", '--test-notify goal', 0, [ref]$procId)
  }
  Shot 'msix-toast'
  $null = Wait-Pulse-Window 30
  Write-Result $(if ($w -ge 0) { 'PASS' } else { 'FAIL' }) 'msix-alert' "packaged Pulse showed the goal alert after ${w}s"
  if ($w -ge 0) {
    Place-Pulse; $null = Go-Page 'NavSettings'; Start-Sleep 12
    Click-NotificationCenter; Shot 'msix-after-click'; Close-NotificationCenter
    $front = Pulse-Front; $title = Pulse-Title
    Write-Result $(if ($front -and $title.StartsWith('Good ')) { 'PASS' } else { 'FAIL' }) 'msix-alert-click' "pulseInFront=$front title='$title'"
  }
  $alias = Join-Path $env:LOCALAPPDATA 'Microsoft\WindowsApps\pulse.exe'
  $o = (& pulse --version 2>&1 | ForEach-Object { "$_" }) -join ' '
  Write-Result $(if ((Test-Path $alias) -and $o) { 'PASS' } else { 'FAIL' }) 'msix-cli' "alias present=$(Test-Path $alias) output='$o'"
  Get-ChildItem "$env:LOCALAPPDATA\Packages\$($pk.PackageFamilyName)" -Recurse -Include *.log, settings.json -ErrorAction SilentlyContinue |
    ForEach-Object { Copy-Item $_.FullName (Join-Path $script:dir ("msix_" + $_.Name)) -Force }
}

# Seeds the fixture data twice: into the real data folder, and into a reference copy that no Pulse build ever opens.
# The reference copy is what the proof of "data kept" compares with, so it does not depend on the old build having the pulse tool.
$script:refDir = Join-Path $env:TEMP 'pulse-ref'
function Seed-Fixture {
  $seed = & "$inRoot\fixseeder\FixtureSeeder.exe" 2>&1; Log "fixture seed: $($seed -join ' | ')"
  $ref = & "$inRoot\fixseeder\FixtureSeeder.exe" --db (Join-Path $script:refDir 'digital_wellbeing.db') 2>&1; Log "fixture seed (reference copy): $($ref -join ' | ')"
}
# "Name  1h 5m" rows of 'pulse apps': name and time, without the bar.
function Get-AppRows([string]$text) {
  return @($text -split "`n" | ForEach-Object { if ($_ -match '^\s*(.+?)\s+((?:\d+h\s*)?\d+m)\b') { "$($Matches[1].Trim()) $($Matches[2] -replace '\s+', '')" } })
}
function Get-OldApps { if (Test-Path $cliExe) { return (Run-Cli @('apps', '--week', '--top', '100')).Text } else { return '' } }
# Run after the update, with the NEW pulse tool. Every row of the reference copy (what the seeder wrote) must be in the real data,
# and so must every row the old tool showed before the update (when it had the tool). No rows to compare is a FAIL.
function Test-DataKept([string]$name, [string]$before) {
  $env:PULSE_DATA_DIR = $script:refDir; $exp = Run-Cli @('apps', '--week', '--top', '100'); Remove-Item Env:\PULSE_DATA_DIR
  $act = Run-Cli @('apps', '--week', '--top', '100')
  Set-Content "$script:dir\$name-cli.txt" @('before (old tool, may be empty)', $before, 'expected (seeded reference copy)', $exp.Text, 'after (installed data)', $act.Text)
  $expRows = Get-AppRows $exp.Text; $actRows = Get-AppRows $act.Text; $oldRows = Get-AppRows $before
  # The running Pulse adds its own 0m row after the update, so only check that every expected row is still there.
  $missing = @($expRows + $oldRows | Where-Object { $actRows -notcontains $_ })
  $ok = ($exp.Code -eq 0 -and $act.Code -eq 0 -and $expRows.Count -gt 0 -and $missing.Count -eq 0)
  return @{ Ok = $ok; Text = "compared $($expRows.Count) seeded rows of 'pulse apps --week' and $($oldRows.Count) rows from the old tool; missing or changed=$($missing.Count)$(if ($missing) { ' (' + ($missing -join '; ') + ')' }); tool exit codes $($exp.Code)/$($act.Code)" }
}

function Check-Upgrade {
  $v1 = Install-Pulse "$inRoot\prev\Setup.exe"
  Fresh-State; Kill-Pulse
  Seed-Fixture
  Write-Settings @{ FirstRunCompleted = $true; Theme = 'Light'; BreakReminder_Enabled = $true; BreakReminder_Interval = 30 }
  $before = Get-OldApps
  $settingsBefore = Get-Content "$pdir\settings.json" -Raw
  $null = Start-Pulse; Place-Pulse
  # Like a user: run the new Setup.exe over the old install while Pulse is running, then click Update.
  Start-Process "$inRoot\new\Setup.exe"
  $btn = $null; $sw = [Diagnostics.Stopwatch]::StartNew()
  while (-not $btn -and $sw.Elapsed.TotalSeconds -lt 40) {
    foreach ($w in [Windows.Automation.AutomationElement]::RootElement.FindAll([Windows.Automation.TreeScope]::Children, [Windows.Automation.Condition]::TrueCondition)) {
      try { foreach ($e in $w.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)) { try { if ($e.Current.Name -match '^Update$') { $btn = $e; break } } catch {} } } catch {}
      if ($btn) { break }
    }
    Start-Sleep 1
  }
  Shot 'upgrade-setup-dialog'
  if ($btn) { $r = $btn.Current.BoundingRectangle; Click-At ([int]($r.X + $r.Width / 2)) ([int]($r.Y + $r.Height / 2)) }
  $sw = [Diagnostics.Stopwatch]::StartNew(); $v2 = $null; $up = $false
  while ($sw.Elapsed.TotalSeconds -lt 240) {
    $v2 = (Get-Item $appExe -ErrorAction SilentlyContinue).VersionInfo.ProductVersion
    $up = [bool](Get-Process DigitalWellbeing -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 })
    if ($v2 -and $v2 -ne $v1 -and $up) { break }
    Start-Sleep 3
  }
  if (-not (Get-Process DigitalWellbeing -ErrorAction SilentlyContinue)) { $null = Start-Pulse }
  Start-Sleep 8
  $kept = Test-DataKept 'upgrade' $before
  Write-Result $(if ($v2 -and $v2 -ne $v1) { 'PASS' } else { 'FAIL' }) 'upgrade-version' "$v1 -> $v2, Setup dialog Update button found=$($null -ne $btn), Pulse running=$up"
  $keptSettings = (Get-Content "$pdir\settings.json" -Raw) -match 'Light'
  Write-Result $(if ($keptSettings -and $kept.Ok) { 'PASS' } else { 'FAIL' }) 'upgrade-data' "settings kept=$keptSettings, $($kept.Text)"
}

# The old install's own Update.exe applies the new full package, then waits for the new Pulse (it starts it itself).
# Returns the new version, the exit code, whether Pulse runs with a window, the expected version and the arguments.
function Apply-NewPackage {
  $nupkg = Get-ChildItem "$inRoot\pkg" -Filter *-full.nupkg | Select-Object -First 1
  $want = if ($job.ExpectedVersion) { $job.ExpectedVersion } else { $nupkg.Name -replace '^.*?-(\d[^-]*(?:-[^-]+)*)-full\.nupkg$', '$1' }
  # Like the download: the package sits in the packages folder of the old install.
  New-Item -ItemType Directory -Force "$appDir\packages" | Out-Null
  $pkg = Join-Path "$appDir\packages" $nupkg.Name; Copy-Item $nupkg.FullName $pkg -Force
  $u = Join-Path $appDir 'Update.exe'; $vlog = "$script:dir\velopack-apply.log"
  $a = @('--silent', '--log', $vlog, 'apply', '--package', $pkg)
  Log "apply command: $u $($a -join ' ')"
  $pr = Start-Process $u -ArgumentList $a -PassThru; $null = $pr.Handle
  if (-not $pr.WaitForExit(240000)) { Shot 'apply-hung'; $pr.Kill() }
  $code = $pr.ExitCode; Log "apply exit code $code"
  $sw = [Diagnostics.Stopwatch]::StartNew(); $v2 = $null; $up = $false
  while ($sw.Elapsed.TotalSeconds -lt 120) {
    $v2 = Exe-Version
    $up = [bool](Get-Process DigitalWellbeing -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 })
    if ($v2 -and $v2 -like "$want*" -and $up) { break }
    Start-Sleep 3
  }
  if (-not (Get-Process DigitalWellbeing -ErrorAction SilentlyContinue)) { $null = Start-Pulse; $up = [bool](Get-Process DigitalWellbeing -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 }) }
  Start-Sleep 8; Shot 'apply-after'
  # Velopack writes its own log: copy every log of the old install and the Velopack log folder next to the results.
  Get-ChildItem "$env:LOCALAPPDATA\velopack", $appDir -Filter *.log -ErrorAction SilentlyContinue | ForEach-Object { Copy-Item $_.FullName (Join-Path $script:dir ("velopack_" + $_.Name)) -Force }
  return @{ V2 = $v2; Up = $up; Code = $code; Want = $want; Args = $a }
}

# The path real users of an old version take: the old Pulse has downloaded the new full package, and the OLD install's own
# Update.exe applies it. The download half cannot be tested (old releases have no test feed), the apply half can.
# Command line as UpdateManager.ApplyUpdatesAndRestart builds it (Velopack UpdateExe.cs): [--silent] apply [--package <file in the
# packages folder>] [--waitPid <pid>] [--norestart]. The same options exist in Velopack 0.0.1298, 1.2.158 and 1.2.161 (the versions
# of the old Pulse releases). Pulse is stopped, so there is no --waitPid. Without --norestart Update.exe starts the new Pulse.
function Check-Apply {
  $v1 = Install-Pulse "$inRoot\prev\Setup.exe"
  if (-not $v1) { Write-Result 'FAIL' 'apply-version' 'the old Setup.exe did not install Pulse'; return }
  Fresh-State; Kill-Pulse
  Seed-Fixture
  Write-Settings @{ FirstRunCompleted = $true; Theme = 'Light'; BreakReminder_Enabled = $true; BreakReminder_Interval = 30 }
  $before = Get-OldApps
  $null = Start-Pulse; Place-Pulse; Kill-Pulse           # the old build has opened the data once
  $errors0 = @(Pulse-Log | Select-String -Pattern ' ERROR ').Count
  $ap = Apply-NewPackage
  $v2 = $ap.V2; $up = $ap.Up; $code = $ap.Code; $want = $ap.Want; $a = $ap.Args
  $okV = ($code -eq 0 -and $v2 -and $v2 -ne $v1 -and $v2 -like "$want*" -and $up)
  Write-Result $(if ($okV) { 'PASS' } else { 'FAIL' }) 'apply-version' "$v1 -> $v2 (expected $want), Update.exe $($a -join ' ') exit $code, Pulse running with a window=$up; log velopack-apply.log"
  $kept = Test-DataKept 'apply' $before
  $keptSettings = (Get-Content "$pdir\settings.json" -Raw) -match 'Light'
  Write-Result $(if ($keptSettings -and $kept.Ok) { 'PASS' } else { 'FAIL' }) 'apply-data' "settings kept=$keptSettings, $($kept.Text)"
  $errors = @(Pulse-Log | Select-String -Pattern ' ERROR ').Count - $errors0
  Write-Result $(if ($errors -eq 0) { 'PASS' } else { 'FAIL' }) 'apply-log-errors' "error lines in the Pulse log since the update: $errors"
}

# Data that an OLD Pulse recorded itself, in its own folder and file layout, must survive the update. Nothing is seeded, and
# nothing is written into %LocalAppData%\Pulse before the update (the new app only moves the old "Digital Wellbeing" folder
# when Pulse does not exist yet). Needs -Previous and -Package like 'apply'.
$localData = $env:LOCALAPPDATA
function Old-DataDir { foreach ($n in 'Digital Wellbeing', 'Pulse') { if (Test-Path (Join-Path $localData "$n\digital_wellbeing.db")) { return Join-Path $localData $n } }; return $null }
# Prints "size", "table <name> <rows>" and "screen <date> <seconds>" lines from a database file (FixtureSeeder --dump, raw SQL).
function Dump-Db([string]$db, [string]$file) {
  $o = @(& "$inRoot\fixseeder\FixtureSeeder.exe" --dump $db 2>&1 | ForEach-Object { "$_" })
  Set-Content $file $o
  $t = @{}; $scr = @{}; $size = 0
  foreach ($l in $o) {
    if ($l -match '^size (\d+)$') { $size = [long]$Matches[1] }
    elseif ($l -match '^table (\S+) (\d+)$') { $t[$Matches[1]] = [int]$Matches[2] }
    elseif ($l -match '^screen (\S+) (\d+)$') { $scr[$Matches[1]] = [int]$Matches[2] }
  }
  return @{ Size = $size; Tables = $t; Screen = $scr; Text = ($o -join '; ') }
}
function Count-Errors([string]$dir) { return @(Get-ChildItem $dir -Recurse -Filter *.log -ErrorAction SilentlyContinue | Get-Content -ErrorAction SilentlyContinue | Select-String -Pattern ' ERROR ').Count }
# Clicks the first button whose name looks like a first-run step, up to $rounds times. Returns the names it clicked.
function Pass-FirstRun([int]$rounds = 6) {
  $clicked = @()
  for ($i = 0; $i -lt $rounds; $i++) {
    Shot "owndata-first-run-$i"
    $btn = $null
    try {
      $cond = New-Object Windows.Automation.PropertyCondition ([Windows.Automation.AutomationElement]::ControlTypeProperty), ([Windows.Automation.ControlType]::Button)
      foreach ($e in (Ui-Win).FindAll([Windows.Automation.TreeScope]::Descendants, $cond)) {
        try { if ($e.Current.Name -match '^(Get started|Start|Continue|Next|Skip|Skip for now|Done|Finish|Got it|Let.s go|OK|Close)$' -and $e.Current.IsEnabled) { $btn = $e; break } } catch {}
      }
    } catch {}
    if (-not $btn) { break }
    # The button can sit below the visible part of a scrolled page, so a click at its position misses: invoke it.
    $clicked += $btn.Current.Name
    try { Invoke-El $btn } catch { Ui-Click $btn }
    Start-Sleep 3
  }
  return $clicked
}
# Moves the focus between two windows now and then, so app usage rows exist, and sends input all the time.
function Switch-Windows([int]$seconds, $npHwnd) {
  $t0 = Get-Date; $i = 0
  while (((Get-Date) - $t0).TotalSeconds -lt $seconds) {
    $h = if ($i % 2 -eq 0) { $npHwnd } else { Pulse-Hwnd }
    [W]::ShowWindow($h, 9) | Out-Null; [W]::SetForegroundWindow($h) | Out-Null
    for ($k = 0; $k -lt 4; $k++) { Nudge; Start-Sleep 5 }
    $i++
  }
}
# What the two data folders hold (name, size, creation and write time), for the record next to the results.
function List-Folders([string]$title) {
  $o = @("== $title ($(Get-Date -Format 'HH:mm:ss'))")
  foreach ($n in 'Digital Wellbeing', 'Pulse') {
    $f = Join-Path $localData $n
    if (-not (Test-Path $f)) { $o += "$n : missing"; continue }
    $o += "$n : exists, created $((Get-Item $f).CreationTime.ToString('HH:mm:ss'))"
    $o += @(Get-ChildItem $f -Recurse -File -ErrorAction SilentlyContinue | ForEach-Object { "  $($_.FullName.Substring($f.Length)) $($_.Length) bytes, created $($_.CreationTime.ToString('HH:mm:ss')), written $($_.LastWriteTime.ToString('HH:mm:ss'))" })
  }
  Add-Content "$script:dir\owndata-folders.txt" $o
}
function Check-OwnData {
  $v1 = Install-Pulse "$inRoot\prev\Setup.exe"
  if (-not $v1) { Write-Result 'FAIL' 'owndata-version' 'the old Setup.exe did not install Pulse'; return }
  Kill-Pulse
  # Old releases need the .NET Desktop Runtime (like on a user's PC); the sandbox has none, so use the host's, mapped read-only.
  # It is removed again before the update, so the new build starts under the sandbox's own conditions.
  $env:DOTNET_ROOT = "$desk\dotnet"
  $null = Start-Pulse; Place-Pulse
  $clicked = Pass-FirstRun
  Log "owndata first-run buttons clicked: $($clicked -join ', ')"
  # The sandbox has no Notepad: a console window is the second window.
  $np = Start-Process cmd -ArgumentList '/k', 'title Other window' -PassThru; Start-Sleep 4
  $npH = (Get-Process -Id $np.Id -ErrorAction SilentlyContinue).MainWindowHandle
  if (-not $npH) { Log 'second window has no handle'; $npH = Pulse-Hwnd } else { [W]::MoveWindow($npH, 900, 120, 800, 600, $true) | Out-Null }
  Switch-Windows 330 $npH                              # the app writes screen time and app usage to the database every 5 minutes
  Start-Sleep 35
  Shot 'owndata-old-running'
  Stop-Process -Id $np.Id -Force -ErrorAction SilentlyContinue
  if (Test-Path $cliExe) { $null = Run-Cli @('stop'); $null = Wait-NoPulse 20 }   # a normal quit saves what is pending (old builds without the tool: killed)
  Kill-Pulse
  Remove-Item Env:\DOTNET_ROOT
  $dirOld = Old-DataDir
  if (-not $dirOld) { Write-Result 'FAIL' 'owndata-recorded' "the old version $v1 wrote no digital_wellbeing.db in 'Digital Wellbeing' or 'Pulse'"; return }
  $oldName = Split-Path $dirOld -Leaf
  # One setting changed in the old version's own settings file (while it is stopped), so "settings kept" has something to compare.
  $sf = Join-Path $dirOld 'settings.json'
  $sj = if (Test-Path $sf) { Get-Content $sf -Raw | ConvertFrom-Json } else { [pscustomobject]@{} }
  $sj | Add-Member -NotePropertyName 'BreakReminder_Interval' -NotePropertyValue 37 -Force
  ($sj | ConvertTo-Json) | Set-Content $sf -Encoding UTF8
  $b = Dump-Db (Join-Path $dirOld 'digital_wellbeing.db') "$script:dir\owndata-before.txt"
  $errors0 = Count-Errors $dirOld
  $today = Get-Date -Format 'yyyy-MM-dd'
  $secB = if ($b.Screen.ContainsKey($today)) { $b.Screen[$today] } else { 0 }
  $screenRows = @($b.Tables.Keys | Where-Object { $_ -like 'ScreenTime*' } | ForEach-Object { $b.Tables[$_] } | Measure-Object -Sum).Sum
  $appRows = @($b.Tables.Keys | Where-Object { $_ -like 'AppUsage*' } | ForEach-Object { $b.Tables[$_] } | Measure-Object -Sum).Sum
  $okRec = (($secB -ge 120 -or $screenRows -ge 1) -and $appRows -ge 1)
  Write-Result $(if ($okRec) { 'PASS' } else { 'FAIL' }) 'owndata-recorded' "old version $v1 recorded in folder '$oldName': screen time today $secB s, screen time rows $screenRows, app usage rows $appRows, db $($b.Size) bytes, first-run buttons clicked: $($clicked -join ', '); owndata-before.txt"
  List-Folders 'before the update'
  $ap = Apply-NewPackage
  List-Folders 'after the update'
  $okV = ($ap.Code -eq 0 -and $ap.V2 -and $ap.V2 -ne $v1 -and $ap.V2 -like "$($ap.Want)*" -and $ap.Up)
  Write-Result $(if ($okV) { 'PASS' } else { 'FAIL' }) 'owndata-version' "$v1 -> $($ap.V2) (expected $($ap.Want)), Update.exe exit $($ap.Code), Pulse running with a window=$($ap.Up); log velopack-apply.log"
  Start-Sleep 30
  $td = Run-Cli @('today'); $wk = Run-Cli @('apps', '--week')
  Set-Content "$script:dir\owndata-cli.txt" @("today => $($td.Code)", $td.Text, "apps --week => $($wk.Code)", $wk.Text)
  $mNew = Get-ScreenMinutes
  Kill-Pulse
  $dbNew = Join-Path $pdir 'digital_wellbeing.db'
  $inNew = Test-Path $dbNew
  $a = if ($inNew) { Dump-Db $dbNew "$script:dir\owndata-after.txt" } else { @{ Size = 0; Tables = @{}; Screen = @{}; Text = 'no database' } }
  $oldGone = -not (Test-Path (Join-Path $localData 'Digital Wellbeing'))
  if ($oldName -eq 'Digital Wellbeing') {
    $okF = ($oldGone -and $inNew); $case = "moved from 'Digital Wellbeing' to 'Pulse': old folder gone=$oldGone, Pulse holds the database=$inNew"
  } else { $okF = $inNew; $case = "folder was already 'Pulse': Pulse holds the database=$inNew" }
  Write-Result $(if ($okF) { 'PASS' } else { 'FAIL' }) 'owndata-folder' $case
  $lost = @($b.Tables.Keys | Where-Object { -not $a.Tables.ContainsKey($_) -or $a.Tables[$_] -lt $b.Tables[$_] } | ForEach-Object { "$_ $($b.Tables[$_])->$(if ($a.Tables.ContainsKey($_)) { $a.Tables[$_] } else { 'missing' })" })
  $secA = if ($a.Screen.ContainsKey($today)) { $a.Screen[$today] } else { 0 }
  $minB = [int][Math]::Floor($secB / 60)
  $okK = ($okRec -and $lost.Count -eq 0 -and $secA -ge $secB -and $td.Code -eq 0 -and $mNew -ge $minB)
  $kSet = (Get-Content (Join-Path $pdir 'settings.json') -Raw -ErrorAction SilentlyContinue) -match '"BreakReminder_Interval":\s*37'
  Write-Result $(if ($okK -and $kSet) { 'PASS' } else { 'FAIL' }) 'owndata-kept' "tables before $($b.Tables.Count) after $($a.Tables.Count), fewer rows or missing: $($lost.Count)$(if ($lost) { ' (' + ($lost -join '; ') + ')' }); screen time today before $secB s after $secA s; pulse today exit $($td.Code) shows $mNew min (old recorded $minB min); db $($b.Size) -> $($a.Size) bytes; setting BreakReminder_Interval 37 kept=$kSet"
  $errors = (Count-Errors $pdir) - $errors0
  Write-Result $(if ($errors -eq 0) { 'PASS' } else { 'FAIL' }) 'owndata-log-errors' "error lines in the Pulse log since the update: $errors"
}

# Starts Pulse like Windows does at sign-in (--startup) and points it at a test feed folder (see TESTING.md, test-only switches).
function Start-PulseFeed([string]$feed) {
  $env:PULSE_TEST_MODE = '1'; $env:PULSE_TEST_UPDATE_FEED = $feed
  Start-Process $appExe -ArgumentList '--startup'
  Remove-Item Env:\PULSE_TEST_MODE, Env:\PULSE_TEST_UPDATE_FEED
}
function Exe-Version { return (Get-Item $appExe -ErrorAction SilentlyContinue).VersionInfo.ProductVersion }
function Wait-Version([string]$like, [int]$seconds) {
  for ($i = 0; $i -lt $seconds; $i++) { if ((Exe-Version) -like $like -and (Get-Process DigitalWellbeing -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 })) { return $true }; Start-Sleep 1 }
  return $false
}
function Invoke-El($el) { $el.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke() }
# The page has no scroll pattern for its items, and UI Automation reports a position for items that are scrolled
# out of view. So do not trust the position: go to the very bottom of the page (a sure anchor), then go up in small
# steps until the element reports that it is not off screen.
function Wheel([int]$clicks) {
  $d = [BitConverter]::ToUInt32([BitConverter]::GetBytes([int](-120 * $clicks)), 0)
  [W]::SetCursorPos(700, 500) | Out-Null; [W]::mouse_event(0x0800, 0, 0, $d, [UIntPtr]::Zero); Start-Sleep -Milliseconds 300
}
function Scroll-To([string]$id) {
  for ($i = 0; $i -lt 40; $i++) { Wheel 5 }              # bottom of the page
  for ($i = 0; $i -lt 60; $i++) {
    $el = Ui-Find $id; if (-not $el) { return $null }
    $r = $el.Current.BoundingRectangle
    if (-not $el.Current.IsOffscreen -and $r.Y -gt 180 -and ($r.Y + $r.Height) -lt 900) { Wheel -1; return $el }   # one step up: leave room under it
    Wheel -1
  }
  return (Ui-Find $id)
}

# Windows ends the session (shutdown or sign-out) by sending WM_QUERYENDSESSION, then WM_ENDSESSION, to every
# top-level window. A real sign-out would close the sandbox together with this script, so send the same two messages.
function Send-EndSession {
  $p = Get-Process DigitalWellbeing -ErrorAction SilentlyContinue | Select-Object -First 1; if (-not $p) { return 0 }
  $logoff = [IntPtr]([int64]0x80000000)
  $q = [W]::SendAll([uint32]$p.Id, 0x0011, [IntPtr]::Zero, $logoff)    # WM_QUERYENDSESSION, ENDSESSION_LOGOFF
  $e = [W]::SendAll([uint32]$p.Id, 0x0016, [IntPtr]1, $logoff)         # WM_ENDSESSION, the session is ending
  Log "session end sent to $q window(s) (query) and $e (end)"
  return $e
}
function Wait-NoPulse([int]$seconds) { for ($i = 0; $i -lt $seconds; $i++) { if (-not (Get-Process DigitalWellbeing -ErrorAction SilentlyContinue)) { return $true }; Start-Sleep 1 }; return $false }
function Wait-Download([string]$feed, [int]$seconds) {
  Start-PulseFeed $feed
  for ($i = 0; $i -lt $seconds; $i++) { if (@(Pulse-Log | Select-String 'downloaded in the background').Count -ge 1) { return $true }; if ($i % 15 -eq 0) { Nudge }; Start-Sleep 1 }
  return $false
}

# Install automatically, and Pulse ends without a normal quit. The update must still be installed.
#   A: the Updates card in Settings with the dropdown and Restart now (picture only).
#   B: Pulse is killed (what Windows does when the exit takes too long): the next start must install the update.
#   C: Windows ends the session (WM_QUERYENDSESSION and WM_ENDSESSION, not a real sign-out): Pulse must leave, and
#      the update must be installed by then or by the next start.
function Check-Shutdown {
  $v1 = Install-Pulse "$inRoot\new\Setup.exe"
  if (-not $v1) { Write-Result 'FAIL' 'shutdown-install' 'Setup.exe did not install Pulse'; return }
  Fresh-State; Write-Settings @{ FirstRunCompleted = $true; UpdateMode = 'Automatic' }
  $got = Wait-Download "$desk\feed" 180
  Write-Result $(if ($got) { 'PASS' } else { 'FAIL' }) 'shutdown-download' "old $v1, background download logged=$got"
  if (-not $got) { return }

  Start-Pulse -NoWait; $null = Wait-Pulse-Window 30; Place-Pulse; $null = Go-Page 'NavSettings' 'Settings'
  $el = Scroll-To 'UpdateModeCombo'; Start-Sleep 1
  Shot 'shutdown-updates-card'
  $r = if ($el) { $el.Current.BoundingRectangle } else { $null }
  $rn = Ui-Find 'RestartNowButton'; $rr = if ($rn) { $rn.Current.BoundingRectangle } else { $null }
  $okCard = $el -and -not $el.Current.IsOffscreen -and $rn -and -not $rn.Current.IsOffscreen
  Write-Result $(if ($okCard) { 'PASS' } else { 'FAIL' }) 'shutdown-updates-card' "dropdown on screen=$([bool]($el -and -not $el.Current.IsOffscreen)), Restart now row on screen=$([bool]($rn -and -not $rn.Current.IsOffscreen)); picture shutdown-updates-card"

  # B: kill. Nothing runs on exit, so the updater is never started.
  Kill-Pulse
  $still = Exe-Version
  Start-Pulse -NoWait
  $okB = $false; for ($i = 0; $i -lt 150; $i++) { if ((Exe-Version) -like '2.5.3*') { $okB = $true; break }; Start-Sleep 1 }
  $null = Wait-Pulse-Window 60; Shot 'shutdown-after-kill-start'
  Write-Result $(if ($still -like '2.5.1*' -and $okB) { 'PASS' } else { 'FAIL' }) 'shutdown-kill-next-start' "after the kill the version was $still; after the next start it is $(Exe-Version) (expected 2.5.3)"

  # C: the session ends. Start again from the old version.
  Kill-Pulse
  $u = Join-Path $appDir 'Update.exe'
  $pr = Start-Process $u -ArgumentList 'uninstall', '--silent' -PassThru
  if (-not $pr.WaitForExit(90000)) { $pr.Kill() }
  Start-Sleep 5
  $v1 = Install-Pulse "$inRoot\new\Setup.exe"
  Fresh-State; Write-Settings @{ FirstRunCompleted = $true; UpdateMode = 'Automatic' }
  $got = Wait-Download "$desk\feed" 180
  if (-not $got) { Write-Result 'FAIL' 'shutdown-endsession' "no background download (version $v1)"; return }
  $sent = (Send-EndSession) -gt 0
  $left = Wait-NoPulse 30
  $logTxt = (Pulse-Log) -join "`n"
  $clean = $logTxt -match 'App shutdown complete'
  $inst = $false; for ($i = 0; $i -lt 90; $i++) { if ((Exe-Version) -like '2.5.3*') { $inst = $true; break }; Start-Sleep 1 }
  Shot 'shutdown-endsession-after'
  Write-Result $(if ($sent -and $left -and $clean) { 'PASS' } else { 'FAIL' }) 'shutdown-endsession-exit' "session-end messages sent=$sent, Pulse exited=$left, OnExit finished (log 'App shutdown complete')=$clean"
  Write-Result 'PASS' 'shutdown-endsession-handoff' "version right after the exit, without a new start: $(Exe-Version) (2.5.3 means the updater started from OnExit; 2.5.1 means it did not)"
  if (-not $inst) {
    Start-Pulse -NoWait
    for ($i = 0; $i -lt 150; $i++) { if ((Exe-Version) -like '2.5.3*') { $inst = $true; break }; Start-Sleep 1 }
  }
  Write-Result $(if ($inst) { 'PASS' } else { 'FAIL' }) 'shutdown-endsession-installed' "the update is installed after the session ended and, if needed, one more start: version $(Exe-Version)"
}

# Mode "Download and ask me", then "Install automatically", against the test feeds mapped as feed and feed2.
function Check-Update {
  $v1 = Install-Pulse "$inRoot\new\Setup.exe"
  if (-not $v1) { Write-Result 'FAIL' 'update-install' 'Setup.exe did not install Pulse'; return }
  Write-Result 'PASS' 'update-install' "old version $v1"
  Fresh-State; Write-Settings @{ FirstRunCompleted = $true; UpdateMode = 'DownloadAndAsk' }
  # The screen also changes when the desktop icon appears, so wait for the log line that comes right before the notification.
  Start-PulseFeed "$desk\feed"
  $w = -1; $sw = [Diagnostics.Stopwatch]::StartNew()
  while ($sw.Elapsed.TotalSeconds -lt 180) {
    if (@(Pulse-Log | Select-String 'downloaded in the background').Count -ge 1) { $w = [int]$sw.Elapsed.TotalSeconds; break }
    if ([int]$sw.Elapsed.TotalSeconds % 15 -eq 0) { Nudge }
    Start-Sleep 1
  }
  Start-Sleep 2; Shot 'update-ready-toast'
  Write-Result $(if ($w -ge 0) { 'PASS' } else { 'FAIL' }) 'update-ask-notification' "sign-in start (--startup), update downloaded and notified after ${w}s"
  if ($w -lt 0) { return }
  Start-Sleep 12
  Click-NotificationCenter
  $null = Wait-Pulse-Window 30; Place-Pulse
  $row = $null; for ($i = 0; $i -lt 10 -and -not $row; $i++) { $row = Ui-Find 'RestartNowButton'; if (-not $row) { Start-Sleep 1 } }
  if ($row) { $row = Scroll-To 'UpdateModeCombo'; $row = Ui-Find 'RestartNowButton' }
  Shot 'update-settings'
  $okS = ((Pulse-Title) -eq 'Settings') -and [bool]$row -and (Exists-El 'UpdateModeCombo')
  Write-Result $(if ($okS) { 'PASS' } else { 'FAIL' }) 'update-ask-settings' "click opened title='$(Pulse-Title)', Restart now row=$([bool]$row), Updates dropdown=$(Exists-El 'UpdateModeCombo')"
  if (-not $row) { return }
  Invoke-El $row
  $okR = Wait-Version '2.5.2*' 120
  $null = Wait-Pulse-Window 30; Place-Pulse; Start-Sleep 3
  Shot 'update-restarted'
  Write-Result $(if ($okR) { 'PASS' } else { 'FAIL' }) 'update-ask-restart' "after Restart now: installed version $(Exe-Version), Pulse running with a window=$okR"

  # Install automatically: download in the background, install when Pulse quits, say so after the next start.
  Kill-Pulse
  Write-Settings @{ FirstRunCompleted = $true; UpdateMode = 'Automatic' }
  Start-PulseFeed "$desk\feed2"
  $got = $false
  for ($i = 0; $i -lt 150; $i++) { if (@(Pulse-Log | Select-String 'downloaded in the background').Count -ge 2) { $got = $true; break }; if ($i % 15 -eq 0) { Nudge }; Start-Sleep 2 }
  Write-Result $(if ($got) { 'PASS' } else { 'FAIL' }) 'update-auto-download' "background download logged=$got, version still $(Exe-Version)"
  if (-not $got) { return }
  $null = Run-Cli @('stop')
  $okI = $false; for ($i = 0; $i -lt 120; $i++) { if ((Exe-Version) -like '2.5.3*') { $okI = $true; break }; Start-Sleep 1 }
  Write-Result $(if ($okI) { 'PASS' } else { 'FAIL' }) 'update-auto-install' "after quitting Pulse the installed version is $(Exe-Version)"
  # Pulse says what it installed 60 s after it starts, and clears AutoInstallVersion in settings.json just before it
  # does. Wait for that, not for a screen change.
  Start-Pulse -NoWait
  $w = -1; $sw = [Diagnostics.Stopwatch]::StartNew()
  while ($sw.Elapsed.TotalSeconds -lt 150) {
    $st = Get-Content "$pdir\settings.json" -Raw -ErrorAction SilentlyContinue
    if ($st -and $st -match '"AutoInstallVersion":""') { $w = [int]$sw.Elapsed.TotalSeconds; break }
    if ([int]$sw.Elapsed.TotalSeconds % 15 -eq 0) { Nudge }
    Start-Sleep 1
  }
  Start-Sleep 2; Shot 'update-installed-toast'
  $null = Wait-Pulse-Window 30; Place-Pulse; $null = Go-Page 'NavDashboard'
  Start-Sleep 8
  Click-NotificationCenter
  $null = Wait-Pulse-Window 30
  Shot 'update-installed-after-click'
  $okN = ($w -ge 0) -and ((Pulse-Title) -eq 'Settings')
  Write-Result $(if ($okN -and $okI) { 'PASS' } else { 'FAIL' }) 'update-auto-installed-notification' "'installed' logged after ${w}s; clicking it opened '$(Pulse-Title)' (expected Settings); version $(Exe-Version)"
}

# "Download and ask me": a downloaded update must wait for the user's click, also after Pulse quits and starts again.
# The next start must say so again (notification), and Settings must show the Updates card with Restart now.
function Check-Pending {
  $v1 = Install-Pulse "$inRoot\new\Setup.exe"
  if (-not $v1) { Write-Result 'FAIL' 'pending-install' 'Setup.exe did not install Pulse'; return }
  Fresh-State; Write-Settings @{ FirstRunCompleted = $true; UpdateMode = 'DownloadAndAsk' }
  $got = Wait-Download "$desk\feed" 180
  Write-Result $(if ($got) { 'PASS' } else { 'FAIL' }) 'pending-download' "old $v1, background download logged=$got"
  if (-not $got) { return }
  Start-Sleep 12
  Open-NotificationCenter; Click-At ($scr.Width - 90) 48; Start-Sleep 1; Close-NotificationCenter   # Clear all: the next notification is a new one
  $null = Run-Cli @('stop'); $gone = Wait-NoPulse 30
  Start-Sleep 20
  $afterQuit = Exe-Version
  Start-Pulse -NoWait; $sw = [Diagnostics.Stopwatch]::StartNew()
  $null = Wait-Pulse-Window 60
  Start-Sleep 20
  $afterStart = Exe-Version
  Write-Result $(if ($gone -and $afterQuit -like "$v1*" -and $afterStart -like "$v1*") { 'PASS' } else { 'FAIL' }) 'pending-no-auto-install' "Pulse quit=$gone; version after the quit $afterQuit, after the next start $afterStart (both must stay $v1)"
  while ($sw.Elapsed.TotalSeconds -lt 80) { Nudge; Start-Sleep 5 }                      # the notification comes 60 s after the start
  Click-NotificationCenter
  $null = Wait-Pulse-Window 30; Place-Pulse
  $row = Ui-Find 'RestartNowButton'
  Write-Result $(if ((Pulse-Title) -eq 'Settings' -and $row) { 'PASS' } else { 'FAIL' }) 'pending-ready-again' "clicking the notification opened '$(Pulse-Title)', Restart now row present=$([bool]$row)"
  $el = Scroll-To 'UpdateModeCombo'; Start-Sleep 1
  Shot 'pending-updates-card'
  $rn = Ui-Find 'RestartNowButton'
  $okCard = $el -and -not $el.Current.IsOffscreen -and $rn -and -not $rn.Current.IsOffscreen
  Write-Result $(if ($okCard) { 'PASS' } else { 'FAIL' }) 'pending-updates-card' "dropdown on screen=$([bool]($el -and -not $el.Current.IsOffscreen)), Restart now row on screen=$([bool]($rn -and -not $rn.Current.IsOffscreen)); picture pending-updates-card"
  # The Hearing card's Device type dropdown must be as readable as the others (dark theme).
  $dt = Scroll-To 'DeviceTypeOverrideCombo'; Start-Sleep 1
  Shot 'pending-hearing-device-type'
  Write-Result $(if ($dt -and -not $dt.Current.IsOffscreen) { 'PASS' } else { 'FAIL' }) 'pending-hearing-dropdown' "Device type dropdown on screen=$([bool]($dt -and -not $dt.Current.IsOffscreen)); picture pending-hearing-device-type"
}

# One dropdown, closed and open, as a picture. Pulse must be on the page that holds it.
function Shot-Dropdown([string]$id, [string]$name) {
  $el = Scroll-To $id
  if (-not $el -or $el.Current.IsOffscreen) { Write-Result 'FAIL' "dd-$name" "dropdown $id not on screen"; return }
  Start-Sleep 1; Shot "dd-$name-closed"
  $r = $el.Current.BoundingRectangle
  Ui-Click $el; Start-Sleep 2; Shot "dd-$name-open"
  # Where the items of the open popup are on screen (UI Automation), next to the box: left/right of the box and of the items.
  $m = ''
  try {
    $cond = New-Object Windows.Automation.PropertyCondition ([Windows.Automation.AutomationElement]::ControlTypeProperty), ([Windows.Automation.ControlType]::ListItem)
    $b = @(); foreach ($i in [Windows.Automation.AutomationElement]::RootElement.FindAll([Windows.Automation.TreeScope]::Descendants, $cond)) { try { $x = $i.Current.BoundingRectangle; if ($x.Width -gt 0 -and $x.Y -gt $r.Y) { $b += $x } } catch {} }
    if ($b.Count) { $m = " box x=$([int]$r.X)..$([int]($r.X + $r.Width)) bottom=$([int]($r.Y + $r.Height)); items x=$([int](($b | % { $_.X } | Measure-Object -Minimum).Minimum))..$([int](($b | % { $_.X + $_.Width } | Measure-Object -Maximum).Maximum)) top=$([int](($b | % { $_.Y } | Measure-Object -Minimum).Minimum)) n=$($b.Count)" }
  } catch { $m = " (items not measured: $_)" }
  Press-Keys @(0x1B); Start-Sleep 1
  Write-Result 'PASS' "dd-$name" "$id closed and open; pictures dd-$name-closed, dd-$name-open;$m"
}

# The shared dropdown style, in the dark and the light theme. The theme is set in settings.json before Pulse starts.
function Check-Dropdowns {
  $v1 = Install-Pulse "$inRoot\new\Setup.exe"
  if (-not $v1) { Write-Result 'FAIL' 'dd-install' 'Setup.exe did not install Pulse'; return }
  foreach ($theme in 'Dark', 'Light') {
    $t = $theme.ToLower()
    Kill-Pulse
    Fresh-State; Write-Settings @{ FirstRunCompleted = $true; UpdateMode = 'Automatic' }
    Set-Content "$pdir\theme.json" "{`"Mode`":`"$theme`"}" -Encoding UTF8       # the theme lives in theme.json, not settings.json
    $p = Start-Pulse
    if (-not $p) { Write-Result 'FAIL' "dd-$t-start" 'no Pulse window'; continue }
    Place-Pulse
    $null = Go-Page 'NavSettings' 'Settings'
    Shot-Dropdown 'UpdateModeCombo' "$t-updates"
    Shot-Dropdown 'DeviceTypeOverrideCombo' "$t-hearing"
    $null = Go-Page 'NavLimits' 'Limits'
    foreach ($id in 'AppPickerCombo', 'RemindEveryComboBox') {
      if (Exists-El $id) { Shot-Dropdown $id "$t-limits-$id" } else { Shot "dd-$t-limits-page"; Write-Result 'FAIL' "dd-$t-limits-$id" "$id not found on the Limits page (picture dd-$t-limits-page)" }
    }
  }
}

# The real in-app update: the OLD installed Pulse finds the newest release on GitHub by itself. A person presses
# "Check for updates" in Settings (the button has no AutomationId, so it is found by its name), answers Yes in the
# "Update Available" box, and Pulse downloads, installs and restarts itself. Needs -Previous and a public newer release.
# v2.5.0 also checks once by itself 5 s after a hand start and shows the same box: that one is answered No and noted,
# so that the button is the path that is proved.
function Find-Dialog([string]$title) {
  # A WPF message box is an owned window: UI Automation lists it under the Pulse window, not under the desktop.
  $c = New-Object Windows.Automation.PropertyCondition ([Windows.Automation.AutomationElement]::NameProperty), $title
  $d = [Windows.Automation.AutomationElement]::RootElement.FindFirst([Windows.Automation.TreeScope]::Children, $c)
  if (-not $d -and (Pulse-Hwnd) -ne [IntPtr]::Zero) { $d = (Ui-Win).FindFirst([Windows.Automation.TreeScope]::Descendants, $c) }
  return $d
}
function Wait-Dialog([string]$title, [int]$seconds) {
  for ($i = 0; $i -lt $seconds; $i++) { $d = Find-Dialog $title; if ($d) { return $d }; Start-Sleep 1 }
  return $null
}
function Dialog-Text($d) {
  $t = $d.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)
  return (@($t | Where-Object { $_.Current.ControlType.ProgrammaticName -eq 'ControlType.Text' } | ForEach-Object { $_.Current.Name }) -join ' ' -replace '\s+', ' ')
}
function Press-Dialog($d, [string]$name) {
  $b = $d.FindFirst([Windows.Automation.TreeScope]::Descendants, (New-Object Windows.Automation.PropertyCondition ([Windows.Automation.AutomationElement]::NameProperty), $name))
  if ($b) { Invoke-El $b; return $true }
  return $false
}
function Check-InApp {
  $v1 = Install-Pulse "$inRoot\prev\Setup.exe"
  if (-not $v1) { Write-Result 'FAIL' 'inapp-found' 'the old Setup.exe did not install Pulse'; return }
  Fresh-State; Kill-Pulse
  Seed-Fixture
  Write-Settings @{ FirstRunCompleted = $true; Theme = 'Light'; BreakReminder_Enabled = $true; BreakReminder_Interval = 30 }
  $before = Get-OldApps
  foreach ($u in 'https://api.github.com/repos/swarajdhondge/digitalwellbeingpc/releases?per_page=5', 'https://github.com/swarajdhondge/digitalwellbeingpc/releases/download/v2.6.0/RELEASES') {
    try { $t0 = Get-Date; $r = Invoke-WebRequest $u -UseBasicParsing -TimeoutSec 40 -Headers @{ 'User-Agent' = 'pulse-release-check' }; Log "probe $u : $($r.StatusCode), $($r.RawContentLength) bytes, $([int]((Get-Date) - $t0).TotalMilliseconds) ms" } catch { Log "probe $u failed: $_" }
  }
  try { $t0 = Get-Date; $rl = Invoke-RestMethod 'https://api.github.com/repos/swarajdhondge/digitalwellbeingpc/releases/latest' -UseBasicParsing -TimeoutSec 30 -Headers @{ 'User-Agent' = 'pulse-release-check' }; Log "network probe: latest release $($rl.tag_name) in $([int]((Get-Date) - $t0).TotalMilliseconds) ms" } catch { Log "network probe failed: $_" }
  # A network can lose single addresses of the download hosts. Pin each host to an address that answers, as a healthy network gives.
  foreach ($h in 'release-assets.githubusercontent.com', 'objects.githubusercontent.com') {
    $good = $null
    foreach ($ip in @(try { [Net.Dns]::GetHostAddresses($h) | Where-Object { $_.AddressFamily -eq 'InterNetwork' } | ForEach-Object { "$_" } } catch { @() })) {
      $c = New-Object Net.Sockets.TcpClient
      try { if ($c.ConnectAsync($ip, 443).Wait(3000) -and $c.Connected) { $good = $ip } } catch {} finally { $c.Close() }
      Log "address check $h $ip answers=$($good -eq $ip)"
      if ($good) { break }
    }
    if ($good) { Add-Content "$env:WINDIR\System32\drivers\etc\hosts" "$good $h"; Log "pinned $h to $good" } else { Log "no address of $h answers" }
  }
  ipconfig /flushdns | Out-Null
  $null = Start-Pulse; Place-Pulse
  $auto = Wait-Dialog 'Update Available' 45        # the old version's own check runs 5 s after the start; the box blocks the window
  if ($auto) {
    Shot 'inapp-auto-dialog'; Log "own check showed: $(Dialog-Text $auto)"
    $null = Press-Dialog $auto 'No'; Start-Sleep 2
  }
  $null = Go-Page 'NavSettings' 'Settings'
  $btn = [Windows.Automation.AutomationElement]::FromHandle((Pulse-Hwnd)).FindFirst([Windows.Automation.TreeScope]::Descendants,
    (New-Object Windows.Automation.PropertyCondition ([Windows.Automation.AutomationElement]::NameProperty), 'Check for updates'))
  if (-not $btn) { Shot 'inapp-no-button'; Write-Result 'FAIL' 'inapp-found' "no 'Check for updates' button on the Settings page (picture inapp-no-button)"; return }
  Shot 'inapp-before-click'
  Invoke-El $btn
  $d = Wait-Dialog 'Update Available' 45
  if (-not $d) {
    Log "no dialog after 45 s; Pulse connections: $(@(Get-NetTCPConnection -OwningProcess (Get-Process DigitalWellbeing).Id -ErrorAction SilentlyContinue | ForEach-Object { "$($_.RemoteAddress):$($_.RemotePort) $($_.State)" }) -join ', ')"
    $d = Wait-Dialog 'Update Available' 255
  }
  $st = @([Windows.Automation.AutomationElement]::FromHandle((Pulse-Hwnd)).FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition) | ForEach-Object { $_.Current.Name } | Where-Object { $_ -match 'update|Checking|reach|version' }) -join ' | '
  Log "status texts after the click: $st"
  Shot 'inapp-dialog'
  $text = if ($d) { Dialog-Text $d } else { '' }
  Write-Result $(if ($d) { 'PASS' } else { 'FAIL' }) 'inapp-found' "after the button the old version $v1 showed $(if ($d) { "'Update Available': $text" } else { 'no dialog within 300 s' }); its own check on start showed a dialog=$([bool]$auto)"
  if (-not $d) { return }
  $errors0 = @(Pulse-Log | Select-String -Pattern ' ERROR ').Count
  $null = Press-Dialog $d 'Yes'
  $sw = [Diagnostics.Stopwatch]::StartNew(); $v2 = $null; $up = $false
  while ($sw.Elapsed.TotalSeconds -lt 360) {
    $v2 = Exe-Version
    $up = [bool](Get-Process DigitalWellbeing -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 })
    if ($v2 -and $v2 -ne $v1 -and $up) { break }
    Start-Sleep 3
  }
  if (-not (Get-Process DigitalWellbeing -ErrorAction SilentlyContinue)) { $null = Start-Pulse; $up = [bool](Get-Process DigitalWellbeing -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 }) }
  Start-Sleep 8; Shot 'inapp-after'
  Get-ChildItem "$env:LOCALAPPDATA\velopack", $appDir -Filter *.log -ErrorAction SilentlyContinue | ForEach-Object { Copy-Item $_.FullName (Join-Path $script:dir ("velopack_" + $_.Name)) -Force }
  $want = $job.ExpectedVersion
  $okV = ($v2 -and $v2 -ne $v1 -and $up -and ((-not $want) -or $v2 -like "$want*"))
  Write-Result $(if ($okV) { 'PASS' } else { 'FAIL' }) 'inapp-version' "$v1 -> $v2 (expected '$want') after Yes in the dialog, Pulse running with a window=$up, took $([int]$sw.Elapsed.TotalSeconds) s"
  $kept = Test-DataKept 'inapp' $before
  $keptSettings = (Get-Content "$pdir\settings.json" -Raw) -match 'Light'
  Write-Result $(if ($keptSettings -and $kept.Ok) { 'PASS' } else { 'FAIL' }) 'inapp-data' "settings kept=$keptSettings, $($kept.Text)"
  $errors = @(Pulse-Log | Select-String -Pattern ' ERROR ').Count - $errors0
  Write-Result $(if ($errors -eq 0) { 'PASS' } else { 'FAIL' }) 'inapp-log-errors' "error lines in the Pulse log since the update: $errors"
}

try {
  Disable-Dnd
  foreach ($c in $job.Checks) {
    Log "===== check $c ====="
    try {
      switch ($c) {
        'smoke'    { Check-Smoke }
        'alerts'   { Check-Alerts }
        'tracking' { Check-Tracking }
        'ui'       { Check-Ui }
        'msix'     { Check-Msix }
        'upgrade'  { Check-Upgrade }
        'apply'    { Check-Apply }
        'owndata'  { Check-OwnData }
        'inapp'    { Check-InApp }
        'update'   { Check-Update }
        'shutdown' { Check-Shutdown }
        'pending'  { Check-Pending }
        'dropdowns' { Check-Dropdowns }
      }
    } catch { Write-Result 'FAIL' $c "error: $_ $($_.ScriptStackTrace)" }
  }
} catch { Log "RUN ERROR: $_ $($_.ScriptStackTrace)" }
Collect-Logs
Set-Content "$outRoot\done.txt" "done $(Get-Date -Format o)"
shutdown /s /t 0
