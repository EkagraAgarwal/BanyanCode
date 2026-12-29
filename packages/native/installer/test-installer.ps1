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
