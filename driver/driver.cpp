#include <initguid.h>
#include "driver.h"

static TunetCableContext* g_Cables = nullptr;

static const PWSTR g_WaveNames[TUNET_NUM_CABLES] = {
    L"TunetWave1", L"TunetWave2", L"TunetWave3", L"TunetWave4"
};
static const PWSTR g_TopoNames[TUNET_NUM_CABLES] = {
    L"TunetTopo1", L"TunetTopo2", L"TunetTopo3", L"TunetTopo4"
};

static NTSTATUS InstallSubdevice(
    _In_ PDEVICE_OBJECT DeviceObject,
    _In_ PIRP Irp,
    _In_ PWSTR Name,
    _In_ REFGUID PortClassId,
    _In_ PUNKNOWN MiniportUnknown,
    _In_ PRESOURCELIST ResourceList,
    _Out_ PUNKNOWN* OutPortUnknown
) {
    PPORT port = nullptr;
    NTSTATUS status = PcNewPort(&port, PortClassId);
    if (!NT_SUCCESS(status)) return status;

    status = port->Init(DeviceObject, Irp, MiniportUnknown, nullptr, ResourceList);
    if (NT_SUCCESS(status)) {
        status = PcRegisterSubdevice(DeviceObject, Name, port);
    }

    if (NT_SUCCESS(status)) {
        *OutPortUnknown = port; // caller releases
    } else {
        port->Release();
        *OutPortUnknown = nullptr;
    }
    return status;
}

extern "C" NTSTATUS StartDevice(
    _In_ PDEVICE_OBJECT DeviceObject,
    _In_ PIRP Irp,
    _In_ PRESOURCELIST ResourceList
) {
    PAGED_CODE();

    if (!g_Cables) {
        g_Cables = (TunetCableContext*)ExAllocatePool2(
            POOL_FLAG_NON_PAGED,
            sizeof(TunetCableContext) * TUNET_NUM_CABLES,
            TUNET_POOL_TAG
        );
        if (!g_Cables) return STATUS_INSUFFICIENT_RESOURCES;
        for (ULONG i = 0; i < TUNET_NUM_CABLES; i++) {
            g_Cables[i].Index = i;
            g_Cables[i].Ring.Init();
            g_Cables[i].RenderActive = 0;
        }
    }

    NTSTATUS status = STATUS_SUCCESS;

    for (ULONG i = 0; i < TUNET_NUM_CABLES; i++) {
        PUNKNOWN waveMini = nullptr;
        PUNKNOWN topoMini = nullptr;
        PUNKNOWN wavePort = nullptr;
        PUNKNOWN topoPort = nullptr;

        status = CreateTunetWaveMiniport(&waveMini, &g_Cables[i], nullptr, NonPagedPoolNx);
        if (!NT_SUCCESS(status)) break;

        status = CreateTunetTopoMiniport(&topoMini, nullptr, PagedPool);
        if (!NT_SUCCESS(status)) {
            waveMini->Release();
            break;
        }

        status = InstallSubdevice(DeviceObject, Irp, g_WaveNames[i], CLSID_PortWaveRT, waveMini, ResourceList, &wavePort);
        waveMini->Release();
        if (!NT_SUCCESS(status)) {
            topoMini->Release();
            break;
        }

        status = InstallSubdevice(DeviceObject, Irp, g_TopoNames[i], CLSID_PortTopology, topoMini, ResourceList, &topoPort);
        topoMini->Release();
        if (!NT_SUCCESS(status)) {
            wavePort->Release();
            break;
        }

        // Link Wave Render Bridge -> Topology WaveOut Source
        PcRegisterPhysicalConnection(
            DeviceObject,
            wavePort,
            PIN_WAVE_RENDER_BRIDGE,
            topoPort,
            PIN_TOPO_WAVEOUT_SOURCE
        );

        // Link Topology WaveIn Dest -> Wave Capture Bridge
        PcRegisterPhysicalConnection(
            DeviceObject,
            topoPort,
            PIN_TOPO_WAVEIN_DEST,
            wavePort,
            PIN_WAVE_CAPTURE_BRIDGE
        );

        wavePort->Release();
        topoPort->Release();
    }

    return status;
}

extern "C" NTSTATUS AddDevice(
    _In_ PDRIVER_OBJECT DriverObject,
    _In_ PDEVICE_OBJECT PhysicalDeviceObject
) {
    PAGED_CODE();
    return PcAddAdapterDevice(
        DriverObject,
        PhysicalDeviceObject,
        StartDevice,
        TUNET_NUM_CABLES * 2,
        0
    );
}

extern "C" VOID DriverUnload(_In_ PDRIVER_OBJECT DriverObject) {
    UNREFERENCED_PARAMETER(DriverObject);
    if (g_Cables) {
        ExFreePoolWithTag(g_Cables, TUNET_POOL_TAG);
        g_Cables = nullptr;
    }
}

extern "C" NTSTATUS DriverEntry(
    _In_ PDRIVER_OBJECT DriverObject,
    _In_ PUNICODE_STRING RegistryPath
) {
    NTSTATUS status = PcInitializeAdapterDriver(DriverObject, RegistryPath, AddDevice);
    if (NT_SUCCESS(status)) {
        DriverObject->DriverUnload = DriverUnload;
    }
    return status;
}
