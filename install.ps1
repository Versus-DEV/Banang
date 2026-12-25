param([string]$Source = "target\release\bn.exe")
$ErrorActionPreference = "Stop"
if (-not (Test-Path $Source)) { throw "$Source not found; run: cargo build --release" }
$dir = Join-Path $env:LOCALAPPDATA "Banang\bin"
New-Item -ItemType Directory -Force $dir | Out-Null
Copy-Item $Source (Join-Path $dir "bn.exe") -Force
$path = [Environment]::GetEnvironmentVariable("Path", "User")
if (($path -split ";") -notcontains $dir) {
    [Environment]::SetEnvironmentVariable("Path", "$path;$dir", "User")
}
Write-Host "installed bn to $dir (open a new terminal)"
