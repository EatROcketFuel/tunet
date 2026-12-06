#include "driver.h"

static KSDATARANGE_AUDIO g_WavePinDataRanges[] = {
    {
        {
            sizeof(KSDATARANGE_AUDIO),
            0,
            0,
            0,
            STATICGUIDOF(KSDATAFORMAT_TYPE_AUDIO),
            STATICGUIDOF(KSDATAFORMAT_SUBTYPE_PCM),
            STATICGUIDOF(KSDATAFORMAT_SPECIFIER_WAVEFORMATEX)
        },
        TUNET_CHANNELS,
        TUNET_BITS,
        TUNET_BITS,
        TUNET_SAMPLE_RATE,
        TUNET_SAMPLE_RATE
    }
};

static PKSDATARANGE g_WavePinDataRangePointers[] = {
    PKSDATARANGE(&g_WavePinDataRanges[0])
};

static KSDATARANGE g_WaveBridgeRanges[] = {
    {
        sizeof(KSDATARANGE),
        0,
        0,
        0,
        STATICGUIDOF(KSDATAFORMAT_TYPE_AUDIO),
        STATICGUIDOF(KSDATAFORMAT_SUBTYPE_ANALOG),
        STATICGUIDOF(KSDATAFORMAT_SPECIFIER_NONE)
    }
};

static PKSDATARANGE g_WaveBridgeRangePointers[] = {
    &g_WaveBridgeRanges[0]
};

static PCPIN_DESCRIPTOR g_WavePins[] = {
    // 0: PIN_WAVE_RENDER_SINK
    {
        1, 1, 0, nullptr,
        {
            0, nullptr, 0, nullptr,
            SIZEOF_ARRAY(g_WavePinDataRangePointers), g_WavePinDataRangePointers,
            KSPIN_DATAFLOW_IN,
            KSPIN_COMMUNICATION_SINK,
            &KSCATEGORY_AUDIO,
            nullptr,
            0
        }
    },
    // 1: PIN_WAVE_RENDER_BRIDGE
    {
        0, 0, 0, nullptr,
        {
            0, nullptr, 0, nullptr,
            SIZEOF_ARRAY(g_WaveBridgeRangePointers), g_WaveBridgeRangePointers,
            KSPIN_DATAFLOW_OUT,
            KSPIN_COMMUNICATION_NONE,
            &KSCATEGORY_AUDIO,
            nullptr,
            0
        }
    },
    // 2: PIN_WAVE_CAPTURE_SOURCE
    {
        1, 1, 0, nullptr,
        {
            0, nullptr, 0, nullptr,
            SIZEOF_ARRAY(g_WavePinDataRangePointers), g_WavePinDataRangePointers,
            KSPIN_DATAFLOW_OUT,
            KSPIN_COMMUNICATION_SINK,
            &KSCATEGORY_AUDIO,
            &KSAUDFNAME_RECORDING_CONTROL,
            0
        }
    },
    // 3: PIN_WAVE_CAPTURE_BRIDGE
    {
        0, 0, 0, nullptr,
        {
            0, nullptr, 0, nullptr,
            SIZEOF_ARRAY(g_WaveBridgeRangePointers), g_WaveBridgeRangePointers,
            KSPIN_DATAFLOW_IN,
            KSPIN_COMMUNICATION_NONE,
            &KSCATEGORY_AUDIO,
            nullptr,
            0
        }
    }
};

static PCCONNECTION_DESCRIPTOR g_WaveConnections[] = {
    { PCFILTER_NODE, PIN_WAVE_RENDER_SINK,    PCFILTER_NODE, PIN_WAVE_RENDER_BRIDGE },
    { PCFILTER_NODE, PIN_WAVE_CAPTURE_BRIDGE, PCFILTER_NODE, PIN_WAVE_CAPTURE_SOURCE }
};

static PCFILTER_DESCRIPTOR g_WaveFilterDescriptor = {
    0,
    nullptr,
    sizeof(PCPIN_DESCRIPTOR),
    SIZEOF_ARRAY(g_WavePins),
    g_WavePins,
    sizeof(PCNODE_DESCRIPTOR),
    0,
    nullptr,
    SIZEOF_ARRAY(g_WaveConnections),
    g_WaveConnections,
    0,
    nullptr
};

class CTunetWaveRTStream : public IMiniportWaveRTStream, public CUnknown {
private:
    PPORTWAVERTSTREAM m_PortStream;
    TunetCableContext* m_Cable;
    BOOLEAN m_Capture;
    KSSTATE m_State;

