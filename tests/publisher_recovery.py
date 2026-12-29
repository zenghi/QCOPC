"""Recovery of loopback mock posts and their original mobile buyer links."""
from concurrent.futures import ThreadPoolExecutor
import http.client
import json
import shutil
import threading
import time
import unittest
from uuid import uuid4

from playwright.sync_api import sync_playwright

import auto_referrals as demo
from auto_referrals_browser import reader_checkout
from sim_publisher import Publisher


class LostAck(demo.PublisherAndMerchant):
    def reply(self, data):
        host = self.server.host
        if self.path == "/sim/publish" and (len(host.publish_calls) == 1 or host.drop_all):
            # The publisher committed successfully. Discard all in-process
            # state and close before the scheduler receives even one header.
            host.publisher = Publisher(host.publisher.path)
            host.committed.set()
            host.release.wait(8)
            self.close_connection = True
            return
        super().reply(data)


class PublisherRecovery(unittest.TestCase):
    def setUp(self):
        self.h = demo.Automatic()
        self.addCleanup(self.h.doCleanups)
        self.h.setUp()
        self.h.drop_all = False
        self.h.committed = threading.Event()
        self.h.release = threading.Event()
        self.h.release.set()
        self.addCleanup(self.h.release.set)

    def deliver(self, post, status=200, *, auth=True, key=None):
        h = self.h
        conn = http.client.HTTPConnection("127.0.0.1", h.mock.server_port, timeout=5)
        headers = {"Content-Type": "application/json", "Idempotency-Key": key or post["job_id"]}
        if auth:
            headers["Authorization"] = "Bearer " + h.keys["publisher"]
        try:
            conn.request("POST", "/sim/publish", json.dumps(post).encode(), headers)
            reply = conn.getresponse()
            self.assertEqual(reply.status, status)
            data = reply.read()
            if status == 200:
                self.assertEqual(json.loads(data), {"published": True, "receipt_id": post["source"]})
        finally:
            conn.close()

    def test_lost_ack_restores_both_paths(self):
        h = self.h
        h.mock.RequestHandlerClass = LostAck
        # No test-side registration of receipts or buyer links.
        goal = h.api("/goals", h.plan())["goals"][0]
        state = h.wait_for(lambda s: any(j["status"] == "published" for j in s["jobs"]))
        job, = (j for j in state["jobs"] if j["goal_id"] == goal["id"] and j["status"] == "published")
        source = "sim-" + job["id"]
        self.assertEqual(job["receipt"], source)
        self.assertEqual(h.publish_calls, [job["id"]] * 2)
        original, = h.posts
        self.assertEqual(original[1]["source"], source)
        with sync_playwright() as pw:
            browser = pw.chromium.launch(executable_path=shutil.which("chromium"))
            try:
                direct = reader_checkout(h, browser, source, False)
                assisted = reader_checkout(h, browser, source, True)
            finally:
                browser.close()
        self.assertNotEqual(direct["order"], assisted["order"])
        row, = h.report()["sources"]
        self.assertEqual((row["orders"], row["direct"], row["qualified_leads"], row["received_cents"]),
                         (2, 1, 1, 0))
        self.assertEqual(h.posts, [original])

    def interrupted(self, mode):
        h = self.h
        h.mock.RequestHandlerClass = LostAck
        h.drop_all = mode == "twice"
        h.release.clear()
        end = int(time.time()) + (5 if mode == "expire" else 120)
        goal = h.api("/goals", h.plan(publish_until=end))["goals"][0]
        self.assertTrue(h.committed.wait(8))
        if mode == "goal":
            h.api("/goals/"+goal["id"]+"/pause", {"paused": True})
        elif mode == "global":
            h.api("/pause", {"paused": True})
        elif mode == "expire":
            time.sleep(max(0, end-time.time()+0.1))
        h.release.set()
        state = h.wait_for(lambda s: any(j["status"] == "unknown" for j in s["jobs"]))
        job, = (j for j in state["jobs"] if j["status"] == "unknown")
        self.assertEqual(h.publish_calls, [job["id"]] * (2 if h.drop_all else 1))
        self.assertEqual(len(h.posts), 1)
        self.assertFalse(h.report()["sources"])
        self.assertFalse(job["receipt"])

    def test_pause_during_delivery_stops_retry(self):
        self.interrupted("global")

    def test_goal_pause_during_delivery_stops_retry(self):
        self.interrupted("goal")

    def test_expiry_during_delivery_stops_retry(self):
        self.interrupted("expire")

    def test_lost_second_response_stays_unverified(self):
        self.interrupted("twice")

    def test_replay_conflict_and_restart(self):
        h = self.h
        source, _ = h.publish()
        original, = h.posts
        _, post = original
        self.deliver(post)
        self.deliver(dict(reversed(list(post.items()))))
        with ThreadPoolExecutor(max_workers=4) as pool:
            list(pool.map(self.deliver, [post] * 8))
        h.stop()
        h.start()
        self.deliver(post)
        self.deliver(dict(post, draft=dict(post["draft"], title="另一篇稿件")), 409)
        self.deliver(dict(post, source="sim-fake"), 400)
        self.deliver(dict(post, simulation=False), 400)
        self.deliver(dict(post, draft=dict(post["draft"], body=post["product"])), 400)
        self.deliver(post, 400, key=str(uuid4()))
        self.deliver(post, 403, auth=False)
        self.assertEqual(h.posts, [original])
        self.assertEqual(h.publisher.lookup(source), post)
        self.assertTrue(h.visit("/post/" + source)["intent"])
        self.assertFalse(any(k.encode() in h.publisher.path.read_bytes() for k in h.keys.values()))

    def test_old_connection_cannot_publish_into_another_workspace(self):
        h = self.h
        h.publish()
        _, post = h.posts[0]
        entered, release = threading.Event(), threading.Event()

        class Held(demo.PublisherAndMerchant):
            def setup(self):
                super().setup()
                entered.set()
                release.wait(8)

        h.mock.RequestHandlerClass = Held
        with ThreadPoolExecutor(max_workers=1) as pool:
            old = pool.submit(self.deliver, post, 409)
            try:
                self.assertTrue(entered.wait(5))
                h.stop()
                h.data = h.data.parent / "other"
                h.start()
            finally:
                release.set()
            old.result(timeout=5)
        self.assertFalse(h.posts)
        h.visit("/post/" + post["source"], status=404)
        self.assertFalse(h.report()["sources"])

    def test_concurrent_first_publication(self):
        h = self.h
        h.publish()
        _, post = h.posts[0]
        key = str(uuid4())
        source = "sim-" + key
        other = dict(post, job_id=key, source=source, checkout_path="/checkout/" + source)
        self.deliver(other, 403, auth=False)
        h.visit("/post/" + source, status=404)
        with ThreadPoolExecutor(max_workers=4) as pool:
            list(pool.map(self.deliver, [other] * 8))
        self.assertEqual([p for _, p in h.posts if p["source"] == source], [other])
        self.assertEqual(h.publisher.lookup(source), other)
        # A mock publisher receipt alone cannot authorize a QCOPC source.
        self.assertEqual([r["source"] for r in h.report()["sources"]], [post["source"]])


if __name__ == "__main__":
    unittest.main(verbosity=2)
