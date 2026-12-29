# Builds TerramoldSetup.exe in target\windows, on Windows.
#
#   packaging\windows\build.ps1 [version]
#
# Needs Rust and Inno Setup 6 (iscc). Without a code signing certificate
# the installer is unsigned, so Windows SmartScreen asks people to confirm
# it the first time ("More info", "Run anyway").
param([string]$Version = "0.0.0")
$ErrorActionPreference = "Stop"

$root = Resolve-Path "$PSScriptRoot\..\.."
cargo build --release --locked --manifest-path "$root\Cargo.toml" -p terramold-service -p terramold-tray
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

$iscc = (Get-Command iscc -ErrorAction SilentlyContinue).Source
if (-not $iscc) { $iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" }
if (-not (Test-Path $iscc)) { throw "Inno Setup 6 is not installed" }

& $iscc "/DVersion=$Version" "/DSource=$root\target\release" "$PSScriptRoot\terramold.iss"
if ($LASTEXITCODE -ne 0) { throw "iscc failed" }
Write-Output "$root\target\windows\TerramoldSetup.exe"
