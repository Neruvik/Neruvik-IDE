#!/usr/bin/env python3
# Time until a Markdown file is on screen, and the memory it takes, in the real window of Neruvik,
# VS Code or PhpStorm.
#
#   cargo build --release --locked
#   python3 scripts/bench-markdown-linux.py
#   python3 scripts/bench-markdown-linux.py -n 10 -s 64
#   python3 scripts/bench-markdown-linux.py -n 10 -f docs/user-guide.md target/release/neruvik
#   python3 scripts/bench-markdown-linux.py -e vscode code
#   python3 scripts/bench-markdown-linux.py -e phpstorm \
#       --license ~/.config/JetBrains/PhpStorm2026.3/phpstorm.key \
#       ~/.local/share/JetBrains/Toolbox/apps/phpstorm/bin/phpstorm
#
# Each run starts the app on a small project with no open tabs, opens the document from the file
# search and switches to its preview. The time runs from the press of the key, or the release of
# the button, until the editor's area shows what it shows once it has stopped changing. The text can
# be read before that where an editor adds its colors later, so that time is told too. Memory is
# the PSS of the app's process tree, as in bench-linux.py, three seconds after the content stopped
# changing. Between runs the app keeps its settings and caches, but forgets its open tabs.
#
# The other editors get a new profile without added extensions, with a caret that does not blink
# and without their welcome pages. PhpStorm is told to show the text alone at first, as the others
# do, and not the text beside the preview; it needs the file with your license, which is copied into the
# session and deleted with it.
#
# The app runs in a virtual KWin session of its own, with its own home folder, so the person's
# settings and screen are left alone and the screen may be locked. It needs kwin_wayland, Xwayland,
# dbus-run-session and libXtst. The places clicked and watched are those of the default layouts in a
# window of 1920 x 1080: a change of a layout has to be followed here.
import argparse
import ctypes
import importlib.util
import json
import os
import shlex
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
from collections import Counter

HERE = os.path.dirname(os.path.abspath(__file__))
INSIDE = "NERUVIK_BENCH_SESSION"  # Set for the copy of this script that runs in the session.
SCREEN = (1920, 1080)
NAME = "sample.md"
QUIET = 1.5  # Seconds without a change after which the content counts as final.
LIMIT = 20  # Seconds after which a run fails.
SAME = 0.02  # The share of the changed bytes that may still differ from the final content.
# A session bus that starts no services: the document portal would mount a folder in the home of
# the session, which then could not be removed.
BUS = """<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"""
WORDS = ("editor project window buffer syntax render memory thread server commit branch request "
         "table column index query layout parser token module cursor scroll panel schema").split()


def load_bench_linux():
    """The window list, process tree and memory functions of bench-linux.py."""
    spec = importlib.util.spec_from_file_location("bench_linux", f"{HERE}/bench-linux.py")
    module = importlib.util.module_from_spec(spec)
    # No __pycache__ in the repository.
    sys.dont_write_bytecode = True
    spec.loader.exec_module(module)
    return module


bench = load_bench_linux()


def document(size):
    """The mixed document of src/timing.rs, byte for byte, so that both measure the same."""
    state = 42

    def words(count):
        nonlocal state
        picked = []
        for _ in range(count):
            state = (state * 6364136223846793005 + 1442695040888963407) % 2**64
            picked.append(WORDS[(state >> 33) % len(WORDS)])
        return " ".join(picked)

    def section(index):
        part = f"## Section {index}: {words(4)}\n\n"
        for _ in range(2):
            part += (f"{words(18)} **{words(3)}** and *{words(2)}* with `{words(1)}_{index}()`. "
                     f"See [{words(2)}](https://example.com/{index}). {words(22)}.\n\n")
        part += "".join(f"- {words(8)}\n" for _ in range(4)) + "\n"
        if index % 3 == 0:
            part += "| Name | Value | Notes |\n|---|---:|---|\n"
            for row in range(6):
                name, notes = words(1), words(5)
                part += f"| {name} | {row * index} | {notes} |\n"
            part += "\n"
        elif index % 3 == 1:
            part += (f"```rust\nfn section_{index}(input: &str) -> usize {{\n    // {words(6)}\n"
                     "    let total = input.lines().map(str::len).sum();\n"
                     "    println!(\"{total}\");\n    total\n}\n```\n\n")
        return part

    text, index = "# Large document\n\n", 1
    while len(text) + len(part := section(index)) <= size:
        text += part
        index += 1
    while len(text) < size:
        text += words(1) + " "
    return text + "\n"