    PMDL m_Mdl;
    PUCHAR m_Buffer;
    ULONG m_BufferSize;
    ULONG m_DmaPos;
    ULONGLONG m_TotalBytes;

    KTIMER m_Timer;
    KDPC m_Dpc;
    KSPIN_LOCK m_Lock;
    LARGE_INTEGER m_LastTick;
    LARGE_INTEGER m_PerfFreq;

    static void DpcRoutine(
        _In_ PKDPC Dpc,
        _In_opt_ PVOID DeferredContext,
        _In_opt_ PVOID SystemArgument1,
        _In_opt_ PVOID SystemArgument2
    ) {
        UNREFERENCED_PARAMETER(Dpc);
        UNREFERENCED_PARAMETER(SystemArgument1);
        UNREFERENCED_PARAMETER(SystemArgument2);
        auto* self = (CTunetWaveRTStream*)DeferredContext;
        if (self) self->OnTimerTick();
    }

    void OnTimerTick() {
        KIRQL oldIrql;
        KeAcquireSpinLock(&m_Lock, &oldIrql);

        if (m_State != KSSTATE_RUN || !m_Buffer || m_BufferSize == 0) {
            KeReleaseSpinLock(&m_Lock, oldIrql);
            return;
        }

        LARGE_INTEGER now = KeQueryPerformanceCounter(nullptr);
        LONGLONG deltaTicks = now.QuadPart - m_LastTick.QuadPart;
        if (deltaTicks <= 0 || m_PerfFreq.QuadPart <= 0) {
            KeReleaseSpinLock(&m_Lock, oldIrql);
            return;
        }

        // Compute frames elapsed since last tick
        ULONGLONG bytes = (ULONGLONG)((deltaTicks * TUNET_BYTES_PER_SEC) / m_PerfFreq.QuadPart);
        bytes = (bytes / TUNET_BLOCK_ALIGN) * TUNET_BLOCK_ALIGN;
        if (bytes == 0) {
            KeReleaseSpinLock(&m_Lock, oldIrql);
            return;
        }
        if (bytes > m_BufferSize) {
            bytes = m_BufferSize;
        }

        m_LastTick = now;

        ULONG chunk = (ULONG)bytes;
        ULONG first = m_BufferSize - m_DmaPos;
        if (first > chunk) first = chunk;

        if (!m_Capture) {
            // Render stream: copy from WaveRT cyclic buffer -> Cable RingBuffer
            m_Cable->Ring.Write(m_Buffer + m_DmaPos, first);
            if (chunk > first) {
                m_Cable->Ring.Write(m_Buffer, chunk - first);
            }
        } else {
            // Capture stream: copy from Cable RingBuffer -> WaveRT cyclic buffer
            if (InterlockedCompareExchange(&m_Cable->RenderActive, 0, 0) > 0) {
                m_Cable->Ring.Read(m_Buffer + m_DmaPos, first);
                if (chunk > first) {
                    m_Cable->Ring.Read(m_Buffer, chunk - first);
                }
            } else {
                RtlZeroMemory(m_Buffer + m_DmaPos, first);
                if (chunk > first) {
                    RtlZeroMemory(m_Buffer, chunk - first);
                }
            }
        }

        m_DmaPos = (m_DmaPos + chunk) % m_BufferSize;
        m_TotalBytes += chunk;

        KeReleaseSpinLock(&m_Lock, oldIrql);
    }

public:
    DECLARE_STD_UNKNOWN();

    CTunetWaveRTStream(PUNKNOWN UnknownOuter)
        : CUnknown(UnknownOuter)
        , m_PortStream(nullptr)
        , m_Cable(nullptr)
        , m_Capture(FALSE)
        , m_State(KSSTATE_STOP)
        , m_Mdl(nullptr)
        , m_Buffer(nullptr)
        , m_BufferSize(0)
        , m_DmaPos(0)
        , m_TotalBytes(0) {
        KeInitializeSpinLock(&m_Lock);
        KeInitializeTimer(&m_Timer);
        KeInitializeDpc(&m_Dpc, DpcRoutine, this);
        m_LastTick.QuadPart = 0;
        KeQueryPerformanceCounter(&m_PerfFreq);
    }

