"""Run cargo build --bins and then python3 tests/workers.py.

Only 127.0.0.1 is used. The first test runs two actual worker processes.
The other tests use the worker protocol directly to control completion timing.
"""
import http.client
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import tempfile
import time
import unittest

if __package__:
    from .smoke import BINARY, HOST, ROOT, plan
else:
    from smoke import BINARY, HOST, ROOT, plan


WORKER = BINARY.with_name("qcopc-worker" + BINARY.suffix)
CLAIM = "/worker/claim"
COMPLETE = "/worker/complete"


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=4)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=4)


class Workers(unittest.TestCase):
    def setUp(self):
        self.assertTrue(BINARY.is_file() and WORKER.is_file(), "Run cargo build --bins")
        directory = tempfile.TemporaryDirectory(prefix="qcopc-workers-")
        self.addCleanup(directory.cleanup)
        self.data = Path(directory.name)
        self.owner = secrets.token_hex(32)
        self.worker = secrets.token_hex(32)
        self.leases = set()
        # Registered before process cleanups, so the files are closed first.
        self.addCleanup(self.check_files)
        self.start_server()

    def check_secrets(self, data, *, check_leases=False):
        for value in (self.owner, self.worker):
            if value.encode() in data:
                self.fail("A bearer credential appeared in an output")
        if check_leases and any(value.encode() in data for value in self.leases):
            self.fail("A worker lease appeared outside its claim response")

    def check_files(self):
        # A pending job's lease is intentionally durable in the private ledger.
        # No owner/worker bearer credential should be persisted there or logged.
        for path in self.data.rglob("*"):
            if path.is_file():
                self.check_secrets(path.read_bytes(), check_leases=path.suffix == ".log")

    def launch(self, binary, **settings):
        env = {k: v for k, v in os.environ.items() if not k.startswith("QCO_")}
        env.update(settings)
        with (self.data / (binary.stem + ".log")).open("ab") as log:
            process = subprocess.Popen(
                [str(binary)], env=env, cwd=ROOT, stdin=subprocess.DEVNULL,
                stdout=log, stderr=subprocess.STDOUT,
            )
        self.addCleanup(stop, process)
        return process

    def start_server(self):
        with socket.socket() as sock:
            sock.bind((HOST, 0))
            self.port = sock.getsockname()[1]
        self.server = self.launch(
            BINARY, QCO_BIND=f"{HOST}:{self.port}", QCO_DATA_DIR=str(self.data),
            QCO_TOKEN=self.owner, QCO_WORKER_TOKEN=self.worker,
        )
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            self.assertIsNone(self.server.poll(), "Server exited before startup")
            try:
                self.api("/state")
                return
            except ConnectionError:
                time.sleep(0.04)
        self.fail("Server did not start")

    def api(self, path, data=None, *, worker=False, status=200):
        token = self.worker if worker else self.owner
        body = None if data is None else json.dumps(data, ensure_ascii=False).encode()
        headers = {"Content-Type": "application/json", "Authorization": f"Bearer {token}"}
        conn = http.client.HTTPConnection(HOST, self.port, timeout=5)
        try:
            conn.request("GET" if body is None else "POST", "/api" + path, body, headers)
            response = conn.getresponse()
            raw = response.read()
            self.check_secrets(response.headers.as_bytes(), check_leases=True)
            self.check_secrets(raw, check_leases=path != CLAIM)
            self.assertEqual(response.status, status, path)
            return json.loads(raw)
        finally:
            conn.close()

    def wait_for(self, predicate):
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            state = self.api("/state")
            if predicate(state):
                return state
            time.sleep(0.05)
        jobs = [(j["platform"], j["worker"], j["status"]) for j in state["jobs"]]
        self.fail(f"Timed out waiting for worker state, jobs {jobs}")

    def test_two_real_workers_share_campaign(self):
        self.api("/state", worker=True, status=401)
        self.api("/pause", {"paused": True}, worker=True, status=401)
        self.api(CLAIM, {"name": "test"}, status=401)
        self.assertFalse(self.api("/state")["paused"])

        names = {"仓库机-01", "工作站-02"}
        nodes = [
            self.launch(WORKER, QCO_SERVER=f"http://{HOST}:{self.port}",
                        QCO_WORKER_TOKEN=self.worker, QCO_WORKER_NAME=name)
            for name in names
        ]
        self.wait_for(lambda s: {w["name"] for w in s["workers"] if w["online"]} == names)
        # Create only once both nodes have registered. No owner key enters the
        # workers' environments. Empty audience is a supported optional field.
        request = plan(platforms=["小红书", "抖音", "淘宝", "X"], audience="")
        self.api("/goals", request)
        state = self.wait_for(lambda s: len(s["jobs"]) == 6 and all(
            j["status"] in ("ready", "done") for j in s["jobs"]))
        delegated = set()
        for j in state["jobs"]:
            self.assertNotIn("lease", j)
            self.assertNotIn("expires", j)
            if j["kind"] == "content":
                self.assertEqual(j["status"], "ready")
                self.assertFalse(j["receipt"])
                self.assertIn(request["product"], j["draft"]["body"])
                if j["worker"] != "本机":
                    self.assertEqual(j["attempts"], 1)
                    delegated.add(j["worker"])
            else:
                self.assertEqual((j["worker"], j["status"]), ("本机", "done"))
        self.assertEqual(delegated, names)
        self.assertTrue(all(p.poll() is None for p in nodes))

    def hold_task(self):
        name = "测试机"
        registration = self.api(CLAIM, {"name": name}, worker=True)
        self.assertIsNone(registration["task"])
        self.api("/goals", plan(platforms=["小红书"]))
        response = self.api(CLAIM, {"name": name}, worker=True)
        self.assertEqual(set(response), {"task"})
        task = response["task"]
        self.assertIsNotNone(task)
        self.assertEqual(set(task), {"id", "lease", "platform", "product",
                                     "selling_points", "audience", "price_cents"})
        self.assertTrue(task["lease"])
        self.leases.add(task["lease"])
        return {"id": task["id"], "name": name, "lease": task["lease"],
                "draft": {"kind": "图文", "title": "其他版本", "body": "未验收稿件", "asset": "实拍图"}}

    @staticmethod
    def content(state):
        return next(j for j in state["jobs"] if j["kind"] == "content")

    def test_interruption_recovery_and_late_completion(self):
        result = self.hold_task()
        self.api(COMPLETE, {**result, "lease": secrets.token_hex(16)}, worker=True, status=400)
        self.api(COMPLETE, {**result, "name": "另一台机器"}, worker=True, status=400)
        state = self.api("/pause", {"paused": True})
        job = self.content(state)
        self.assertEqual(job["status"], "running")
        self.assertIsNone(job["draft"])
        self.assertNotIn("lease", job)

        # Simulate a lost worker reply by interrupting the coordinator with
        # an active lease. Recovery must invalidate it even before expiry.
        self.server.kill()
        self.server.wait(timeout=4)
        self.start_server()
        state = self.api("/state")
        self.assertTrue(state["paused"])
        self.assertEqual(self.content(state)["status"], "queued")
        self.api(COMPLETE, result, worker=True, status=400)
        self.api("/pause", {"paused": False})
        state = self.wait_for(lambda s: self.content(s)["status"] == "ready")
        final = self.content(state)
        self.assertEqual((final["id"], final["worker"], final["attempts"]),
                         (result["id"], "本机", 2))
        self.assertNotEqual(final["draft"], result["draft"])
        # Even a matching draft cannot resurrect the previous lease.
        self.api(COMPLETE, {**result, "draft": final["draft"]}, worker=True, status=400)
        self.assertEqual(self.content(self.api("/state")), final)

    def test_unverified_worker_copy_falls_back_to_local_template(self):
        result = self.hold_task()
        self.assertTrue(self.api(COMPLETE, result, worker=True)["ok"])
        state = self.wait_for(lambda s: self.content(s)["status"] == "ready")
        job = self.content(state)
        self.assertEqual((job["worker"], job["attempts"]), ("本机", 2))
        self.assertNotEqual(job["draft"], result["draft"])
        self.assertIn("A1 头戴式耳机", job["draft"]["body"])
        self.api(COMPLETE, result, worker=True, status=400)


if __name__ == "__main__":
    unittest.main(verbosity=2)
