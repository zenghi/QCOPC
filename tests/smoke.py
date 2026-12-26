"""Run after cargo build --bin qcopc with python3 tests/smoke.py.

Uses only loopback connections, an isolated database and randomly generated
credentials. Every server process is terminated before its directory is removed.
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
from concurrent.futures import ThreadPoolExecutor


ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / "target" / "debug" / ("qcopc.exe" if os.name == "nt" else "qcopc")
HOST = "127.0.0.1"
PLATFORMS = "小红书 抖音 哔哩哔哩 微博 X 亚马逊 拼多多 视频号 微信公众号 快手 淘宝 京东 YouTube Instagram TikTok 1688 Telegram Mastodon".split()


def plan(**changes):
    return {
        "request_id": secrets.token_hex(16),
        "title": "本周推广 A1",
        "product": "A1 头戴式耳机",
        "selling_points": "雾银与岩黑两款配色",
        "audience": "日常通勤人群",
        "price_cents": 69900,
        "cost_cents": 42000,
        "stock": 860,
        "reserved": 200,
        "qty": 500,
        "offer_cents": 52000,
        "margin_pct": 25,
        "budget_cents": 300000,
        "platforms": PLATFORMS,
        "start_at": 0,
        "interval_min": 0,
        "auto_publish": False,
        "use_models": False,
        **changes,
    }


class Smoke(unittest.TestCase):
    def setUp(self):
        self.assertTrue(BINARY.is_file(), "Build the server with cargo build --bin qcopc")
        self.token = secrets.token_hex(32)
        self.data = tempfile.TemporaryDirectory(prefix="qcopc-smoke-")
        self.addCleanup(self.data.cleanup)
        self.addCleanup(self.stop)
        self.start()

    def start(self):
        with socket.socket() as sock:
            sock.bind((HOST, 0))
            self.port = sock.getsockname()[1]
        env = {k: v for k, v in os.environ.items() if not k.startswith("QCO_")}
        env.update(QCO_BIND=f"{HOST}:{self.port}", QCO_TOKEN=self.token,
                   QCO_DATA_DIR=self.data.name)
        self.process = subprocess.Popen(
            [str(BINARY)], cwd=ROOT, env=env, stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
        )
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            if self.process.poll() is not None:
                self.fail(f"qcopc exited during startup ({self.process.returncode})")
            try:
                self.api("/state")
                return
            except ConnectionError:
                time.sleep(0.04)
        self.fail("qcopc did not become ready within 10 seconds")

    def stop(self):
        if hasattr(self, "process") and self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=4)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait(timeout=4)

    def api(self, route, data=None, *, reject=False, auth=True):
        # HTTPConnection does not follow redirects or consult proxy settings.
        conn = http.client.HTTPConnection(HOST, self.port, timeout=5)
        headers = {"Content-Type": "application/json"}
        if auth:
            headers["Authorization"] = "Bearer " + self.token
        body = None if data is None else json.dumps(data, ensure_ascii=False).encode()
        try:
            conn.request("GET" if data is None else "POST", "/api" + route, body, headers)
            res = conn.getresponse()
            raw = res.read()
        finally:
            conn.close()
        self.assertNotIn(self.token.encode(), raw, "Owner token leaked in HTTP response")
        if not auth:
            self.assertIn(res.status, (401, 403), route)
            return
        if reject:
            self.assertTrue(400 <= res.status < 500, f"{route} returned {res.status}")
            return
        self.assertEqual(res.status, 200, f"{route} returned {raw[:250]!r}")
        result = json.loads(raw)
        self.assertTrue({"paused", "goals", "jobs", "events"} <= result.keys())
        return result

    def wait_for(self, condition):
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            state = self.api("/state")
            if condition(state):
                return state
            time.sleep(0.1)
        summary = [(j["platform"] or j["kind"], j["status"], j["detail"])
                   for j in state["jobs"]]
        self.fail(f"Timed out waiting for jobs: {summary}")

    def test_auth_validation_and_local_isolation(self):
        self.api("/state", auth=False)
        self.api("/pause", {"paused": True}, auth=False)
        state = self.api("/state")
        self.assertFalse(state["paused"])
        self.assertEqual(state["platforms"], PLATFORMS)
        for key in ("goals", "jobs", "workers", "models", "publishable"):
            self.assertEqual(state[key], [], key)
        for invalid in (
            {"platforms": ["unknown/../channel"]}, {"platforms": []},
            {"platforms": ["淘宝", "淘宝"]}, {"reserved": 861}, {"qty": -1},
            {"price_cents": 0}, {"price_cents": 100_000_001},
            {"margin_pct": 100}, {"product": "A1\x00B"},
            {"title": " "}, {"use_models": True}, {"auto_publish": True},
            {"order": {"paid_cents": 999}},
        ):
            with self.subTest(invalid=invalid):
                self.api("/goals", plan(**invalid), reject=True)
        self.api("/goals/missing/order", {"action": "confirm"}, reject=True)
        self.api("/goals/missing/pause", {"paused": True}, reject=True)
        state = self.api("/state")
        self.assertEqual(state["goals"], [])
        self.assertEqual(state["jobs"], [])

    def test_campaign_revision_order_and_restart(self):
        self.api("/pause", {"paused": True})
        request = plan()
        # Simulate several clients retrying a single owner command concurrently.
        with ThreadPoolExecutor(max_workers=5) as pool:
            replies = list(pool.map(lambda _: self.api("/goals", request), range(5)))
        gid = replies[0]["goals"][0]["id"]
        order_route = f"/goals/{gid}/order"
        for state in replies:
            self.assertEqual([g["id"] for g in state["goals"]], [gid])
            self.assertTrue(state["paused"])
            self.assertEqual(len(state["jobs"]), len(PLATFORMS)+2)
            self.assertTrue(all(j["status"] == "queued" for j in state["jobs"]))
        self.api("/goals", {**request, "qty": 501}, reject=True)
        self.api(order_route, {"action": "confirm"}, reject=True)

        self.api("/pause", {"paused": False})
        state = self.wait_for(lambda s: all(j["status"] in ("ready", "done", "blocked")
                                            for j in s["jobs"]))
        jobs = state["jobs"]
        self.assertEqual(len({j["id"] for j in jobs}), len(PLATFORMS)+2)
        self.assertTrue(all(j["goal_id"] == gid for j in jobs))
        self.assertTrue(all("lease" not in j and "expires" not in j for j in jobs))
        self.assertEqual([(j["kind"], j["status"]) for j in jobs if j["kind"] != "content"],
                         [("inventory", "done"), ("quote", "done")])
        content = [j for j in jobs if j["kind"] == "content"]
        self.assertEqual([j["platform"] for j in content], PLATFORMS)
        for j in content:
            self.assertEqual(j["status"], "ready", (j["platform"], j["detail"]))
            self.assertFalse(j["receipt"])
            self.assertIn(request["product"], j["draft"]["body"])
            self.assertTrue(all(j["draft"][k].strip() for k in ("title", "body", "asset", "kind")))

        # A changed draft must be rechecked. The flagged claim must not be
        # stripped and silently accepted, even when all other channels passed.
        job = content[0]
        draft_route = f"/jobs/{job['id']}/draft"
        lookup = lambda s: next(j for j in s["jobs"] if j["id"] == job["id"])
        bad = {**job["draft"], "body": "A1 全网最低价"}
        self.api(draft_route, bad)
        state = self.wait_for(lambda s: lookup(s)["status"] == "blocked")
        self.assertEqual(lookup(state)["draft"], bad)
        revision = {**bad, "body": "A1 头戴式耳机，雾银与岩黑两款配色。"}
        self.api(draft_route, revision)
        state = self.wait_for(lambda s: lookup(s)["status"] == "ready")
        self.assertEqual(lookup(state)["draft"], revision)

        expected = {"unit_cents": 56000, "total_cents": 28_000_000,
                    "paid_cents": 0, "shipped": False}
        state = self.api(order_route, {"action": "confirm"})
        self.assertEqual(state["goals"][0]["order"], expected)
        self.api(order_route, {"action": "confirm"}, reject=True)
        self.api(order_route, {"action": "unknown"}, reject=True)
        deposit = {"action": "collect", "amount_cents": 1234, "request_id": secrets.token_hex(16)}
        expected["paid_cents"] = deposit["amount_cents"]
        with ThreadPoolExecutor(max_workers=4) as pool:
            for result in pool.map(lambda _: self.api(order_route, deposit), range(4)):
                self.assertEqual(result["goals"][0]["order"], expected)
        self.api(order_route, {**deposit, "amount_cents": 100}, reject=True)
        remaining = expected["total_cents"] - expected["paid_cents"]
        for cents in (-1, 0, remaining + 1):
            self.api(order_route, {**deposit, "request_id": secrets.token_hex(16),
                                   "amount_cents": cents}, reject=True)
        self.api(order_route, {"action": "ship"})
        expected["shipped"] = True
        self.api("/pause", {"paused": True})
        self.stop()
        self.start()

        # Read back before retrying, so a replay cannot mask lost state.
        state = self.api("/state")
        self.assertTrue(state["paused"])
        self.assertEqual(state["goals"][0]["id"], gid)
        self.assertEqual(state["goals"][0]["order"], expected)
        self.assertEqual(lookup(state)["draft"], revision)
        self.assertEqual(lookup(state)["status"], "ready")
        self.assertEqual(len(self.api("/goals", request)["goals"]), 1)
        self.assertEqual(self.api(order_route, deposit)["goals"][0]["order"], expected)
        final = {**deposit, "request_id": secrets.token_hex(16), "amount_cents": remaining}
        expected["paid_cents"] = expected["total_cents"]
        self.assertEqual(self.api(order_route, final)["goals"][0]["order"], expected)

    def test_insufficient_inventory_blocks_order(self):
        request = plan(platforms=["淘宝"], qty=661)
        state = self.api("/goals", request)
        gid = state["goals"][0]["id"]
        state = self.wait_for(lambda s: all(j["status"] in ("done", "blocked", "ready")
                                            for j in s["jobs"]))
        statuses = {j["kind"]: j["status"] for j in state["jobs"]}
        self.assertEqual(statuses, {"inventory": "blocked", "quote": "done", "content": "ready"})
        self.api(f"/goals/{gid}/order", {"action": "confirm"}, reject=True)
        self.assertIsNone(self.api("/state")["goals"][0]["order"])
        stock_route = f"/goals/{gid}/stock"
        self.api(stock_route, {"stock": 1, "reserved": 2}, reject=True)
        self.api(stock_route, {"stock": 1000, "reserved": 200})
        self.wait_for(lambda s: all(j["status"] in ("done", "ready") for j in s["jobs"]))
        self.assertEqual(self.api("/goals", request)["goals"][0]["stock"], 1000)
        self.api(f"/goals/{gid}/order", {"action":"confirm"})
        self.api(stock_route, {"stock": 1200, "reserved": 200}, reject=True)


if __name__ == "__main__":
    unittest.main(verbosity=2)