class XImage(ctypes.Structure):
    _fields_ = [
        ("width", ctypes.c_int), ("height", ctypes.c_int), ("xoffset", ctypes.c_int),
        ("format", ctypes.c_int), ("data", ctypes.c_void_p), ("byte_order", ctypes.c_int),
        ("bitmap_unit", ctypes.c_int), ("bitmap_bit_order", ctypes.c_int),
        ("bitmap_pad", ctypes.c_int), ("depth", ctypes.c_int), ("bytes_per_line", ctypes.c_int),
        ("bits_per_pixel", ctypes.c_int), ("red_mask", ctypes.c_ulong),
        ("green_mask", ctypes.c_ulong), ("blue_mask", ctypes.c_ulong),
        ("obdata", ctypes.c_void_p), ("create_image", ctypes.c_void_p),
        ("destroy_image", ctypes.CFUNCTYPE(ctypes.c_int, ctypes.c_void_p)),
    ]


class ClientMessage(ctypes.Structure):
    _fields_ = [
        ("type", ctypes.c_int), ("serial", ctypes.c_ulong), ("send_event", ctypes.c_int),
        ("display", ctypes.c_void_p), ("window", ctypes.c_ulong),
        ("message_type", ctypes.c_ulong), ("format", ctypes.c_int), ("data", ctypes.c_long * 5),
        ("padding", ctypes.c_long * 24),  # An XEvent is larger than this one kind of it.
    ]


class Screen(bench.X11):
    """The X display, with input and pictures of a window."""

    def __init__(self):
        super().__init__()
        ulong, pointer, integer = ctypes.c_ulong, ctypes.c_void_p, ctypes.c_int
        self.test = ctypes.CDLL("libXtst.so.6")
        self.lib.XGetImage.restype = ctypes.POINTER(XImage)
        self.lib.XGetImage.argtypes = [
            pointer, ulong, integer, integer, ctypes.c_uint, ctypes.c_uint, ulong, integer]
        self.lib.XStringToKeysym.restype = ulong
        self.lib.XStringToKeysym.argtypes = [ctypes.c_char_p]
        self.lib.XKeysymToKeycode.restype = ctypes.c_ubyte
        self.lib.XKeysymToKeycode.argtypes = [pointer, ulong]
        self.lib.XSync.argtypes = [pointer, integer]
        self.lib.XSendEvent.argtypes = [pointer, ulong, integer, ctypes.c_long, pointer]
        self.test.XTestFakeKeyEvent.argtypes = [pointer, ctypes.c_uint, integer, ulong]
        self.test.XTestFakeButtonEvent.argtypes = [pointer, ctypes.c_uint, integer, ulong]
        self.test.XTestFakeMotionEvent.argtypes = [pointer, integer, integer, integer, ulong]

    def window(self, pids):
        """The visible window of the processes, or None."""
        for window in self.property(self.root, b"_NET_CLIENT_LIST"):
            owner = self.property(window, b"_NET_WM_PID")
            if owner and owner[0] in pids:
                attributes = bench.WindowAttributes()
                found = self.lib.XGetWindowAttributes(
                    self.display, window, ctypes.byref(attributes))
                if found and attributes.map_state == bench.IS_VIEWABLE:
                    return window, (attributes.width, attributes.height)
        return None

    def maximize(self, window):
        def atom(name):
            return self.lib.XInternAtom(self.display, name, False)

        message = ClientMessage(
            type=33, window=window, message_type=atom(b"_NET_WM_STATE"), format=32)
        message.data[:4] = [1, atom(b"_NET_WM_STATE_MAXIMIZED_VERT"),
                            atom(b"_NET_WM_STATE_MAXIMIZED_HORZ"), 2]
        self.lib.XSendEvent(
            self.display, self.root, False, 1 << 20 | 1 << 19, ctypes.byref(message))
        self.lib.XSync(self.display, False)

    def key(self, name, down):
        code = self.lib.XKeysymToKeycode(self.display, self.lib.XStringToKeysym(name.encode()))
        self.test.XTestFakeKeyEvent(self.display, code, down, 0)
        self.lib.XSync(self.display, False)

    def press(self, *names):
        for name in names:
            self.key(name, True)
        time.sleep(0.02)
        for name in reversed(names):
            self.key(name, False)
        time.sleep(0.02)

    def chord(self, *names):
        """What holds the keys down, the last one at the end, and what lets them go."""
        def down():
            for name in names:
                self.key(name, True)

        def release():
            for name in reversed(names):
                self.key(name, False)

        return down, release

    def point(self, place):
        self.test.XTestFakeMotionEvent(self.display, -1, *place, 0)
        self.lib.XSync(self.display, False)

    def button(self, down):
        self.test.XTestFakeButtonEvent(self.display, 1, down, 0)
        self.lib.XSync(self.display, False)

    def picture(self, window, area):
        left, top, right, bottom = area
        image = self.lib.XGetImage(
            self.display, window, left, top, right - left, bottom - top, 0xFFFFFFFF, 2)
        if not image:
            raise RuntimeError("the window could not be read")
        content = image.contents
        data = ctypes.string_at(content.data, content.bytes_per_line * content.height)
        content.destroy_image(ctypes.cast(image, ctypes.c_void_p))
        return data