    ~CTunetWaveRTStream() {
        KeCancelTimer(&m_Timer);
        KeFlushQueuedDpcs();
        if (!m_Capture && m_Cable && m_State == KSSTATE_RUN) {
            InterlockedDecrement(&m_Cable->RenderActive);
        }
        if (m_Mdl && m_PortStream) {
            if (m_Buffer) {
                m_PortStream->UnmapAllocatedPages(m_Buffer, m_Mdl);
                m_Buffer = nullptr;
            }
            m_PortStream->FreePagesFromMdl(m_Mdl);
            m_Mdl = nullptr;
        }
        if (m_PortStream) {
            m_PortStream->Release();
            m_PortStream = nullptr;
        }
    }

    NTSTATUS Init(PPORTWAVERTSTREAM PortStream, TunetCableContext* Cable, BOOLEAN Capture) {
        m_PortStream = PortStream;
        m_PortStream->AddRef();
        m_Cable = Cable;
        m_Capture = Capture;
        return STATUS_SUCCESS;
    }

    IMP_IMiniportWaveRTStream;
};

STDMETHODIMP CTunetWaveRTStream::NonDelegatingQueryInterface(
    _In_ REFIID Interface,
    _COM_Outptr_ PVOID* Object
) {
    if (IsEqualGUIDAligned(Interface, IID_IUnknown)) {
        *Object = PVOID(PUNKNOWN(PMINIPORTWAVERTSTREAM(this)));
    } else if (IsEqualGUIDAligned(Interface, IID_IMiniportWaveRTStream)) {
        *Object = PVOID(PMINIPORTWAVERTSTREAM(this));
    } else {
        *Object = nullptr;
        return STATUS_INVALID_PARAMETER;
    }
    PUNKNOWN(*Object)->AddRef();
    return STATUS_SUCCESS;
}

STDMETHODIMP CTunetWaveRTStream::AllocateAudioBuffer(
    _In_ ULONG RequestedSize,
    _Out_ PMDL* AudioBufferMdl,
    _Out_ ULONG* ActualSize,
    _Out_ ULONG* OffsetFromFirstPage,
    _Out_ MEMORY_CACHING_TYPE* CacheType
) {
    ULONG size = RequestedSize;
    if (size < 4096) size = 4096;
    if (size > 65536) size = 65536;
    size = (size / TUNET_BLOCK_ALIGN) * TUNET_BLOCK_ALIGN;

    PHYSICAL_ADDRESS highAddr;
    highAddr.QuadPart = -1;
    m_Mdl = m_PortStream->AllocatePagesForMdl(highAddr, size);
    if (!m_Mdl) return STATUS_INSUFFICIENT_RESOURCES;

    m_Buffer = (PUCHAR)m_PortStream->MapAllocatedPages(m_Mdl, MmCached);
    if (!m_Buffer) {
        m_PortStream->FreePagesFromMdl(m_Mdl);
        m_Mdl = nullptr;
        return STATUS_INSUFFICIENT_RESOURCES;
    }

    RtlZeroMemory(m_Buffer, size);
    m_BufferSize = size;
    m_DmaPos = 0;
    m_TotalBytes = 0;

    *AudioBufferMdl = m_Mdl;
    *ActualSize = size;
    *OffsetFromFirstPage = 0;
    *CacheType = MmCached;
    return STATUS_SUCCESS;
}

STDMETHODIMP_(VOID) CTunetWaveRTStream::FreeAudioBuffer(
    _In_opt_ PMDL AudioBufferMdl,
    _In_ ULONG BufferSize
) {
    UNREFERENCED_PARAMETER(BufferSize);
    if (m_Mdl && m_Mdl == AudioBufferMdl) {
        if (m_Buffer) {
            m_PortStream->UnmapAllocatedPages(m_Buffer, m_Mdl);
            m_Buffer = nullptr;
        }
        m_PortStream->FreePagesFromMdl(m_Mdl);
        m_Mdl = nullptr;
        m_BufferSize = 0;
    }
}

STDMETHODIMP_(VOID) CTunetWaveRTStream::GetHWLatency(_Out_ KSRTAUDIO_HWLATENCY* hwLatency) {
    hwLatency->FifoSize = TUNET_BYTES_PER_SEC / 100; // 10ms
    hwLatency->ChipsetDelay = 0;
    hwLatency->CodecDelay = 0;
}

STDMETHODIMP CTunetWaveRTStream::GetPositionRegister(_Out_ KSRTAUDIO_HWREGISTER* Register) {
    UNREFERENCED_PARAMETER(Register);
    return STATUS_UNSUCCESSFUL;
}

