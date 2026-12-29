"""Crash the loopback seller at each side of the order delivery boundary."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
import multiprocessing
import os
import sqlite3
import threading
import time
import unittest

import auto_referrals as demo


def interrupted_checkout(path, source, token, port, vendor_key, stage):
    # The token was issued by the original mock HTTP storefront. Run the
    # confirmation in a new process, so os._exit drops every in-memory fact.
    host = demo.Automatic()
    host.port, host.keys = port, {"vendor": vendor_key}

    def deliver(events):
        if stage == "before_send":
            os._exit(21)
        receipt = host.emit(events)
        if stage == "lost_ack":
            os._exit(22)
        return receipt

    seller = demo.Merchant(path, deliver)
    if seller.confirm(source, "/checkout", token):
        os._exit(23)


def record(path, token):
    with closing(sqlite3.connect(path)) as db:
        events, response, acknowledged = db.execute(
            "SELECT events, response, acknowledged FROM intents WHERE token=?", (token,)
        ).fetchone()
        return json.loads(events), json.loads(response), acknowledged


class Recovery(unittest.TestCase):
    def setUp(self):
        self.h = demo.Automatic()
        self.addCleanup(self.h.doCleanups)
        self.h.setUp()

    def exercise(self, stage, assisted):
        h = self.h
        source, _ = h.publish()
        token = h.begin(source, assisted)["intent"]
        path = h.merchant.path
        h.merchant.stop()
        child = multiprocessing.get_context("spawn").Process(
            target=interrupted_checkout, args=(path, source, token, h.port, h.keys["vendor"], stage))
        child.start()
        child.join(10)
        if child.is_alive():
            child.kill()
            child.join()
            self.fail("merchant subprocess timed out")
        self.assertEqual(child.exitcode, {"before_send": 21, "lost_ack": 22, "after_ack": 23}[stage])
        events, original, ack = record(path, token)
        self.assertEqual(ack, int(stage == "after_ack"))
        self.assertEqual(len(h.report()["orders"]), int(stage != "before_send"))
        # Restarting alone must drain the outbox before any explicit retry.
        deliver = h.emit
        sent = []

        def recover(batch):
            sent.append(batch)
            return deliver(batch)

        h.stop()
        h.emit = recover
        h.start()
        after = h.report()
        self.assertEqual(record(path, token), (events, original, 1))
        with ThreadPoolExecutor(max_workers=4) as pool:
            list(pool.map(lambda _: h.merchant.flush(), range(4)))
            # Late network duplicates can still arrive after the outbox is empty.
            list(pool.map(deliver, [events] * 4))
        self.assertEqual(h.report(), after)
        row, = after["orders"]
        self.assertEqual((row["order"], row["payment"], row["proof"], row["source"]),
                         (original["order"], events[2]["payment"], events[0]["proof"], source))
        self.assertEqual((row["paid_at"], row["status"], row["received_cents"]),
                         (events[2]["at"], "estimated", 0))
        self.assertEqual(len(after["leads"]), int(assisted))
        self.assertEqual(row["lead"], events[0].get("lead"))
        if assisted:
            self.assertEqual(row["lead"], after["leads"][0]["lead"])
        h.stop()
        h.start()
        self.assertEqual(h.report(), after)
        self.assertEqual(sent, [] if stage == "after_ack" else [events])
        self.assertFalse(any(v.encode() in path.read_bytes() for v in h.keys.values()))

    def test_direct_before(self):
        self.exercise("before_send", False)

    def test_direct_lost_ack(self):
        self.exercise("lost_ack", False)

    def test_direct_after(self):
        self.exercise("after_ack", False)

    def test_assisted_before(self):
        self.exercise("before_send", True)

    def test_assisted_lost_ack(self):
        self.exercise("lost_ack", True)

    def test_assisted_after(self):
        self.exercise("after_ack", True)

    def test_concurrent_senders_recover_one_pending_payment(self):
        h = self.h
        source, _ = h.publish()
        payload = h.begin(source)
        sent = []

        def deliver(events):
            sent.append(events)
            return h.emit(events)

        # Lose the first receipt and race four retries against the timer.
        h.merchant.emit = lambda events: None
        original = h.visit("/checkout/" + source, payload)
        self.assertEqual(record(h.merchant.path, payload["intent"])[2], 0)
        h.merchant.emit = deliver
        with ThreadPoolExecutor(max_workers=4) as pool:
            list(pool.map(lambda _: h.merchant.flush(), range(4)))
        self.assertEqual(len(sent), 1)
        row, = h.report()["orders"]
        self.assertEqual((row["order"], row["received_cents"]), (original["order"], 0))

    def test_only_exact_positive_acknowledgement_closes_the_outbox(self):
        h = self.h
        source, _ = h.publish()
        token = h.begin(source)["intent"]
        path = h.merchant.path
        h.merchant.stop()
        seller = demo.Merchant(path, lambda events: {"accepted": False})
        seller.confirm(source, "/checkout", token)
        for bad in [None, {}, {"accepted": 1}, {"accepted": 1.0}, {"accepted": "true"},
                    {"accepted": True, "unexpected": "discard"}]:
            seller.emit = lambda events: bad
            seller.flush()
            self.assertEqual(record(path, token)[2], 0)
        self.assertFalse(h.report()["orders"])
        h.stop()
        h.start()
        self.assertEqual(record(path, token)[2], 1)
        self.assertEqual(len(h.report()["orders"]), 1)

    def test_inflight_delivery_and_post_cannot_cross_data_directories(self):
        h = self.h
        source, _ = h.publish()
        token = h.begin(source)["intent"]
        original, old = h.data, h.merchant
        sending, release = threading.Event(), threading.Event()

        def interrupted(events):
            sending.set()
            release.wait(5)
            return None

        old.emit = interrupted
        with ThreadPoolExecutor(max_workers=2) as pool:
            purchase = pool.submit(old.confirm, source, "/checkout", token)
            self.assertTrue(sending.wait(5))
            shutdown = pool.submit(h.stop)
            try:
                self.assertTrue(old.stopping.wait(5))
                self.assertFalse(shutdown.done())
            finally:
                release.set()
            order = purchase.result(timeout=5)
            shutdown.result(timeout=5)
        self.assertFalse(old.worker.is_alive())
        h.data = original.parent / "other"
        h.start()
        self.assertIsNone(old.confirm(source, "/checkout", token))
        self.assertIsNone(h.merchant.confirm(source, "/checkout", token))
        old.flush()
        self.assertFalse(h.report()["orders"])
        self.assertFalse(h.posts)
        h.visit("/post/" + source, status=404)
        h.stop()
        h.data = original
        h.start()
        row, = h.report()["orders"]
        self.assertEqual(row["order"], order["order"])
        self.assertTrue(h.publisher.lookup(source))

    def test_unattended_retry_after_lost_ack(self):
        h = self.h
        source, _ = h.publish()
        payload = h.begin(source, assisted=True)
        attempts = []

        def flaky(events):
            attempts.append(events)
            if len(attempts) == 1:
                return None
            accepted = h.emit(events)
            if len(attempts) == 2:
                raise ConnectionError("response lost")
            return accepted

        h.merchant.emit = flaky
        order = h.visit("/checkout/" + source, payload)
        limit = time.monotonic() + 6
        while time.monotonic() < limit:
            if record(h.merchant.path, payload["intent"])[2]:
                break
            time.sleep(0.05)
        else:
            self.fail("automatic retry did not drain the outbox")
        self.assertEqual(attempts, [attempts[0]] * 3)
        report = h.report()
        row, = report["orders"]
        self.assertEqual((row["order"], row["received_cents"]), (order["order"], 0))
        self.assertEqual(h.visit("/checkout/" + source, payload), order)
        self.assertEqual(len(attempts), 3)
        self.assertEqual(h.report(), report)


if __name__ == "__main__":
    unittest.main(verbosity=2)