def difference(one, other):
    """How many of a sample of the pixels differ."""
    # Every 13th pixel keeps this fast without numpy; 13 does not divide the width.
    step = 4 * 13
    return sum(one[at:at + 3] != other[at:at + 3] for at in range(0, len(one), step))


def ink(picture):
    """Which of the same sample of the pixels stand out from the background, in any color."""
    bright = [sum(picture[at:at + 3]) for at in range(0, len(picture), 4 * 13)]
    background = Counter(bright).most_common(1)[0][0]
    return [abs(pixel - background) > 180 for pixel in bright]


def time_to_content(screen, window, area, act, after=lambda: None):
    """Milliseconds from `act` until the watched area is as it is once it stops changing, and
    until half of its letters are in their place, in whatever color.

    `after` runs once, shortly after `act`: a key that stays down would repeat.
    """
    before = screen.picture(window, area)
    pictures = [(0.0, before)]
    start = last = time.monotonic()
    act()
    pending = True
    while True:
        picture = screen.picture(window, area)
        now = time.monotonic()
        if pending and now - start > 0.03:
            after()
            pending = False
        if picture != pictures[-1][1]:
            pictures.append((now - start, picture))
            last = now
        if now - last > QUIET and now - start > 2 * QUIET:
            break
        if now - start > LIMIT:
            raise RuntimeError(f"the content still changes after {LIMIT} s")
    final = pictures[-1][1]
    changed = difference(before, final)
    if changed < 500:
        raise RuntimeError("the content did not appear: is the layout of the window another one?")
    letters = ink(final)

    def first(is_there):
        return next(elapsed * 1000 for elapsed, picture in pictures[1:] if is_there(picture))

    def readable(picture):
        both = sum(there and wanted for there, wanted in zip(ink(picture), letters))
        return both >= sum(letters) / 2

    return first(lambda picture: difference(picture, final) <= SAME * changed), first(readable)


def memory():
    return bench.memory_kib(bench.process_tree())[1] / 1024


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as file:
        file.write(text)


class Neruvik:
    area = (410, 150, 1440, 790)  # Left, top, right, bottom of what is watched.
    settle = 2  # Seconds from the window until the app is at rest.
    search = ("Control_L", "p")
    default = f"{HERE}/../target/release/neruvik"

    def __init__(self, app, home):
        self.app, self.home = app, home

    def prepare(self, options):
        """Sets up the profile, once for all runs."""

    def forget_tabs(self, project):
        shutil.rmtree(os.path.join(project, ".neruvik"), ignore_errors=True)

    def command(self, project):
        return [self.app, project], {}

    def preview(self, screen):
        """Moves to the preview button. Returns what presses it, and what follows."""
        screen.point((1357, 113))
        time.sleep(0.3)
        # A click counts when the button goes up.
        screen.button(True)
        time.sleep(0.05)
        return lambda: screen.button(False), lambda: None

    def finish(self, screen):
        """What to do before the app is stopped."""


