"""Loopback-only updater tests. Requires OpenSSL 3. Never executes test payloads."""
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import platform
import subprocess
import tempfile
import threading
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
EXE = ".exe" if os.name == "nt" else ""
UPDATER = ROOT / "target" / "debug" / ("qcopc-updater" + EXE)
FILENAME = "qcopc" + EXE
VERSION = "900.0.1"
OS = {"Darwin": "macos"}.get(platform.system(), platform.system().lower())
CPU = {"amd64": "x86_64", "arm64": "aarch64"}.get(platform.machine().lower(),
                                                platform.machine().lower())
OLD = b"old example file, not executable"
NEW = b"new inert example payload, never run"


class Fixture(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        case = self.server.case
        case.requests.append(self.path)
        if self.path == "/release/manifest.json":
            if case.redirect:
                self.send_response(302)
                self.send_header("Location", "/redirected")
                self.end_headers()
                return
            data = case.envelope
        elif self.path == f"/release/{VERSION}/{FILENAME}":
            data = case.download
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


class Update(unittest.TestCase):
    def setUp(self):
        self.assertTrue(UPDATER.is_file(), "Run cargo build --locked --bin qcopc-updater")
        temp = tempfile.TemporaryDirectory(prefix="qcopc-test-update-")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.live = self.root / FILENAME
        self.live.write_bytes(OLD)
        self.staged = self.root / ".qcopc-update.bin"
        self.previous = self.root / (FILENAME + ".previous")
        self.data = self.root / "data"
        self.data.mkdir()
        (self.data / "qcopc.lock").touch()
        self.openssl("genpkey", "-algorithm", "ED25519", "-out", "key.pem")
        public = self.openssl("pkey", "-in", "key.pem", "-pubout", "-outform", "DER")
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Fixture)
        self.server.case = self
        self.addCleanup(self.server.server_close)
        thread = threading.Thread(target=self.server.serve_forever, args=(0.05,), daemon=True)
        thread.start()
        self.addCleanup(thread.join, 2)
        self.addCleanup(self.server.shutdown)
        self.requests = []
        self.download = NEW
        self.redirect = False
        self.sign()
        self.env = {k: v for k, v in os.environ.items() if not k.startswith("QCO_")}
        self.env.update(QCO_UPDATE_DIR=str(self.root), QCO_DATA_DIR=str(self.data),
                        QCO_UPDATE_PUBLIC_KEY=public[-32:].hex(),
                        QCO_UPDATE_MANIFEST_URL=f"http://127.0.0.1:{self.server.server_port}/release/manifest.json",
                        QCO_UPDATE_TEST_LOOPBACK="1")

    def openssl(self, *args):
        return subprocess.check_output(["openssl", *args], cwd=self.root,
                                       stdin=subprocess.DEVNULL, timeout=10)

    def sign(self, **changes):
        fields = {"schema": "qcopc-update-v1", "file": FILENAME, "platform": OS + "-" + CPU,
                  "bytes": len(NEW), "sha256": hashlib.sha256(NEW).hexdigest(),
                  "version": VERSION, "expires_at": int(time.time()) + 3600, **changes}
        raw = json.dumps(fields, separators=(",", ":")).encode()
        (self.root / "payload").write_bytes(raw)
        sig = self.openssl("pkeyutl", "-sign", "-rawin", "-inkey", "key.pem", "-in", "payload")
        self.envelope = json.dumps({"payload": raw.decode(), "signature": sig.hex()}).encode()

    def invoke(self, mode, ok=True, **extra):
        result = subprocess.run([str(UPDATER), mode], env={**self.env, **extra},
                                cwd=self.root, stdin=subprocess.DEVNULL,
                                capture_output=True, timeout=10)
        self.assertEqual(result.returncode == 0, ok, result.stderr[:200])

    def test_signed_check_stage_offline_replace_and_rollback_prevention(self):
        self.invoke("check")
        self.assertEqual(self.requests, ["/release/manifest.json"])
        self.assertFalse(self.staged.exists())
        self.invoke("stage", QCO_UPDATE_APPLY="1")
        self.assertEqual(self.staged.read_bytes(), NEW)
        self.assertEqual(self.live.read_bytes(), OLD)
        self.assertFalse(self.previous.exists())
        calls = list(self.requests)
        self.invoke("apply", ok=False)
        self.staged.write_bytes(b"!" + NEW[1:])
        self.invoke("apply", ok=False, QCO_UPDATE_APPLY="1")
        self.assertEqual(self.live.read_bytes(), OLD)
        self.assertFalse(self.previous.exists())
        self.staged.write_bytes(NEW)
        if os.name == "posix":
            import fcntl
            with (self.data / "qcopc.lock").open("rb") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                self.invoke("apply", ok=False, QCO_UPDATE_APPLY="1")
            self.assertEqual(self.live.read_bytes(), OLD)
        self.invoke("apply", QCO_UPDATE_APPLY="1")
        self.invoke("apply", QCO_UPDATE_APPLY="1")
        self.assertEqual(self.requests, calls, "apply must be fully offline")
        self.assertEqual(self.live.read_bytes(), NEW)
        self.assertEqual(self.previous.read_bytes(), OLD)
        self.sign(version="900.0.0")
        self.invoke("stage", ok=False)
        self.sign(sha256="b" * 64)
        self.invoke("stage", ok=False)
        self.assertEqual(self.live.read_bytes(), NEW)
        self.assertEqual(self.previous.read_bytes(), OLD)

    def test_reject_redirect_wrong_platform_invalid_manifest_and_digest(self):
        self.invoke("stage", ok=False, QCO_UPDATE_TEST_LOOPBACK="0")
        self.assertFalse(self.requests)
        self.redirect = True
        self.invoke("stage", ok=False)
        self.assertNotIn("/redirected", self.requests)
        self.redirect = False
        doc = json.loads(self.envelope)
        doc["payload"] += " "
        self.envelope = json.dumps(doc).encode()
        self.invoke("stage", ok=False)
        for change in ({"expires_at": 30}, {"platform": "other-os"}, {"version": "0.0.0"},
                       {"file": "../foreign"}, {"schema": "unknown"}, {"url": "/elsewhere"}):
            self.sign(**change)
            self.invoke("stage", ok=False)
        self.assertTrue(all(p == "/release/manifest.json" for p in self.requests))
        self.sign()
        self.download = b"?" + NEW[1:]
        self.invoke("stage", ok=False)
        self.assertFalse(self.staged.exists())
        self.assertEqual(self.live.read_bytes(), OLD)
        self.assertFalse(self.previous.exists())

    def test_watch_only_stages(self):
        proc = subprocess.Popen([str(UPDATER), "watch"], env={**self.env, "QCO_UPDATE_APPLY": "1"},
                                cwd=self.root, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
        try:
            deadline = time.monotonic() + 8
            while not (self.root / ".qcopc-update.json").exists():
                self.assertIsNone(proc.poll())
                self.assertLess(time.monotonic(), deadline)
                time.sleep(0.04)
            self.assertEqual(self.staged.read_bytes(), NEW)
            self.assertEqual(self.live.read_bytes(), OLD)
            self.assertFalse(self.previous.exists())
        finally:
            proc.terminate()
            proc.wait(timeout=5)


if __name__ == "__main__":
    unittest.main(verbosity=2)
