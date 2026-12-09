# Startup time and memory benchmark for Windows, the counterpart of bench-macos.swift.
#
#   cargo build --release --locked
#   powershell -ExecutionPolicy Bypass -File scripts\bench-windows.ps1 -Project C:\src\some-repo
#   powershell -ExecutionPolicy Bypass -File scripts\bench-windows.ps1 -Project C:\src\some-repo `
#       target\release\neruvik.exe "$env:LOCALAPPDATA\Programs\Microsoft VS Code\Code.exe"
#
# Each app is launched Runs + 1 times; the first (cold) run is dropped. Startup is the time from
# launch until a visible, titled top-level window of the app's process tree appears, so splash
# screens without a title do not count. Memory is the private working set (Task Manager's Memory
# column) summed over the process tree (helpers, language servers) after the settle delay. Close
# other instances first: editors that hand a launch over to a running instance exit at once and
# fail the run. Without -Project an editor may reopen its last session instead of an empty window.
[CmdletBinding(PositionalBinding = $false)]
param(
    [ValidateRange(1, 1000)] [int] $Runs = 10,
    [ValidateRange(0, 600)] [double] $Settle = 5,
    [string] $Project,
    [Parameter(ValueFromRemainingArguments)] [string[]] $Apps
)

$ErrorActionPreference = 'Stop'

if ($Project -and -not (Test-Path -LiteralPath $Project -PathType Container)) {
    [Console]::Error.WriteLine("error: project folder not found: $Project")
    exit 2
}
if (-not $Apps) { $Apps = @('target\release\neruvik.exe') }

Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;

public static class BenchNative {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct ProcessEntry {
        public uint dwSize, cntUsage, th32ProcessID;
        public IntPtr th32DefaultHeapID;
        public uint th32ModuleID, cntThreads, th32ParentProcessID;
        public int pcPriClassBase;
        public uint dwFlags;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)] public string szExeFile;
    }

    delegate bool EnumWindowsProc(IntPtr hwnd, IntPtr lParam);

    [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr CreateToolhelp32Snapshot(uint flags, uint pid);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern bool Process32FirstW(IntPtr snapshot, ref ProcessEntry entry);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern bool Process32NextW(IntPtr snapshot, ref ProcessEntry entry);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumWindowsProc callback, IntPtr lParam);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] static extern IntPtr GetWindow(IntPtr hwnd, uint cmd);
    [DllImport("user32.dll")] static extern int GetWindowTextLengthW(IntPtr hwnd);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);

    // Pids of root and all its descendants.
    public static List<int> Tree(int root) {
        var children = new Dictionary<int, List<int>>();
        IntPtr snapshot = CreateToolhelp32Snapshot(0x2, 0);
        try {
            var entry = new ProcessEntry { dwSize = (uint)Marshal.SizeOf(typeof(ProcessEntry)) };
            for (bool ok = Process32FirstW(snapshot, ref entry); ok; ok = Process32NextW(snapshot, ref entry)) {
                int parent = (int)entry.th32ParentProcessID, pid = (int)entry.th32ProcessID;
                if (pid == parent) continue;
                if (!children.ContainsKey(parent)) children[parent] = new List<int>();
                children[parent].Add(pid);
            }
        } finally {
            CloseHandle(snapshot);
        }
        var pids = new List<int> { root };
        for (int i = 0; i < pids.Count; i++) {
            List<int> next;
            if (children.TryGetValue(pids[i], out next)) pids.AddRange(next);
        }
        return pids;
    }

    // True when a visible, unowned, titled top-level window belongs to one of pids.
    public static bool HasWindow(List<int> pids) {
        var set = new HashSet<int>(pids);
        bool found = false;
        EnumWindows((hwnd, _) => {
            uint pid;
            GetWindowThreadProcessId(hwnd, out pid);
            if (set.Contains((int)pid) && IsWindowVisible(hwnd)
                && GetWindow(hwnd, 4) == IntPtr.Zero && GetWindowTextLengthW(hwnd) > 0) {
                found = true;
                return false;
            }
            return true;
        }, IntPtr.Zero);
        return found;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct MemoryCounters {
        public uint cb, PageFaultCount;
        public UIntPtr PeakWorkingSetSize, WorkingSetSize, QuotaPeakPagedPoolUsage, QuotaPagedPoolUsage,
            QuotaPeakNonPagedPoolUsage, QuotaNonPagedPoolUsage, PagefileUsage, PeakPagefileUsage,
            PrivateUsage, PrivateWorkingSetSize;
        public ulong SharedCommitUsage;
    }

    [DllImport("kernel32.dll")] static extern IntPtr OpenProcess(uint access, bool inherit, int pid);
    [DllImport("kernel32.dll")] static extern bool K32GetProcessMemoryInfo(IntPtr process, ref MemoryCounters counters, uint size);

    // Private working set in bytes (Task Manager's Memory column) summed over pids that are still
    // alive. Shared pages such as system DLLs are left out, so multi-process apps are not counted
    // several times over.
    public static long PrivateWorkingSet(List<int> pids) {
        long total = 0;
        foreach (int pid in pids) {
            IntPtr process = OpenProcess(0x1000, false, pid);
            if (process == IntPtr.Zero) continue;
            try {
                var counters = new MemoryCounters { cb = (uint)Marshal.SizeOf(typeof(MemoryCounters)) };
                if (K32GetProcessMemoryInfo(process, ref counters, counters.cb))
                    total += (long)counters.PrivateWorkingSetSize.ToUInt64();
            } finally {
                CloseHandle(process);
            }
        }
        return total;
    }
}
'@

