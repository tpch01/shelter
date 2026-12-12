#!/usr/bin/env python3
"""Run local HTTP and CLI smoke checks against Shelter."""
import argparse
import http.server
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import time
import uuid

BODY = b"Shelter download fixture\n"


class Fixture(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Length", str(len(BODY)))
        self.end_headers()
        self.wfile.write(BODY)

    def log_message(self, *_):
        pass


def run_smoke(app, cli, base, root):
    for folder in ("runtime", "config", "data", "downloads"):
        (root / folder).mkdir(mode=0o700)
    env = dict(os.environ, XDG_RUNTIME_DIR=str(root / "runtime"),
               XDG_CONFIG_HOME=str(root / "config"), XDG_DATA_HOME=str(root / "data"))

    def call(*args):
        result = subprocess.run([str(cli), *map(str, args)], env=env, text=True,
                                capture_output=True, timeout=20)
        return result.returncode, json.loads(result.stdout)

    def ok(*args):
        code, response = call(*args)
        assert code == 0, (args, response)
        return response["result"]

    def wait_for_state(job, states):
        until = time.monotonic() + 20
        while time.monotonic() < until:
            entry = ok("inspect", job)
            state = entry["state"]
            if state in states:
                return state
            time.sleep(0.15)
        raise AssertionError((states, entry))

    with (root / "app.log").open("w+") as log:
        child = subprocess.Popen([str(app)], env=env, stdout=log, stderr=log)
        try:
            deadline = time.monotonic() + 15
            while child.poll() is None and time.monotonic() < deadline:
                if call("list")[0] == 0:
                    break
                time.sleep(0.1)
            else:
                log.seek(0)
                raise RuntimeError(
                    f"Shelter did not start local control (exit {child.poll()}): {log.read()[-2000:]}"
                )
            key = str(uuid.uuid4())
            add = ("add", base + "/file.bin", "--destination", root / "downloads",
                   "--paused", "--request-id", key)
            job = ok(*add)["id"]
            wait_for_state(job, {"paused"})
            assert ok(*add)["id"] == job
            ok("resume", job)
            wait_for_state(job, {"completed"})
            assert (root / "downloads" / "file.bin").read_bytes() == BODY
            print("Shelter: paused add, idempotent replay, resume and file bytes passed.", flush=True)
        finally:
            if child.poll() is None:
                child.terminate()
                try:
                    child.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--shelter-bin", type=Path, default=Path(__file__).absolute().parent / "target/debug")
    args = parser.parse_args()
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server, tempfile.TemporaryDirectory(prefix="sh-smoke-", dir="/tmp") as directory:
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        root = Path(directory)
        base = f"http://127.0.0.1:{server.server_port}"
        try:
            run_smoke(args.shelter_bin / "shelter", args.shelter_bin / "shelter-cli", base, root)
        finally:
            server.shutdown()
            worker.join()


if __name__ == "__main__":
    main()
