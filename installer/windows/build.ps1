<#
  build.ps1 -Bin <folder with pulse-service.exe pulse-helper.exe pulse-shell.exe pulse.exe> -Out <output folder> [-Version 3.0.0]
  Builds Pulse-full.msi with WiX 5 Runs on Windows. WiX lives in a tool folder of your choice, called <tools> below (a dotnet tool, with its
  own profile, NuGet cache and dotnet home in that folder; nothing is installed for the whole PC). First install, once:
    dotnet tool install wix --version 5.0.2 --tool-path <tools>\bin ; wix extension add WixToolset.UI.wixext/5.0.2 ; wix extension add WixToolset.Util.wixext/5.0.2
  (with USERPROFILE, DOTNET_CLI_HOME and NUGET_PACKAGES pointed into <tools>, as below).
#>
param([Parameter(Mandatory = $true)][string]$Bin, [Parameter(Mandatory = $true)][string]$Out, [string]$Version = '3.0.0')
$ErrorActionPreference = 'Stop'
$t = '<tools>'
$env:USERPROFILE = "$t\home"; $env:DOTNET_CLI_HOME = "$t\dotnet"; $env:NUGET_PACKAGES = "$t\nuget"; $env:DOTNET_CLI_TELEMETRY_OPTOUT = '1'
if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "A MSI version has three numbers: $Version" }
New-Item -ItemType Directory -Force $Out | Out-Null
# sq.version: the same manifest text that Velopack writes; pulse_update::version::installed_version reads the <version> tag.
[IO.File]::WriteAllText((Join-Path $Out 'sq.version'), "<package><metadata><version>$Version</version></metadata></package>`n")
$here = Split-Path $MyInvocation.MyCommand.Path
& "$t\bin\wix.exe" build "$here\Pulse.wxs" -arch x64 -ext WixToolset.UI.wixext -ext WixToolset.Util.wixext -d "Version=$Version" -d "Bin=$Bin" -d "Out=$Out" -d "Here=$here\" -o (Join-Path $Out 'Pulse-full.msi')
if ($LASTEXITCODE -ne 0) { throw "wix build failed: $LASTEXITCODE" }
Get-Item (Join-Path $Out 'Pulse-full.msi') | Select-Object FullName, Length
