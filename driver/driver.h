#pragma once

#define PC_NEW_NAMES 1
#include <portcls.h>
#include <stdunk.h>
#include <ksdebug.h>
#include <ksmedia.h>
#include "ringbuf.h"

#define TUNET_NUM_CABLES 4
#define TUNET_POOL_TAG 'tnuT'

// Fixed native format: 48 kHz, 16-bit PCM, 2-channel stereo (universal Windows 11 WASAPI shared format)
#define TUNET_SAMPLE_RATE 48000
#define TUNET_CHANNELS    2
#define TUNET_BITS        16
#define TUNET_BLOCK_ALIGN (TUNET_CHANNELS * (TUNET_BITS / 8))
#define TUNET_BYTES_PER_SEC (TUNET_SAMPLE_RATE * TUNET_BLOCK_ALIGN)

// Shared state per virtual cable pair (Render -> RingBuffer -> Capture)
struct TunetCableContext {
    ULONG Index;
    TunetRingBuffer Ring;
    volatile LONG RenderActive;
};

// Pin IDs for each cable's WaveRT filter
enum {
    PIN_WAVE_RENDER_SINK = 0,
    PIN_WAVE_RENDER_BRIDGE = 1,
    PIN_WAVE_CAPTURE_SOURCE = 2,
    PIN_WAVE_CAPTURE_BRIDGE = 3
};

// Pin IDs for each cable's Topology filter
enum {
    PIN_TOPO_WAVEOUT_SOURCE = 0,
    PIN_TOPO_LINEOUT_DEST = 1,
    PIN_TOPO_MIC_SOURCE = 2,
    PIN_TOPO_WAVEIN_DEST = 3
};

NTSTATUS CreateTunetWaveMiniport(
    _Out_ PUNKNOWN* Unknown,
    _In_ TunetCableContext* Cable,
    _In_opt_ PUNKNOWN UnknownOuter,
    _In_ POOL_TYPE PoolType
);

NTSTATUS CreateTunetTopoMiniport(
    _Out_ PUNKNOWN* Unknown,
    _In_opt_ PUNKNOWN UnknownOuter,
    _In_ POOL_TYPE PoolType
);
