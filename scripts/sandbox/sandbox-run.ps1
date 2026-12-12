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
function Test-AlertClick([string]$kind, [string]$expect, [scriptblock]$verify, [bool]$exitBeforeClick = $false, [string]$prefix = '') {
  $name = "${prefix}alert-$kind$(if ($exitBeforeClick) { '-exited' })"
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

  # Pulse started like a user starts it (the Start menu shortcut): the first close of the window sends a real alert,
  # which must be a Windows toast and not the tray balloon.
  $wc = Wait-Toast 30 { [void][W]::PostMessage((Pulse-Hwnd), 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) }   # WM_CLOSE, posted like the click on the X does
  Start-Sleep 3; Shot 'smoke-close-alert'
  $balloons = @(Pulse-Log | Select-String 'Toast not available').Count
  Pulse-Log | Set-Content (Join-Path $script:dir 'smoke-close-alert-pulse.log')
  Write-Result $(if ($wc -ge 0 -and $balloons -eq 0) { 'PASS' } else { 'FAIL' }) 'smoke-close-alert' "Pulse started from the shortcut; alert after closing the window seen after ${wc}s, tray balloon fallback lines in the log=$balloons"

  Test-AlertClick 'goal' 'Pulse in front on the Dashboard' { param($front, $title) $front -and $title.StartsWith('Good ') }

  Kill-Pulse
  $regBefore = @(Get-ToastRegistration | Where-Object { $_ -notlike 'NotificationSettings *' })
  $u = Join-Path $appDir 'Update.exe'
  # Without --silent the uninstaller waits for a click on a confirmation dialog.
  $pr = Start-Process $u -ArgumentList 'uninstall', '--silent' -PassThru
  if (-not $pr.WaitForExit(120000)) { Shot 'uninstall-hung'; $pr.Kill() }
  Start-Sleep 10
  $gone = -not (Test-Path (Join-Path $appDir 'current'))
  Write-Result $(if ($gone) { 'PASS' } else { 'FAIL' }) 'smoke-uninstall' "Update.exe uninstall --silent exit $($pr.ExitCode); install folder gone=$gone"
  # The uninstall hook removes the notification registration (the entry in Windows Settings is Windows' own and may stay).
  $regAfter = @(Get-ToastRegistration | Where-Object { $_ -notlike 'NotificationSettings *' })
  Write-Result $(if ($regBefore.Count -ge 3 -and $regAfter.Count -eq 0) { 'PASS' } else { 'FAIL' }) 'smoke-uninstall-registration' "before: $($regBefore -join ' | '); after: $(if ($regAfter) { $regAfter -join ' | ' } else { 'nothing' })"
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

    # The same, with the packaged Pulse closed: Windows starts it through the manifest's activator and Pulse opens the page.
    Kill-Pulse
    $w2 = Wait-Toast 60 {
      $mgr = [IApplicationActivationManager](New-Object ApplicationActivationManager); $procId = [uint32]0
      [void]$mgr.ActivateApplication("$($pk.PackageFamilyName)!$appId", '--test-notify goal', 0, [ref]$procId)
    }
    $null = Wait-Pulse-Window 30
    if ($w2 -lt 0) { Write-Result 'FAIL' 'msix-alert-click-closed' 'no second alert within 60 s' }
    else {
      Place-Pulse; $null = Go-Page 'NavSettings'; Start-Sleep 12
      Kill-Pulse
      Click-NotificationCenter
      for ($i = 0; $i -lt 40; $i++) { if (Get-Process DigitalWellbeing -ErrorAction SilentlyContinue) { break }; Start-Sleep 1 }
      Start-Sleep 8
      Shot 'msix-after-click-closed'; Close-NotificationCenter
      $front = Pulse-Front; $title = Pulse-Title
      Write-Result $(if ($front -and $title.StartsWith('Good ')) { 'PASS' } else { 'FAIL' }) 'msix-alert-click-closed' "packaged Pulse was closed; pulseInFront=$front title='$title'"
    }
  }
  $alias = Join-Path $env:LOCALAPPDATA 'Microsoft\WindowsApps\pulse.exe'
  $o = (& pulse --version 2>&1 | ForEach-Object { "$_" }) -join ' '
  Write-Result $(if ((Test-Path $alias) -and $o) { 'PASS' } else { 'FAIL' }) 'msix-cli' "alias present=$(Test-Path $alias) output='$o'"
  Get-ChildItem "$env:LOCALAPPDATA\Packages\$($pk.PackageFamilyName)" -Recurse -Include *.log, settings.json -ErrorAction SilentlyContinue |
    ForEach-Object { Copy-Item $_.FullName (Join-Path $script:dir ("msix_" + $_.Name)) -Force }
}

