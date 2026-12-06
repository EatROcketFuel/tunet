@echo off
chcp 65001 >nul
echo ============================================
echo   Tunet Virtual Audio Driver - Установка
echo ============================================

net session >nul 2>&1
if %errorlevel% neq 0 (
    echo [!] Запустите этот скрипт от имени Администратора.
    pause
    exit /b 1
)

set "DIR=%~dp0"

echo [1/4] Включение тестового режима подписи драйверов (Test Signing)...
bcdedit /set testsigning on
if %errorlevel% neq 0 (
    echo [!] Не удалось включить testsigning. Если включён Secure Boot в BIOS, отключите его.
)

echo [2/4] Установка тестового сертификата Tunet...
certutil -addstore -f "Root" "%DIR%TunetTestCert.cer" >nul
certutil -addstore -f "TrustedPublisher" "%DIR%TunetTestCert.cer" >nul

echo [3/4] Добавление драйвера в Windows Driver Store...
pnputil /add-driver "%DIR%TunetDriver.inf" /install

echo [4/4] Создание виртуального аудиоустройства Tunet (4 кабеля)...
"%DIR%tunet_devinstall.exe" install "%DIR%TunetDriver.inf"

echo.
echo ============================================
echo Готово! Если драйвер устанавливался впервые,
echo ПЕРЕЗАГРУЗИТЕ компьютер, чтобы Windows 11
echo активировала тестовый режим и подняла 4 кабеля:
echo   Tunet Cable 1 .. Tunet Cable 4
echo ============================================
pause
