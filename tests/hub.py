"""Run after cargo build --locked --bins. Only loopback and synthetic data."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import hmac
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
import tempfile
import threading
import time
import unittest

sys.dont_write_bytecode = True
if __package__:
    from . import smoke
else:
    import smoke

HOST = "127.0.0.1"
BILLING = "billing.example.test"
HUB = smoke.BINARY.with_name("qcopc-hub" + smoke.BINARY.suffix)


class HubTest(unittest.TestCase):
    def setUp(self):
        self.assertTrue(HUB.is_file() and smoke.BINARY.is_file(), "cargo build --locked --bins")
        temp = tempfile.TemporaryDirectory(prefix="qcopc-hub-")
        self.addCleanup(temp.cleanup)
        self.dir = Path(temp.name)
        self.logs = []
        self.secret = "whsec_" + secrets.token_hex(32)
        self.owner = {name: secrets.token_hex(32) for name in ("alpha", "beta")}
        self.backend = {name: secrets.token_hex(32) for name in self.owner}
        self.tokens = [self.secret, *self.owner.values(), *self.backend.values()]
        self.addCleanup(self.check_secrets)
        self.tenants = []
        self.ports = {}
        for name, key in self.backend.items():
            _, port = self.launch(smoke.BINARY, QCO_TOKEN=key,
                                  QCO_DATA_DIR=str(self.dir / name), QCO_BIND=HOST + ":0")
            self.ports[name] = port
            self.tenants.append({
                "id": name, "host": name + ".example.test", "port": port,
                "billing": {"provider": "stripe", "customer": "cus_" + name,
                            "subscription": "sub_" + name, "price": "price_team"},
            })
        self.env = {
            "QCO_HUB_BIND": HOST + ":0", "QCO_HUB_DATA_DIR": str(self.dir / "billing"),
            "QCO_HUB_BILLING_HOST": BILLING, "QCO_STRIPE_MODE": "test",
            "QCO_STRIPE_WEBHOOK_SECRET": self.secret,
        }
        for name in self.owner:
            self.env["QCO_HUB_" + name.upper() + "_TOKEN"] = self.owner[name]
            self.env["QCO_HUB_" + name.upper() + "_BACKEND_TOKEN"] = self.backend[name]
        self.start()

    def check_secrets(self):
        for path in self.dir.rglob("*"):
            if path.is_file():
                self.assertFalse(self.leaked(path.read_bytes()), "Credential in log or database")

    def leaked(self, data):
        return any(t.encode() in data for t in self.tokens)

    @staticmethod
    def stop(p):
        if p.poll() is None:
            p.terminate()
            try:
                p.wait(timeout=4)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait(timeout=4)

    def launch(self, binary, **values):
        clean = {k: v for k, v in os.environ.items() if not k.startswith("QCO_")}
        log = self.dir / ("proc-" + secrets.token_hex(4) + ".log")
        with log.open("wb") as stream:
            process = subprocess.Popen([str(binary)], cwd=smoke.ROOT, env={**clean, **values},
                                       stdin=subprocess.DEVNULL, stdout=stream,
                                       stderr=subprocess.STDOUT)
        self.addCleanup(self.stop, process)
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            self.assertIsNone(process.poll(), "Program exited during startup")
            port = re.search(rb"http://127\.0\.0\.1:(\d+)\s", log.read_bytes())
            if port:
                return process, int(port[1])
            time.sleep(0.03)
        self.fail("Server did not bind to an ephemeral port")

    def start(self):
        self.proc, self.port = self.launch(HUB, QCO_HUB_TENANTS=json.dumps(self.tenants), **self.env)

    def call(self, name, path="/api/state", data=None, status=200, *, token=True,
             headers=None, raw=None, port=None):
        host = name + ".example.test" if name in self.owner else name
        request = {"Host": host, "Content-Type": "application/json"}
        if token:
            key = self.owner[name] if token is True else token
            request["Authorization"] = "Bearer " + key
        request.update(headers or {})
        if data is not None:
            raw = json.dumps(data).encode()
        c = http.client.HTTPConnection(HOST, port or self.port, timeout=6)
        try:
            c.request("GET" if raw is None else "POST", path, raw, request)
            r = c.getresponse()
            body = r.read()
            self.assertFalse(self.leaked(body + str(r.headers).encode()), "Credential in response")
            self.assertEqual(r.status, status, path)
            if port is None:
                self.assertEqual(r.getheader("Cache-Control"), "no-store")
            return json.loads(body) if "json" in r.getheader("Content-Type", "") else body
        finally:
            c.close()

    @staticmethod
    def event(name, created, until=None, status="active"):
        item = {"price": {"id": "price_team"}, "quantity": 1,
                "current_period_end": until if until is not None else int(time.time()) + 3600}
        return {"id": "evt_" + secrets.token_hex(12), "type": "customer.subscription.updated",
                "created": created, "livemode": False,
                "data": {"object": {"object": "subscription", "id": "sub_" + name,
                                    "customer": "cus_" + name, "status": status,
                                    "items": {"data": [item]}}}}

    def signed(self, event, status=200, *, delta=0, tamper=False):
        t = str(int(time.time()) + delta)
        raw = json.dumps(event, separators=(",", ":")).encode()
        sig = hmac.new(self.secret.encode(), t.encode() + b"." + raw, hashlib.sha256).hexdigest()
        return self.call(BILLING, "/billing/stripe", raw=raw + (b" " if tamper else b""),
                         headers={"Stripe-Signature": f"t={t},v1={'0' * 64},v1={sig}"},
                         status=status, token=False)

    def backend_state(self, name):
        return self.call(name, token=self.backend[name], port=self.ports[name])

    def wait_paused(self, name, timeout=14):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            state = self.backend_state(name)
            if state["paused"]:
                return state
            time.sleep(0.1)
        self.fail("Expected the hub to suspend the inactive backend")

    def test_host_credentials_backend_auth_and_independent_data(self):
        self.call("unconfigured.example.test", token=False, status=421)
        self.call("alpha", status=401, token=False)
        self.call("alpha", status=401, token=self.owner["beta"])
        self.call("alpha", status=401, token=self.backend["alpha"])
        self.call("alpha", status=403, headers={"Origin": "https://beta.example.test"})
        self.call("alpha", "/app.js", token=False)
        self.assertFalse(self.call("alpha", "/api/subscription")["active"])
        self.call("alpha", status=402)
        self.call("alpha", "/api/goals", smoke.plan(), status=402)
        self.call("alpha", "/api/referrals", status=402)
        now = int(time.time())
        for name in self.owner:
            self.assertEqual(self.signed(self.event(name, now))["action"], "applied")
        self.assertFalse(self.call("alpha")["fleet"]["pairing"])
        for path in ["/api/node/join", "/api/fleet/invite", "/api/fleet/revoke/node",
                     "/api/node/heartbeat", "/api/worker/claim", "/api/node/claim", "/api/erp/import",
                     "/api/erp/%69mport", "/api/erp/../node", "/billing/stripe"]:
            self.call("alpha", path, {}, status=404)
        self.call("alpha", "/api/state?anything=1", status=400)
        for name in self.owner:
            request = smoke.plan(title=f"private {name}", platforms=["微博"], request_id="same-input")
            state = self.call(name, "/api/goals", request,
                              headers={"X-Forwarded-Host": "unconfigured.example.test"})
            self.assertEqual(len(state["goals"]), 1)
            self.assertEqual(state["goals"][0]["title"], "private " + name)
        # An independent bearer presented directly to a backend is never a hub login token.
        self.call("alpha", token=self.owner["alpha"], status=401, port=self.ports["alpha"])
        self.call("alpha", "/api/erp/items", {"request_id": "stock-1", "sku": "A1",
                                             "name": "tenant-only-erp", "on_hand": 32})
        state_a, state_b = self.call("alpha"), self.call("beta")
        self.assertNotEqual(state_a["goals"][0]["id"], state_b["goals"][0]["id"])
        self.assertIn("tenant-only-erp", json.dumps(state_a))
        self.assertNotIn("tenant-only-erp", json.dumps(state_b))
        self.assertIn("private alpha", json.dumps(state_a))
        self.assertNotIn("private alpha", json.dumps(state_b))
        # Identical demo IDs on different hosts must not deduplicate or leak
        # across tenants, even when a forwarded host is supplied.
        for name in self.owner:
            payload = {"simulation": True, "as_of": 20, "events": [
                {"type": "inquiry", "lead": "sim-same", "source": "sim-" + name,
                 "qualified": True, "at": 10, "follow_up": 15}
            ]}
            self.call(name, "/api/referrals/import", payload,
                      headers={"X-Forwarded-Host": "beta.example.test"})
        for name in self.owner:
            lead, = self.call(name, "/api/referrals")["leads"]
            self.assertEqual(lead["source"], "sim-" + name)
        self.call("alpha", "/api/referrals", token=self.owner["beta"], status=401)
        self.call("beta", "/api/referrals/import", payload, token=self.owner["alpha"], status=401)
        # Deliberately point tenant A at a real backend missing its owner token.
        self.stop(self.proc)
        _, insecure = self.launch(smoke.BINARY, QCO_BIND=HOST + ":0",
                                  QCO_DATA_DIR=str(self.dir / "bad-config"))
        self.tenants[0]["port"] = insecure
        self.start()
        self.call("alpha", status=502)
        self.call("alpha", "/api/emergency-pause", {}, status=502)
        self.assertFalse(self.call(HOST, token=False, port=insecure)["paused"])
        self.call("beta")

    def test_automatic_pause_and_authenticated_emergency(self):
        # No active subscription at startup. The watcher requires no browser.
        for name in self.owner:
            self.wait_paused(name, 4)
        ts = int(time.time()) - 60
        for name in self.owner:
            self.signed(self.event(name, ts))
            self.assertTrue(self.call(name)["paused"])
            self.assertFalse(self.call(name, "/api/pause", {"paused": False})["paused"])
        self.signed(self.event("alpha", ts + 1, status="past_due"))
        self.call("alpha", "/api/emergency-pause", {}, token=False, status=401)
        self.call("alpha", "/api/emergency-pause", {}, token=self.owner["beta"], status=401)
        self.call("alpha", "/api/emergency-pause", {"paused": False}, status=400)
        self.call("alpha", "/api/pause", {"paused": False}, status=402)
        self.call("alpha", "/api/state", status=402)
        self.assertEqual(self.call("alpha", "/api/emergency-pause", {}), {"paused": True})
        first = self.backend_state("alpha")
        self.assertTrue(first["paused"])
        self.assertEqual(self.call("alpha", "/api/emergency-pause", {}), {"paused": True})
        self.assertEqual(self.backend_state("alpha")["events"], first["events"])
        self.assertFalse(self.call("beta")["paused"])
        # Restore the entitlement only. The owner must explicitly resume.
        self.signed(self.event("alpha", ts + 2))
        self.assertTrue(self.call("alpha")["paused"])
        self.assertFalse(self.call("alpha", "/api/pause", {"paused": False})["paused"])
        self.signed(self.event("alpha", ts + 3, until=int(time.time()) + 2))
        # No further requests through the hub until its periodic expiry check.
        self.wait_paused("alpha")
        self.call("alpha", status=402)
        self.assertFalse(self.call("beta")["paused"])
        self.signed(self.event("alpha", ts + 4))
        self.assertTrue(self.call("alpha")["paused"])
        self.assertFalse(self.call("alpha", "/api/pause", {"paused": False})["paused"])

    def test_signed_events_concurrent_replay_expiry_revocation_and_restart(self):
        ts = int(time.time()) - 120
        first = self.event("alpha", ts)
        self.signed(first, 400, tamper=True)
        self.signed(first, 400, delta=-301)
        self.signed(first, 400, delta=600)
        self.signed({**first, "livemode": True}, 400)
        mismatch = self.event("alpha", ts)
        mismatch["data"]["object"]["customer"] = "cus_beta"
        self.assertEqual(self.signed(mismatch)["action"], "ignored")
        self.call("alpha", status=402)
        with ThreadPoolExecutor(max_workers=4) as pool:
            decisions = [r["action"] for r in pool.map(self.signed, [first] * 4)]
        self.assertCountEqual(decisions, ["applied", "duplicate", "duplicate", "duplicate"])
        self.call("alpha")
        self.call("beta", status=402)
        self.stop(self.proc)
        self.start()
        self.assertEqual(self.signed(first)["action"], "duplicate")
        self.assertTrue(self.call("alpha", "/api/subscription")["active"])

        downgraded = self.event("alpha", ts + 1)
        downgraded["data"]["object"]["items"]["data"][0]["price"]["id"] = "price_other"
        self.signed(downgraded)
        self.call("alpha", status=402)
        self.assertEqual(self.signed(self.event("alpha", ts))["action"], "stale")
        # A legacy subscription may expose expiry on the subscription itself.
        legacy = self.event("alpha", ts + 2)
        obj = legacy["data"]["object"]
        del obj["items"]["data"][0]["current_period_end"]
        obj["current_period_end"] = int(time.time()) + 2
        self.signed(legacy)
        self.call("alpha")
        time.sleep(2.05)
        self.assertEqual(self.call("alpha", "/api/subscription")["status"], "expired")
        self.call("alpha", status=402)
        self.call("alpha", "/api/pause", {"paused": True}, status=402)
        self.signed(self.event("alpha", ts + 3))
        self.call("alpha")
        revoked = self.event("alpha", ts + 3, status="canceled")
        revoked["type"] = "customer.subscription.deleted"
        self.signed(revoked)
        self.assertEqual(self.signed(self.event("alpha", ts + 4))["action"], "stale")
        self.call("alpha", status=402)

    def test_large_json_and_oversize_response(self):
        # A provider with a valid token returns a large authenticated JSON result.
        # For an oversized response, detect the limit before waiting for its body.
        self.signed(self.event("alpha", int(time.time())))
        self.stop(self.proc)
        expected = "Bearer " + self.backend["alpha"]

        class Backend(BaseHTTPRequestHandler):
            oversized = False

            def log_message(self, *args):
                pass

            def do_GET(self):
                if self.path != "/api/state" or self.headers.get("Authorization") != expected:
                    self.send_response(401)
                    self.end_headers()
                    return
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                if self.oversized:
                    self.send_header("Content-Length", str(32 * 1024 * 1024 + 1))
                    self.end_headers()
                else:
                    raw = b'{"ok":true}' + b" " * (16 * 1024 * 1024)
                    self.send_header("Content-Length", str(len(raw)))
                    self.end_headers()
                    self.wfile.write(raw)

        with ThreadingHTTPServer((HOST, 0), Backend) as server:
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                self.tenants[0]["port"] = server.server_port
                self.start()
                self.assertEqual(self.call("alpha"), {"ok": True})
                Backend.oversized = True
                error = self.call("alpha", status=507)["error"]
                self.assertIn("32 MiB", error)
                self.assertIn("核对", error)
            finally:
                server.shutdown()
                thread.join(timeout=3)


if __name__ == "__main__":
    unittest.main(verbosity=2)
