#pragma once
#include <ntddk.h>

// 32 KB stereo PCM ring buffer (~170ms at 48kHz 16-bit stereo or ~85ms at 32-bit float stereo)
#define TUNET_RING_CAPACITY 32768

struct TunetRingBuffer {
    KSPIN_LOCK Lock;
    ULONG ReadPos;
    ULONG WritePos;
    ULONG Available;
    UCHAR Data[TUNET_RING_CAPACITY];

    void Init() {
        KeInitializeSpinLock(&Lock);
        ReadPos = 0;
        WritePos = 0;
        Available = 0;
        RtlZeroMemory(Data, sizeof(Data));
    }

    void Reset() {
        KIRQL oldIrql;
        KeAcquireSpinLock(&Lock, &oldIrql);
        ReadPos = 0;
        WritePos = 0;
        Available = 0;
        KeReleaseSpinLock(&Lock, oldIrql);
    }

    void Write(const UCHAR* src, ULONG len) {
        if (!src || len == 0) return;
        KIRQL oldIrql;
        KeAcquireSpinLock(&Lock, &oldIrql);

        if (len >= TUNET_RING_CAPACITY) {
            src += (len - TUNET_RING_CAPACITY);
            len = TUNET_RING_CAPACITY;
            ReadPos = 0;
            WritePos = 0;
            Available = 0;
        }

        // If overflow, advance ReadPos to drop oldest bytes
        if (Available + len > TUNET_RING_CAPACITY) {
            ULONG drop = (Available + len) - TUNET_RING_CAPACITY;
            ReadPos = (ReadPos + drop) % TUNET_RING_CAPACITY;
            Available -= drop;
        }

        ULONG first = TUNET_RING_CAPACITY - WritePos;
        if (first > len) first = len;
        RtlCopyMemory(Data + WritePos, src, first);
        if (len > first) {
            RtlCopyMemory(Data, src + first, len - first);
        }
        WritePos = (WritePos + len) % TUNET_RING_CAPACITY;
        Available += len;

        KeReleaseSpinLock(&Lock, oldIrql);
    }

    void Read(UCHAR* dst, ULONG len) {
        if (!dst || len == 0) return;
        KIRQL oldIrql;
        KeAcquireSpinLock(&Lock, &oldIrql);

        ULONG toRead = (Available < len) ? Available : len;
        if (toRead > 0) {
            ULONG first = TUNET_RING_CAPACITY - ReadPos;
            if (first > toRead) first = toRead;
            RtlCopyMemory(dst, Data + ReadPos, first);
            if (toRead > first) {
                RtlCopyMemory(dst + first, Data, toRead - first);
            }
            ReadPos = (ReadPos + toRead) % TUNET_RING_CAPACITY;
            Available -= toRead;
        }
        if (toRead < len) {
            RtlZeroMemory(dst + toRead, len - toRead);
        }

        KeReleaseSpinLock(&Lock, oldIrql);
    }
};
