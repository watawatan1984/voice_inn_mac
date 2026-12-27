// A sound device for tests: what is played on it comes back as its input.
// Two channels, 48 kHz, 32-bit float. Only for throwaway machines.

#include <CoreAudio/AudioServerPlugIn.h>
#include <mach/mach_time.h>
#include <pthread.h>
#include <stdatomic.h>
#include <string.h>

enum { kPlugIn = kAudioObjectPlugInObject, kDevice = 2, kInput = 3, kOutput = 4 };
enum { kChannels = 2, kPeriod = 16384, kRing = 65536 };
static const Float64 kRate = 48000;

static AudioServerPlugInHostRef gHost;
static atomic_uint gRefs = 1;
static pthread_mutex_t gLock = PTHREAD_MUTEX_INITIALIZER;
static UInt32 gRunning;
static UInt64 gAnchor;
static Float64 gTicksPerFrame;
static Float32 gRing[kRing * kChannels];

static const AudioStreamBasicDescription kFormat = {
    .mSampleRate = 48000, .mFormatID = kAudioFormatLinearPCM,
    .mFormatFlags = kAudioFormatFlagsNativeFloatPacked,
    .mBytesPerPacket = 8, .mFramesPerPacket = 1, .mBytesPerFrame = 8,
    .mChannelsPerFrame = kChannels, .mBitsPerChannel = 32 };

static AudioServerPlugInDriverInterface gInterface;
static AudioServerPlugInDriverInterface *gInterfacePtr = &gInterface;
static AudioServerPlugInDriverRef gDriver = &gInterfacePtr;

static HRESULT Query(void *d, REFIID iid, LPVOID *out) {
    CFUUIDRef id = CFUUIDCreateFromUUIDBytes(NULL, iid);
    Boolean ok = CFEqual(id, IUnknownUUID) || CFEqual(id, kAudioServerPlugInDriverInterfaceUUID);
    CFRelease(id);
    if (!ok) return E_NOINTERFACE;
    gRefs++;
    *out = gDriver;
    return S_OK;
}
static ULONG AddRef(void *d) { return ++gRefs; }
static ULONG Release(void *d) { return --gRefs; }

static OSStatus Initialize(AudioServerPlugInDriverRef d, AudioServerPlugInHostRef host) {
    gHost = host;
    struct mach_timebase_info t;
    mach_timebase_info(&t);
    gTicksPerFrame = 1e9 * t.denom / t.numer / kRate;
    return 0;
}
static OSStatus CreateDevice(AudioServerPlugInDriverRef d, CFDictionaryRef x, const AudioServerPlugInClientInfo *c, AudioObjectID *o) { return kAudioHardwareUnsupportedOperationError; }
static OSStatus DestroyDevice(AudioServerPlugInDriverRef d, AudioObjectID o) { return kAudioHardwareUnsupportedOperationError; }
static OSStatus Client(AudioServerPlugInDriverRef d, AudioObjectID o, const AudioServerPlugInClientInfo *c) { return 0; }
static OSStatus Change(AudioServerPlugInDriverRef d, AudioObjectID o, UInt64 a, void *i) { return 0; }

// Every property's value; 0 for "there is no such property".
typedef union {
    UInt32 u[8];
    Float64 f;
    CFStringRef s;
    AudioStreamBasicDescription format;
    AudioStreamRangedDescription ranged;
    AudioValueRange range;
    struct { AudioChannelLayoutTag tag; UInt32 bitmap, count; AudioChannelDescription d[2]; } layout;
} Value;

