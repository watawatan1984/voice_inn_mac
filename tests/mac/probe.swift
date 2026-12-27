// Small tools the Mac tests need: press a key, look at another app, take times.
import AppKit
import ApplicationServices
import AVFoundation
import CoreAudio

func ms() -> Int { Int(Date().timeIntervalSince1970 * 1000) }
func fail(_ s: String) -> Never { FileHandle.standardError.write((s + "\n").data(using: .utf8)!); exit(1) }

let masks: [CGKeyCode: UInt64] = [58: 0x80020, 61: 0x80040, 59: 0x40001, 62: 0x42000]

func key(_ code: CGKeyCode, _ down: Bool) {
    let e = CGEvent(keyboardEventSource: CGEventSource(stateID: .hidSystemState), virtualKey: code, keyDown: down)!
    e.type = .flagsChanged
    e.flags = CGEventFlags(rawValue: down ? masks[code]! : 0)
    e.post(tap: .cghidEventTap)
}

func text(of bundle: String) -> String {
    guard let app = NSRunningApplication.runningApplications(withBundleIdentifier: bundle).first else { return "" }
    let e = AXUIElementCreateApplication(app.processIdentifier)
    func get(_ e: AXUIElement, _ a: String) -> CFTypeRef? {
        var v: CFTypeRef?
        return AXUIElementCopyAttributeValue(e, a as CFString, &v) == .success ? v : nil
    }
    func find(_ e: AXUIElement, _ depth: Int) -> String? {
        if get(e, kAXRoleAttribute) as? String == kAXTextAreaRole { return get(e, kAXValueAttribute) as? String }
        if depth == 0 { return nil }
        for c in get(e, kAXChildrenAttribute) as? [AXUIElement] ?? [] {
            if let t = find(c, depth - 1) { return t }
        }
        return nil
    }
    guard let w = get(e, kAXMainWindowAttribute) ?? get(e, kAXFocusedWindowAttribute) else { return "" }
    return find(w as! AXUIElement, 4) ?? ""
}

