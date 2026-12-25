// 像读屏软件那样读一个进程的界面。
// 用法：axread <pid> [步骤…]   没有步骤就把整棵树打出来；press:名字（同名的几个：press:名字@补的字）/ set:名字=字 / focus（现在停在哪）/ sleep:毫秒 / tree / watch:毫秒（听它主动念什么）/ act:名字@那样东西（按它带的动作，通知上的「允许」「关闭」这种）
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
func find(_ what: String) -> AXUIElement? {
    let parts = what.split(separator: "@", maxSplits: 1).map(String.init)
    let name = parts[0]
    let list = all(app).filter { e in parts.count < 2 || text(e, kAXHelpAttribute).contains(parts[1]) }
    let named = { (e: AXUIElement) in [kAXTitleAttribute, kAXDescriptionAttribute].map { text(e, $0) } }
    return list.first { named($0).contains(name) } ?? list.first { named($0).contains { $0.contains(name) } }
}
/// 头一次问才开始报：等它报上来
func ready() { for _ in 0..<40 where all(app).count < 12 { usleep(50_000) } }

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
    default: print("不认识 \(step)")
    }
}