function Check-Upgrade {
  $v1 = Install-Pulse "$inRoot\prev\Setup.exe"
  Fresh-State; Kill-Pulse
  $seed = & "$inRoot\fixseeder\FixtureSeeder.exe" 2>&1; Log "fixture seed: $($seed -join ' | ')"
  Write-Settings @{ FirstRunCompleted = $true; Theme = 'Light'; BreakReminder_Enabled = $true; BreakReminder_Interval = 30 }
  $before = (Run-Cli @('apps', '--week')).Text
  $settingsBefore = Get-Content "$pdir\settings.json" -Raw
  $null = Start-Pulse; Place-Pulse
  # The old build registers for notifications when it starts. It has no --test-notify, so make it show a real alert:
  # the first close of the window sends the "Pulse is still running" alert. It stays in the Notification Center.
  $regOld = @(Get-ToastRegistration)
  $wOld = Wait-Toast 30 { [void][W]::PostMessage((Pulse-Hwnd), 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) }   # WM_CLOSE, posted like the click on the X does
  Shot 'upgrade-old-alert'
  Start-Sleep 12
  $aumid = Get-PulseAumid
  Pulse-Log | Set-Content (Join-Path $script:dir 'old-build-pulse.log')
  Open-NotificationCenter; Shot 'upgrade-nc-before-update'; Close-NotificationCenter    # the old build's alert is in the list
  Write-Result $(if ($wOld -ge 0 -and $regOld.Count -ge 3) { 'PASS' } else { 'FAIL' }) 'upgrade-old-alert' "old build showed its alert after ${wOld}s; registration before the update: $($regOld -join ' | ')"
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
  $after = (Run-Cli @('apps', '--week')).Text
  Set-Content "$script:dir\upgrade-cli.txt" @('before', $before, 'after', $after)
  # The running Pulse adds its own 0m row after the update, so check that every seeded row is still there and unchanged.
  $afterRows = @($after -split "`n" | ForEach-Object { $_.Trim() })
  $sameApps = $true; foreach ($r in @($before -split "`n" | Where-Object { $_ -match '\d+\s*[hm]\b' })) { if ($afterRows -notcontains $r.Trim()) { $sameApps = $false } }
  Write-Result $(if ($v2 -and $v2 -ne $v1) { 'PASS' } else { 'FAIL' }) 'upgrade-version' "$v1 -> $v2, Setup dialog Update button found=$($null -ne $btn), Pulse running=$up"
  $keptSettings = (Get-Content "$pdir\settings.json" -Raw) -match 'Light'
  Write-Result $(if ($keptSettings -and $sameApps) { 'PASS' } else { 'FAIL' }) 'upgrade-data' "settings kept=$keptSettings, every seeded row of 'pulse apps --week' unchanged=$sameApps"

  # Notifications over the update. 1: the new build shows an alert and its click opens the page. 2: an alert in the old
  # format (launch argument "action=limit"), clicked while Pulse is closed, starts Pulse and opens the page. 3: there is
  # still one registration: the same app ID and class ID as before, and one entry in Windows Settings.
  # The pictures upgrade-nc-before-update and upgrade-nc-after-update show whether the old build's alert survived the update.
  Get-ChildItem $appDir, "$env:LOCALAPPDATA\Velopack" -Recurse -Filter *.log -ErrorAction SilentlyContinue | ForEach-Object { Copy-Item $_.FullName (Join-Path $script:dir ("velopack_" + $_.Name)) -Force }
  Open-NotificationCenter; Shot 'upgrade-nc-after-update'; Close-NotificationCenter
  Test-AlertClick 'goal' 'Dashboard' { param($f, $t) $f -and $t.StartsWith('Good ') } $false 'upgrade-'
  $null = Wait-Toast 20 { Show-OldFormatToast $aumid }
  Start-Sleep 12; Kill-Pulse
  Click-NotificationCenter
  for ($i = 0; $i -lt 40; $i++) { if (Get-Process DigitalWellbeing -ErrorAction SilentlyContinue) { break }; Start-Sleep 1 }
  Start-Sleep 8
  Shot 'upgrade-old-format-after-click'; Close-NotificationCenter
  $front = Pulse-Front; $title = Pulse-Title
  Write-Result $(if ($front -and $title -eq 'Limits') { 'PASS' } else { 'FAIL' }) 'upgrade-old-format-click' "alert in the old format clicked while Pulse was closed; pulseInFront=$front title='$title'"
  $regNew = @(Get-ToastRegistration)
  $oldOnly = @($regOld | Where-Object { $_ -notlike 'NotificationSettings *' }); $newOnly = @($regNew | Where-Object { $_ -notlike 'NotificationSettings *' })
  $same = (-not (Compare-Object $oldOnly $newOnly))
  $ids = @($regNew | Where-Object { $_ -like 'AppUserModelId *' }).Count; $classes = @($regNew | Where-Object { $_ -like 'CLSID *' }).Count
  $entries = @($regNew | Where-Object { $_ -like 'NotificationSettings *' }).Count
  Write-Result $(if ($ids -eq 1 -and $classes -eq 1 -and $entries -eq 1 -and $same) { 'PASS' } else { 'FAIL' }) 'upgrade-one-registration' "app IDs=$ids, classes=$classes, Windows Settings entries=$entries, registration identical to the old build's=$same; now: $($regNew -join ' | ')"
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