let a = CommandLine.arguments
switch a[1] {
case "down": print(ms()); key(CGKeyCode(a[2])!, true)
case "up": print(ms()); key(CGKeyCode(a[2])!, false)
case "front": print(NSWorkspace.shared.frontmostApplication?.bundleIdentifier ?? "-")
case "text": print(text(of: a[2]))
case "wait-text":  // BUNDLE NEEDLE SECONDS: prints the time the text was there
    let end = ms() + Int(Double(a[4])! * 1000)
    while ms() < end {
        if text(of: a[2]).contains(a[3]) { print(ms()); exit(0) }
        usleep(3000)
    }
    fail("not there; text is: \(text(of: a[2]))")
case "wait-window":  // PID SECONDS: prints the time its button was on screen
    let end = ms() + Int(Double(a[3])! * 1000)
    while ms() < end {
        let all = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
        if all.contains(where: { w in  // the round button
            let b = w[kCGWindowBounds as String] as? [String: Double] ?? [:]
            return w[kCGWindowOwnerPID as String] as? Int == Int(a[2])! && b["Width"] == 60 && b["Height"] == 60
        }) {
            print(ms()); exit(0)
        }
        usleep(3000)
    }
    fail("no window")
case "button":  // PID: X and Y of the round button
    let all = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
    for w in all where w[kCGWindowOwnerPID as String] as? Int == Int(a[2])! {
        let b = w[kCGWindowBounds as String] as? [String: Double] ?? [:]
        if b["Width"] == 60 { print(Int(b["X"]!), Int(b["Y"]!)) }
    }
case "drag":  // X Y DX DY, from the top left of the screen
    let (x, y, dx, dy) = (Double(a[2])!, Double(a[3])!, Double(a[4])!, Double(a[5])!)
    func mouse(_ t: CGEventType, _ p: CGPoint) {
        CGEvent(mouseEventSource: nil, mouseType: t, mouseCursorPosition: p, mouseButton: .left)!.post(tap: .cghidEventTap)
        usleep(30000)
    }
    mouse(.mouseMoved, CGPoint(x: x, y: y))
    mouse(.leftMouseDown, CGPoint(x: x, y: y))
    for i in 1...10 { mouse(.leftMouseDragged, CGPoint(x: x + dx * Double(i) / 10, y: y + dy * Double(i) / 10)) }
    mouse(.leftMouseUp, CGPoint(x: x + dx, y: y + dy))
case "level":  // SECONDS: how loud the default input is
    let engine = AVAudioEngine()
    let input = engine.inputNode
    var sum = 0.0, n = 0
    input.installTap(onBus: 0, bufferSize: 4096, format: nil) { b, _ in
        guard let c = b.floatChannelData else { return }
        for i in 0..<Int(b.frameLength) { sum += Double(c[0][i] * c[0][i]); n += 1 }
    }
    do { try engine.start() } catch { fail("cannot record: \(error)") }
    Thread.sleep(forTimeInterval: Double(a[2])!)
    print("input level \((sum / Double(max(1, n))).squareRoot()) of \(n) samples, \(input.outputFormat(forBus: 0))")
case "clip-count": print(NSPasteboard.general.changeCount)
case "wait-clip":  // COUNT SECONDS: prints the time the clipboard changed
    let end = ms() + Int(Double(a[3])! * 1000)
    while ms() < end {
        if NSPasteboard.general.changeCount != Int(a[2])! { print(ms()); exit(0) }
        usleep(1000)
    }
    fail("the clipboard did not change")
case "loopback":  // until killed: what the Mac plays becomes the default input
    func sys(_ what: String, _ r: OSStatus) { if r != noErr { fail("\(what): \(r)") } }
    func address(_ s: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress(mSelector: s, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
    }
    let system = AudioObjectID(kAudioObjectSystemObject)
    var output = AudioObjectID(0), size = UInt32(4), at = address(kAudioHardwarePropertyDefaultOutputDevice)
    sys("output", AudioObjectGetPropertyData(system, &at, 0, nil, &size, &output))
    var uid: Unmanaged<CFString>?
    size = UInt32(MemoryLayout<CFString?>.size); at = address(kAudioDevicePropertyDeviceUID)
    sys("uid", AudioObjectGetPropertyData(output, &at, 0, nil, &size, &uid))
    let device = uid!.takeRetainedValue() as String
    let tap = CATapDescription(stereoGlobalTapButExcludeProcesses: [])
    tap.uuid = UUID(); tap.isPrivate = false; tap.name = "Loopback"
    var tapID = AudioObjectID(0)
    sys("tap", AudioHardwareCreateProcessTap(tap, &tapID))
    let description: [String: Any] = [
        kAudioAggregateDeviceNameKey: "Loopback", kAudioAggregateDeviceUIDKey: "test.loopback",
        kAudioAggregateDeviceIsPrivateKey: false, kAudioAggregateDeviceMainSubDeviceKey: device,
        kAudioAggregateDeviceTapAutoStartKey: true,
        kAudioAggregateDeviceSubDeviceListKey: [[kAudioSubDeviceUIDKey: device]],
        kAudioAggregateDeviceTapListKey: [[kAudioSubTapUIDKey: tap.uuid.uuidString, kAudioSubTapDriftCompensationKey: true]],
    ]
    var made = AudioObjectID(0)
    sys("device", AudioHardwareCreateAggregateDevice(description as CFDictionary, &made))
    Thread.sleep(forTimeInterval: 1)
    at = address(kAudioHardwarePropertyDefaultInputDevice)
    sys("default input", AudioObjectSetPropertyData(system, &at, 0, nil, 4, &made))
    print("loopback ready"); fflush(stdout)
    while true { sleep(1000) }
case "ms": print(ms())
default: fail("?")
}
