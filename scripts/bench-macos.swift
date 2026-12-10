#!/usr/bin/env swift
// Startup time and memory benchmark for macOS.
//
//   sh scripts/package-macos.sh
//   swift scripts/bench-macos.swift -p ~/projects/some-repo
//   swift scripts/bench-macos.swift -p ~/projects/some-repo target/Neruvik.app "/Applications/Visual Studio Code.app"
//
// Each app is launched runs + 1 times; the first (cold) run is dropped. Startup is the time from
// launch until the app's first on-screen window. Memory is the resident size summed over the app's
// process tree (helpers, language servers) after the settle delay. Close other instances first.
import CoreGraphics
import Foundation

struct Options {
    var runs = 10
    var settle = 5.0
    var project: String?
    var apps: [String] = []
}

struct Sample {
    let startup: Double
    let memoryMiB: Double
}

func fail(_ message: String, status: Int32 = 1) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(status)
}

func usage() -> Never {
    fail("""
        usage: swift scripts/bench-macos.swift [-n runs] [-s settle-seconds] [-p project-dir] [App.app ...]
        Default app: target/Neruvik.app (build it with sh scripts/package-macos.sh).
        """, status: 2)
}

func parseOptions() -> Options {
    var options = Options()
    var args = CommandLine.arguments.dropFirst().makeIterator()
    while let arg = args.next() {
        switch arg {
        case "-n":
            guard let value = args.next(), let runs = Int(value), runs > 0 else { usage() }
            options.runs = runs
        case "-s":
            guard let value = args.next(), let settle = Double(value), settle >= 0 else { usage() }
            options.settle = settle
        case "-p":
            guard let value = args.next() else { usage() }
            var isDirectory: ObjCBool = false
            guard FileManager.default.fileExists(atPath: value, isDirectory: &isDirectory),
                  isDirectory.boolValue else {
                fputs("error: project folder not found: \(value)\n", stderr)
                exit(2)
            }
            options.project = value
        case "-h", "--help":
            usage()
        default:
            options.apps.append(arg)
        }
    }
    if options.apps.isEmpty {
        options.apps = ["target/Neruvik.app"]
    }
    return options
}

func executable(of app: String) -> URL {
    guard let url = Bundle(path: app)?.executableURL else { fail("not an app bundle: \(app)") }
    return url
}

func hasWindow(_ pid: pid_t) -> Bool {
    let info = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID)
    guard let windows = info as? [[String: Any]] else { return false }
    return windows.contains { window in
        (window[kCGWindowOwnerPID as String] as? Int) == Int(pid)
            && (window[kCGWindowLayer as String] as? Int) == 0
    }
}

/// Resident size in KiB of `root` and all its descendants, with their pids.
func processTree(_ root: pid_t) -> (pids: [pid_t], residentKiB: Int) {
    let ps = Process()
    ps.executableURL = URL(fileURLWithPath: "/bin/ps")
    ps.arguments = ["-A", "-o", "pid=,ppid=,rss="]
    let pipe = Pipe()
    ps.standardOutput = pipe
    guard (try? ps.run()) != nil else { return ([root], 0) }
    let output = String(decoding: pipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
    ps.waitUntilExit()
    let rows = output.split(separator: "\n").compactMap { line -> (pid_t, pid_t, Int)? in
        let fields = line.split(separator: " ").compactMap { Int($0) }
        return fields.count == 3 ? (pid_t(fields[0]), pid_t(fields[1]), fields[2]) : nil
    }
    var pids: [pid_t] = [root]
    var index = 0
    while index < pids.count {
        let parent = pids[index]
        pids += rows.filter { $0.1 == parent }.map { $0.0 }
        index += 1
    }
    let resident = rows.filter { pids.contains($0.0) }.reduce(0) { $0 + $1.2 }
    return (pids, resident)
}

func stop(_ pids: [pid_t]) {
    pids.forEach { kill($0, SIGTERM) }
    Thread.sleep(forTimeInterval: 3)
    pids.filter { kill($0, 0) == 0 }.forEach { kill($0, SIGKILL) }
}

func measure(_ exe: URL, project: String?, settle: Double) -> Sample? {
    let app = Process()
    app.executableURL = exe
    app.arguments = project.map { [$0] } ?? []
    app.standardOutput = FileHandle.nullDevice
    app.standardError = FileHandle.nullDevice
    let start = Date()
    guard (try? app.run()) != nil else { return nil }
    while !hasWindow(app.processIdentifier) {
        if !app.isRunning || Date().timeIntervalSince(start) > 60 {
            stop(processTree(app.processIdentifier).pids)
            return nil
        }
        usleep(5_000)
    }
    let startup = Date().timeIntervalSince(start)
    Thread.sleep(forTimeInterval: settle)
    let tree = processTree(app.processIdentifier)
    // An app that quit during the settle delay has no memory to report: drop the run.
    guard app.isRunning, tree.residentKiB > 0 else {
        stop(tree.pids)
        return nil
    }
    stop(tree.pids)
    return Sample(startup: startup, memoryMiB: Double(tree.residentKiB) / 1024)
}

func median(_ values: [Double]) -> Double {
    let sorted = values.sorted()
    let mid = sorted.count / 2
    return sorted.count % 2 == 0 ? (sorted[mid - 1] + sorted[mid]) / 2 : sorted[mid]
}

func sysctl(_ name: String) -> String {
    var size = 0
    guard sysctlbyname(name, nil, &size, nil, 0) == 0 else { return "?" }
    var buffer = [CChar](repeating: 0, count: size)
    guard sysctlbyname(name, &buffer, &size, nil, 0) == 0 else { return "?" }
    return String(cString: buffer)
}

let options = parseOptions()
let system = ProcessInfo.processInfo
print("Machine: \(sysctl("hw.model")), \(sysctl("machdep.cpu.brand_string")), "
    + "\(system.physicalMemory >> 30) GB RAM, \(system.operatingSystemVersionString)")
print("Runs: \(options.runs) after one cold run, settle \(options.settle) s, project: \(options.project ?? "none")")
print("")
print("| App | Startup median (min-max) | Memory median |")
print("|---|---|---|")
for app in options.apps {
    let exe = executable(of: app)
    var samples: [Sample] = []
    for run in 0...options.runs {
        guard let sample = measure(exe, project: options.project, settle: options.settle) else {
            fail("\(app): no window within 60 s or the app exited")
        }
        if run > 0 { samples.append(sample) }
        Thread.sleep(forTimeInterval: 1)
    }
    let startups = samples.map { $0.startup * 1000 }
    let name = URL(fileURLWithPath: app).deletingPathExtension().lastPathComponent
    print(String(format: "| %@ | %.0f ms (%.0f-%.0f) | %.0f MiB |", name, median(startups),
                 startups.min() ?? 0, startups.max() ?? 0, median(samples.map { $0.memoryMiB })))
}
