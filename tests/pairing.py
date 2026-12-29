"""Pairing boundaries, restart, revocation and quota checks on loopback only."""
from concurrent.futures import ThreadPoolExecutor
import http.client
import json
import os
import sys
from unittest.mock import patch
import subprocess
import time
import unittest

import fleet
import smoke

sys.path.insert(0, str(smoke.ROOT / "node"))
import qcopc_node as node


class Pairing(unittest.TestCase):
    def setUp(self):
        self.host = fleet.Fleet()
        self.addCleanup(self.host.doCleanups)
        self.host.setUp()
        self.call = self.host.call
        self.keys = self.host.keys

    def offer(self, name="office", capabilities=None, limit=10):
        invitation = self.call("/fleet/invite", dict(name=name,
            capabilities=capabilities or ["copy"], daily_limit=limit))
        self.assertTrue(0 < invitation["expires"] - time.time() <= 601)
        self.keys["code"] = invitation["code"]

    def pair(self, **settings):
        self.offer(**settings)
        joined = self.call("/node/join", {}, "code")
        self.keys["paired"] = joined["token"]

    def test_only_one_redeemer_and_no_plaintext_in_storage(self):
        self.offer()
        self.keys["old_code"] = self.keys["code"]
        self.offer()
        self.call("/node/join", {}, "old_code", 401)

        def redeem(_):
            con = http.client.HTTPConnection("127.0.0.1", self.host.port, timeout=5)
            try:
                con.request("POST", "/api/node/join", "{}", {
                    "Authorization": "Bearer " + self.keys["code"], "Content-Type": "application/json"})
                response = con.getresponse()
                return response.status, json.loads(response.read())
            finally:
                con.close()

        with ThreadPoolExecutor(max_workers=8) as pool:
            replies = list(pool.map(redeem, range(8)))
        self.assertCountEqual([status for status, _ in replies], [200] + [401] * 7)
        paired, = [r for status, r in replies if status == 200]
        self.keys["paired"] = paired["token"]
        self.assertEqual(set(paired), {"token", "name", "capabilities"})
        self.assertEqual(paired["capabilities"], ["copy"])
        self.call("/node/join", {}, "code", 401)
        self.call("/state", user="paired", status=401)
        self.call("/state", user="code", status=401)
        self.call("/fleet/revoke/office", {}, "paired", 401)
        self.call("/node/claim", {"capabilities": ["copy"]}, "code", 401)
        self.call("/node/claim", {"capabilities": ["video"]}, "paired", 400)
        self.call("/node/claim", {"capabilities": []}, "paired")
        self.call("/node/claim", {"capabilities": ["copy"], "tools": {"copy": "LM Studio"}}, "paired")
        state = self.call("/state")
        self.assertNotIn("digest", json.dumps(state["fleet"]))
        self.assertTrue(state["fleet"]["pairing"])
        self.offer(name="pending")
        fleet.stop(self.host.srv)
        for file in self.host.folder.glob("qcopc.sqlite*"):
            raw = file.read_bytes()
            for key in self.keys.values():
                self.assertFalse(key.encode() in raw)
        self.host.start()
        self.call("/node/join", {}, "code", 401)
        self.call("/node/claim", {"capabilities": ["copy"]}, "paired")
        node, = [n for n in self.call("/state")["fleet"]["nodes"] if n["paired"]]
        self.assertEqual((node["name"], node["daily_limit"]), ("office", 10))
        self.assertFalse(node["tools"])

    def test_untrusted_input_and_role_separation(self):
        params = {"name": "office", "capabilities": ["copy"]}
        for user in ("a", "bridge"):
            self.call("/fleet/invite", params, user, 401)
            self.call("/node/join", {}, user, 401)
        self.call("/fleet/revoke/a", {}, status=400)
        for invalid in (dict(name="a"), dict(name=".."), dict(name="本机"), dict(name="a/a"),
                        dict(capabilities=[]), dict(capabilities=["copy", "copy"]),
                        dict(capabilities=["shell"]), dict(daily_limit=0)):
            self.call("/fleet/invite", {**params, **invalid}, status=400)
        self.pair()
        self.call("/fleet/invite", params, status=400)
        for bad in ("x" * 81, "file:///path", "a\nb", self.keys["owner"],
                    self.keys["paired"], self.keys["code"]):
            self.call("/node/claim", {"capabilities": ["copy"], "tools": {"copy": bad}}, "paired", 400)
        self.call("/node/claim", {"capabilities": ["copy"], "tools": {"poster": "bad"}}, "paired", 400)
        for backups in (["x"] * 2, ["main"], ["m" + str(i) for i in range(6)], [self.keys["paired"]]):
            self.call("/node/claim", {"capabilities": ["copy"], "tools": {"copy": "main"},
                                      "standby_models": backups}, "paired", 400)
        for bad in ("x" * 201, "account " + self.keys["paired"], "pair#" + self.keys["code"]):
            self.call("/goals", smoke.plan(campaign_brief=bad), status=400)
        self.assertFalse(self.call("/state")["goals"])

    def test_revoke_in_flight_fences_lease_and_keeps_spent_quota(self):
        self.pair(limit=1)
        self.call("/goals", smoke.plan(platforms=["微博"], node_copy=True))
        request = {"capabilities": ["copy"], "heartbeat": True}
        task = self.call("/node/claim", request, "paired")["task"]
        lease = {k: task[k] for k in ("id", "lease")}
        self.call("/node/heartbeat", lease, "a", 400)
        self.call("/node/heartbeat", {**lease, "lease": "wrong"}, "paired", 400)
        self.call("/node/heartbeat", lease, "paired")
        state = self.call("/fleet/revoke/office", {})
        self.assertEqual(state["fleet"]["tasks"][0]["state"], "queued")
        self.keys["previous"] = self.keys["paired"]
        self.pair(limit=1)
        self.call("/node/claim", request, "previous", 401)
        self.call("/node/heartbeat", lease, "previous", 401)
        self.call("/node/finish", dict(lease, draft=task["draft"]), "previous", 401)
        self.call("/node/finish", dict(lease, draft=task["draft"]), "paired", 400)
        self.assertIsNone(self.call("/node/claim", request, "paired")["task"])
        node, = [n for n in self.call("/state")["fleet"]["nodes"] if n["paired"]]
        self.assertEqual(node["today"], 1)
        next_task = self.host.claim("a")
        self.assertEqual(task["id"], next_task["id"])
        self.assertNotEqual(lease["lease"], next_task["lease"])
        self.call("/node/heartbeat", {k: next_task[k] for k in lease}, "a", 400)
        self.assertEqual(self.call("/state")["fleet"]["tasks"][0]["expires"] -
                         self.call("/state")["fleet"]["tasks"][0]["updated_at"], 180)

    def test_host_restarts_fence_leases_without_blaming_the_paired_tool(self):
        self.pair(limit=3)
        self.call("/goals", smoke.plan(platforms=["微博"], node_copy=True))
        request = dict(capabilities=["copy"], heartbeat=True)
        leases = set()
        for attempt in range(1, 4):
            task = self.call("/node/claim", request, "paired")["task"]
            self.assertIsNotNone(task)
            self.assertNotIn(task["lease"], leases)
            leases.add(task["lease"])
            fleet.stop(self.host.srv)
            self.host.start()
            old = {k: task[k] for k in ("id", "lease")}
            self.call("/node/heartbeat", old, "paired", 400)
            self.call("/node/finish", dict(old, draft=task["draft"]), "paired", 400)
            pool = self.call("/state")["fleet"]
            node, = [item for item in pool["nodes"] if item["paired"]]
            self.assertEqual((node["today"], node["score"]["failed"]), (attempt, 0))
            tool = node["score"]["tools"]["copy"]
            self.assertEqual((tool["failed"], tool["streak"], tool["cooling"]), (0, 0, False))
            work, = pool["tasks"]
            self.assertEqual((work["id"], work["attempts"]), (task["id"], attempt))
            self.assertEqual(work["state"], "queued" if attempt < 3 else "fallback")
        self.assertIsNone(self.call("/node/claim", request, "paired")["task"])
        self.host.wait(lambda s: s["jobs"][-1]["status"] == "ready")
        self.assertFalse(self.host.posts)

    def test_failed_review_rotates_models_only_between_paid_slots(self):
        self.pair(limit=2)
        self.call("/goals", smoke.plan(platforms=["微博"], node_copy=True))
        original = node.post
        calls = []

        def service(url, key, data, *args, **kwargs):
            if url.startswith(self.host.server + "/api/node/"):
                return original(url, key, data, *args, **kwargs)
            calls.append((data["model"], bool(key)))
            info = json.loads(data["messages"][1]["content"])
            draft = info["draft"]
            if len(calls) == 1:
                draft["body"] = info["product"] + " ¥1"
            return {"choices": [{"message": {"content": json.dumps(draft)}}]}

        catalogs = [{"models": [{"name": "local-1"}]}, {"data": [{"id": "local-2"}]}]
        token = self.keys["paired"]
        with patch.dict(os.environ, self.host.env, clear=True), patch.object(
                node, "local_catalog", side_effect=catalogs), patch.object(node, "post", service):
            tools = node.discover({"copy"}, token, True)
            self.assertTrue(node.run_once(self.host.server, token, tools))
            self.assertEqual(calls, [("local-1", False)])
            pending, = self.call("/state")["fleet"]["tasks"]
            self.assertEqual((pending["state"], pending["attempts"]), ("queued", 1))
            self.assertTrue(node.run_once(self.host.server, token, tools))
        end = self.host.wait(lambda s: s["jobs"][-1]["status"] == "ready")
        self.assertEqual(calls, [("local-1", False), ("local-2", False)])
        self.assertEqual(end["jobs"][-1]["model"], "LM Studio · local-2")
        worker, = [n for n in end["fleet"]["nodes"] if n["paired"]]
        self.assertEqual(worker["standby_models"], ["Ollama · local-1"])
        self.assertEqual((worker["today"], worker["score"]["failed"], worker["score"]["accepted"]),
                         (2, 1, 1))
        self.assertFalse(self.host.posts)

    def test_same_name_repair_cannot_retrieve_an_old_receipt(self):
        self.pair()
        self.call("/goals", smoke.plan(node_copy=True, platforms=["微博"]))
        task = self.call("/node/claim", dict(capabilities=["copy"], heartbeat=True), "paired")["task"]
        result = {k: task[k] for k in ("id", "lease", "draft")}
        self.assertTrue(self.call("/node/finish", result, "paired")["accepted"])
        self.assertTrue(self.call("/node/finish", result, "paired")["accepted"])
        self.keys["retired"] = self.keys["paired"]
        self.call("/fleet/revoke/office", {})
        self.pair()
        self.call("/node/finish", result, "retired", 401)
        self.call("/node/finish", result, "paired", 400)

    def test_cannot_downgrade_paired_host_to_unauthenticated_or_reuse_identity(self):
        self.pair()
        fleet.stop(self.host.srv)
        base = dict(self.host.env, QCO_BIND="127.0.0.1:0", QCO_DATA_DIR=self.host.tmp.name)
        for config in ({}, dict(QCO_TOKEN=self.keys["paired"]), dict(
                QCO_TOKEN=self.keys["owner"], QCO_NODE_KEY_CONFLICT=self.keys["a"],
                QCO_NODES=json.dumps([dict(name="office", capabilities=["copy"],
                                          key_env="QCO_NODE_KEY_CONFLICT")]))):
            result = subprocess.run([smoke.BINARY], env={**base, **config}, timeout=6, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            for key in self.keys.values():
                self.assertFalse(key.encode() in result.stdout + result.stderr)


if __name__ == "__main__":
    unittest.main(verbosity=2)