class VsCode(Neruvik):
    area = (400, 110, 1700, 1040)
    settle = 6
    default = "code"

    def prepare(self, options):
        write(f"{self.home}/code/User/settings.json", json.dumps({
            "editor.cursorBlinking": "solid",
            "security.workspace.trust.enabled": False,
            "telemetry.telemetryLevel": "off",
            "update.mode": "none",
            "workbench.secondarySideBar.defaultVisibility": "hidden",
            "workbench.startupEditor": "none",
        }))

    def forget_tabs(self, project):
        for name in ("User/workspaceStorage", "Backups"):
            shutil.rmtree(f"{self.home}/code/{name}", ignore_errors=True)

    def command(self, project):
        return [self.app, "--ozone-platform=x11", "--skip-welcome",
                "--user-data-dir", f"{self.home}/code",
                "--extensions-dir", f"{self.home}/extensions", project], {}

    def preview(self, screen):
        return screen.chord("Control_L", "Shift_L", "v")


class PhpStorm(Neruvik):
    area = (510, 70, 1500, 900)
    settle = 12
    search = ("Control_L", "Shift_L", "n")
    default = "phpstorm"

    def __init__(self, app, home):
        super().__init__(app, home)
        product = os.path.join(os.path.dirname(os.path.realpath(app)), "../product-info.json")
        if not os.path.isfile(product):
            bench.fail("error: pass the path of bin/phpstorm in PhpStorm's own folder", 2)
        with open(product, encoding="utf-8") as info:
            folder = json.load(info)["dataDirectoryName"]
        self.config = f"{home}/.config/JetBrains/{folder}"

    def prepare(self, options):
        config = self.config
        write(f"{config}/options/editor.xml",
              '<application><component name="EditorSettings">'
              '<option name="IS_CARET_BLINKING" value="false" /></component></application>')
        write(f"{config}/options/linux/keymap.xml",
              '<application><component name="KeymapManager"><active_keymap name="Bench" />'
              '</component></application>')
        # The two layouts have no keys of their own.
        write(f"{config}/keymaps/Bench.xml",
              '<keymap version="1" name="Bench" parent="$default">'
              '<action id="TextEditorWithPreview.Layout.EditorOnly">'
              '<keyboard-shortcut first-keystroke="ctrl alt shift E" /></action>'
              '<action id="TextEditorWithPreview.Layout.PreviewOnly">'
              '<keyboard-shortcut first-keystroke="ctrl alt shift P" /></action></keymap>')
        write(f"{self.home}/vmoptions", "\n".join((
            f"-Duser.home={self.home}", "-Dawt.toolkit.name=XToolkit", "-Dnosplash=true",
            "-Didea.trust.all.projects=true", "-Djb.consents.confirmation.enabled=false",
            "-Djb.privacy.policy.text=<!--999.999-->",
            "-Dide.show.tips.on.startup.default.value=false", "")))
        if options.license:
            shutil.copyfile(options.license, f"{config}/phpstorm.key")
            os.chmod(f"{config}/phpstorm.key", 0o600)

    def forget_tabs(self, project):
        write(f"{project}/.idea/workspace.xml",
              '<project version="4"><component name="ProjectId" id="bench" /></project>')
        write(f"{self.config}/workspace/bench.xml", '<project version="4"></project>')

    def command(self, project):
        return [self.app, project], {"PHPSTORM_VM_OPTIONS": f"{self.home}/vmoptions"}

    def preview(self, screen):
        return screen.chord("Control_L", "Alt_L", "Shift_L", "p")

    def finish(self, screen):
        # It opens a new file as text beside the preview, but a known one in the layout it had. The
        # run that is dropped sets that for the others, and has the news of the version shown.
        for keys in (("Control_L", "Alt_L", "Shift_L", "e"), ("Control_L", "s")):
            screen.press(*keys)
            time.sleep(2)


