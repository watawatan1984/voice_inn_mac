// Small tools the Mac tests need: press a key, look at another app, take times.
import AppKit
import ApplicationServices
import AVFoundation
import CoreAudio

func ms() -> Int { Int(Date().timeIntervalSince1970 * 1000) }
func fail(_ s: String) -> Never { FileHandle.standardError.write((s + "\n").data(using: .utf8)!); exit(1) }

let masks: [CGKeyCode: UInt64] = [58: 0x80020, 61: 0x80040, 59: 0x40001, 62: 0x42000, 54: 0x100010]

func key(_ code: CGKeyCode, _ down: Bool) {
    let e = CGEvent(keyboardEventSource: CGEventSource(stateID: .hidSystemState), virtualKey: code, keyDown: down)!
    e.type = .flagsChanged
    // The other key may be held as well, and a real keyboard says so
    let held = CGEventSource.flagsState(.combinedSessionState).rawValue
    e.flags = CGEventFlags(rawValue: down ? held | masks[code]! : held & ~masks[code]!)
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

// Prints when the key changed. An event sent just before a program ends can get
// lost on its way to the system, so this stays until the system knows about it.
// A key that went down counts from the first try: the app may have seen that one.
func press(_ code: CGKeyCode, _ down: Bool) {
    let first = ms()
    for _ in 1...5 {
        let sent = ms()
        key(code, down)
        while ms() < sent + 1000 {
            let general = CGEventFlags(rawValue: masks[code]! & 0xffff0000)
            if CGEventSource.flagsState(.combinedSessionState).contains(general) == down { print(down ? first : sent); return }
            usleep(1000)
        }
        FileHandle.standardError.write("the system did not take the key; sending it again\n".data(using: .utf8)!)
    }
    fail("the key does not work")
}

// Opens the app's menu in the menu bar and chooses the first item with this text.
func choose(_ pid: pid_t, _ text: String) {
    let app = AXUIElementCreateApplication(pid)
    func get(_ e: AXUIElement, _ a: String) -> CFTypeRef? {
        var v: CFTypeRef?
        return AXUIElementCopyAttributeValue(e, a as CFString, &v) == .success ? v : nil
    }
    func children(_ e: AXUIElement) -> [AXUIElement] { get(e, kAXChildrenAttribute) as? [AXUIElement] ?? [] }
    guard let bar = get(app, "AXExtrasMenuBar"), let icon = children(bar as! AXUIElement).first else { fail("no menu bar icon") }
    // Pressing it returns only once the menu is closed again, so do it on the side.
    DispatchQueue.global().async { AXUIElementPerformAction(icon, kAXPressAction as CFString) }
    let end = ms() + 5000
    while ms() < end {
        usleep(200_000)
        for menu in children(icon) {
            let items = children(menu).map { ($0, get($0, kAXTitleAttribute) as? String ?? "") }
            if let i = items.first(where: { $0.1.contains(text) }) {
                AXUIElementPerformAction(i.0, kAXPressAction as CFString)
                print(i.1); return
            }
            if !items.isEmpty { fail("not in the menu: \(items.map { $0.1 })") }
        }
    }
    fail("the menu did not open")
}

// Everything in the app's windows: the element, what it is, and its text
func parts(_ pid: pid_t) -> [(AXUIElement, String, String)] {
    var found: [(AXUIElement, String, String)] = []
    func get(_ e: AXUIElement, _ a: String) -> CFTypeRef? {
        var v: CFTypeRef?
        return AXUIElementCopyAttributeValue(e, a as CFString, &v) == .success ? v : nil
    }
    func walk(_ e: AXUIElement, _ depth: Int) {
        let role = get(e, kAXRoleAttribute) as? String ?? ""
        let text = [kAXTitleAttribute, kAXValueAttribute].compactMap { get(e, $0) as? String }.first { !$0.isEmpty }
        found.append((e, role, text ?? ""))
        if depth > 0 { for c in get(e, kAXChildrenAttribute) as? [AXUIElement] ?? [] { walk(c, depth - 1) } }
    }
    for w in get(AXUIElementCreateApplication(pid), kAXWindowsAttribute) as? [AXUIElement] ?? [] { walk(w, 8) }
    return found
}

let a = CommandLine.arguments
switch a[1] {
case "down": press(CGKeyCode(a[2])!, true)
case "up": press(CGKeyCode(a[2])!, false)
case "menu": choose(pid_t(a[2])!, a[3])
case "pick":  // PID TEXT: clicks this item of the menu the app has opened anywhere
    let end = ms() + 5000
    while ms() < end {
        usleep(200_000)
        let all = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
        for w in all where w[kCGWindowOwnerPID as String] as? Int == Int(a[2])! && w[kCGWindowLayer as String] as? Int == 101 {
            let b = w[kCGWindowBounds as String] as? [String: Double] ?? [:]
            for y in stride(from: b["Y"]! + 4, to: b["Y"]! + b["Height"]!, by: 6) {
                let p = CGPoint(x: b["X"]! + 40, y: y)
                var e: AXUIElement?, title: CFTypeRef?
                AXUIElementCopyElementAtPosition(AXUIElementCreateSystemWide(), Float(p.x), Float(p.y), &e)
                if let e { AXUIElementCopyAttributeValue(e, kAXTitleAttribute as CFString, &title) }
                guard let t = title as? String, t.contains(a[3]) else { continue }
                for k in [CGEventType.mouseMoved, .leftMouseDown, .leftMouseUp] {
                    CGEvent(mouseEventSource: nil, mouseType: k, mouseCursorPosition: p, mouseButton: .left)!.post(tap: .cghidEventTap)
                    usleep(100_000)
                }
                print(t); exit(0)
            }
        }
    }
    fail("no such menu item")
case "command":  // KEYCODE, with Command
    for d in [true, false] {
        let e = CGEvent(keyboardEventSource: CGEventSource(stateID: .hidSystemState), virtualKey: CGKeyCode(a[2])!, keyDown: d)!
        e.flags = CGEventFlags(rawValue: masks[54]!)
        e.post(tap: .cghidEventTap)
        usleep(50_000)
    }
case "press":  // PID TITLE: a button in one of the app's windows
    guard let b = parts(pid_t(a[2])!).first(where: { $0.1 == kAXButtonRole && $0.2 == a[3] }) else {
        fail("no such button: \(parts(pid_t(a[2])!).filter { $0.1 == kAXButtonRole }.map { $0.2 })")
    }
    AXUIElementPerformAction(b.0, kAXPressAction as CFString)
case "words":  // PID: all the text in the app's windows
    for p in parts(pid_t(a[2])!) where !p.2.isEmpty { print(p.2) }
case "titles":  // PID: of its windows
    var v: CFTypeRef?
    AXUIElementCopyAttributeValue(AXUIElementCreateApplication(pid_t(a[2])!), kAXWindowsAttribute as CFString, &v)
    for w in v as? [AXUIElement] ?? [] {
        var t: CFTypeRef?
        AXUIElementCopyAttributeValue(w, kAXTitleAttribute as CFString, &t)
        print(t as? String ?? "")
    }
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
case "click":  // where the pointer is, with Command
    let p = CGEvent(source: nil)!.location
    for t in [CGEventType.leftMouseDown, .leftMouseUp] {
        let e = CGEvent(mouseEventSource: CGEventSource(stateID: .hidSystemState), mouseType: t, mouseCursorPosition: p, mouseButton: .left)!
        e.flags = CGEventFlags(rawValue: masks[54]!)
        e.post(tap: .cghidEventTap)
        usleep(50_000)
    }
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
    let level = (sum / Double(max(1, n))).squareRoot()
    print("input level \(level) of \(n) samples, \(input.outputFormat(forBus: 0))")
    if level < 0.001 { fail("the input is silent") }
case "clip-count": print(NSPasteboard.general.changeCount)
case "wait-clip":  // COUNT SECONDS: prints the time the clipboard changed
    let end = ms() + Int(Double(a[3])! * 1000)
    while ms() < end {
        if NSPasteboard.general.changeCount != Int(a[2])! { print(ms()); exit(0) }
        usleep(1000)
    }
    fail("the clipboard did not change")
case "use-device":  // UID: makes it the default for playing and recording
    let system = AudioObjectID(kAudioObjectSystemObject)
    func address(_ s: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress(mSelector: s, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
    }
    var device = AudioObjectID(0), size = UInt32(4), at = address(kAudioHardwarePropertyTranslateUIDToDevice)
    var uid = a[2] as CFString
    AudioObjectGetPropertyData(system, &at, UInt32(MemoryLayout<CFString>.size), &uid, &size, &device)
    if device == 0 { fail("no such sound device") }
    for s in [kAudioHardwarePropertyDefaultInputDevice, kAudioHardwarePropertyDefaultOutputDevice] {
        at = address(s)
        let r = AudioObjectSetPropertyData(system, &at, 0, nil, 4, &device)
        if r != noErr { fail("cannot use it: \(r)") }
    }
case "ms": print(ms())
default: fail("?")
}
