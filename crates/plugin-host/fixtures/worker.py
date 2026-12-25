#!/usr/bin/python3
"""Local deterministic stdio peer for host tests."""
import json
import os
from pathlib import Path
import sys
import time

stdin = sys.stdin.buffer
stdout = sys.stdout.buffer
mode = Path("mode").read_text()
Path("started").write_text(str(os.getpid()))


def send(request_id, result):
    body = json.dumps({"jsonrpc": "2.0", "id": request_id, "result": result}).encode()
    stdout.write(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
    stdout.flush()


def response(body):
    return {"code": 200, "body": body, "headers": []}


while header := stdin.readline():
    length = int(header.partition(b":")[2])
    stdin.readline()
    call = json.loads(stdin.read(length))
    method = call["method"]
    request_id = call.get("id")
    if method == "initialize":
        identity = dict(call["params"])
        identity.pop("locale")
        if mode == "incompatible":
            identity["protocol_version"] += 1
        if mode == "closed-input":
            os.close(0)
            send(request_id, identity)
            time.sleep(20)
        send(request_id, identity)
    elif method == "ui.mount":
        controls = []
        if mode == "fields":
            field = {"label": "Name", "input": {"type": "text"}}
            controls = [{"id": "name", "kind": "field", **field}]
        send(request_id, {
            "id": call["params"]["view"],
            "revision": 1,
            "sections": [{"id": "request", "title": mode, "controls": controls}],
            "outputs": [{"id": "result", "label": mode, "source": "body"}],
        })
    elif method == "ui.event":
        params = call["params"]
        replacement = None
        if mode in {"invalid-patch", "invalid-replacement"}:
            replacement = {"id": params["view"], "revision": 0, "sections": []}
        send(request_id, {
            "view": params["view"],
            "base_revision": 999 if mode == "invalid-patch" else params["revision"],
            "replacement": replacement,
            "action": {"kind": "elasticsearch_request", "query": f"GET /{mode}"},
        })
    elif method == "elasticsearch/execute":
        trace = Path("execute")
        with trace.open("a") as log:
            log.write("call\n")
        if mode == "crash":
            os._exit(1)
        if mode == "corrupt":
            stdout.write(b"Content-Length: 42\r\n\r\n{")
            stdout.flush()
            break
        if mode != "late" or call["params"]["path"] != "/slow":
            send(request_id + 100, response("unknown"))
            send(request_id, response("current"))
    elif method == "example/echo":
        send(request_id, call["params"])
    elif method == "$/cancelRequest":
        Path("cancel").touch()
        send(call["params"]["id"], response("late"))
    elif method == "shutdown":
        Path("shutdown").touch()
        if mode == "hang":
            time.sleep(20)
        send(request_id, None)
    elif method == "exit":
        break
