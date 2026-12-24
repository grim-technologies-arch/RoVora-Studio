# Builds dist\RoVora-Studio-Setup-<version>.exe and its SHA-256 file. Needs Rust, Node and Inno Setup 6.
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
$version = [regex]::Match((Get-Content Cargo.toml -Raw), '(?m)^version = "([^"]+)"').Groups[1].Value
$iscc = @("$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:ProgramFiles\Inno Setup 6\ISCC.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 6 was not found. Install it with: winget install JRSoftware.InnoSetup' }

cargo build --release --locked
if ($LASTEXITCODE) { throw 'The build failed' }
node installer/licenses.mjs
if ($LASTEXITCODE) { throw 'The licence file was not made' }
& $iscc /Qp "/DVersion=$version" installer\rovora.iss
if ($LASTEXITCODE) { throw 'The installer was not made' }

$setup = "dist\RoVora-Studio-Setup-$version.exe"
$hash = (Get-FileHash $setup -Algorithm SHA256).Hash.ToLower()
[IO.File]::WriteAllText("$PWD\$setup.sha256", "$hash  RoVora-Studio-Setup-$version.exe`n")
Get-Item $setup | Select-Object FullName, Length
