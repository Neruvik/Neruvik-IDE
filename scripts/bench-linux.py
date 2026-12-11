#!/usr/bin/env python3
# Startup time and memory benchmark for Linux, the counterpart of bench-macos.swift.
#
#   sh scripts/package-linux.sh
#   python3 scripts/bench-linux.py -p ~/projects/some-repo
#   python3 scripts/bench-linux.py -p ~/projects/some-repo \
#       neruvik-0.1.2-x86_64.AppImage target/release/neruvik /usr/share/code/code
#
# Each app is launched runs + 1 times; the first (cold) run is dropped. Startup is the time from
# launch until a visible, titled window of the app's process tree appears; splash screens without a
# title or titled "splash" do not count. Memory is summed over the process tree (AppImage FUSE
# daemon, helpers, language servers) after the settle delay, as RSS (like the macOS benchmark;
# shared pages count once per process) and as PSS (shared pages are divided among the processes
# using them). Close other instances first: editors that hand a launch over to a running instance
# exit at once and fail the run. Flatpak and Snap apps are not supported.
# Keep the screen unlocked while it runs: a locked session does not show new windows.
#
# Windows are found through X11, because Wayland does not let a client see other clients' windows.
# In a Wayland session the apps therefore run under XWayland, not natively.
import argparse
import ctypes
import ctypes.util
import glob
import os
import platform
import shutil
import signal
import statistics
import subprocess
import sys
import time

PR_SET_CHILD_SUBREAPER = 36
IS_VIEWABLE = 2


def fail(message, status=1):
    print(message, file=sys.stderr)
    sys.exit(status)


class WindowAttributes(ctypes.Structure):
    _fields_ = [
        ("x", ctypes.c_int), ("y", ctypes.c_int),
        ("width", ctypes.c_int), ("height", ctypes.c_int),
        ("border_width", ctypes.c_int), ("depth", ctypes.c_int),
        ("visual", ctypes.c_void_p), ("root", ctypes.c_ulong),
        ("window_class", ctypes.c_int), ("bit_gravity", ctypes.c_int),
        ("win_gravity", ctypes.c_int), ("backing_store", ctypes.c_int),
        ("backing_planes", ctypes.c_ulong), ("backing_pixel", ctypes.c_ulong),
        ("save_under", ctypes.c_int), ("colormap", ctypes.c_ulong),
        ("map_installed", ctypes.c_int), ("map_state", ctypes.c_int),
        ("all_event_masks", ctypes.c_long), ("your_event_mask", ctypes.c_long),
        ("do_not_propagate_mask", ctypes.c_long), ("override_redirect", ctypes.c_int),
        ("screen", ctypes.c_void_p),
    ]


class X11:
    """The window manager's list of top-level windows, read through libX11."""

    def __init__(self):
        lib = ctypes.CDLL(ctypes.util.find_library("X11") or "libX11.so.6")
        ulong, pointer = ctypes.c_ulong, ctypes.POINTER
        lib.XOpenDisplay.restype = ctypes.c_void_p
        lib.XOpenDisplay.argtypes = [ctypes.c_char_p]
        lib.XDefaultRootWindow.restype = ulong
        lib.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
        lib.XInternAtom.restype = ulong
        lib.XInternAtom.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_int]
        lib.XGetWindowProperty.argtypes = [
            ctypes.c_void_p, ulong, ulong, ctypes.c_long, ctypes.c_long, ctypes.c_int, ulong,
            pointer(ulong), pointer(ctypes.c_int), pointer(ulong), pointer(ulong),
            pointer(ctypes.c_void_p),
        ]
        lib.XGetWindowAttributes.argtypes = [ctypes.c_void_p, ulong, pointer(WindowAttributes)]
        lib.XFree.argtypes = [ctypes.c_void_p]
        # A window can close between listing and querying it; the default handler would exit.
        handler = ctypes.CFUNCTYPE(ctypes.c_int, ctypes.c_void_p, ctypes.c_void_p)
        self.ignore_errors = handler(lambda _display, _event: 0)
        lib.XSetErrorHandler.argtypes = [handler]
        lib.XSetErrorHandler(self.ignore_errors)
        self.lib = lib
        self.display = lib.XOpenDisplay(None)
        if not self.display:
            fail("no X display: run this in a desktop session (X11, or Wayland with XWayland)")
        self.root = lib.XDefaultRootWindow(self.display)

    def property(self, window, name):
        """The property as a list of ints (format 32) or bytes (format 8), empty when missing."""
        atom = self.lib.XInternAtom(self.display, name, False)
        kind, count, rest = ctypes.c_ulong(), ctypes.c_ulong(), ctypes.c_ulong()
        width = ctypes.c_int()
        data = ctypes.c_void_p()
        status = self.lib.XGetWindowProperty(
            self.display, window, atom, 0, 4096, False, 0, ctypes.byref(kind),
            ctypes.byref(width), ctypes.byref(count), ctypes.byref(rest), ctypes.byref(data))
        if status != 0 or not data:
            return []
        try:
            if width.value == 32:
                return ctypes.cast(data, ctypes.POINTER(ctypes.c_ulong))[:count.value]
            return ctypes.string_at(data, count.value) if width.value == 8 else []
        finally:
            self.lib.XFree(data)

    def has_window(self, pids):
        """True when a viewable, titled top-level window belongs to one of pids."""
        for window in self.property(self.root, b"_NET_CLIENT_LIST"):
            owner = self.property(window, b"_NET_WM_PID")
            if not owner or owner[0] not in pids:
                continue
            attributes = WindowAttributes()
            if not self.lib.XGetWindowAttributes(self.display, window, ctypes.byref(attributes)):
                continue
            title = self.property(window, b"_NET_WM_NAME") or self.property(window, b"WM_NAME")
            # JetBrains IDEs title their splash screen "splash" and a loading window " ".
            if attributes.map_state == IS_VIEWABLE and bytes(title).strip() not in (b"", b"splash"):
                return True
        return False


