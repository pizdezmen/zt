# Настройка среды для сборки игры на Windows и полная проверка.
# Запуск из корня проекта (PowerShell):
#   powershell -ExecutionPolicy Bypass -File tools\setup.ps1
$ErrorActionPreference = "Stop"
Set-Location (Split-Path $PSScriptRoot -Parent)

function Has($cmd) { [bool](Get-Command $cmd -ErrorAction SilentlyContinue) }
function Step($text) { Write-Host "`n=== $text ===" -ForegroundColor Cyan }

Step "1. Сборщик C++ (MSVC Build Tools)"
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vc = $null
if (Test-Path $vswhere) {
    $vc = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
}
if ($vc) {
    Write-Host "Есть: $vc"
} else {
    Write-Host "Не найдено, ставлю Visual Studio Build Tools 2022 (несколько ГБ, 10-20 минут)..."
    winget install --id Microsoft.VisualStudio.2022.BuildTools -e --accept-package-agreements --accept-source-agreements `
        --override "--quiet --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
}

Step "2. Rust (rustup)"
if (-not (Has rustup)) {
    Write-Host "Не найден, ставлю rustup..."
    winget install --id Rustlang.Rustup -e --accept-package-agreements --accept-source-agreements
    $env:Path += ";$env:USERPROFILE\.cargo\bin"
}
rustup --version
# Версию берёт из rust-toolchain.toml (1.97.1), докачает сама.
rustc --version
cargo --version

Step "3. Git"
if (Has git) { git --version } else { Write-Host "git не найден: winget install Git.Git" -ForegroundColor Yellow }

Step "4. Модель персонажа"
if (Test-Path "assets\characters\player.glb") {
    Write-Host "assets\characters\player.glb на месте"
} else {
    Write-Host "Нет assets\characters\player.glb, см. README (tools\convert_mixamo.py)" -ForegroundColor Yellow
}

Step "5. Тесты"
cargo test -p shared -p server
if ($LASTEXITCODE -ne 0) { throw "Тесты упали" }

Step "6. Сборка release (первый раз 5-15 минут)"
$sw = [Diagnostics.Stopwatch]::StartNew()
cargo build --release
if ($LASTEXITCODE -ne 0) { throw "Сборка упала" }
Write-Host ("Собрано за {0:N0} с" -f $sw.Elapsed.TotalSeconds)

Step "7. Запуск игры на 25 секунд"
$log = "target\game-check.log"
$logErr = "target\game-check-err.log"
$p = Start-Process cargo -ArgumentList "run","--release" -PassThru -NoNewWindow -RedirectStandardOutput $log -RedirectStandardError $logErr
Start-Sleep 25
if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force; Get-Process game -ErrorAction SilentlyContinue | Stop-Process -Force }
$text = (Get-Content $log -Raw -Encoding UTF8) + (Get-Content $logErr -Raw -Encoding UTF8)
if ($text -match "Загружено анимаций: (\d+)") { Write-Host "Анимаций загружено: $($Matches[1])" -ForegroundColor Green }
else { Write-Host "Строки про анимации нет, смотри $log" -ForegroundColor Yellow }
$errors = Select-String -Path $log, $logErr -Pattern "ERROR|panicked" -Encoding UTF8
if ($errors) { Write-Host "Ошибки в логе:" -ForegroundColor Red; $errors | ForEach-Object { $_.Line } }
else { Write-Host "Ошибок в логе нет" -ForegroundColor Green }

Step "Готово"
Write-Host "Играть: cargo run --release"
