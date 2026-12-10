# BanyanCode PowerShell Installer
#
# Usage:
#   irm https://raw.githubusercontent.com/EkagraAgarwal/BanyanCode/main/install.ps1 | iex
#
#   # or with pinned version:
#   $env:VERSION = "26.07.1"
#   irm https://raw.githubusercontent.com/EkagraAgarwal/BanyanCode/main/install.ps1 | iex
#
#   # or from a local build (no download):
#   ./install.ps1 -Binary C:\path\to\banyancode.exe

[CmdletBinding()]
param(
    [string]$Version = $env:VERSION,
    [string]$Binary,
    [string]$Repo = "EkagraAgarwal/BanyanCode",
    [switch]$NoModifyPath
)

$ErrorActionPreference = "Stop"
$APP = "banyancode"
$INSTALL_DIR = Join-Path $env:LOCALAPPDATA "$APP\bin"

function Print-Message {
    param([string]$Level, [string]$Message, [string]$Color)
    $ts = Get-Date -Format "HH:mm:ss"
    Write-Host "[$ts] " -NoNewline -ForegroundColor DarkGray
    if ($Color) {
        Write-Host $Message -ForegroundColor $Color
    } else {
        Write-Host $Message
    }
}

function Show-Usage {
    @"
BanyanCode PowerShell Installer

Usage:
    irm https://raw.githubusercontent.com/EkagraAgarwal/BanyanCode/main/install.ps1 | iex

    # Pin a version:
    `$env:VERSION = "26.07.1"
    irm https://raw.githubusercontent.com/EkagraAgarwal/BanyanCode/main/install.ps1 | iex

    # Install from a local binary:
    ./install.ps1 -Binary C:\path\to\banyancode.exe

    # Don't modify user PATH:
    ./install.ps1 -NoModifyPath
"@
}

if ($args -contains "-h" -or $args -contains "--help") {
    Show-Usage
    exit 0
}

Print-Message info "BanyanCode Installer" "Cyan"
Print-Message info "Repo: $Repo / Install dir: $INSTALL_DIR" "DarkGray"

# Resolve target arch + asset. .NET Framework 4.x (used by Windows
# PowerShell 5.1) has no System.Runtime.InteropServices.RuntimeInformation
# type, so reflectively probe for it and fall back to PROCESSOR_ARCHITECTURE
# when missing. This keeps the installer working on every PS 5.1+ runtime
# the user might have installed.
$arch = if (-not [Environment]::Is64BitOperatingSystem) {
    "x86"
} else {
    try {
        $val = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture
        if ($null -ne $val) {
            $val.ToString().ToLower()
        } else {
            throw "OSArchitecture is null"
        }
    } catch {
        switch -Regex ($env:PROCESSOR_ARCHITECTURE) {
            '^ARM'   { "arm64" }
            '^AMD64' { "x64" }
            '^X86'   { "x86" }
            default  { "x64" }
        }
    }
}

# Normalize values PowerShell may emit
$arch = switch -Regex ($arch) {
    '^arm'   { 'arm64' }
    '^x(64|86)' { 'x64' }
    default { 'x64' }
}

# AVX2 / baseline detection via Win32
function Test-Avx2 {
    try {
        $sig = @'
[DllImport("kernel32.dll")]
public static extern bool IsProcessorFeaturePresent(int ProcessorFeature);
'@
        $k = Add-Type -MemberDefinition $sig -Name "K32$([Guid]::NewGuid().ToString('N'))" -Namespace "Win32" -PassThru
        return $k::IsProcessorFeaturePresent(40)
    } catch {
        return $false
    }
}

# No windows-x64-baseline build is published, so a CPU without AVX2 gets the
# regular x64 build with a warning instead of a download that 404s.
$target = "windows-$arch"
if (($arch -eq "x64") -and -not (Test-Avx2)) {
    Print-Message warn "This CPU reports no AVX2; installing the regular x64 build, which may not run." "Yellow"
}

$filename = "$APP-$target.zip"
$downloadUrl = if ($Version) {
    "https://github.com/$Repo/releases/download/v$Version/$filename"
} else {
    "https://github.com/$Repo/releases/latest/download/$filename"
}

Print-Message info "Target: $filename" "DarkGray"

if ($Binary) {
    Print-Message info "Installing from local binary: $Binary" "Yellow"
    if (-not (Test-Path $Binary)) {
        Print-Message error "Binary not found: $Binary" "Red"
        exit 1
    }
    $specificVersion = "local"
} else {
    Print-Message info "Downloading from $downloadUrl" "Cyan"

    # New-TemporaryFile creates a .tmp path, which Expand-Archive rejects
    # because it expects .zip. Use a .zip suffix from the start.
    $tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("$APP-$PID-$([System.Guid]::NewGuid().ToString('N').Substring(0, 8)).zip")
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        $wc = New-Object System.Net.WebClient
        $wc.DownloadFile($downloadUrl, $tmp)
    } catch {
        Print-Message error "Download failed: $_" "Red"
        exit 1
    }

    Print-Message info "Extracting..." "Cyan"
    $extractDir = Join-Path ([System.IO.Path]::GetTempPath()) ("$APP-install-$PID")
    New-Item -ItemType Directory -Path $extractDir -Force | Out-Null
    Expand-Archive -Path $tmp -DestinationPath $extractDir -Force
    $binaryPath = Join-Path $extractDir "$APP.exe"
    if (-not (Test-Path $binaryPath)) {
        Print-Message error "Expected binary not found at $binaryPath" "Red"
        exit 1
    }
    $Binary = $binaryPath
    Remove-Item -Path $tmp -Force -ErrorAction SilentlyContinue
}

# Install into $INSTALL_DIR
New-Item -ItemType Directory -Path $INSTALL_DIR -Force | Out-Null
Copy-Item -Path $Binary -Destination (Join-Path $INSTALL_DIR "$APP.exe") -Force
$sidecar = Join-Path (Split-Path $Binary) "banyan-indexer.exe"
if (Test-Path $sidecar) { Copy-Item -Path $sidecar -Destination (Join-Path $INSTALL_DIR "banyan-indexer.exe") -Force }
if ($extractDir) { Remove-Item -Path $extractDir -Recurse -Force -ErrorAction SilentlyContinue }

# Verify
& "$INSTALL_DIR\$APP.exe" --version | Out-Null
Print-Message info "Installed $APP $specificVersion to $INSTALL_DIR\$APP.exe" "Green"

# PATH modification
if (-not $NoModifyPath) {
    $current = [Environment]::GetEnvironmentVariable("Path", "User")
    if ($current -notlike "*$INSTALL_DIR*") {
        Print-Message info "Adding $INSTALL_DIR to user PATH..." "Yellow"
        [Environment]::SetEnvironmentVariable(
            "Path",
            "$current;$INSTALL_DIR",
            "User"
        )
        # Refresh current shell PATH
        $env:Path = [Environment]::GetEnvironmentVariable("Path", "User") + ";" + [Environment]::GetEnvironmentVariable("Path", "Machine")
        Print-Message info "PATH updated. Restart your shell for changes to take effect." "Yellow"
    }
}

# Banner
Write-Host ""
Write-Host "  BanyanCode installed successfully." -ForegroundColor Green
Write-Host "  Get started: open a new PowerShell, cd to a project, run 'banyancode'." -ForegroundColor Cyan
Write-Host "  Docs: https://github.com/$Repo/blob/main/packages/docs/src/content/docs/banyancode-install.mdx" -ForegroundColor DarkGray
Write-Host ""