def process_tree():
    """Pids of all live descendants of this script, which is the launched app's process tree.

    The script is a child subreaper, so processes that outlive their parent (a daemonized FUSE
    mount, an editor that forks and exits its launcher) are reparented to it and stay in the tree.
    """
    try:
        while os.waitpid(-1, os.WNOHANG)[0]:
            pass
    except ChildProcessError:
        pass
    children = {}
    for entry in os.listdir("/proc"):
        if not entry.isdigit():
            continue
        try:
            with open(f"/proc/{entry}/stat", "rb") as stat:
                # The command name may contain spaces and parentheses; fields follow the last one.
                fields = stat.read().rpartition(b")")[2].split()
        except OSError:
            continue
        if fields[0] != b"Z":
            children.setdefault(int(fields[1]), []).append(int(entry))
    pids = [os.getpid()]
    for parent in pids:
        pids += children.get(parent, [])
    return set(pids[1:])


def memory_kib(pids):
    """Summed RSS and PSS in KiB, and how many processes did not let us read theirs."""
    rss, pss, unreadable = 0, 0, 0
    for pid in pids:
        try:
            with open(f"/proc/{pid}/smaps_rollup") as rollup:
                for line in rollup:
                    if line.startswith("Rss:"):
                        rss += int(line.split()[1])
                    elif line.startswith("Pss:"):
                        pss += int(line.split()[1])
        except PermissionError:
            unreadable += 1
        except OSError:
            pass  # Exited since it was listed.
    return rss, pss, unreadable


def send(pids, signum):
    for pid in pids:
        try:
            os.kill(pid, signum)
        except (ProcessLookupError, PermissionError):
            pass


def stop():
    # An interrupt in the middle would leave the app running, so deliver it after the cleanup.
    mask = signal.pthread_sigmask(signal.SIG_BLOCK, {signal.SIGINT, signal.SIGTERM})
    try:
        send(process_tree(), signal.SIGTERM)
        time.sleep(3)
        deadline = time.monotonic() + 10
        while (left := process_tree()) and time.monotonic() < deadline:
            send(left, signal.SIGKILL)
            time.sleep(0.05)
        if left:
            fail(f"error: processes {sorted(left)} survived SIGKILL")
    finally:
        signal.pthread_sigmask(signal.SIG_SETMASK, mask)


def launch_environment():
    env = dict(os.environ)
    # An AppImage would unpack itself on every launch instead of mounting.
    for name in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET", "APPIMAGE_EXTRACT_AND_RUN"):
        env.pop(name, None)
    env.update(XDG_SESSION_TYPE="x11", GDK_BACKEND="x11", QT_QPA_PLATFORM="xcb")
    return env