STDMETHODIMP CTunetWaveRTStream::GetClockRegister(_Out_ KSRTAUDIO_HWREGISTER* Register) {
    UNREFERENCED_PARAMETER(Register);
    return STATUS_UNSUCCESSFUL;
}

STDMETHODIMP CTunetWaveRTStream::GetPosition(_Out_ PKSAUDIO_POSITION Position) {
    KIRQL oldIrql;
    KeAcquireSpinLock(&m_Lock, &oldIrql);
    Position->PlayOffset = m_TotalBytes;
    Position->WriteOffset = m_TotalBytes;
    KeReleaseSpinLock(&m_Lock, oldIrql);
    return STATUS_SUCCESS;
}

STDMETHODIMP CTunetWaveRTStream::SetFormat(_In_ PKSDATAFORMAT DataFormat) {
    UNREFERENCED_PARAMETER(DataFormat);
    return STATUS_SUCCESS;
}

STDMETHODIMP CTunetWaveRTStream::SetState(_In_ KSSTATE State) {
    KIRQL oldIrql;
    KeAcquireSpinLock(&m_Lock, &oldIrql);
    KSSTATE prev = m_State;
    m_State = State;

    if (State == KSSTATE_RUN && prev != KSSTATE_RUN) {
        m_LastTick = KeQueryPerformanceCounter(&m_PerfFreq);
        if (!m_Capture && m_Cable) {
            m_Cable->Ring.Reset();
            InterlockedIncrement(&m_Cable->RenderActive);
        }
        LARGE_INTEGER due;
        due.QuadPart = -100000LL; // 10ms
        KeSetTimerEx(&m_Timer, due, 10, &m_Dpc);
    } else if (State != KSSTATE_RUN && prev == KSSTATE_RUN) {
        KeCancelTimer(&m_Timer);
        if (!m_Capture && m_Cable) {
            InterlockedDecrement(&m_Cable->RenderActive);
            m_Cable->Ring.Reset();
        }
        if (State == KSSTATE_STOP) {
            m_DmaPos = 0;
            m_TotalBytes = 0;
        }
    }

    KeReleaseSpinLock(&m_Lock, oldIrql);
    return STATUS_SUCCESS;
}

class CTunetMiniportWaveRT : public IMiniportWaveRT, public CUnknown {
private:
    TunetCableContext* m_Cable;

public:
    DECLARE_STD_UNKNOWN();

    CTunetMiniportWaveRT(PUNKNOWN UnknownOuter, TunetCableContext* Cable)
        : CUnknown(UnknownOuter)
        , m_Cable(Cable) {}

    ~CTunetMiniportWaveRT() {}

    IMP_IMiniportWaveRT;
};

STDMETHODIMP CTunetMiniportWaveRT::NonDelegatingQueryInterface(
    _In_ REFIID Interface,
    _COM_Outptr_ PVOID* Object
) {
    PAGED_CODE();
    if (IsEqualGUIDAligned(Interface, IID_IUnknown)) {
        *Object = PVOID(PUNKNOWN(PMINIPORTWAVERT(this)));
    } else if (IsEqualGUIDAligned(Interface, IID_IMiniport)) {
        *Object = PVOID(PMINIPORT(this));
    } else if (IsEqualGUIDAligned(Interface, IID_IMiniportWaveRT)) {
        *Object = PVOID(PMINIPORTWAVERT(this));
    } else {
        *Object = nullptr;
        return STATUS_INVALID_PARAMETER;
    }
    PUNKNOWN(*Object)->AddRef();
    return STATUS_SUCCESS;
}

STDMETHODIMP CTunetMiniportWaveRT::Init(
    _In_opt_ PUNKNOWN UnknownAdapter,
    _In_ PRESOURCELIST ResourceList,
    _In_ PPORTWAVERT Port
) {
    UNREFERENCED_PARAMETER(UnknownAdapter);
    UNREFERENCED_PARAMETER(ResourceList);
    UNREFERENCED_PARAMETER(Port);
    PAGED_CODE();
    return STATUS_SUCCESS;
}

STDMETHODIMP CTunetMiniportWaveRT::GetDescription(_Out_ PPCFILTER_DESCRIPTOR* OutFilterDescriptor) {
    PAGED_CODE();
    *OutFilterDescriptor = &g_WaveFilterDescriptor;
    return STATUS_SUCCESS;
}

