# Собирает переносимую папку с игрой: dist\ZT (и архив dist\ZT.zip).
# Папку можно скопировать на любой компьютер с Windows 10/11 и запустить
# game.exe: Rust и исходники там не нужны.
# Запуск из корня проекта (PowerShell):
#   powershell -ExecutionPolicy Bypass -File tools\package.ps1
# Флаг -NoZip: без архива, только папка. -NoCheck: без пробного запуска.
param([switch]$NoZip, [switch]$NoCheck)
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root

function Step($text) { Write-Host "`n=== $text ===" -ForegroundColor Cyan }

$target = "x86_64-pc-windows-msvc"
# Отдельная папка сборки: флаги ниже другие, чем у обычного cargo run,
# и без своей папки каждая сборка пересобирала бы всё заново.
$buildDir = Join-Path $root "target\dist-build"
$out = Join-Path $root "dist\ZT"

Step "1. Модели"
if (-not (Test-Path "assets\characters\player.glb")) {
    throw "Нет assets\characters\player.glb, без него игра не запустится (см. README)"
}
if (-not (Test-Path "assets\characters\zombies.glb")) {
    Write-Host "Нет assets\characters\zombies.glb: зомби в папке не будет" -ForegroundColor Yellow
}
if (-not (Get-ChildItem "assets\vehicles\*.glb" -ErrorAction SilentlyContinue)) {
    Write-Host "Нет моделей машин в assets\vehicles: машины будут коробками" -ForegroundColor Yellow
}
if (-not (Test-Path "assets\furniture\furniture.glb")) {
    Write-Host "Нет assets\furniture\furniture.glb: мебель будет коробками" -ForegroundColor Yellow
}

Step "2. Сборка release (первый раз 10-20 минут, дальше быстро)"
# +crt-static: библиотека C++ (VCRUNTIME140.dll) зашивается в exe,
# иначе на чужом компьютере без Visual C++ Redistributable игра не стартует.
# --target нужен, чтобы этот флаг не попал в сборочные скрипты и макросы.
$env:RUSTFLAGS = "-C target-feature=+crt-static"
$env:CARGO_TARGET_DIR = $buildDir
try {
    cargo build --release -p client --target $target
    if ($LASTEXITCODE -ne 0) { throw "Сборка упала" }
} finally {
    Remove-Item Env:RUSTFLAGS, Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue
}
$release = Join-Path $buildDir "$target\release"

Step "3. Папка dist\ZT"
# Миры (saves\) и settings.ron в папке не трогаем: если уже играл из неё,
# они остаются. Заменяются только exe, библиотека Steam и assets.
New-Item -ItemType Directory -Force $out | Out-Null
Copy-Item (Join-Path $release "game.exe") $out -Force
# Библиотека Steam: без неё game.exe не запустится вообще (даже без Steam).
$dll = Get-ChildItem (Join-Path $release "build") -Recurse -Filter steam_api64.dll |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $dll) { throw "Не нашёл steam_api64.dll в $release\build" }
Copy-Item $dll.FullName $out -Force
# Только то, что игра грузит: шрифты, звуки и модели. Остальное в assets\
# (архивы наборов, старые модели) в папку игры не попадает.
if (Test-Path "$out\assets") { Remove-Item "$out\assets" -Recurse -Force }
New-Item -ItemType Directory -Force "$out\assets\characters" | Out-Null
Copy-Item "assets\fonts" "$out\assets\fonts" -Recurse
Copy-Item "assets\sounds" "$out\assets\sounds" -Recurse
foreach ($model in "player.glb", "zombies.glb") {
    if (Test-Path "assets\characters\$model") { Copy-Item "assets\characters\$model" "$out\assets\characters" }
}
# Модели машин: по файлу на вид (car.glb от прежней сборки игра уже не грузит).
$cars = Get-ChildItem "assets\vehicles\*.glb" -ErrorAction SilentlyContinue | Where-Object Name -ne "car.glb"
if ($cars) {
    New-Item -ItemType Directory -Force "$out\assets\vehicles" | Out-Null
    $cars | Copy-Item -Destination "$out\assets\vehicles"
}
if (Test-Path "assets\furniture\furniture.glb") {
    New-Item -ItemType Directory -Force "$out\assets\furniture" | Out-Null
    Copy-Item "assets\furniture\furniture.glb" "$out\assets\furniture"
}
$size = (Get-ChildItem $out -Recurse -File | Measure-Object Length -Sum).Sum / 1MB
Write-Host ("Готово: {0} ({1:N0} МБ)" -f $out, $size) -ForegroundColor Green

if (-not $NoCheck) {
    Step "4. Пробный запуск из папки на 20 секунд"
    # Запуск из другой текущей папки: проверка, что игра ищет всё рядом с exe.
    $log = Join-Path $root "target\dist-check.log"
    $logErr = Join-Path $root "target\dist-check-err.log"
    $p = Start-Process (Join-Path $out "game.exe") -WorkingDirectory $env:TEMP -PassThru -NoNewWindow `
        -RedirectStandardOutput $log -RedirectStandardError $logErr
    Start-Sleep 20
    if ($p.HasExited) {
        Write-Host "Игра закрылась сама (код $($p.ExitCode)), смотри $log" -ForegroundColor Red
    } else {
        Stop-Process -Id $p.Id -Force
    }
    $errors = Select-String -Path $log, $logErr -Pattern "ERROR|panicked" -Encoding UTF8
    if ($errors) { Write-Host "Ошибки в логе:" -ForegroundColor Red; $errors | ForEach-Object { $_.Line } }
    else { Write-Host "Ошибок в логе нет" -ForegroundColor Green }
}

if (-not $NoZip) {
    Step "5. Архив dist\ZT.zip"
    # В архив только игра: миры и настройки с этого компьютера не кладём.
    $zip = Join-Path $root "dist\ZT.zip"
    if (Test-Path $zip) { Remove-Item $zip -Force }
    $files = @("game.exe", "steam_api64.dll", "assets") | ForEach-Object { Join-Path $out $_ }
    Compress-Archive -Path $files -DestinationPath $zip
    Write-Host ("Архив: {0} ({1:N0} МБ)" -f $zip, ((Get-Item $zip).Length / 1MB)) -ForegroundColor Green
}

Step "Готово"
Write-Host "Папка с игрой: $out"
Write-Host "На другом компьютере: распаковать ZT.zip куда угодно и запустить game.exe."
Write-Host "Для игры через Steam там должен быть открыт Steam."