def measure(x11, exe, project, settle):
    """One launch: (startup ms, RSS MiB, PSS MiB), or None when the app gave no window or quit."""
    start = time.monotonic()
    try:
        subprocess.Popen(
            [exe] + ([project] if project else []), env=launch_environment(),
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            start_new_session=True)
        empty_since = None
        while True:
            pids = process_tree()
            if x11.has_window(pids):
                break
            now = time.monotonic()
            # One scan can miss a launcher handing over to its child, so only a tree that stays
            # empty means the app exited.
            empty_since = None if pids else empty_since or now
            if (empty_since and now - empty_since > 1) or now - start > 60:
                return None
            time.sleep(0.005)
        startup = (time.monotonic() - start) * 1000
        time.sleep(settle)
        pids = process_tree()
        # An app that quit during the settle delay has no memory to report: drop the run.
        if not x11.has_window(pids):
            return None
        rss, pss, unreadable = memory_kib(pids)
        if unreadable:
            print(f"warning: memory of {unreadable} process(es) could not be read", file=sys.stderr)
        return startup, rss / 1024, pss / 1024
    finally:
        stop()


def machine():
    cpu = platform.machine()
    with open("/proc/cpuinfo") as info:
        for line in info:
            if line.startswith("model name"):
                cpu = line.partition(":")[2].strip()
                break
    with open("/proc/meminfo") as info:
        ram = round(int(info.readline().split()[1]) / 1024 / 1024)
    try:
        system = platform.freedesktop_os_release()["PRETTY_NAME"]
    except (OSError, KeyError):
        system = "Linux"
    session = os.environ.get("XDG_SESSION_TYPE", "unknown")
    desktop = os.environ.get("XDG_CURRENT_DESKTOP", "unknown desktop")
    through = "XWayland" if session == "wayland" else "X11"
    return (f"{cpu}, {ram} GB RAM, {system}, kernel {platform.release()}, "
            f"{desktop} {session} session, windows through {through}")


def default_app():
    built = glob.glob(f"neruvik-*-{platform.machine()}.AppImage")
    if not built:
        fail("no neruvik-*.AppImage here: build it with sh scripts/package-linux.sh")
    return max(built, key=os.path.getmtime)


def executable(app):
    # A bare file name means the file here; anything else may be a command on PATH.
    path = os.path.abspath(app) if os.path.isfile(app) else shutil.which(app)
    if not path or not os.access(path, os.X_OK):
        fail(f"not an executable file: {app}")
    return path


def parse_options():
    parser = argparse.ArgumentParser(
        description="Startup time and memory benchmark for Linux.",
        epilog="Default app: the newest neruvik-*.AppImage in the current folder "
               "(build it with sh scripts/package-linux.sh).")
    parser.add_argument("-n", dest="runs", type=int, default=10, help="measured runs (default 10)")
    parser.add_argument("-s", dest="settle", type=float, default=5,
                        help="seconds from first window to the memory sample (default 5)")
    parser.add_argument("-p", dest="project", help="project folder passed to each app")
    parser.add_argument("apps", nargs="*", help="AppImages, executables or commands on PATH")
    options = parser.parse_args()
    if options.runs < 1 or not options.settle >= 0:
        parser.error("-n must be at least 1 and -s must not be negative")
    if options.project is not None and not os.path.isdir(options.project):
        fail(f"error: project folder not found: {options.project}", 2)
    return options


def main():
    options = parse_options()
    apps = [(app, executable(app)) for app in options.apps or [default_app()]]
    x11 = X11()
    ctypes.CDLL(None, use_errno=True).prctl(PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0)
    # Ctrl-C and kill unwind through measure(), which stops the app it launched.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))

    print(f"Machine: {machine()}")
    print(f"Runs: {options.runs} after one cold run, settle {options.settle:g} s, "
          f"project: {options.project or 'none'}")
    print()
    print("| App | Startup median (min-max) | Memory median (RSS) | Memory median (PSS) |")
    print("|---|---|---|---|")
    for app, exe in apps:
        samples = []
        for run in range(options.runs + 1):
            sample = measure(x11, exe, options.project, options.settle)
            if not sample:
                fail(f"{app}: no window within 60 s or the app exited (is the screen locked?)")
            if run > 0:
                samples.append(sample)
            time.sleep(1)
        startups, rss, pss = zip(*samples)
        name = os.path.basename(app).removesuffix(".AppImage")
        print(f"| {name} | {statistics.median(startups):.0f} ms "
              f"({min(startups):.0f}-{max(startups):.0f}) | {statistics.median(rss):.0f} MiB | "
              f"{statistics.median(pss):.0f} MiB |",
              flush=True)


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        sys.exit(130)
