"""Run python3 tests/studio.py after cargo build --locked --bin qcopc.
Uses a temporary unpacked studio, actual child processes and loopback only.
"""
import http.client
import json
import os
from pathlib import Path
import queue
import re
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest

import smoke

ADDRESS = ("127.0.0.1", 3000)


def api(token, path="/state", body=None, expect=200):
    conn = http.client.HTTPConnection(*ADDRESS, timeout=5)
    try:
        headers = {"Content-Type": "application/json"}
        if token:
            headers["Authorization"] = "Bearer " + token
        conn.request("POST" if body else "GET", "/api" + path,
                     json.dumps(body) if body else None, headers)
        response = conn.getresponse()
        data = response.read()
        if response.status != expect:
            raise AssertionError(f"{path} returned {response.status} (expected {expect})")
        if token and token.encode() in data:
            raise AssertionError("credential in response")
        return data if path.startswith("/fleet/assets/") else json.loads(data)
    finally:
        conn.close()


def shutdown(proc):
    if proc.poll() is None:
        proc.send_signal(signal.CTRL_BREAK_EVENT if os.name == "nt" else signal.SIGINT)
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
            raise
    proc.stdout.close()


class Studio(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="qc studio ")
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        (self.root / "node").mkdir()
        shutil.copy2(smoke.BINARY, self.root)
        for name in ["studio.html", "qcopc_node.py", "local_studio.py"]:
            shutil.copy2(smoke.ROOT / "node" / name, self.root / "node")
        self.old = secrets.token_hex(32)
        self.env = {k: v for k, v in os.environ.items() if not k.upper().startswith("QCO_")}
        self.env.update(QCO_BIND="invalid", QCO_DATA_DIR=str(self.root / "wrong"),
                        QCO_TOKEN=self.old, QCO_NODE_TOKEN=self.old, QCO_CAPS="copy",
                        QCO_NODES="invalid", QCO_OPEN_BROWSER="1", QCO_SOCIAL_INBOX_TOKEN="bad",
                        QCO_PUBLISH_ALLOWLIST="Telegram", QCO_WORKER_TOKEN="bad",
                        QCO_ERP_IMPORT_TOKEN="bad", QCO_PUBLISH_URL="http://127.0.0.1:1",
                        PYTHONIOENCODING="utf-8")
        self.command = [sys.executable, self.root / "node" / "local_studio.py"]

    def start(self):
        proc = subprocess.Popen(self.command, env=self.env, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                                creationflags=subprocess.CREATE_NEW_PROCESS_GROUP if os.name == "nt" else 0)
        self.addCleanup(shutdown, proc)
        events = queue.Queue()

        def read():
            for line in proc.stdout:
                events.put(line.decode("utf-8", "replace").strip())
            events.put(None)

        thread = threading.Thread(target=read, daemon=True)
        thread.start()
        pids = None
        deadline = time.monotonic() + 40
        while True:
            line = events.get(timeout=max(.1, deadline - time.monotonic()))
            if line is None:
                self.fail("launcher exited before readiness")
            self.assertTrue(self.old not in line, "inherited credential in terminal")
            match = re.search(r"主机 PID (\d+) +节点 PID (\d+)", line)
            if match:
                pids = tuple(map(int, match.groups()))
            if line.startswith("老板登录令牌 "):
                self.assertIsNotNone(pids)
                token = line.split()[-1]
                self.assertTrue(len(token) >= 32)
                return proc, token, pids

    def assert_stopped(self, pids):
        with socket.socket() as sock:
            self.assertNotEqual(sock.connect_ex(ADDRESS), 0)
        if os.name != "nt":
            for pid in pids:
                with self.assertRaises(ProcessLookupError):
                    os.kill(pid, 0)

    def test_port_occupied_no_login(self):
        with socket.socket() as occupied:
            if os.name != "nt":
                occupied.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            occupied.bind(ADDRESS)
            occupied.listen()
            run = subprocess.run(self.command, env=self.env, stdout=subprocess.PIPE,
                                 stderr=subprocess.STDOUT, timeout=20)
            self.assertNotEqual(run.returncode, 0)
            self.assertNotIn("老板登录令牌".encode(), run.stdout)
            self.assertIn(b"3000", run.stdout)
            self.assertFalse((self.root / "studio-data").exists())
            occupied.settimeout(.15)
            with self.assertRaises(socket.timeout):
                occupied.accept()

    def test_missing_playwright_no_login(self):
        run = subprocess.run([self.command[0], "-I", "-S", self.command[1]], env=self.env,
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=20)
        self.assertNotEqual(run.returncode, 0)
        self.assertNotIn("老板登录令牌".encode(), run.stdout)
        self.assertIn(b"Playwright", run.stdout)
        self.assertFalse((self.root / "studio-data").exists())

    def test_render_restart_and_exit(self):
        proc, token, pids = self.start()
        state = api(token)
        api(None, expect=401)
        api(self.old, expect=401)
        self.assertEqual((state["models"], state["publishable"], state["publish_target"]), ([], [], ""))
        self.assertFalse((self.root / "wrong").exists())
        self.assertTrue((self.root / "studio-data" / "qcopc.sqlite").is_file())
        node, = state["fleet"]["nodes"]
        self.assertEqual(node["name"], "studio")
        self.assertTrue(node["online"])
        caps = sorted(node["active_caps"])
        self.assertIn(caps, [["poster"], ["poster", "video"]])
        for cap in caps:
            api(token, "/goals", smoke.plan(platforms=["微博"], creative=cap))
        deadline = time.monotonic() + 100
        while True:
            state = api(token)
            tasks = state["fleet"]["tasks"]
            if (len(tasks) == len(caps) and all(t["state"] == "done" for t in tasks)
                    and all(j["status"] == ("ready" if j["kind"] == "content" else "done")
                            for j in state["jobs"])):
                break
            self.assertLess(time.monotonic(), deadline, [(t["cap"], t["state"]) for t in tasks])
            time.sleep(.25)
        self.assertEqual(sorted(t["cap"] for t in tasks), caps)
        for task in tasks:
            data = api(token, "/fleet/assets/" + task["id"])
            self.assertEqual(len(data), task["size"])
            if task["cap"] == "poster":
                self.assertTrue(data.startswith(b"\x89PNG\r\n\x1a\n"))
            else:
                self.assertEqual(data[4:8], b"ftyp")
        shutdown(proc)
        self.assertEqual(proc.returncode, 0)
        self.assert_stopped(pids)

        proc, new, pids = self.start()
        self.assertTrue(new != token, "owner token reused")
        api(token, expect=401)
        self.assertEqual(api(new)["fleet"]["tasks"], tasks)
        self.assertEqual(api(new, "/fleet/assets/" + task["id"]), data)
        os.kill(pids[1], signal.SIGTERM)
        self.assertNotEqual(proc.wait(timeout=10), 0)
        self.assert_stopped(pids)

        if os.name != "nt":
            # Missing libx264 should not prevent poster work. Verify the probe
            # itself never receives the surrounding production configuration.
            ffmpeg = self.root / "ffmpeg"
            ffmpeg.write_text(
                '#!/bin/sh\nif env | grep -q "^QCO_"; then echo libx264; fi\n'
                'echo checked > "$(dirname "$0")/probe.txt"\n', encoding="utf-8")
            ffmpeg.chmod(0o700)
            self.env["PATH"] = str(self.root) + os.pathsep + self.env["PATH"]
        proc, latest, pids = self.start()
        if os.name != "nt":
            self.assertTrue((self.root / "probe.txt").is_file())
            self.assertEqual(api(latest)["fleet"]["nodes"][0]["active_caps"], ["poster"])
        os.kill(pids[0], signal.SIGTERM)
        self.assertNotEqual(proc.wait(timeout=10), 0)
        self.assert_stopped(pids)


if __name__ == "__main__":
    unittest.main(verbosity=2)