static Boolean Look(AudioObjectID o, const AudioObjectPropertyAddress *a, Value *v, UInt32 *size) {
    memset(v, 0, sizeof *v);
    Boolean in = a->mScope != kAudioObjectPropertyScopeOutput, out = a->mScope != kAudioObjectPropertyScopeInput;
#define NUMBER(x) do { v->u[0] = (x); *size = 4; return 1; } while (0)
#define STRING(x) do { v->s = CFSTR(x); *size = sizeof(CFStringRef); return 1; } while (0)
#define EMPTY do { *size = 0; return 1; } while (0)
    if (a->mSelector == kAudioObjectPropertyBaseClass) NUMBER(kAudioObjectClassID);
    if (a->mSelector == kAudioObjectPropertyManufacturer) STRING("Voice In tests");
    if (o == kPlugIn) switch (a->mSelector) {
        case kAudioObjectPropertyClass: NUMBER(kAudioPlugInClassID);
        case kAudioObjectPropertyOwner: NUMBER(kAudioObjectUnknown);
        case kAudioObjectPropertyOwnedObjects:
        case kAudioPlugInPropertyDeviceList:
        case kAudioPlugInPropertyTranslateUIDToDevice: NUMBER(kDevice);
        case kAudioPlugInPropertyResourceBundle: STRING("");
    }
    if (o == kDevice) switch (a->mSelector) {
        case kAudioObjectPropertyClass: NUMBER(kAudioDeviceClassID);
        case kAudioObjectPropertyOwner: NUMBER(kPlugIn);
        case kAudioObjectPropertyName: STRING("Test Loopback");
        case kAudioDevicePropertyDeviceUID: STRING("VoiceInTestLoopback");
        case kAudioDevicePropertyModelUID: STRING("VoiceInTestLoopbackModel");
        case kAudioObjectPropertyOwnedObjects:
        case kAudioDevicePropertyStreams: {
            UInt32 n = 0;
            if (in) v->u[n++] = kInput;
            if (out) v->u[n++] = kOutput;
            *size = n * 4;
            return 1;
        }
        case kAudioObjectPropertyControlList: EMPTY;
        case kAudioDevicePropertyTransportType: NUMBER(kAudioDeviceTransportTypeVirtual);
        case kAudioDevicePropertyRelatedDevices: NUMBER(kDevice);
        case kAudioDevicePropertyClockDomain:
        case kAudioDevicePropertyLatency:
        case kAudioDevicePropertySafetyOffset:
        case kAudioDevicePropertyIsHidden: NUMBER(0);
        case kAudioDevicePropertyDeviceIsAlive:
        case kAudioDevicePropertyDeviceCanBeDefaultDevice:
        case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice: NUMBER(1);
        case kAudioDevicePropertyDeviceIsRunning: NUMBER(gRunning > 0);
        case kAudioDevicePropertyZeroTimeStampPeriod: NUMBER(kPeriod);
        case kAudioDevicePropertyNominalSampleRate: v->f = kRate; *size = 8; return 1;
        case kAudioDevicePropertyAvailableNominalSampleRates:
            v->range.mMinimum = v->range.mMaximum = kRate; *size = sizeof v->range; return 1;
        case kAudioDevicePropertyPreferredChannelsForStereo: v->u[0] = 1; v->u[1] = 2; *size = 8; return 1;
        case kAudioDevicePropertyPreferredChannelLayout:
            v->layout.tag = kAudioChannelLayoutTag_UseChannelDescriptions;
            v->layout.count = 2;
            v->layout.d[0].mChannelLabel = kAudioChannelLabel_Left;
            v->layout.d[1].mChannelLabel = kAudioChannelLabel_Right;
            *size = sizeof v->layout; return 1;
    }
    if (o == kInput || o == kOutput) switch (a->mSelector) {
        case kAudioObjectPropertyClass: NUMBER(kAudioStreamClassID);
        case kAudioObjectPropertyOwner: NUMBER(kDevice);
        case kAudioObjectPropertyName: STRING("Stream");
        case kAudioObjectPropertyOwnedObjects: EMPTY;
        case kAudioStreamPropertyIsActive:
        case kAudioStreamPropertyStartingChannel: NUMBER(1);
        case kAudioStreamPropertyDirection: NUMBER(o == kInput);
        case kAudioStreamPropertyTerminalType:
            NUMBER(o == kInput ? kAudioStreamTerminalTypeMicrophone : kAudioStreamTerminalTypeSpeaker);
        case kAudioStreamPropertyLatency: NUMBER(0);
        case kAudioStreamPropertyVirtualFormat:
        case kAudioStreamPropertyPhysicalFormat: v->format = kFormat; *size = sizeof v->format; return 1;
        case kAudioStreamPropertyAvailableVirtualFormats:
        case kAudioStreamPropertyAvailablePhysicalFormats:
            v->ranged.mFormat = kFormat;
            v->ranged.mSampleRateRange.mMinimum = v->ranged.mSampleRateRange.mMaximum = kRate;
            *size = sizeof v->ranged; return 1;
    }
    return 0;
}

