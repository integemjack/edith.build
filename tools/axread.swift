// 像读屏软件那样读一个进程的界面。
// 用法：axread <pid> [步骤…]   没有步骤就把整棵树打出来；press:名字（同名的几个：press:名字@补的字）/ set:名字=字 / focus（现在停在哪）/ sleep:毫秒 / tree / icon（菜单栏里的图标，点开了的话还有菜单）/ watch:毫秒（听它主动念什么）/ act:名字@那样东西（按它带的动作，通知上的「允许」「关闭」这种）
// 屏幕上的（真的动鼠标，只在 GitHub 的机器上用）：where:名字（正中间在哪）/ rect（最大的窗口在哪、多大）/ rects（一个个）/ place:x,y,宽,高 / click:x,y / double:x,y / poke:x,y（点，但不把它叫到前面）/ esc / close（点最大那个窗口的关闭）/ drag:x,y,x,y
import AppKit
import ApplicationServices

let args = CommandLine.arguments
guard args.count > 1, let pid = pid_t(args[1]) else { print("axread <pid> [步骤…]"); exit(1) }
guard AXIsProcessTrusted() else { print("没有「辅助功能」权限"); exit(2) }
let app = AXUIElementCreateApplication(pid)

func get(_ e: AXUIElement, _ name: String) -> AnyObject? {
    var v: AnyObject?
    return AXUIElementCopyAttributeValue(e, name as CFString, &v) == .success ? v : nil
}
func text(_ e: AXUIElement, _ name: String) -> String { (get(e, name)).map { "\($0)" } ?? "" }
func kids(_ e: AXUIElement) -> [AXUIElement] { get(e, kAXChildrenAttribute) as? [AXUIElement] ?? [] }
func line(_ e: AXUIElement) -> String {
    let role = text(e, kAXRoleAttribute).replacingOccurrences(of: "AX", with: "")
    let parts = [("", kAXTitleAttribute), ("说明=", kAXDescriptionAttribute), ("值=", kAXValueAttribute), ("补=", kAXHelpAttribute), ("空=", kAXPlaceholderValueAttribute)]
        .compactMap { p in let t = text(e, p.1); return t.isEmpty ? nil : "\(p.0)「\(t.replacingOccurrences(of: "\n", with: "⏎"))」" }
    let open = get(e, "AXExpanded").map { ($0 as? Bool) == true ? " 展开着" : " 收着" } ?? ""
    let on = open + (text(e, kAXFocusedAttribute) == "1" ? " ◀" : "")
    return "\(role) \(parts.joined(separator: " "))\(on)"
}
func show(_ e: AXUIElement, _ depth: Int = 0) {
    print(String(repeating: "  ", count: depth) + line(e))
    for k in kids(e) { show(k, depth + 1) }
}
func all(_ e: AXUIElement) -> [AXUIElement] { [e] + kids(e).flatMap(all) }
/// 菜单栏里它的图标，和点开了的菜单
func icons() -> [AXUIElement] { (get(app, "AXExtrasMenuBar")).map { all($0 as! AXUIElement) } ?? [] }
func find(_ what: String) -> AXUIElement? {
    let parts = what.split(separator: "@", maxSplits: 1).map(String.init)
    let name = parts[0]
    let list = (all(app) + icons()).filter { e in parts.count < 2 || text(e, kAXHelpAttribute).contains(parts[1]) }
    let named = { (e: AXUIElement) in [kAXTitleAttribute, kAXDescriptionAttribute].map { text(e, $0) } }
    return list.first { named($0).contains(name) } ?? list.first { named($0).contains { $0.contains(name) } }
}
/// 头一次问才开始报：等它报上来
func ready() { for _ in 0..<40 where all(app).count < 12 { usleep(50_000) } }

func frame(_ e: AXUIElement) -> CGRect {
    var (p, s) = (CGPoint.zero, CGSize.zero)
    if let v = get(e, kAXPositionAttribute) { AXValueGetValue(v as! AXValue, .cgPoint, &p) }
    if let v = get(e, kAXSizeAttribute) { AXValueGetValue(v as! AXValue, .cgSize, &s) }
    return CGRect(origin: p, size: s)
}
func windows() -> [AXUIElement] { kids(app).filter { text($0, kAXRoleAttribute) == "AXWindow" }.sorted { frame($0).width * frame($0).height > frame($1).width * frame($1).height } }
func say(_ w: AXUIElement) -> String { let r = frame(w); return "\(Int(r.minX)),\(Int(r.minY)),\(Int(r.width)),\(Int(r.height)) \(text(w, kAXTitleAttribute))" }
func mouse(_ type: CGEventType, _ x: Double, _ y: Double, _ times: Int64 = 1) {
    let e = CGEvent(mouseEventSource: nil, mouseType: type, mouseCursorPosition: CGPoint(x: x, y: y), mouseButton: .left)!
    e.setIntegerValueField(.mouseEventClickState, value: times)
    e.post(tap: .cghidEventTap)
    usleep(50_000)
}

