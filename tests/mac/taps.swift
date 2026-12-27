import AVFoundation
import CoreAudio
func ad(_ s: AudioObjectPropertySelector, _ sc: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress(mSelector: s, mScope: sc, mElement: kAudioObjectPropertyElementMain) }
let system = AudioObjectID(kAudioObjectSystemObject)
func get(_ s: AudioObjectPropertySelector) -> AudioObjectID { var o = AudioObjectID(0), z = UInt32(4), a = ad(s); AudioObjectGetPropertyData(system, &a, 0, nil, &z, &o); return o }
func str(_ o: AudioObjectID, _ s: AudioObjectPropertySelector) -> String { var u: Unmanaged<CFString>?; var z = UInt32(8), a = ad(s); return AudioObjectGetPropertyData(o, &a, 0, nil, &z, &u) == noErr ? u!.takeRetainedValue() as String : "?" }
func streams(_ o: AudioObjectID, _ sc: AudioObjectPropertyScope) -> [UInt32] {
    var z = UInt32(0), a = ad(kAudioDevicePropertyStreamConfiguration, sc); AudioObjectGetPropertyDataSize(o, &a, 0, nil, &z)
    let p = UnsafeMutableRawPointer.allocate(byteCount: Int(max(z, 16)), alignment: 16); AudioObjectGetPropertyData(o, &a, 0, nil, &z, p)
    return UnsafeMutableAudioBufferListPointer(p.assumingMemoryBound(to: AudioBufferList.self)).map { $0.mNumberChannels } }
let out = get(kAudioHardwarePropertyDefaultOutputDevice)
print("default out", str(out, kAudioObjectPropertyName), streams(out, kAudioObjectPropertyScopeInput), streams(out, kAudioObjectPropertyScopeOutput), "in", str(get(kAudioHardwarePropertyDefaultInputDevice), kAudioObjectPropertyName))
let uid = str(out, kAudioDevicePropertyDeviceUID)
let withDevice = CommandLine.arguments[1] == "with"
let t = CATapDescription(stereoGlobalTapButExcludeProcesses: [])
t.uuid = UUID(); t.isPrivate = false; t.name = "L"
var tap = AudioObjectID(0)
print("tap", AudioHardwareCreateProcessTap(t, &tap), tap)
var d: [String: Any] = [kAudioAggregateDeviceNameKey: "L", kAudioAggregateDeviceUIDKey: "test.l", kAudioAggregateDeviceIsPrivateKey: false, kAudioAggregateDeviceIsStackedKey: false, kAudioAggregateDeviceTapAutoStartKey: true,
    kAudioAggregateDeviceTapListKey: [[kAudioSubTapUIDKey: t.uuid.uuidString, kAudioSubTapDriftCompensationKey: true]]]
if withDevice { d[kAudioAggregateDeviceMainSubDeviceKey] = uid; d[kAudioAggregateDeviceSubDeviceListKey] = [[kAudioSubDeviceUIDKey: uid]] }
var agg = AudioObjectID(0)
print("agg", AudioHardwareCreateAggregateDevice(d as CFDictionary, &agg), agg)
sleep(1)
print("streams", streams(agg, kAudioObjectPropertyScopeInput), streams(agg, kAudioObjectPropertyScopeOutput))
var a = ad(kAudioHardwarePropertyDefaultInputDevice)
print("set", AudioObjectSetPropertyData(system, &a, 0, nil, 4, &agg)); sleep(1)
print("default in", str(get(kAudioHardwarePropertyDefaultInputDevice), kAudioObjectPropertyName))
var peak = [Float](repeating: 0, count: 8), calls = 0
var proc: AudioDeviceIOProcID?
print("io", AudioDeviceCreateIOProcIDWithBlock(&proc, agg, nil) { _, input, _, _, _ in
    calls += 1
    let l = UnsafeMutableAudioBufferListPointer(UnsafeMutablePointer(mutating: input))
    for (i, b) in l.enumerated() where i < 8 { let f = b.mData!.assumingMemoryBound(to: Float.self); for k in 0..<Int(b.mDataByteSize) / 4 { peak[i] = max(peak[i], abs(f[k])) } }
})
print("start", AudioDeviceStart(agg, proc)); sleep(4); print("calls", calls, "peak", peak)
