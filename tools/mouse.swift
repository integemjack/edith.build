// 往指定进程发真的鼠标事件（不动用户的光标），看窗口怎么响应：mouse <pid> 步骤…
// 步骤：move:x,y（只挪过去）/ click:x,y / right:x,y（右键）/ middle:x,y（中键）/ cmdclick:x,y / ctrlclick:x,y / double:x,y / drag:x0,y0,x1,y1 / wheel:x,y,dy[,dx]（往下、往右滚是负的）（窗口里的坐标，左上角是 0,0）/ sleep:<毫秒> / rect（打印窗口在哪、多大）/ win:<几>（后面的给第几大的窗口，0 是最大的）/ id（窗口号，截图用）
import AppKit
import Foundation

let args = CommandLine.arguments
guard args.count > 2, let pid = pid_t(args[1]) else { print("mouse <pid> 步骤..."); exit(1) }

/// 开着几个窗口时给第几大的（win: 换）
var nth = 0
func window() -> (Int, CGRect) {
    let all = CGWindowListCopyWindowInfo([.optionAll], kCGNullWindowID) as! [[String: Any]]
    let mine = all.filter { $0[kCGWindowOwnerPID as String] as? pid_t == pid && $0[kCGWindowLayer as String] as? Int == 0 }
        .map { ($0[kCGWindowNumber as String] as! Int, CGRect(dictionaryRepresentation: $0[kCGWindowBounds as String] as! CFDictionary)!) }
    let sorted = mine.sorted { $0.1.width * $0.1.height > $1.1.width * $1.1.height }
    return nth < sorted.count ? sorted[nth] : (0, .zero)
}
typealias Place = @convention(c) (CGEvent, CGPoint) -> Void
let place = unsafeBitCast(dlsym(UnsafeMutableRawPointer(bitPattern: -2), "CGEventSetWindowLocation")!, to: Place.self)
func post(_ type: NSEvent.EventType, _ x: Double, _ y: Double, _ clicks: Int = 1, _ keys: NSEvent.ModifierFlags = []) {
    let (number, r) = window()
    let flipped = NSPoint(x: x, y: r.height - y)
    let e = NSEvent.mouseEvent(with: type, location: flipped, modifierFlags: keys, timestamp: ProcessInfo.processInfo.systemUptime,
                               windowNumber: number, context: nil, eventNumber: 0, clickCount: clicks, pressure: type == .leftMouseUp ? 0 : 1)!.cgEvent!
    e.location = CGPoint(x: r.minX + x, y: r.minY + y)
    if type == .rightMouseDown || type == .rightMouseUp { e.setIntegerValueField(.mouseEventButtonNumber, value: 1) }
    if type == .otherMouseDown || type == .otherMouseUp { e.setIntegerValueField(.mouseEventButtonNumber, value: 2) }
    // 收的那边按窗口里的位置算，得另外写上（系统没公开的函数）
    place(e, CGPoint(x: x, y: y))
    e.postToPid(pid)
    usleep(40_000)
}
for step in args[2...] {
    let parts = step.split(separator: ":").map(String.init)
    let n = (parts.count > 1 ? parts[1] : "").split(separator: ",").compactMap { Double($0) }
    switch parts[0] {
    case "sleep": usleep(useconds_t(n[0] * 1000))
    case "win": nth = Int(n[0])
    case "id": print(window().0)
    case "rect": let r = window().1; print("窗口 \(Int(r.minX)),\(Int(r.minY)) \(Int(r.width))×\(Int(r.height))")
    case "cmdclick", "ctrlclick":
        for type: NSEvent.EventType in [.mouseMoved, .leftMouseDown, .leftMouseUp] { post(type, n[0], n[1], 1, parts[0] == "cmdclick" ? .command : .control) }
    case "move": post(.mouseMoved, n[0], n[1])
    case "right":
        for type: NSEvent.EventType in [.mouseMoved, .rightMouseDown, .rightMouseUp] { post(type, n[0], n[1]) }
    case "middle":
        for type: NSEvent.EventType in [.mouseMoved, .otherMouseDown, .otherMouseUp] { post(type, n[0], n[1]) }
    case "click", "double":
        post(.mouseMoved, n[0], n[1])
        for i in 1...(parts[0] == "double" ? 2 : 1) {
            post(.leftMouseDown, n[0], n[1], i)
            post(.leftMouseUp, n[0], n[1], i)
        }
    case "wheel":
        let (number, r) = window()
        let e = CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 2, wheel1: Int32(n[2]), wheel2: n.count > 3 ? Int32(n[3]) : 0, wheel3: 0)!
        e.location = CGPoint(x: r.minX + n[0], y: r.minY + n[1])
        // 51：发给哪个窗口（系统没公开名字）
        for field: UInt32 in [51, 91, 92] { e.setIntegerValueField(CGEventField(rawValue: field)!, value: Int64(number)) }
        place(e, CGPoint(x: n[0], y: n[1]))
        e.postToPid(pid)
        usleep(40_000)
    case "drag":
        let from = window().1.origin
        let to = { (x: Double, y: Double) in let now = window().1.origin; return (from.x + x - now.x, from.y + y - now.y) }
        post(.leftMouseDown, n[0], n[1])
        for i in 1...10 {
            let (x, y) = to(n[0] + (n[2] - n[0]) * Double(i) / 10, n[1] + (n[3] - n[1]) * Double(i) / 10)
            post(.leftMouseDragged, x, y)
        }
        let (x, y) = to(n[2], n[3])
        post(.leftMouseUp, x, y)
    default: print("不认识：\(step)")
    }
}