ready()
for step in args.count > 2 ? Array(args[2...]) : ["tree"] {
    let (what, rest) = step.split(separator: ":", maxSplits: 1).map(String.init).reduce(into: ("", "")) { if $0.0.isEmpty { $0.0 = $1 } else { $0.1 = $1 } }
    switch what {
    case "tree": for w in kids(app) where text(w, kAXRoleAttribute) == "AXWindow" { show(w) }
    case "sleep": usleep(useconds_t(Int(rest)! * 1000))
    case "focus": print("停在", (get(app, kAXFocusedUIElementAttribute)).map { line($0 as! AXUIElement) } ?? "没有")
    case "press":
        guard let e = find(rest) else { print("没有「\(rest)」"); continue }
        print("按", line(e), AXUIElementPerformAction(e, kAXPressAction as CFString) == .success ? "好" : "没按成")
    case "set":
        let p = rest.split(separator: "=", maxSplits: 1).map(String.init)
        guard let e = find(p[0]) else { print("没有「\(p[0])」"); continue }
        print("填", line(e), AXUIElementSetAttributeValue(e, kAXValueAttribute as CFString, p[1] as CFString) == .success ? "好" : "没填成")
    case "act":
        let p = rest.components(separatedBy: "@")
        for e in all(app) {
            var names: CFArray?
            AXUIElementCopyActionNames(e, &names)
            for name in names as? [String] ?? [] {
                var said: CFString?
                AXUIElementCopyActionDescription(e, name as CFString, &said)
                let says = "\(name) \(said ?? "" as CFString)"
                if rest.isEmpty { print(line(e), "能：\(says)") } else if (name as String).split(separator: "\n")[0].replacingOccurrences(of: "Name:", with: "") == p[0], p.count == 1 || line(e).contains(p[1]) { print("做", says, AXUIElementPerformAction(e, name as CFString) == .success ? "好" : "没成") }
            }
        }
    case "watch":
        var o: AXObserver?
        AXObserverCreateWithInfoCallback(pid, { _, _, _, info, _ in
            if let t = (info as NSDictionary)["AXAnnouncementKey"] { print("念：\(t)") }
        }, &o)
        for e in [app] + kids(app) { AXObserverAddNotification(o!, e, kAXAnnouncementRequestedNotification as CFString, nil) }
        CFRunLoopAddSource(CFRunLoopGetCurrent(), AXObserverGetRunLoopSource(o!), .defaultMode)
        CFRunLoopRunInMode(.defaultMode, Double(rest)! / 1000, false)
    case "where":
        guard let e = find(rest) else { print("没有「\(rest)」"); continue }
        print("\(Int(frame(e).midX)),\(Int(frame(e).midY))")
    case "icon": icons().forEach { print("\(Int(frame($0).midX)),\(Int(frame($0).midY)) \(line($0))") }
    case "poke":
        let n = rest.split(separator: ",").compactMap { Double($0) }
        for type in [CGEventType.mouseMoved, .leftMouseDown, .leftMouseUp] { mouse(type, n[0], n[1]) }
    case "esc": for down in [true, false] { CGEvent(keyboardEventSource: nil, virtualKey: 53, keyDown: down)!.post(tap: .cghidEventTap) }
    case "close":
        guard let b = windows().first.flatMap({ get($0, kAXCloseButtonAttribute) }) else { print("没有关闭按钮"); continue }
        print(AXUIElementPerformAction(b as! AXUIElement, kAXPressAction as CFString) == .success ? "关了" : "没关成")
    case "quit": print(NSRunningApplication(processIdentifier: pid)?.terminate() == true ? "请它退了" : "没这个程序")
    case "rect": print(windows().first.map(say) ?? "没有窗口")
    case "rects": windows().forEach { print(say($0)) }
    case "place":
        let n = rest.split(separator: ",").compactMap { Double($0) }
        guard let w = windows().first else { print("没有窗口"); continue }
        // 先挪再改大小：在小的那块上放不下的话先改会被压小
        var (p, s) = (CGPoint(x: n[0], y: n[1]), CGSize(width: n[2], height: n[3]))
        AXUIElementSetAttributeValue(w, kAXPositionAttribute as CFString, AXValueCreate(.cgPoint, &p)!)
        AXUIElementSetAttributeValue(w, kAXSizeAttribute as CFString, AXValueCreate(.cgSize, &s)!)
    case "click", "double":
        let n = rest.split(separator: ",").compactMap { Double($0) }
        NSRunningApplication(processIdentifier: pid)?.activate()
        usleep(200_000)
        mouse(.mouseMoved, n[0], n[1])
        for i in 1...(what == "double" ? 2 : 1) { mouse(.leftMouseDown, n[0], n[1], Int64(i)); mouse(.leftMouseUp, n[0], n[1], Int64(i)) }
    case "drag":
        let n = rest.split(separator: ",").compactMap { Double($0) }
        NSRunningApplication(processIdentifier: pid)?.activate()
        usleep(200_000)
        mouse(.mouseMoved, n[0], n[1])
        mouse(.leftMouseDown, n[0], n[1])
        for i in 1...20 { mouse(.leftMouseDragged, n[0] + (n[2] - n[0]) * Double(i) / 20, n[1] + (n[3] - n[1]) * Double(i) / 20) }
        mouse(.leftMouseUp, n[2], n[3])
    default: print("不认识 \(step)")
    }
}