STDMETHODIMP CTunetMiniportWaveRT::DataRangeIntersection(
    _In_ ULONG PinId,
    _In_ PKSDATARANGE DataRange,
    _In_ PKSDATARANGE MatchingDataRange,
    _In_ ULONG OutputBufferLength,
    _Out_writes_bytes_to_opt_(OutputBufferLength, *ResultantFormatLength) PVOID ResultantFormat,
    _Out_ PULONG ResultantFormatLength
) {
    UNREFERENCED_PARAMETER(PinId);
    UNREFERENCED_PARAMETER(DataRange);
    UNREFERENCED_PARAMETER(MatchingDataRange);
    PAGED_CODE();

    const ULONG requiredSize = sizeof(KSDATAFORMAT_WAVEFORMATEX);
    *ResultantFormatLength = requiredSize;
    if (OutputBufferLength == 0) {
        return STATUS_BUFFER_OVERFLOW;
    }
    if (OutputBufferLength < requiredSize) {
        return STATUS_BUFFER_TOO_SMALL;
    }

    auto* fmt = (PKSDATAFORMAT_WAVEFORMATEX)ResultantFormat;
    RtlZeroMemory(fmt, requiredSize);
    fmt->DataFormat.FormatSize = requiredSize;
    fmt->DataFormat.MajorFormat = KSDATAFORMAT_TYPE_AUDIO;
    fmt->DataFormat.SubFormat = KSDATAFORMAT_SUBTYPE_PCM;
    fmt->DataFormat.Specifier = KSDATAFORMAT_SPECIFIER_WAVEFORMATEX;
    fmt->WaveFormatEx.wFormatTag = WAVE_FORMAT_PCM;
    fmt->WaveFormatEx.nChannels = TUNET_CHANNELS;
    fmt->WaveFormatEx.nSamplesPerSec = TUNET_SAMPLE_RATE;
    fmt->WaveFormatEx.wBitsPerSample = TUNET_BITS;
    fmt->WaveFormatEx.nBlockAlign = TUNET_BLOCK_ALIGN;
    fmt->WaveFormatEx.nAvgBytesPerSec = TUNET_BYTES_PER_SEC;
    fmt->WaveFormatEx.cbSize = 0;

    return STATUS_SUCCESS;
}

STDMETHODIMP CTunetMiniportWaveRT::NewStream(
    _Out_ PMINIPORTWAVERTSTREAM* OutStream,
    _In_ PPORTWAVERTSTREAM PortStream,
    _In_ ULONG Pin,
    _In_ BOOLEAN Capture,
    _In_ PKSDATAFORMAT DataFormat
) {
    UNREFERENCED_PARAMETER(Pin);
    UNREFERENCED_PARAMETER(DataFormat);
    PAGED_CODE();

    CTunetWaveRTStream* stream = new (NonPagedPoolNx, TUNET_POOL_TAG) CTunetWaveRTStream(nullptr);
    if (!stream) return STATUS_INSUFFICIENT_RESOURCES;

    NTSTATUS status = stream->Init(PortStream, m_Cable, Capture);
    if (!NT_SUCCESS(status)) {
        stream->Release();
        return status;
    }

    *OutStream = stream;
    stream->AddRef();
    return STATUS_SUCCESS;
}

STDMETHODIMP CTunetMiniportWaveRT::GetDeviceDescription(_Out_ PDEVICE_DESCRIPTION DeviceDescription) {
    PAGED_CODE();
    RtlZeroMemory(DeviceDescription, sizeof(DEVICE_DESCRIPTION));
    DeviceDescription->Version = DEVICE_DESCRIPTION_VERSION;
    DeviceDescription->Master = TRUE;
    DeviceDescription->ScatterGather = TRUE;
    DeviceDescription->Dma32BitAddresses = TRUE;
    DeviceDescription->Dma64BitAddresses = TRUE;
    DeviceDescription->InterfaceType = Internal;
    DeviceDescription->MaximumLength = 65536;
    return STATUS_SUCCESS;
}

NTSTATUS CreateTunetWaveMiniport(
    _Out_ PUNKNOWN* Unknown,
    _In_ TunetCableContext* Cable,
    _In_opt_ PUNKNOWN UnknownOuter,
    _In_ POOL_TYPE PoolType
) {
    PAGED_CODE();
    CTunetMiniportWaveRT* p = new (PoolType, TUNET_POOL_TAG) CTunetMiniportWaveRT(UnknownOuter, Cable);
    if (!p) return STATUS_INSUFFICIENT_RESOURCES;
    *Unknown = PUNKNOWN(PMINIPORTWAVERT(p));
    (*Unknown)->AddRef();
    return STATUS_SUCCESS;
}
