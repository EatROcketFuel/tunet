@echo off
chcp 65001 >nul
echo ============================================
echo   Tunet Virtual Audio Driver - Удаление
echo ============================================

net session >nul 2>&1
if %errorlevel% neq 0 (
    echo [!] Запустите этот скрипт от имени Администратора.
    pause
    exit /b 1
)

set "DIR=%~dp0"

echo [1/2] Удаление виртуального устройства Tunet...
"%DIR%tunet_devinstall.exe" remove

echo [2/2] Удаление пакета драйвера из хранилища Windows...
for /f "tokens=2 delims=:" %%a in ('pnputil /enum-drivers ^| findstr /i /c:"TunetDriver.inf" /c:"oem"') do (
    echo Проверьте pnputil /enum-drivers при необходимости ручной очистки.
)

echo Готово!
pause
