"""Run python3 tests/bridge.py after cargo build --locked --bin qcopc.

The actual scheduler, SQLite store and HTTP client talk only to an ephemeral
loopback server. No external credentials, model calls or posts are required.
"""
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


FIRST = "/primary/v1/chat/completions"
SECOND = "/backup/v1/chat/completions"
PUBLISH = "/publish"
CHANNELS = ["微博", "X"]
GOOD_TEXT = "A1 头戴式耳机，通勤时你会选雾银还是岩黑？"
BAD_TEXT = "全网最低价"
RECEIPT = "bridge-weibo-001"


class Bridge(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        case = self.server.case
        raw = self.rfile.read(int(self.headers["Content-Length"]))
        token = case.keys.get(self.path)
        valid = token and self.headers.get("Authorization") == "Bearer " + token
        if not valid or case.has_secret(raw):
            case.invalid_request.set()
            self.send_error(403)
            return
        data = json.loads(raw)
        key = self.headers.get("Idempotency-Key")
        with case.lock:
            case.calls.append((self.path, data, key, time.time()))

        code = 200
        if self.path == FIRST:
            # Simulate a misbehaving provider reflecting its credential in an error.
            code = 503
            reply = {"error": token}
        elif self.path == SECOND:
            prompt = json.loads(data["messages"][1]["content"])
            body = GOOD_TEXT if prompt["platform"] == "微博" else BAD_TEXT
            if prompt["product"] == "changed-price":
                body = "新品 ¥1"
            draft = {**prompt["draft"], "body": body}
            reply = {"choices": [{"message": {"content": json.dumps(draft)}}]}
        else:
            case.received.set()
            case.release.wait(timeout=12)
            reply = {"published": True, "diagnostic": token}
            if data["platform"] == "微博":
                reply["receipt_id"] = RECEIPT
            # X omits receipt_id, so even HTTP 200 cannot be considered success.
        response = json.dumps(reply).encode()
        try:
            self.send_response(code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(response)))
            self.end_headers()
            self.wfile.write(response)
        except ConnectionError:
            # The crash test intentionally terminates the client before its receipt.
            pass


def content(state):
    return {j["platform"]: j for j in state["jobs"] if j["kind"] == "content"}


