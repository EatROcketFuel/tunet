#include "driver.h"

static KSDATARANGE g_TopoPinDataRanges[] = {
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

static PKSDATARANGE g_TopoPinDataRangePointers[] = {
    &g_TopoPinDataRanges[0]
};

static PCPIN_DESCRIPTOR g_TopoPins[] = {
    // 0: PIN_TOPO_WAVEOUT_SOURCE (bridge from WaveRT render)
    {
        0, 0, 0, nullptr,
        {
            0, nullptr, 0, nullptr,
            SIZEOF_ARRAY(g_TopoPinDataRangePointers), g_TopoPinDataRangePointers,
            KSPIN_DATAFLOW_IN,
            KSPIN_COMMUNICATION_NONE,
            &KSCATEGORY_AUDIO,
            nullptr,
            0
        }
    },
    // 1: PIN_TOPO_LINEOUT_DEST (virtual speaker endpoint: Tunet Input)
    {
        0, 0, 0, nullptr,
        {
            0, nullptr, 0, nullptr,
            SIZEOF_ARRAY(g_TopoPinDataRangePointers), g_TopoPinDataRangePointers,
            KSPIN_DATAFLOW_OUT,
            KSPIN_COMMUNICATION_NONE,
            &KSNODETYPE_SPEAKER,
            nullptr,
            0
        }
    },
    // 2: PIN_TOPO_MIC_SOURCE (virtual microphone endpoint: Tunet Mic)
    {
        0, 0, 0, nullptr,
        {
            0, nullptr, 0, nullptr,
            SIZEOF_ARRAY(g_TopoPinDataRangePointers), g_TopoPinDataRangePointers,
            KSPIN_DATAFLOW_IN,
            KSPIN_COMMUNICATION_NONE,
            &KSNODETYPE_MICROPHONE,
            nullptr,
            0
        }
    },
    // 3: PIN_TOPO_WAVEIN_DEST (bridge to WaveRT capture)
    {
        0, 0, 0, nullptr,
        {
            0, nullptr, 0, nullptr,
            SIZEOF_ARRAY(g_TopoPinDataRangePointers), g_TopoPinDataRangePointers,
            KSPIN_DATAFLOW_OUT,
            KSPIN_COMMUNICATION_NONE,
            &KSCATEGORY_AUDIO,
            nullptr,
            0
        }
    }
};

static PCCONNECTION_DESCRIPTOR g_TopoConnections[] = {
    { PCFILTER_NODE, PIN_TOPO_WAVEOUT_SOURCE, PCFILTER_NODE, PIN_TOPO_LINEOUT_DEST },
    { PCFILTER_NODE, PIN_TOPO_MIC_SOURCE,     PCFILTER_NODE, PIN_TOPO_WAVEIN_DEST }
};

static PCFILTER_DESCRIPTOR g_TopoFilterDescriptor = {
    0,
    nullptr,
    sizeof(PCPIN_DESCRIPTOR),
    SIZEOF_ARRAY(g_TopoPins),
    g_TopoPins,
    sizeof(PCNODE_DESCRIPTOR),
    0,
    nullptr,
    SIZEOF_ARRAY(g_TopoConnections),
    g_TopoConnections,
    0,
    nullptr
};

class CTunetMiniportTopology : public IMiniportTopology, public CUnknown {
public:
    DECLARE_STD_UNKNOWN();
    DEFINE_STD_CONSTRUCTOR(CTunetMiniportTopology);
    ~CTunetMiniportTopology() {}

    IMP_IMiniportTopology;
};

STDMETHODIMP CTunetMiniportTopology::NonDelegatingQueryInterface(
    _In_ REFIID Interface,
    _COM_Outptr_ PVOID* Object
) {
    PAGED_CODE();
    if (IsEqualGUIDAligned(Interface, IID_IUnknown)) {
        *Object = PVOID(PUNKNOWN(PMINIPORTTOPOLOGY(this)));
    } else if (IsEqualGUIDAligned(Interface, IID_IMiniport)) {
        *Object = PVOID(PMINIPORT(this));
    } else if (IsEqualGUIDAligned(Interface, IID_IMiniportTopology)) {
        *Object = PVOID(PMINIPORTTOPOLOGY(this));
    } else {
        *Object = nullptr;
        return STATUS_INVALID_PARAMETER;
    }
    PUNKNOWN(*Object)->AddRef();
    return STATUS_SUCCESS;
}

STDMETHODIMP CTunetMiniportTopology::Init(
    _In_opt_ PUNKNOWN UnknownAdapter,
    _In_ PRESOURCELIST ResourceList,
    _In_ PPORTTOPOLOGY Port
) {
    UNREFERENCED_PARAMETER(UnknownAdapter);
    UNREFERENCED_PARAMETER(ResourceList);
    UNREFERENCED_PARAMETER(Port);
    PAGED_CODE();
    return STATUS_SUCCESS;
}

STDMETHODIMP CTunetMiniportTopology::GetDescription(_Out_ PPCFILTER_DESCRIPTOR* OutFilterDescriptor) {
    PAGED_CODE();
    *OutFilterDescriptor = &g_TopoFilterDescriptor;
    return STATUS_SUCCESS;
}

STDMETHODIMP CTunetMiniportTopology::DataRangeIntersection(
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
    UNREFERENCED_PARAMETER(OutputBufferLength);
    UNREFERENCED_PARAMETER(ResultantFormat);
    UNREFERENCED_PARAMETER(ResultantFormatLength);
    return STATUS_NOT_IMPLEMENTED;
}

NTSTATUS CreateTunetTopoMiniport(
    _Out_ PUNKNOWN* Unknown,
    _In_opt_ PUNKNOWN UnknownOuter,
    _In_ POOL_TYPE PoolType
) {
    PAGED_CODE();
    CTunetMiniportTopology* p = new (PoolType, TUNET_POOL_TAG) CTunetMiniportTopology(UnknownOuter);
    if (!p) return STATUS_INSUFFICIENT_RESOURCES;
    *Unknown = PUNKNOWN(PMINIPORTTOPOLOGY(p));
    (*Unknown)->AddRef();
    return STATUS_SUCCESS;
}
