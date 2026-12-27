// 用 CGEvent.postToPid 往指定进程发真实键码（经过系统输入法）。
// 用法：presskeys <pid> <步骤>...   步骤：拼音字母串 / space / return / comma / period / bs / esc / cmd+a（组合键）/ sleep:<毫秒> / ime:<输入法 id> / hold:<按住 ⌘ 的毫秒> / long:<毫秒>:cmd+d（按住一个组合）
import Carbon
import Foundation

let codes: [Character: CGKeyCode] = [
    "a": 0, "s": 1, "d": 2, "f": 3, "h": 4, "g": 5, "z": 6, "x": 7, "c": 8, "v": 9, "b": 11, "q": 12, "w": 13, "e": 14, "r": 15,
    "y": 16, "t": 17, "1": 18, "2": 19, "3": 20, "4": 21, "6": 22, "5": 23, "9": 25, "7": 26, "8": 28, "0": 29, "o": 31, "u": 32,
    "i": 34, "p": 35, "l": 37, "j": 38, "k": 40, "n": 45, "m": 46,
]
let named: [String: CGKeyCode] = ["space": 49, "return": 36, "pagedown": 121, "pageup": 116, "comma": 43, "period": 47, "bs": 51, "esc": 53, "left": 123, "right": 124, "down": 125, "up": 126, "tab": 48, "del": 117, "slash": 44, "grave": 50, "equal": 24, "minus": 27, "f10": 109]

func selectIME(_ id: String) {
    let list = TISCreateInputSourceList([kTISPropertyInputSourceID as String: id] as CFDictionary, false).takeRetainedValue() as! [TISInputSource]
    if let s = list.first { TISSelectInputSource(s) } else { FileHandle.standardError.write("没有输入法 \(id)\n".data(using: .utf8)!) }
}

let args = CommandLine.arguments
guard args.count > 2, let pid = pid_t(args[1]) else { print("presskeys <pid> 步骤..."); exit(1) }
let src = CGEventSource(stateID: .hidSystemState)
func press(_ k: CGKeyCode, _ flags: CGEventFlags = []) {
    for down in [true, false] {
        let e = CGEvent(keyboardEventSource: src, virtualKey: k, keyDown: down)!
        e.flags = flags
        e.postToPid(pid)
        usleep(25_000)
    }
    usleep(60_000)
}
for step in args[2...] {
    // 组合键：cmd+c、shift+alt+left…
    if step.contains("+") && !step.hasPrefix("long:") {
        let parts = step.split(separator: "+").map(String.init)
        let all: [String: CGEventFlags] = ["cmd": .maskCommand, "shift": .maskShift, "alt": .maskAlternate, "ctrl": .maskControl]
        let flags = parts.dropLast().reduce(CGEventFlags()) { $0.union(all[$1] ?? []) }
        if let k = named[parts.last!] ?? codes[Character(parts.last!)] { press(k, flags) }
        continue
    }
    if step.hasPrefix("sleep:") { usleep(useconds_t(Int(step.dropFirst(6))! * 1000)); continue }
    // 只按住 ⌘（毫秒），不带别的键
    if step.hasPrefix("hold:") {
        for flags: CGEventFlags in [.maskCommand, []] {
            let e = CGEvent(keyboardEventSource: src, virtualKey: 55, keyDown: flags == .maskCommand)!
            e.type = .flagsChanged
            e.flags = flags
            e.postToPid(pid)
            if flags == .maskCommand { usleep(useconds_t(Int(step.dropFirst(5))! * 1000)) }
        }
        continue
    }
    // 按住一个组合多少毫秒：long:1500:cmd+d
    if step.hasPrefix("long:") {
        let part = step.split(separator: ":").map(String.init)
        let keys = part[2].split(separator: "+").map(String.init)
        let all: [String: CGEventFlags] = ["cmd": .maskCommand, "shift": .maskShift, "alt": .maskAlternate, "ctrl": .maskControl]
        let flags = keys.dropLast().reduce(CGEventFlags()) { $0.union(all[$1] ?? []) }
        for down in [true, false] {
            let e = CGEvent(keyboardEventSource: src, virtualKey: codes[Character(keys.last!)]!, keyDown: down)!
            e.flags = flags
            e.postToPid(pid)
            if down { usleep(useconds_t(Int(part[1])! * 1000)) }
        }
        usleep(100_000)
        continue
    }
    if step.hasPrefix("ime:") { selectIME(String(step.dropFirst(4))); usleep(300_000); continue }
    if let k = named[step] { press(k); continue }
    for c in step { if let k = codes[c] { press(k) } }
}