class BridgeTest(unittest.TestCase):
    wait_for = smoke.Smoke.wait_for
    stop = smoke.Smoke.stop

    def setUp(self):
        self.assertTrue(smoke.BINARY.is_file(), "Run cargo build --locked --bin qcopc")
        self.keys = {k: secrets.token_hex(32) for k in ("owner", FIRST, SECOND, PUBLISH)}
        self.calls = []
        self.lock = threading.Lock()
        self.invalid_request = threading.Event()
        self.received = threading.Event()
        self.release = threading.Event()
        self.release.set()
        data = tempfile.TemporaryDirectory(prefix="qcopc-bridge-")
        self.addCleanup(data.cleanup)
        self.data = Path(data.name)
        self.log = self.data / "server.log"
        server = ThreadingHTTPServer((smoke.HOST, 0), Bridge)
        server.case = self
        self.addCleanup(server.server_close)
        self.base = f"http://{smoke.HOST}:{server.server_port}"
        thread = threading.Thread(target=server.serve_forever, args=(0.05,), daemon=True)
        thread.start()
        self.addCleanup(thread.join, 2)
        self.addCleanup(server.shutdown)
        self.addCleanup(self.check_private)
        self.addCleanup(self.release.set)
        self.addCleanup(self.stop)
        self.start()

    def has_secret(self, raw):
        return any(token.encode() in raw for token in self.keys.values())

    def check_private(self):
        self.assertFalse(self.invalid_request.is_set(), "Unexpected route, payload or credential")
        for path in self.data.iterdir():
            if path.is_file():
                self.assertFalse(self.has_secret(path.read_bytes()), "Credential persisted on disk")

    def start(self, channels=CHANNELS, account="brand-01"):
        env = {k: v for k, v in os.environ.items() if not k.startswith("QCO_")}
        models = [
            {"label": "主模型", "base_url": self.base + "/primary/v1",
             "model": "first", "key_env": "QCO_FIRST_KEY"},
            {"label": "备用模型", "base_url": self.base + "/backup/v1",
             "model": "second", "key_env": "QCO_SECOND_KEY"},
        ]
        env.update(QCO_BIND=smoke.HOST + ":0", QCO_DATA_DIR=str(self.data),
                   QCO_TOKEN=self.keys["owner"], QCO_MODELS=json.dumps(models),
                   QCO_FIRST_KEY=self.keys[FIRST], QCO_SECOND_KEY=self.keys[SECOND],
                   QCO_PUBLISH_TOKEN=self.keys[PUBLISH], QCO_PUBLISH_URL=self.base + PUBLISH,
                   QCO_PUBLISH_SCOPES=json.dumps({"X":"x:98765"}),QCO_PUBLISH_ALLOWLIST=",".join(channels), QCO_PUBLISH_ACCOUNT=account)
        # Bind port 0 in the child to avoid reserving and releasing a port before startup.
        with self.log.open("ab") as log:
            offset = log.tell()
            self.process = subprocess.Popen([str(smoke.BINARY)], cwd=smoke.ROOT, env=env,
                                            stdin=subprocess.DEVNULL, stdout=log,
                                            stderr=subprocess.STDOUT)
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            self.assertIsNone(self.process.poll(), "QCOPC exited at startup")
            port = re.search(rb"http://127\.0\.0\.1:(\d+)\s", self.log.read_bytes()[offset:])
            if port:
                self.port = int(port[1])
                self.target = self.api("/state")["publish_target"]
                self.assertTrue(self.target.startswith(account + "#"))
                return
            time.sleep(0.04)
        self.fail("Server failed to announce an ephemeral port")

    def api(self, route, data=None, *, reject=False, auth="owner"):
        conn = http.client.HTTPConnection(smoke.HOST, self.port, timeout=5)
        try:
            conn.request("GET" if data is None else "POST", "/api" + route,
                         None if data is None else json.dumps(data).encode(),
                         {"Content-Type": "application/json",
                          "Authorization": "Bearer " + self.keys[auth]})
            result = conn.getresponse()
            raw = result.read()
        finally:
            conn.close()
        self.assertFalse(self.has_secret(raw), "Credential leaked in API response")
        expected = 401 if auth != "owner" else (400 if reject else 200)
        self.assertEqual(result.status, expected, route)
        return json.loads(raw)

    def calls_to(self, path):
        with self.lock:
            return [(data, key, at) for dest, data, key, at in self.calls if dest == path]

    def test_publish_scope_validation_and_live_only_spacing(self):
        self.api("/pause", {"paused": True})
        plan = smoke.plan(platforms=CHANNELS, auto_publish=True, publish_target=self.target)
        mixed = {**plan, "platforms": ["抖音", "微博", "小红书", "X"]}
        # Even when every platform is allowed, malformed consent must never
        # fall back to the legacy "publish all selected" behavior.
        for scope in (None, [], ["微博", "微博"], ["X", "微博"], ["unknown"]):
            with self.subTest(scope=scope):
                self.api("/goals", {**plan, "publish_platforms": scope}, reject=True)
        self.api("/goals", {**plan, "platforms": ["微博"], "publish_platforms": ["X"]}, reject=True)
        self.api("/goals", smoke.plan(platforms=CHANNELS, publish_platforms=["X"]), reject=True)
        self.api("/goals", mixed, reject=True)
        self.api("/goals", {**mixed, "publish_platforms": ["抖音"]}, reject=True)
        self.api("/goals", {**mixed, "publish_platforms": ["微博"], "publish_target": "stale"}, reject=True)
        self.assertFalse(self.api("/state")["goals"])

        due = int(time.time()) + 3600
        state = self.api("/goals", {**mixed, "publish_platforms": CHANNELS,
                                    "start_at": due, "interval_min": 7})
        self.assertEqual({p: j["due_at"] for p, j in content(state).items()},
                         {"抖音": 0, "微博": due, "小红书": 0, "X": due + 420})
        self.assertFalse(self.calls_to(PUBLISH))

    def test_publish_until_must_follow_the_last_live_slot(self):
        self.api("/pause", {"paused": True})
        plan = smoke.plan(platforms=["抖音", "微博", "小红书", "X"], auto_publish=True,
                          publish_target=self.target, publish_platforms=CHANNELS, interval_min=2)
        start = int(time.time()) + 3600
        last = start + 120
        for cutoff in (None, 0, -1, int(time.time()) - 1, 4102444801):
            with self.subTest(cutoff=cutoff):
                self.api("/goals", dict(plan, publish_until=cutoff), reject=True)
        self.api("/goals", smoke.plan(platforms=["微博"], publish_until=start), reject=True)
        for cutoff in (start + 1, last):
            self.api("/goals", dict(plan, start_at=start, publish_until=cutoff), reject=True)
        self.assertFalse(self.api("/state")["goals"])
        state = self.api("/goals", dict(plan, start_at=start, publish_until=last + 1))
        self.assertEqual(content(state)["X"]["due_at"], last)
        self.assertEqual(state["goals"][0]["publish_until"], last + 1)
        self.assertFalse(self.calls_to(PUBLISH))

    def test_paused_campaign_expires_offline_and_stays_local_after_stock_and_edit(self):
        # A shortage holds the post even though its draft has passed review.
        cutoff = int(time.time()) + 5
        request = smoke.plan(platforms=["微博"], auto_publish=True, publish_target=self.target,
                             publish_until=cutoff, stock=250, reserved=200, qty=500)
        goal = self.api("/goals", request)["goals"][0]
        state = self.wait_for(lambda s: content(s)["微博"]["status"] == "scheduled")
        original = content(state)["微博"]
        self.api("/pause", {"paused": True})
        self.stop()
        time.sleep(max(0, cutoff - time.time()))
        self.start()
        # Startup must retire overdue schedules even while dispatch is paused.
        state = self.api("/state")
        self.assertTrue(state["paused"])
        self.assertTrue(state["goals"][0]["publish_expired"])
        self.assertEqual(content(state)["微博"]["status"], "ready")
        self.assertEqual(content(state)["微博"]["draft"], original["draft"])
        self.api("/pause", {"paused": False})
        self.api(f"/goals/{goal['id']}/stock", {"stock": 850, "reserved": 200})
        revision = {**original["draft"], "body": GOOD_TEXT}
        self.api(f"/jobs/{original['id']}/draft", revision)
        state = self.wait_for(lambda s: all(j["status"] in ("ready", "done") for j in s["jobs"]))
        self.assertEqual(content(state)["微博"]["draft"], revision)
        replay = self.api("/goals", request)
        self.assertEqual([g["id"] for g in replay["goals"]], [goal["id"]])
        self.api("/goals", dict(request, publish_until=cutoff + 3600), reject=True)
        self.api("/goals", {k: v for k, v in request.items() if k != "publish_until"}, reject=True)
        self.assertFalse(self.calls_to(PUBLISH))

    def test_inflight_publication_keeps_its_late_receipt(self):
        self.release.clear()
        cutoff = int(time.time()) + 5
        plan = smoke.plan(platforms=["微博"], auto_publish=True, publish_target=self.target,
                          publish_until=cutoff, publish_platforms=["微博"])
        self.api("/goals", plan)
        self.assertTrue(self.received.wait(timeout=8))
        state = self.wait_for(lambda s: s["goals"][0].get("publish_expired"))
        self.assertEqual(content(state)["微博"]["status"], "publishing")
        self.release.set()
        state = self.wait_for(lambda s: content(s)["微博"]["status"] == "published")
        delivered = content(state)["微博"]
        self.assertEqual(delivered["receipt"], RECEIPT)
        self.stop()
        self.start()
        self.assertEqual(content(self.api("/goals", plan))["微博"], delivered)
        post, = self.calls_to(PUBLISH)
        self.assertEqual(post[1], delivered["id"])
        self.assertLess(post[2], cutoff)
        self.assertNotIn("publish_until", post[0])

    def test_mixed_goal_keeps_unselected_channels_local_after_restart(self):
        # X is on the server allowlist but not authorized for this specific goal.
        request = smoke.plan(platforms=["X", "微博", "小红书"], auto_publish=True,
                             publish_target=self.target, publish_platforms=["微博"])
        goal = self.api("/goals", request)["goals"][0]
        self.api("/goals", {**request, "publish_platforms": ["X", "微博"]}, reject=True)
        state = self.wait_for(lambda s: content(s)["微博"]["status"] == "published"
                              and all(content(s)[p]["status"] == "ready" for p in ("X", "小红书")))
        jobs = content(state)
        self.assertEqual(jobs["微博"]["receipt"], RECEIPT)
        self.api("/pause", {"paused": True})
        revision = {**jobs["X"]["draft"], "body": GOOD_TEXT}
        self.api(f"/jobs/{jobs['X']['id']}/draft", revision)
        self.api(f"/goals/{goal['id']}/stock", {"stock": 850, "reserved": 200})
        self.stop()
        self.start()
        self.assertEqual(self.api("/state")["goals"][0]["publish_platforms"], ["微博"])
        self.assertEqual([g["id"] for g in self.api("/goals", request)["goals"]], [goal["id"]])
        self.api("/pause", {"paused": False})
        state = self.wait_for(lambda s: all(j["status"] in ("done", "ready", "published")
                                            for j in s["jobs"]))
        self.assertEqual(content(state)["X"]["draft"], revision)
        self.assertEqual({p: j["status"] for p, j in content(state).items()},
                         {"X": "ready", "微博": "published", "小红书": "ready"})
        self.assertEqual([(post["platform"], key) for post, key, _ in self.calls_to(PUBLISH)],
                         [("微博", jobs["微博"]["id"])])

    def test_routing_review_schedule_and_owner_resolution(self):
        initial = self.api("/state")
        self.assertEqual(initial["models"], ["主模型", "备用模型"])
        self.assertEqual(initial["publishable"], CHANNELS)
        self.api("/goals", smoke.plan(platforms=["抖音"], auto_publish=True, publish_target=self.target), reject=True)
        self.assertEqual(self.api("/state")["goals"], [])

        due = int(time.time()) + 5
        request = smoke.plan(platforms=CHANNELS, start_at=due, use_models=True, auto_publish=True, publish_target=self.target)
        created = self.api("/goals", request)
        gid = created["goals"][0]["id"]
        state = self.wait_for(lambda s: all(j["status"] == "scheduled" for j in content(s).values()))
        jobs = content(state)
        self.assertEqual(set(jobs), set(CHANNELS))
        self.assertTrue(all(j["due_at"] == due for j in jobs.values()))
        self.assertFalse(self.calls_to(PUBLISH))
        self.assertEqual(jobs["微博"]["model"], "备用模型")
        self.assertEqual(jobs["微博"]["draft"]["body"], GOOD_TEXT)
        self.assertEqual(jobs["X"]["model"], "本地模板（复验）")
        self.assertEqual(jobs["X"]["attempts"], 2)
        self.assertNotIn(BAD_TEXT, json.dumps(state, ensure_ascii=False))

        # Check that only the public fields of each plan travel to the two providers.
        prompts = {}
        for endpoint, model in ((FIRST, "first"), (SECOND, "second")):
            calls = self.calls_to(endpoint)
            self.assertEqual(len(calls), 2)
            for payload, key, at in calls:
                self.assertIsNone(key)
                self.assertEqual(payload["model"], model)
                info = json.loads(payload["messages"][1]["content"])
                self.assertEqual(set(info), {"platform", "draft", "product", "audience",
                                             "price_cents", "selling_points"})
                platform = info["platform"]
                if endpoint == FIRST:
                    prompts[platform] = (info, at)
                else:
                    self.assertEqual(info, prompts[platform][0])
                    self.assertGreaterEqual(at, prompts[platform][1])
        self.assertEqual(jobs["X"]["draft"], prompts["X"][0]["draft"])

        final = self.wait_for(lambda s: content(s)["微博"]["status"] == "published"
                              and content(s)["X"]["status"] == "unknown")
        survivor = content(final)["X"]
        self.assertFalse(survivor["receipt"])
        self.assertEqual(content(final)["微博"]["receipt"], RECEIPT)
        posts = self.calls_to(PUBLISH)
        self.assertEqual(len(posts), 2)
        self.assertEqual({key for _, key, _ in posts}, {j["id"] for j in jobs.values()})
        for body, key, at in posts:
            self.assertGreaterEqual(at, due, "A post was sent before its scheduled time")
            job = jobs[body["platform"]]
            self.assertEqual(key, job["id"])
            self.assertEqual(body, {"job_id": key, "product": request["product"],
                                    "platform": job["platform"], "draft": job["draft"]})

        self.stop()
        self.start()
        self.assertEqual(content(self.api("/state"))["X"], survivor)
        self.assertEqual(self.api("/goals", request)["goals"][0]["id"], gid)
        time.sleep(0.85)  # Allow several scheduler ticks with the owner absent.
        self.assertEqual(content(self.api("/state"))["X"]["status"], "unknown")
        route = f"/jobs/{survivor['id']}/resolve"
        self.api(route, {"receipt": "verified-x"}, auth=PUBLISH)
        self.api(route, {"receipt": RECEIPT}, reject=True)
        self.api(route, {"receipt": " "}, reject=True)
        resolved = self.api(route, {"receipt": "verified-x"})
        self.assertEqual(content(resolved)["X"]["status"], "published")
        self.assertEqual(content(resolved)["X"]["receipt"], "verified-x")
        self.api(route, {"receipt": "second-claim"}, reject=True)
        self.assertEqual(self.calls_to(PUBLISH), posts)
        self.assertEqual(len(self.calls_to(FIRST)), 2)
        self.assertEqual(len(self.calls_to(SECOND)), 2)

    def test_pause_restart_resume_and_crash_before_ack(self):
        self.release.clear()
        self.api("/pause", {"paused": True})
        goal = self.api("/goals", smoke.plan(platforms=["微博"], auto_publish=True, publish_target=self.target))["goals"][0]
        route = f"/goals/{goal['id']}/pause"
        self.api(route, {"paused": True})
        self.stop()
        self.start()
        paused = self.api("/state")
        self.assertTrue(paused["paused"] and paused["goals"][0]["paused"])
        self.api("/pause", {"paused": False})
        self.assertFalse(self.received.wait(timeout=0.85))
        self.assertEqual(content(self.api("/state"))["微博"]["status"], "queued")
        self.api(route, {"paused": False})
        self.assertTrue(self.received.wait(timeout=10), "No delivery after resume")
        current = content(self.api("/state"))["微博"]
        self.assertEqual(current["status"], "publishing")
        # A platform may already have received the POST when the scheduler crashes.
        self.process.kill()
        self.process.wait(timeout=5)
        self.release.set()
        self.start()
        time.sleep(0.9)
        job = content(self.api("/state"))["微博"]
        self.assertEqual(job["status"], "unknown")
        self.assertFalse(job["receipt"])
        self.assertEqual([key for _, key, _ in self.calls_to(PUBLISH)], [job["id"]])
        self.assertFalse(self.calls_to(FIRST) or self.calls_to(SECOND))

    def test_change_of_account_preserves_only_a_draft(self):
        self.api("/pause", {"paused": True})
        plan = smoke.plan(platforms=["微博"], auto_publish=True, publish_target=self.target)
        self.api("/goals", plan)
        self.stop()
        self.start(account="brand-02")
        self.api("/goals", {**plan, "request_id": "stale-form"}, reject=True)
        self.api("/pause", {"paused": False})
        state = self.wait_for(lambda s: content(s)["微博"]["status"] == "ready")
        self.assertIn("账号", content(state)["微博"]["detail"])
        self.assertFalse(self.calls_to(PUBLISH))

    def test_product_safety_and_duplicate_receipts(self):
        plan = smoke.plan(platforms=["微博"], auto_publish=True, publish_target=self.target)
        self.api("/goals", {**plan, "audience": "user@example.com"}, reject=True)
        self.api("/goals", plan)
        self.wait_for(lambda s: content(s)["微博"]["status"] == "published")
        self.api("/goals", {**plan, "request_id": "another", "title": "Second"})
        state = self.wait_for(lambda s: any(j["status"] == "unknown" for j in s["jobs"]))
        self.assertEqual(sum(j["status"] == "published" for j in state["jobs"]), 1)
        self.assertEqual(len(self.calls_to(PUBLISH)), 2)

    def test_false_model_price_reverts_to_verified_draft(self):
        self.api("/goals", smoke.plan(platforms=["微博"], product="changed-price",
                                      use_models=True, auto_publish=True, publish_target=self.target))
        state = self.wait_for(lambda s: content(s)["微博"]["status"] == "published")
        self.assertEqual(content(state)["微博"]["model"], "本地模板（复验）")
        post = self.calls_to(PUBLISH)[0][0]["draft"]["body"]
        self.assertIn("¥699", post)
        self.assertNotIn("¥1", post)

    def test_revoke_channel_before_dispatch(self):
        self.api("/pause", {"paused": True})
        self.api("/goals", smoke.plan(platforms=["微博"], auto_publish=True, publish_target=self.target))
        self.stop()
        self.start(channels=["X"])
        self.api("/pause", {"paused": False})
        state = self.wait_for(lambda s: content(s)["微博"]["status"] == "ready")
        self.assertEqual(state["publishable"], ["X"])
        self.assertFalse(self.calls_to(PUBLISH))


if __name__ == "__main__":
    unittest.main(verbosity=2)