EDITORS = {"neruvik": Neruvik, "vscode": VsCode, "phpstorm": PhpStorm}


def open_tabs(project):
    """Whether the project remembers a tab, which would make opening the file a mere switch."""
    session = os.path.join(project, ".neruvik", "session.json")
    if not os.path.exists(session):
        return False
    with open(session, encoding="utf-8") as saved:
        return NAME in saved.read()


NAMES = ("Text can be read, ms", "Text with its colors, ms", "Preview, ms", "PSS before, MiB",
         "PSS with the text, MiB", "PSS with the preview, MiB")


def measure(screen, editor, project, keep_session):
    """One launch: the times and the sizes that `NAMES` tells."""
    if not keep_session:
        editor.forget_tabs(project)
    if open_tabs(project):
        raise RuntimeError(f"{NAME} is already open in the project")
    command, extra = editor.command(project)
    try:
        subprocess.Popen(
            command, env=bench.launch_environment() | extra, stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        deadline = time.monotonic() + LIMIT
        while not screen.window(bench.process_tree()):
            if time.monotonic() > deadline:
                raise RuntimeError("no window")
            time.sleep(0.02)
        time.sleep(editor.settle)
        window = screen.window(bench.process_tree())[0]
        screen.maximize(window)
        time.sleep(2)
        size = screen.window(bench.process_tree())[1]
        if size != SCREEN:
            raise RuntimeError(f"the window is {size}, not {SCREEN}")
        sizes = [memory()]
        screen.press(*editor.search)
        time.sleep(0.5)
        for letter in NAME:
            screen.press({".": "period"}.get(letter, letter))
        time.sleep(1)
        opened, readable = time_to_content(screen, window, editor.area, *screen.chord("Return"))
        time.sleep(QUIET)
        sizes.append(memory())
        rendered, _ = time_to_content(screen, window, editor.area, *editor.preview(screen))
        time.sleep(QUIET)
        sizes.append(memory())
        editor.finish(screen)
        return readable, opened, rendered, *sizes
    finally:
        bench.stop()


def run_inside(options):
    ctypes.CDLL(None, use_errno=True).prctl(bench.PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0)
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    screen = Screen()
    home = os.environ["HOME"]
    project = os.path.join(home, "project")
    editor = EDITORS[options.editor](options.app, home)
    print(f"Machine: {bench.machine()}")
    print(f"Document: {os.path.getsize(os.path.join(project, NAME))} bytes, "
          f"{options.runs} runs after one that is dropped\n")
    runs = [measure(screen, editor, project, options.keep_session)
            for _ in range(options.runs + 1)][1:]
    print("| What | Median (min-max) |\n|---|---:|")
    for name, values in zip(NAMES, zip(*runs)):
        print(f"| {name} | {statistics.median(values):.0f} "
              f"({min(values):.0f}-{max(values):.0f}) |")


def end_group(session):
    """Ends the session with all of its processes: one that lives on would write to its home."""
    deadline = time.monotonic() + 10
    signum = signal.SIGTERM
    while time.monotonic() < deadline + 5:
        session.poll()
        try:
            os.killpg(session.pid, signum)
        except ProcessLookupError:
            return
        time.sleep(0.1)
        signum = 0 if time.monotonic() < deadline else signal.SIGKILL
    bench.fail("error: the KWin session did not end")


def run_session(options):
    """Starts this script again in a KWin session of its own."""
    for tool in ("kwin_wayland", "Xwayland", "dbus-run-session"):
        if not shutil.which(tool):
            bench.fail(f"{tool} is needed and was not found")
    with tempfile.TemporaryDirectory(prefix="neruvik-bench-") as home:
        for folder in ("run", ".config", "project"):
            os.mkdir(os.path.join(home, folder), 0o700)
        # KWin would ask the person before it lets a program press keys.
        with open(os.path.join(home, ".config", "kwinrc"), "w", encoding="utf-8") as settings:
            settings.write("[Xwayland]\nXwaylandEisNoPrompt=true\n")
        bus = os.path.join(home, "bus.conf")
        with open(bus, "w", encoding="utf-8") as settings:
            settings.write(BUS)
        sample = os.path.join(home, "project", NAME)
        if options.file:
            shutil.copyfile(options.file, sample)
        else:
            with open(sample, "w", encoding="utf-8") as text:
                text.write(document(options.size * 1024))
        if options.keep_session:
            os.mkdir(os.path.join(home, "project", ".neruvik"))
            session = os.path.join(home, "project", ".neruvik", "session.json")
            with open(session, "w", encoding="utf-8") as saved:
                saved.write(f'{{"tabs": ["{NAME}"], "active": "{NAME}"}}')
        EDITORS[options.editor](options.app, home).prepare(options)
        env = {name: value for name, value in os.environ.items()
               if name not in ("DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "NERUVIK_CONFIG_DIR")}
        env.update(HOME=home, XDG_RUNTIME_DIR=f"{home}/run", XDG_CONFIG_HOME=f"{home}/.config",
                   XDG_DATA_HOME=f"{home}/.local/share", XDG_CACHE_HOME=f"{home}/.cache")
        env[INSIDE] = "1"
        output, status = os.path.join(home, "output"), os.path.join(home, "status")
        inner = os.path.join(home, "inner.sh")
        arguments = [sys.executable, os.path.abspath(__file__), "-n", str(options.runs),
                     "-e", options.editor]
        arguments += ["--keep-session"] if options.keep_session else []
        with open(inner, "w", encoding="utf-8") as script:
            command = shlex.join([*arguments, options.app])
            script.write(f"#!/bin/sh\n{command} >{shlex.quote(output)} 2>&1\n"
                         f"echo $? >{shlex.quote(status)}\n")
        os.chmod(inner, 0o700)
        width, height = map(str, SCREEN)
        session = subprocess.Popen(
            ["dbus-run-session", f"--config-file={bus}", "--", "kwin_wayland", "--virtual",
             "--width", width, "--height", height, "--xwayland", "--no-lockscreen",
             "--no-global-shortcuts", "--socket", "wayland-bench", "--exit-with-session", inner],
            env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL, start_new_session=True)
        try:
            while session.poll() is None and not os.path.exists(status):
                time.sleep(0.2)
        finally:
            end_group(session)
        if os.path.exists(output):
            with open(output, encoding="utf-8") as text:
                print(text.read(), end="")
        if not os.path.exists(status):
            bench.fail("the KWin session ended early")
        with open(status, encoding="utf-8") as code:
            sys.exit(int(code.read()))


def main():
    parser = argparse.ArgumentParser(
        description="Time and memory to show a Markdown file in an editor's window (KWin only).")
    parser.add_argument("-e", dest="editor", choices=EDITORS, default="neruvik",
                        help="which editor the app is (default neruvik)")
    parser.add_argument("-n", dest="runs", type=int, default=5, help="measured runs (default 5)")
    parser.add_argument("-f", dest="file", help="the document (default: one of its own)")
    parser.add_argument("-s", dest="size", type=int, default=500,
                        help="KiB of the script's own document (default 500)")
    parser.add_argument("--keep-session", action="store_true",
                        help="start with the file open, to check that such a run is refused")
    parser.add_argument("--license", help="the phpstorm.key of your PhpStorm settings")
    parser.add_argument("app", nargs="?", help="default: target/release/neruvik, code or phpstorm")
    options = parser.parse_args()
    if options.runs < 1:
        parser.error("-n must be at least 1")
    if not 1 <= options.size <= 512:
        parser.error("-s must be from 1 to 512, as larger files open in another view")
    if os.environ.get(INSIDE):
        try:
            run_inside(options)
        except RuntimeError as error:
            bench.fail(f"error: {error}")
        return
    options.app = bench.executable(options.app or EDITORS[options.editor].default)
    if options.license and not os.path.isfile(options.license):
        bench.fail(f"error: no such file: {options.license}", 2)
    if options.file and not os.path.isfile(options.file):
        bench.fail(f"error: no such file: {options.file}", 2)
    run_session(options)


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        sys.exit(130)
