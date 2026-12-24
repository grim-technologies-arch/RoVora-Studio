# Installs the newest installer in dist to a temporary folder, runs the program, then removes it.
# It stops if RoVora Studio is already installed, because both would share one entry in Windows.
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{6E0B4C1D-52F7-4E0A-9A3B-8D7C51F2A940}_is1'
if (Test-Path $key) { throw 'RoVora Studio is already installed. Remove it first.' }
$setup = Get-ChildItem dist\RoVora-Studio-Setup-*.exe | Sort-Object LastWriteTime | Select-Object -Last 1
$dir = Join-Path ([IO.Path]::GetTempPath()) "RoVora check $PID"
$menu = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\RoVora Studio.lnk"

$p = Start-Process $setup.FullName -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/TASKS=""', "/DIR=`"$dir`"" -Wait -PassThru
if ($p.ExitCode) { throw "Setup ended with $($p.ExitCode)" }
foreach ($f in "$dir\rovora-studio.exe", "$dir\LICENSE.txt", "$dir\THIRD_PARTY_LICENSES.txt", $menu, $key) { if (-not (Test-Path $f)) { throw "Missing after setup: $f" } }
$out = & "$dir\rovora-studio.exe" doctor | Out-String
Write-Host $out
if (-not $out.Trim()) { throw 'The installed program printed nothing' }

$p = Start-Process "$dir\unins000.exe" -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -Wait -PassThru
for ($i = 0; $i -lt 20 -and (Test-Path "$dir\rovora-studio.exe"); $i++) { Start-Sleep -Milliseconds 250 }
foreach ($f in "$dir\rovora-studio.exe", $menu, $key) { if (Test-Path $f) { throw "Left behind: $f" } }
Write-Host 'Setup, program and removal work.'
