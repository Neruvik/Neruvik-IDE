"""Exercise the headless and UI SDK examples over the native wire protocol."""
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
