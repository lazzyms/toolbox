# Installs the exact Windows x86_64 Tesseract release pinned as `windowsInstaller` in ocr-pin.json
# into a new directory and puts it on PATH for the later workflow steps, where
# stage-ocr-resources.mjs finds it. The installer must match its pinned SHA-256 before it runs,
# and the installed tesseract.exe must report the pinned version. For the CI workflows only.
$ErrorActionPreference = "Stop"

$pin = (Get-Content (Join-Path $PSScriptRoot "..\ocr-pin.json") -Raw | ConvertFrom-Json).windowsInstaller
if (-not $pin) { throw "install-tesseract: ocr-pin.json has no windowsInstaller" }

$work = Join-Path ([System.IO.Path]::GetTempPath()) "toolbox-tesseract-$($pin.version)"
if (Test-Path $work) { Remove-Item $work -Recurse -Force }
New-Item -ItemType Directory -Force -Path $work | Out-Null

$installer = Join-Path $work "tesseract-setup.exe"
Invoke-WebRequest -Uri $pin.url -OutFile $installer
$actual = (Get-FileHash $installer -Algorithm SHA256).Hash.ToLowerInvariant()
if ($actual -ne $pin.sha256) {
    throw "install-tesseract: installer SHA-256 $actual does not match the pinned $($pin.sha256)"
}

# NSIS takes everything after /D= as the directory, so it comes last and stays unquoted. The
# installer has error boxes that /S does not answer, so a failure must not wait for a click.
$directory = Join-Path $work "Tesseract-OCR"
$setup = [System.Diagnostics.Process]::Start($installer, "/S /D=$directory")
if (-not $setup.WaitForExit(300000)) {
    $setup.Kill($true)
    throw "install-tesseract: the Tesseract installer did not finish within 5 minutes"
}
if ($setup.ExitCode -ne 0) { throw "install-tesseract: the Tesseract installer exited with $($setup.ExitCode)" }

$tesseract = Join-Path $directory "tesseract.exe"
if (-not (Test-Path $tesseract)) { throw "install-tesseract: the installer left no tesseract.exe in $directory" }
$version = @(& $tesseract --version)[0]
if ($LASTEXITCODE -ne 0) { throw "install-tesseract: tesseract --version exited with $LASTEXITCODE" }
if ($version -notmatch "^tesseract v?$([regex]::Escape($pin.version))$") {
    throw "install-tesseract: installed '$version', but ocr-pin.json pins $($pin.version)"
}

$directory | Out-File -FilePath $env:GITHUB_PATH -Encoding utf8 -Append
Write-Host "install-tesseract: installed $version -> $directory"
