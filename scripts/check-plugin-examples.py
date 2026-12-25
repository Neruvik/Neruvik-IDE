"""Exercise the SDK examples over the native wire protocol."""
import argparse
import io
import json
from pathlib import Path
import subprocess
import sys


def frame(message):
    body = json.dumps(message, ensure_ascii=False).encode("utf-8")
    return f"Content-Length: {len(body)}\r\n\r\n".encode() + body


def call(request_id, method, params=None):
    message = {"jsonrpc": "2.0", "method": method}
    if request_id is not None:
        message["id"] = request_id
    if params is not None:
        message["params"] = params
    return frame(message)


def replies(output):
    stream = io.BytesIO(output)
    result = []
    while header := stream.readline():
        name, sep, length = header.partition(b": ")
        assert name == b"Content-Length" and sep and header.endswith(b"\r\n"), header
        assert stream.readline() == b"\r\n"
        message = json.loads(stream.read(int(length)))
        assert message["jsonrpc"] == "2.0" and "result" in message, message
        result.append((message["id"], message["result"]))
    return result


def exercise(directory, program, identity, requests):
    start = call(1, "initialize", {**identity, "locale": "en"})
    end = call(2, "shutdown") + call(None, "exit")
    suffix = ".exe" if sys.platform == "win32" else ""
    process = subprocess.run(
        [str(directory / f"{program}{suffix}")],
        input=start + b"".join(requests) + end,
        capture_output=True,
        check=True,
        timeout=10,
    )
    items = replies(process.stdout)
    assert items[0] == (1, identity)
    assert items[-1] == (2, None)
    return items[1:-1]


def controls(view):
    return {control["id"]: control for section in view["sections"] for control in section["controls"]}


def check_settings(directory):
    """A panel with fields: a change is an event, and its answer sets another field."""
    view = "example.settings"
    identity = {
        "id": view, "protocol_version": 1,
        "capabilities": ["neruvik.ui.v1", "neruvik.ui.fields.v1"],
    }
    values = {"source": "address", "path": "", "name": "", "format": "csv", "watch": "true"}
    event = {"view": view, "revision": 1, "action": "source", "fields": values}
    requests = [
        call(3, "ui.mount", {"view": view, "locale": "en"}),
        call(4, "ui.event", event),
        call(5, "ui.event", {**event, "revision": 2, "action": "check"}),
    ]
    mount, change, check = exercise(directory, "settings", identity, requests)
    assert "path" in controls(mount[1]) and "address" not in controls(mount[1])
    view = change[1]["replacement"]
    assert "address" in controls(view) and view["set"] == {"name": "live"}
    view = check[1]["replacement"]
    assert controls(view)["name"]["error"] == "Enter a name." and "set" not in view


def check_showcase(directory):
    """Every kind of field in the form of a run target, with options that come later."""
    identity = {
        "id": "example.run-target", "protocol_version": 1,
        "capabilities": ["neruvik.run-targets.v1"],
    }
    target = {"kind": "showcase", "settings": {}, "place": {}, "locale": "en"}
    outcome = {"status": "exited", "code": 0, "stdout": "1f0c app\n", "stderr": ""}
    failed = {"status": "timed_out"}
    second = {**target, "settings": {"mode": "second"}}
    requests = [
        call(3, "targets/form", target),
        call(4, "targets/form", {**target, "results": [{"id": "names", "outcome": outcome}]}),
        call(5, "targets/form", {**second, "results": [{"id": "no-names", "outcome": failed}]}),
        call(6, "targets/form", {**target, "settings": {"mode": "third"}, "changed": "mode"}),
    ]
    loading, ready, broken, third = (
        reply for _, reply in exercise(directory, "run-target", identity, requests)
    )
    kinds = {control["input"]["type"] for control in controls(loading["view"]).values()}
    assert kinds == {"text", "select", "choice", "switch", "path", "secret", "target", "button"}
    assert controls(loading["view"])["list"]["input"]["state"] == "loading" and loading["probes"]
    options = controls(ready["view"])["list"]["input"]["options"]
    assert options == [{"value": "1f0c", "label": "app"}] and not ready["probes"]
    options = controls(broken["view"])["list"]["input"]
    assert options["state"]["failed"] and options["editable"]
    assert "list" not in controls(third["view"]) and third["view"]["set"] == {"folder": "/srv/app"}


def main(directory, template=None):
    echo = {"id": "example.echo", "protocol_version": 1, "capabilities": ["example/echo"]}
    counter = {
        "id": "example.counter", "protocol_version": 1, "capabilities": ["neruvik.ui.v1"]
    }
    if template != "counter":
        greeting = "Zażółć"
        echo_program = "my-neruvik-plugin" if template == "echo" else "echo"
        assert exercise(directory, echo_program, echo, [call(3, "example/echo", greeting)]) == [
            (3, greeting)
        ]
    if template == "echo":
        return
    if template is None:
        check_settings(directory)
        check_showcase(directory)
    view = counter["id"]
    draft = "Zażółć"
    requests = [
        call(3, "ui.mount", {"view": view, "locale": "en"}),
        call(
            4, "ui.event",
            {"view": view, "revision": 1, "action": "increment", "fields": {"draft": draft}},
        ),
        call(5, "ui.unmount", {"view": view, "revision": 2}),
    ]
    counter_program = "my-neruvik-plugin" if template == "counter" else "counter"
    mount, patch, unmount = exercise(directory, counter_program, counter, requests)
    assert mount[0] == 3 and mount[1]["id"] == view and mount[1]["revision"] == 1
    assert patch[0] == 4 and patch[1]["base_revision"] == 1
    replacement = patch[1]["replacement"]
    assert replacement["revision"] == 2
    section = replacement["sections"][0]
    assert section["title"] == f"Submitted: {draft}"
    increment = next(control for control in section["controls"] if control["id"] == "increment")
    assert increment["label"] == "Count 1"
    assert unmount == (5, None)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--template", dest="template", action="store_const", const="echo")
    mode.add_argument("--template-counter", dest="template", action="store_const", const="counter")
    args = parser.parse_args()
    main(args.directory.resolve(), args.template)