static Boolean Has(AudioServerPlugInDriverRef d, AudioObjectID o, pid_t p, const AudioObjectPropertyAddress *a) {
    Value v; UInt32 n;
    return Look(o, a, &v, &n);
}
static OSStatus Settable(AudioServerPlugInDriverRef d, AudioObjectID o, pid_t p, const AudioObjectPropertyAddress *a, Boolean *out) {
    Value v; UInt32 n;
    if (!Look(o, a, &v, &n)) return kAudioHardwareUnknownPropertyError;
    *out = a->mSelector == kAudioDevicePropertyNominalSampleRate || a->mSelector == kAudioStreamPropertyVirtualFormat ||
           a->mSelector == kAudioStreamPropertyPhysicalFormat || a->mSelector == kAudioStreamPropertyIsActive;
    return 0;
}
static OSStatus GetSize(AudioServerPlugInDriverRef d, AudioObjectID o, pid_t p, const AudioObjectPropertyAddress *a, UInt32 qs, const void *q, UInt32 *out) {
    Value v;
    return Look(o, a, &v, out) ? 0 : kAudioHardwareUnknownPropertyError;
}
static OSStatus Get(AudioServerPlugInDriverRef d, AudioObjectID o, pid_t p, const AudioObjectPropertyAddress *a, UInt32 qs, const void *q, UInt32 room, UInt32 *used, void *data) {
    Value v; UInt32 n;
    if (!Look(o, a, &v, &n)) return kAudioHardwareUnknownPropertyError;
    *used = n < room ? n : room;
    memcpy(data, &v, *used);
    return 0;
}
static OSStatus Set(AudioServerPlugInDriverRef d, AudioObjectID o, pid_t p, const AudioObjectPropertyAddress *a, UInt32 qs, const void *q, UInt32 n, const void *data) { return 0; }

static OSStatus StartIO(AudioServerPlugInDriverRef d, AudioObjectID o, UInt32 c) {
    pthread_mutex_lock(&gLock);
    if (gRunning++ == 0) {
        gAnchor = mach_absolute_time();
        memset(gRing, 0, sizeof gRing);
    }
    pthread_mutex_unlock(&gLock);
    return 0;
}
static OSStatus StopIO(AudioServerPlugInDriverRef d, AudioObjectID o, UInt32 c) {
    pthread_mutex_lock(&gLock);
    if (gRunning) gRunning--;
    pthread_mutex_unlock(&gLock);
    return 0;
}
static OSStatus ZeroTime(AudioServerPlugInDriverRef d, AudioObjectID o, UInt32 c, Float64 *sample, UInt64 *host, UInt64 *seed) {
    Float64 per = gTicksPerFrame * kPeriod;
    UInt64 n = (UInt64)((mach_absolute_time() - gAnchor) / per);
    *sample = (Float64)n * kPeriod;
    *host = gAnchor + (UInt64)(n * per);
    *seed = 1;
    return 0;
}
static OSStatus WillDo(AudioServerPlugInDriverRef d, AudioObjectID o, UInt32 c, UInt32 op, Boolean *will, Boolean *inPlace) {
    *will = op == kAudioServerPlugInIOOperationReadInput || op == kAudioServerPlugInIOOperationWriteMix;
    *inPlace = 1;
    return 0;
}
static OSStatus Around(AudioServerPlugInDriverRef d, AudioObjectID o, UInt32 c, UInt32 op, UInt32 n, const AudioServerPlugInIOCycleInfo *i) { return 0; }
static OSStatus DoIO(AudioServerPlugInDriverRef d, AudioObjectID o, AudioObjectID stream, UInt32 c, UInt32 op, UInt32 frames, const AudioServerPlugInIOCycleInfo *info, void *main, void *second) {
    Float32 *b = main;
    Boolean read = op == kAudioServerPlugInIOOperationReadInput;
    UInt64 at = (UInt64)(read ? info->mInputTime.mSampleTime : info->mOutputTime.mSampleTime);
    for (UInt32 i = 0; i < frames; i++) {
        Float32 *r = gRing + ((at + i) % kRing) * kChannels;
        for (int k = 0; k < kChannels; k++) {
            if (read) { b[i * kChannels + k] = r[k]; r[k] = 0; } else r[k] = b[i * kChannels + k];
        }
    }
    return 0;
}

__attribute__((visibility("default"))) void *LoopbackCreate(CFAllocatorRef a, CFUUIDRef type) {
    if (!CFEqual(type, kAudioServerPlugInTypeUUID)) return NULL;
    gInterface = (AudioServerPlugInDriverInterface){
        NULL, Query, AddRef, Release, Initialize, CreateDevice, DestroyDevice, Client, Client, Change, Change,
        Has, Settable, GetSize, Get, Set, StartIO, StopIO, ZeroTime, WillDo, Around, DoIO, Around };
    return gDriver;
}
