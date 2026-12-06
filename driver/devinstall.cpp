// Tiny Win32 helper to create/remove the ROOT\TunetAudio virtual audio device node
// using SetupAPI + Newdev (no external devcon.exe required).
#include <windows.h>
#include <setupapi.h>
#include <newdev.h>
#include <stdio.h>
#include <wchar.h>

#pragma comment(lib, "setupapi.lib")
#pragma comment(lib, "newdev.lib")

static const GUID GUID_DEVCLASS_MEDIA_LOCAL =
    { 0x4d36e96c, 0xe325, 0x11ce, { 0xbf, 0xc1, 0x08, 0x00, 0x2b, 0xe1, 0x03, 0x18 } };

static const WCHAR* HWID = L"ROOT\\TunetAudio\0\0";

static int RemoveExisting() {
    HDEVINFO devInfo = SetupDiGetClassDevsW(&GUID_DEVCLASS_MEDIA_LOCAL, NULL, NULL, DIGCF_PRESENT);
    if (devInfo == INVALID_HANDLE_VALUE) return 0;

    SP_DEVINFO_DATA devData;
    devData.cbSize = sizeof(devData);
    int removed = 0;

    for (DWORD i = 0; SetupDiEnumDeviceInfo(devInfo, i, &devData); i++) {
        WCHAR buf[512] = { 0 };
        if (SetupDiGetDeviceRegistryPropertyW(
                devInfo, &devData, SPDRP_HARDWAREID, NULL,
                (PBYTE)buf, sizeof(buf), NULL)) {
            if (_wcsicmp(buf, L"ROOT\\TunetAudio") == 0) {
                if (SetupDiCallClassInstaller(DIF_REMOVE, devInfo, &devData)) {
                    removed++;
                }
            }
        }
    }
    SetupDiDestroyDeviceInfoList(devInfo);
    return removed;
}

int wmain(int argc, wchar_t* argv[]) {
    if (argc < 2) {
        wprintf(L"Usage:\n  tunet_devinstall.exe install <full_path_to_inf>\n  tunet_devinstall.exe remove\n");
        return 1;
    }

    if (_wcsicmp(argv[1], L"remove") == 0) {
        int n = RemoveExisting();
        wprintf(L"Removed %d Tunet virtual audio device(s).\n", n);
        return 0;
    }

    if (_wcsicmp(argv[1], L"install") == 0 && argc >= 3) {
        RemoveExisting();

        HDEVINFO devInfo = SetupDiCreateDeviceInfoList(&GUID_DEVCLASS_MEDIA_LOCAL, NULL);
        if (devInfo == INVALID_HANDLE_VALUE) {
            wprintf(L"SetupDiCreateDeviceInfoList failed: %lu\n", GetLastError());
            return 2;
        }

        SP_DEVINFO_DATA devData;
        devData.cbSize = sizeof(devData);
        if (!SetupDiCreateDeviceInfoW(
                devInfo, L"MEDIA", &GUID_DEVCLASS_MEDIA_LOCAL,
                L"Tunet Virtual Audio Cable", NULL, DICD_GENERATE_ID, &devData)) {
            wprintf(L"SetupDiCreateDeviceInfoW failed: %lu\n", GetLastError());
            SetupDiDestroyDeviceInfoList(devInfo);
            return 3;
        }

        if (!SetupDiSetDeviceRegistryPropertyW(
                devInfo, &devData, SPDRP_HARDWAREID,
                (const BYTE*)HWID, (DWORD)((wcslen(L"ROOT\\TunetAudio") + 2) * sizeof(WCHAR)))) {
            wprintf(L"SetupDiSetDeviceRegistryPropertyW failed: %lu\n", GetLastError());
            SetupDiDestroyDeviceInfoList(devInfo);
            return 4;
        }

        if (!SetupDiCallClassInstaller(DIF_REGISTERDEVICE, devInfo, &devData)) {
            wprintf(L"DIF_REGISTERDEVICE failed: %lu\n", GetLastError());
            SetupDiDestroyDeviceInfoList(devInfo);
            return 5;
        }

        BOOL reboot = FALSE;
        if (!UpdateDriverForPlugAndPlayDevicesW(
                NULL, L"ROOT\\TunetAudio", argv[2],
                INSTALLFLAG_FORCE, &reboot)) {
            DWORD err = GetLastError();
            wprintf(L"UpdateDriverForPlugAndPlayDevicesW failed: %lu (0x%08lX)\n", err, err);
            SetupDiCallClassInstaller(DIF_REMOVE, devInfo, &devData);
            SetupDiDestroyDeviceInfoList(devInfo);
            return 6;
        }

        SetupDiDestroyDeviceInfoList(devInfo);
        wprintf(L"Tunet Virtual Audio Driver installed successfully! Reboot required: %s\n",
                reboot ? L"YES" : L"NO");
        return 0;
    }

    return 1;
}