function Stop-Tree([System.Collections.Generic.List[int]] $Pids) {
    # taskkill reports pids that already exited on stderr, which Windows PowerShell turns into errors.
    $ErrorActionPreference = 'SilentlyContinue'
    foreach ($id in $Pids) { & taskkill.exe /PID $id 2>&1 | Out-Null }
    Start-Sleep -Seconds 3
    foreach ($id in $Pids) {
        if (Get-Process -Id $id -ErrorAction SilentlyContinue) { & taskkill.exe /F /PID $id 2>&1 | Out-Null }
    }
}

# One launch: startup in ms and memory in MiB, or $null when the app gave no window or quit.
function Measure-Launch([string] $Exe) {
    $info = New-Object System.Diagnostics.ProcessStartInfo $Exe
    if ($Project) { $info.Arguments = '"' + $Project + '"' }
    $info.UseShellExecute = $false
    # Keep the apps' console output out of the report; nothing subscribes, so it is discarded.
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    $app = [System.Diagnostics.Process]::Start($info)
    $app.BeginOutputReadLine()
    $app.BeginErrorReadLine()
    while (-not [BenchNative]::HasWindow([BenchNative]::Tree($app.Id))) {
        if ($app.HasExited -or $clock.Elapsed.TotalSeconds -gt 60) {
            Stop-Tree ([BenchNative]::Tree($app.Id))
            return $null
        }
        Start-Sleep -Milliseconds 5
    }
    $startup = $clock.Elapsed.TotalMilliseconds
    Start-Sleep -Milliseconds ([int]($Settle * 1000))
    $tree = [BenchNative]::Tree($app.Id)
    $bytes = [BenchNative]::PrivateWorkingSet($tree)
    Stop-Tree $tree
    # An app that quit during the settle delay has no memory to report: drop the run.
    if ($app.HasExited -and $bytes -eq 0) { return $null }
    [pscustomobject]@{ Startup = $startup; MemoryMiB = $bytes / 1MB }
}

function Get-Median([double[]] $Values) {
    $sorted = $Values | Sort-Object
    $mid = [int][math]::Floor($sorted.Count / 2)
    if ($sorted.Count % 2 -eq 0) { ($sorted[$mid - 1] + $sorted[$mid]) / 2 } else { $sorted[$mid] }
}

$cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name.Trim()
$ram = [math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB)
$os = Get-CimInstance Win32_OperatingSystem
$projectText = if ($Project) { $Project } else { 'none' }
Write-Output "Machine: $cpu, $ram GB RAM, $($os.Caption) $($os.Version)"
Write-Output "Runs: $Runs after one cold run, settle $Settle s, project: $projectText"
Write-Output ''
Write-Output '| App | Startup median (min-max) | Memory median |'
Write-Output '|---|---|---|'
foreach ($app in $Apps) {
    $exe = (Resolve-Path -LiteralPath $app).Path
    $samples = @()
    for ($run = 0; $run -le $Runs; $run++) {
        $sample = Measure-Launch $exe
        if (-not $sample) {
            [Console]::Error.WriteLine("${app}: no window within 60 s or the app exited")
            exit 1
        }
        if ($run -gt 0) { $samples += $sample }
        Start-Sleep -Seconds 1
    }
    $startups = [double[]]($samples | ForEach-Object { $_.Startup })
    $stats = $startups | Measure-Object -Minimum -Maximum
    $name = [System.IO.Path]::GetFileNameWithoutExtension($exe)
    $memory = Get-Median ([double[]]($samples | ForEach-Object { $_.MemoryMiB }))
    Write-Output ([string]::Format([cultureinfo]::InvariantCulture, '| {0} | {1:F0} ms ({2:F0}-{3:F0}) | {4:F0} MiB |',
        $name, (Get-Median $startups), $stats.Minimum, $stats.Maximum, $memory))
}
