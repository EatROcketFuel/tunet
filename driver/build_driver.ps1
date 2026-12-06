$ErrorActionPreference = "Stop"

# Locate VS 2022 Build Tools & Windows 11 WDK
$vsBase = "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools"
if (-not (Test-Path $vsBase)) {
    $vsBase = "C:\Program Files\Microsoft Visual Studio\2022\Community"
}
$vcvars = Join-Path $vsBase "VC\Auxiliary\Build\vcvars64.bat"
if (-not (Test-Path $vcvars)) {
    throw "vcvars64.bat not found under $vsBase"
}

$kitRoot = "C:\Program Files (x86)\Windows Kits\10"
$kitVer = (Get-ChildItem (Join-Path $kitRoot "Include") | Where-Object { Test-Path (Join-Path $_.FullName "km\portcls.h") } | Sort-Object Name -Descending | Select-Object -First 1).Name
if (-not $kitVer) {
    throw "WDK km headers (portcls.h) not found in $kitRoot\Include"
}
Write-Host "Using WDK version: $kitVer"

$kmInc = "$kitRoot\Include\$kitVer\km"
$sharedInc = "$kitRoot\Include\$kitVer\shared"
$kmCrt = "$kitRoot\Include\$kitVer\km\crt"
$kmLib = "$kitRoot\Lib\$kitVer\km\x64"
$binDir = "$kitRoot\bin\$kitVer\x64"
$inf2cat = "$kitRoot\bin\$kitVer\x86\inf2cat.exe"
if (-not (Test-Path $inf2cat)) {
    $inf2cat = "$kitRoot\bin\x86\inf2cat.exe"
}
$signtool = "$binDir\signtool.exe"

$outDir = Join-Path $PSScriptRoot "build"
New-Item -ItemType Directory -Force -Path $outDir | Out-Null

# 1. Compile TunetDriver.sys via cmd + vcvars64.bat
$buildCmd = @"
call "$vcvars" >nul
cl /nologo /c /kernel /D_AMD64_ /DAMD64 /D_WIN64 /D_KERNEL_MODE /DPOOL_NX_OPTIN=1 /I"$kmInc" /I"$sharedInc" /I"$kmCrt" /W3 /O2 /GS- /EHs-c- /GR- /Fo"$outDir\\" "$PSScriptRoot\driver.cpp" "$PSScriptRoot\miniport_topo.cpp" "$PSScriptRoot\miniport_wave.cpp"
if errorlevel 1 exit /b 1
link /nologo /DRIVER /SUBSYSTEM:NATIVE,10.00 /MACHINE:X64 /ENTRY:DriverEntry /INTEGRITYCHECK /OPT:REF /OPT:ICF /NODEFAULTLIB /LIBPATH:"$kmLib" /OUT:"$outDir\TunetDriver.sys" "$outDir\driver.obj" "$outDir\miniport_topo.obj" "$outDir\miniport_wave.obj" portcls.lib ksguid.lib stdunk.lib ntoskrnl.lib hal.lib BufferOverflowFastFailK.lib
if errorlevel 1 exit /b 1
cl /nologo /O2 /W3 /EHsc /DUNICODE /D_UNICODE "$PSScriptRoot\devinstall.cpp" /Fe:"$outDir\tunet_devinstall.exe" setupapi.lib newdev.lib
if errorlevel 1 exit /b 1
"@

$tmpBat = Join-Path $outDir "_build_inner.bat"
Set-Content -Path $tmpBat -Value $buildCmd -Encoding ASCII
& cmd.exe /c $tmpBat
if ($LASTEXITCODE -ne 0) {
    throw "Driver compilation failed with exit code $LASTEXITCODE"
}

Copy-Item (Join-Path $PSScriptRoot "TunetDriver.inf") (Join-Path $outDir "TunetDriver.inf") -Force
Copy-Item (Join-Path $PSScriptRoot "install_driver.bat") (Join-Path $outDir "install_driver.bat") -Force
Copy-Item (Join-Path $PSScriptRoot "uninstall_driver.bat") (Join-Path $outDir "uninstall_driver.bat") -Force

# 2. Generate self-signed test certificate for Windows 11 Test Signing mode
$certSubject = "CN=Tunet Audio Test Driver"
$cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object { $_.Subject -eq $certSubject } | Select-Object -First 1
if (-not $cert) {
    $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject $certSubject -CertStoreLocation Cert:\CurrentUser\My -HashAlgorithm SHA256 -KeyLength 2048 -NotAfter (Get-Date).AddYears(5)
}
$cerPath = Join-Path $outDir "TunetTestCert.cer"
Export-Certificate -Cert $cert -FilePath $cerPath -Force | Out-Null

# 3. Generate catalog (.cat) with Inf2Cat and sign .sys + .cat
if (Test-Path $inf2cat) {
    & $inf2cat /driver:"$outDir" /os:10_X64 /verbose
}
if (Test-Path $signtool) {
    & $signtool sign /fd SHA256 /s My /n "Tunet Audio Test Driver" "$outDir\TunetDriver.sys"
    if (Test-Path (Join-Path $outDir "tunetdriver.cat")) {
        & $signtool sign /fd SHA256 /s My /n "Tunet Audio Test Driver" "$outDir\tunetdriver.cat"
    }
}

Write-Host "Build complete! Artifacts in $outDir"
Get-ChildItem $outDir
