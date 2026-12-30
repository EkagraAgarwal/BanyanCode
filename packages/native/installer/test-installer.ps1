param(
  [Parameter(Mandatory = $true)][string]$Setup,
  [string]$Version = ""
)
$ErrorActionPreference = "Stop"

# This script installs for real. Refuse to run unless the CI step sets the flag.
if ($env:BANYANCODE_INSTALLER_TEST -ne "1") {
  throw "Set BANYANCODE_INSTALLER_TEST=1 to run this test. It installs into the current user profile."
}

$setupPath = (Resolve-Path $Setup).Path
$app = Join-Path $env:LOCALAPPDATA "Programs\BanyanCode"
$desktopShortcut = Join-Path ([Environment]::GetFolderPath("Desktop")) "BanyanCode.lnk"
$startShortcut = Join-Path ([Environment]::GetFolderPath("Programs")) "BanyanCode\BanyanCode.lnk"
$markerDir = Join-Path $HOME ".local\share\banyancode"
$marker = Join-Path $markerDir "installer-test-marker.txt"

if (Test-Path $app) { throw "Install folder already exists: $app" }

New-Item -ItemType Directory -Force -Path $markerDir | Out-Null
Set-Content -Path $marker -Value "keep me" -Encoding ascii

function Require-Path([string]$Path, [string]$Label) {
  if (-not (Test-Path $Path)) { throw "Missing $Label : $Path" }
}
function Require-Gone([string]$Path, [string]$Label) {
  if (Test-Path $Path) { throw "Still present after uninstall: $Label $Path" }
}
function User-PathEntries {
  $value = [Environment]::GetEnvironmentVariable("Path", "User")
  if (-not $value) { return @() }
  return $value.Split(";") | ForEach-Object { $_.Trim().Trim('"').TrimEnd("\") }
}

$install = Start-Process -FilePath $setupPath -ArgumentList "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/TASKS=desktopshortcut,addtopath" -Wait -PassThru
if ($install.ExitCode -ne 0) { throw "Setup exited with code $($install.ExitCode)" }

foreach ($name in @("banyancode-desktop.exe", "banyancode.exe", "banyan-indexer.exe", "package.json", "banyancode-setup.json", "LICENSE", "THIRD-PARTY-LICENSES.txt", "unins000.exe")) {
  Require-Path (Join-Path $app $name) $name
}
Require-Path $desktopShortcut "desktop shortcut"
Require-Path $startShortcut "start menu shortcut"
if ((User-PathEntries) -notcontains $app) { throw "User PATH does not contain $app" }

$versionOut = & (Join-Path $app "banyancode.exe") --version
if ($LASTEXITCODE -ne 0) { throw "banyancode --version exited with code $LASTEXITCODE" }
if ($Version -and (($versionOut -join "`n") -notmatch [regex]::Escape($Version))) {
  throw "banyancode --version output '$versionOut' does not contain $Version"
}
$desktopPath = & (Join-Path $app "banyancode.exe") desktop --path
if ($LASTEXITCODE -ne 0) { throw "banyancode desktop --path exited with code $LASTEXITCODE" }
if (($desktopPath -join "`n") -notmatch [regex]::Escape((Join-Path $app "banyancode-desktop.exe"))) {
  throw "banyancode desktop --path output '$desktopPath' does not name the installed desktop app"
}

# An in-place update must work while the program runs, and the running copy must live on.
$home2 = Join-Path $env:TEMP "banyancode-inplace-home"
New-Item -ItemType Directory -Force -Path $home2 | Out-Null
$env:XDG_STATE_HOME = $home2; $env:XDG_DATA_HOME = $home2; $env:XDG_CONFIG_HOME = $home2; $env:XDG_CACHE_HOME = $home2
$running = Start-Process -FilePath (Join-Path $app "banyancode.exe") -ArgumentList "serve", "--port", "47999" -PassThru -WindowStyle Hidden
$deadline = (Get-Date).AddSeconds(60)
while ((Get-Date) -lt $deadline -and -not (Get-NetTCPConnection -LocalPort 47999 -State Listen -ErrorAction SilentlyContinue)) { Start-Sleep -Milliseconds 500 }
if ($running.HasExited) { throw "banyancode serve exited with code $($running.ExitCode) before the in-place update" }
$marker2 = Join-Path $app "banyancode-setup.json"
$wanted = Get-Content $marker2 -Raw
Set-Content -Path $marker2 -Value '{"installer":"windows-setup","version":"0.0.1"}' -Encoding ascii
Remove-Item $desktopShortcut
$inPlaceArguments = @("/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/NOCLOSEAPPLICATIONS", "/INPLACE=1", "/DIR=$app")
$inPlace = Start-Process -FilePath $setupPath -ArgumentList $inPlaceArguments -Wait -PassThru
if ($inPlace.ExitCode -ne 0) { throw "In-place setup exited with code $($inPlace.ExitCode)" }
if ($running.HasExited) { throw "The in-place update stopped the running program" }
if ((Get-Content $marker2 -Raw) -ne $wanted) { throw "The in-place update did not replace banyancode-setup.json" }
if (@(Get-ChildItem $app -Filter "banyancode.exe.old-*").Count -ne 1) { throw "The running copy was not set aside" }
if (Test-Path $desktopShortcut) { throw "The in-place update brought back a removed desktop shortcut" }
& (Join-Path $app "banyancode.exe") --version | Out-Null
if ($LASTEXITCODE -ne 0) { throw "banyancode --version failed after the in-place update" }
Stop-Process -Id $running.Id -Force
$running.WaitForExit()
# With nothing running, the next update clears what the last one set aside.
$again = Start-Process -FilePath $setupPath -ArgumentList $inPlaceArguments -Wait -PassThru
if ($again.ExitCode -ne 0) { throw "Second in-place setup exited with code $($again.ExitCode)" }
if (@(Get-ChildItem $app -Filter "*.old-*").Count -ne 0) { throw "Old copies were left behind" }

$uninstall = Start-Process -FilePath (Join-Path $app "unins000.exe") -ArgumentList "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART" -Wait -PassThru
if ($uninstall.ExitCode -ne 0) { throw "Uninstaller exited with code $($uninstall.ExitCode)" }

# An Inno uninstaller copies itself to a temp file and the first process
# returns before the files are actually gone, so poll before the checks.
$deadline = (Get-Date).AddSeconds(60)
while ((Get-Date) -lt $deadline) {
  if (-not (Test-Path $app) -and -not (Test-Path $desktopShortcut) -and -not (Test-Path $startShortcut)) { break }
  Start-Sleep -Seconds 1
}

Require-Gone $app "install folder"
Require-Gone $desktopShortcut "desktop shortcut"
Require-Gone $startShortcut "start menu shortcut"
if ((User-PathEntries) -contains $app) { throw "User PATH still contains $app" }
Require-Path $marker "marker file in the user data folder"

Write-Host "Setup install and uninstall checks passed."
