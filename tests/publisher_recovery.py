"""Recovery of loopback mock posts and their original mobile buyer links."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from email.utils import formatdate
import hashlib
import http.client
import json
import shutil
import sqlite3
import threading
import time
import unittest
from uuid import uuid4

from playwright.sync_api import sync_playwright

import auto_referrals as demo
import partner_sync as sync
from auto_referrals_browser import reader_checkout
from sim_publisher import Publisher


class LostAck(demo.PublisherAndMerchant):
    def reply(self, data):
        host = self.server.host
        if self.path == "/sim/publish" and (len(host.publish_calls) == 1 or host.drop_all):
            # Simulate an immediate bridge restart in the single-loss case.
            # For concurrent losses, do not invalidate unrelated sockets.
            if not host.drop_all:
                host.publisher = Publisher(host.publisher.path)
            host.committed.set()
            host.release.wait(8)
            self.close_connection = True
            return
        if self.path.startswith("/sim/receipts/"):
            # Corrupt only the response, never the committed publication.
            replies = host.faults.get(data["job_id"], [])
            if replies:
                fault = replies.pop(0)
                if fault == 302:
                    self.send_response(302)
                    self.send_header("Location", "/sim/receipts/do-not-follow")
                    self.end_headers()
                    return
                if isinstance(fault, int):
                    return self.send_error(fault)
                if fault == "missing_time":
                    data.pop("published_at")
                else:
                    data = data | fault
        super().reply(data)


class PublisherRecovery(unittest.TestCase):
    def setUp(self):
        self.h = demo.Automatic()
        self.addCleanup(self.h.doCleanups)
        self.h.setUp()
        self.h.drop_all = False
        self.h.faults = {}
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
                self.assertEqual(json.loads(data), h.publisher.receipt(post["job_id"]))
        finally:
            conn.close()

    def test_late_replay_response_keeps_both_earlier_purchases(self):
        h = self.h
        h.mock.RequestHandlerClass = LostAck
        h.release.clear()
        h.api("/goals", h.plan())
        self.assertTrue(h.committed.wait(8))
        (posted, post), = h.posts
        key = post["job_id"]
        try:
            h.checkout(post["source"])
            pending = h.checkout(post["source"], assisted=True)
            self.assertFalse(pending["sources"])
            self.assertEqual(len(pending["orders"]), 2)
            latest = max(o["paid_at"] for o in pending["orders"])
            time.sleep(max(0, latest + 1.1 - time.time()))
        finally:
            h.release.set()
        job = self.wait_status(key, "published")
        self.assertEqual(job["sim_published_at"], int(posted))
        self.assertGreater(job["updated_at"], latest)
        self.assertEqual(h.publish_calls, [key, key])
        self.assertFalse(h.receipt_calls)
        self.assertEqual(len(h.posts), 1)
        row, = h.report()["sources"]
        self.assertEqual((row["orders"], row["direct"], row["qualified_leads"],
                          row["estimated_cents"], row["received_cents"]), (2, 1, 1, 21600, 0))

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
        self.assertFalse(h.receipt_calls)

    def test_lookup_never_issues_an_intent_or_accepts_credentials(self):
        h = self.h
        h.publish()
        (posted, body), = h.posts
        key = body["job_id"]
        route = "/sim/receipts/" + key
        raw = json.dumps(body, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()
        wanted = dict(published=True, job_id=key, receipt_id=body["source"],
                      published_at=int(posted), payload_sha256=hashlib.sha256(raw).hexdigest())
        self.assertEqual(h.visit(route), wanted)
        self.deliver(dict(reversed(list(body.items()))))
        self.assertEqual(h.visit(route), wanted)
        h.visit("/sim/receipts/" + str(uuid4()), status=404)
        h.visit(route+"?other", status=404)
        for header in ("Authorization", "Cookie"):
            with closing(http.client.HTTPConnection("127.0.0.1", h.mock.server_port, timeout=5)) as conn:
                conn.request("GET", route, headers={header: "unexpected"})
                self.assertEqual(conn.getresponse().status, 403)
        with closing(sqlite3.connect(h.merchant.path)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM intents").fetchone()[0], 0)
        self.assertEqual(h.posts, [(posted, body)])
        self.assertFalse(h.report()["orders"])

    def interrupted(self, mode):
        h = self.h
        h.mock.RequestHandlerClass = LostAck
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
        # Observe beyond the first potential read, including expired grants.
        time.sleep(3)
        self.assertEqual(h.publish_calls, [job["id"]])
        self.assertFalse(h.receipt_calls)
        self.assertEqual(len(h.posts), 1)
        self.assertFalse(h.report()["sources"])
        self.assertFalse(job["receipt"])

    def test_pause_during_delivery_stops_retry(self):
        self.interrupted("global")

    def test_goal_pause_during_delivery_stops_retry(self):
        self.interrupted("goal")

    def test_expiry_during_delivery_stops_retry(self):
        self.interrupted("expire")

    def start_lost(self, faults=(), *, handler=LostAck, **plan):
        h = self.h
        h.mock.RequestHandlerClass = handler
        h.drop_all = True
        state = h.api("/goals", h.plan(**plan))
        goal = state["goals"][0]
        key, = (j["id"] for j in state["jobs"] if j["goal_id"] == goal["id"] and j["platform"])
        h.faults[key] = list(faults)
        return key

    def wait_status(self, key, status):
        def job(s):
            return next((j for j in s["jobs"] if j["id"] == key), None)

        return job(self.h.wait_for(lambda s: job(s)["status"] == status))

    def test_host_crash_before_first_reply_only_reads_after_restart(self):
        h = self.h
        h.release.clear()
        key = self.start_lost()
        try:
            self.assertTrue(h.committed.wait(8))
            job = self.wait_status(key, "publishing")
            self.assertNotIn("sim_check", job)
            self.assertFalse(h.report()["sources"])
            h.process.kill()
            h.stop()
        finally:
            h.release.set()
        h.start()
        job = self.wait_status(key, "published")
        self.assertEqual(job["receipt"], "sim-"+key)
        self.assertEqual(h.publish_calls, [key])
        self.assertEqual(h.receipt_calls, [key])
        self.assertEqual(len(h.posts), 1)
        self.assertFalse(h.report()["orders"])

    def test_explicit_errors_never_trigger_a_lookup(self):
        h = self.h

        class Rejected(demo.PublisherAndMerchant):
            def reply(self, data):
                if self.path == "/sim/publish":
                    if len(h.publish_calls) == 1:
                        return self.send_error(403)
                    if len(h.publish_calls) == 2:
                        data = dict(data, receipt_id="sim-wrong")
                    elif len(h.publish_calls) == 3:
                        data.pop("published_at")
                    else:
                        data["payload_sha256"] = "0" * 64
                super().reply(data)

        # Even a readable original cannot override a refusal or a contradictory
        # receipt. Only transport loss is eligible for reconciliation.
        h.mock.RequestHandlerClass = Rejected
        for _ in range(4):
            state = h.api("/goals", h.plan())
            key, = (j["id"] for j in state["jobs"]
                    if j["goal_id"] == state["goals"][0]["id"] and j["platform"])
            self.wait_status(key, "unknown")
        time.sleep(3)
        self.assertEqual(len(h.publish_calls), 4)
        self.assertEqual(len(h.posts), 4)
        self.assertFalse(h.receipt_calls or h.report()["sources"])

    def test_both_sales_before_receipt_recover_and_share_one_bank_credit(self):
        h = self.h

        def lose_payment_ack(events):
            accepted = h.emit(events)
            # Keep the original confirmed sales in the merchant outbox until
            # restart, even though the workbench already has both payments.
            return None if events[-1]["type"] == "paid" else accepted

        h.merchant.emit = lose_payment_ack
        with sync_playwright() as pw:
            browser = pw.chromium.launch(executable_path=shutil.which("chromium"))
            try:
                key = self.start_lost([503] * 3)
                self.assertNotIn("sim_check", self.wait_status(key, "unknown"))
                (posted, post), = h.posts
                source = "sim-" + key
                self.assertEqual(h.publish_calls, [key, key])
                # The original article is live despite both missing replies.
                # Use two independent readers, neither of whom clicks again
                # after restart. Replays in reader_checkout use the same intent.
                direct = reader_checkout(h, browser, source, False)
                assisted = reader_checkout(h, browser, source, True)
            finally:
                browser.close()
        orders = [direct, assisted]
        before = h.report()
        self.assertEqual((len(before["orders"]), len(before["leads"])), (2, 1))
        self.assertFalse(before["sources"] or direct["lead"])
        self.assertEqual(assisted["lead"], before["leads"][0]["lead"])
        for row in orders:
            self.assertEqual((row["status"], row["estimated_cents"], row["received_cents"]),
                             ("unverified", 0, 0))
        h.process.kill()
        h.stop()
        with closing(sqlite3.connect(h.merchant.path)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM intents WHERE events IS NOT NULL "
                                        "AND acknowledged=0").fetchone()[0], 2)
        # Never let lookup time coincide with either purchase.
        t = max(o["paid_at"] for o in orders)
        time.sleep(max(0, t + 1.1 - time.time()))
        prior_reads = len(h.receipt_calls)
        h.faults.clear()
        h.start()
        job = self.wait_status(key, "published")
        self.assertEqual((job["receipt"], job["sim_published_at"]), (source, int(posted)))
        self.assertGreater(job["updated_at"], t)
        self.assertEqual(h.receipt_calls[prior_reads:], [key])
        result = h.report()
        summary, = result["sources"]
        self.assertEqual((summary["orders"], summary["direct"], summary["qualified_leads"],
                          summary["estimated_cents"], summary["received_cents"]), (2, 1, 1, 21600, 0))
        self.assertEqual(len(result["leads"]), 1)
        for field in ("order", "payment", "proof", "paid_at"):
            self.assertCountEqual([o[field] for o in result["orders"]], [o[field] for o in orders])
        self.assertTrue(all(o["status"] == "estimated" for o in result["orders"]))
        self.shared_credit(orders, t)
        self.assertEqual(h.publish_calls, [key, key])
        self.assertEqual(h.posts, [(posted, post)])

    def shared_credit(self, orders, t):
        h = self.h
        sync.attach(h)
        actions, events, lines = [], [], []
        for i, row in enumerate(orders):
            action = sync.action(str(i), row["source"], row["attributed_at"],
                                 Oid=row["order"], State="APPROVED")
            actions.append(action)
            events.extend(demo.settlement(row["order"], t)[:2])
            lines.append(dict(statement_oid="sim-report", order=row["order"], action=action["Id"],
                              source=row["source"], campaign_id=101, action_tracker_id=1,
                              sale_cents=36000, earnings_cents=10800, cost_cents=0, tax_cents=0))
        header = dict(batch="sim-batch", reference="sim-reference", currency="CNY")
        stub = dict(header, type="withdrawal", at=t+33*demo.DAY, gross_cents=21600, fee_cents=101, lines=lines)
        bank = dict(header, type="bank", at=t+34*demo.DAY, transaction="sim-bank",
                    status="booked", credit_cents=21499)
        statement = sync.statement(h, "sim-actions", actions, size=1)
        sync.announce(h, statement, stub["at"], events=events+[stub])
        pending = sync.wait(h, done=statement["id"])
        self.assertEqual(pending["withdrawals"][0]["status"], "awaiting_bank")
        self.assertEqual(pending["sources"][0]["received_cents"], 0)
        final = h.push(bank)
        batch, = final["withdrawals"]
        self.assertEqual((len(batch["allocations"]), batch["credit_cents"]), (2, 21499))
        self.assertEqual((len(final["orders"]), len(final["leads"])), (2, 1))
        self.assertEqual(final["sources"][0]["net_cents"], 21499)
        h.stop()
        h.start()
        sync.announce(h, statement, bank["at"], events=events+[stub, bank])
        self.assertEqual(h.report(), final)
        self.assertFalse(h.unexpected)

    def test_recovered_source_excludes_early_and_expired_orders(self):
        h = self.h
        deadline = int(time.time()) + 120
        key = self.start_lost(publish_until=deadline)
        job = self.wait_status(key, "published")
        first = job["sim_published_at"]
        early = demo.sale(job["receipt"], first-1, "early", checkout_at=first-1)
        late = demo.sale(job["receipt"], first, "late", checkout_at=deadline)
        result = h.push(*early, *late)
        self.assertEqual([o["status"] for o in result["orders"]], ["unverified"]*2)
        self.assertEqual(result["sources"][0]["estimated_cents"], 0)

    def test_changed_bridge_cannot_receive_a_pending_lookup(self):
        h = self.h
        other = demo.Automatic()
        self.addCleanup(other.doCleanups)
        other.setUp()
        key = self.start_lost()
        self.wait_status(key, "unknown")
        h.checkout("sim-" + key, assisted=True)
        h.stop()
        original = h.config()
        h.config = lambda: original | dict(QCO_PUBLISH_URL=other.config()["QCO_PUBLISH_URL"])
        h.start()
        time.sleep(3)
        self.assertFalse(other.receipt_calls or other.publish_calls)
        review, = h.report()["receipt_reviews"]
        self.assertEqual(review["status"], "target_changed")
        self.assertFalse(h.report()["sources"])
        self.assertEqual(h.publish_calls, [key, key])

    def test_only_consistent_paid_evidence_can_replace_a_decision_reminder(self):
        h = self.h
        cutoff = int(time.time()) + 180
        key = self.start_lost(publish_until=cutoff)
        job = self.wait_status(key, "unknown")
        h.api("/goals/" + job["goal_id"] + "/pause", {"paused": True})
        source, t = "sim-" + key, job["updated_at"]
        events, due = [], {"sim-ticket"}
        for case in ("wrong", "foreign", "early", "expired", "unanswered", "late", "unqualified",
                     "partial", "premature", "unpaid", "duplicate", "held"):
            lead = "sim-lead-" + case
            due.add(lead)
            origin = "sim-other" if case in ("wrong", "foreign") else source
            events.append(dict(type="inquiry", lead=lead, source=origin, at=t,
                               qualified=case != "unqualified", follow_up=t+20))
            if case != "unanswered":
                events.append(dict(type="answer", lead=lead, at=t+(10 if case == "late" else 1),
                                   follow_up=t+25))
            link, placed, paid = demo.sale(origin if case == "foreign" else source, t, case, lead)
            if case == "early":
                link["at"] = job["due_at"] - 1
            if case == "expired":
                placed["at"] = paid["at"] = cutoff
            if case == "partial":
                paid["paid_cents"] -= 1
            if case == "premature":
                paid["at"] = placed["at"] - 1
            events.extend((link, placed))
            if case == "held":
                pending_payment = paid
            elif case != "unpaid":
                events.append(paid)
        events.append(dict(type="ticket", order="sim-held", ticket="sim-ticket", at=t+9, follow_up=t+20))
        # A proof reused on a second order invalidates both, including a direct sale.
        clash = demo.sale(source, t, "clash")
        clash[-1]["payment"] = "sim-pay-duplicate"
        events.extend(clash)

        def pending(snapshot):
            return {r["id"] for r in snapshot["reminders"] if not r["resolved"]}

        before = h.push(*reversed(events), as_of=cutoff+10)
        self.assertFalse(before["receipt_reviews"])
        self.assertEqual(pending(before), due)
        held = h.push(pending_payment)
        review, = held["receipt_reviews"]
        self.assertEqual(review["review_at"], pending_payment["at"])
        self.assertEqual(review["orders"], [dict(order="sim-held", lead="sim-lead-held",
                                                payment="sim-pay-held")])
        self.assertEqual(pending(held), due - {"sim-lead-held"})
        self.assertTrue(all(l["decision_at"] is None for l in held["leads"]))
        self.assertFalse(held["sources"] or h.receipt_calls)
        self.assertEqual(h.push(pending_payment), held)
        h.stop()
        h.start()
        self.assertEqual(h.report(), held)
        # A disputed payout must not turn pending publication evidence
        # back into a customer reminder or imply a verified source.
        payout = demo.settlement("sim-held", t)[1]
        disputed = h.push(payout, dict(payout, payout="sim-second-payout"))
        self.assertEqual(disputed["receipt_reviews"], [review])
        self.assertEqual(pending(disputed), due - {"sim-lead-held"})
        self.assertFalse(disputed["sources"] or h.receipt_calls)
        # A late contradiction must restore the original overdue reminder.
        conflict = h.push(dict(pending_payment, payment="sim-pay-change"))
        self.assertFalse(conflict["receipt_reviews"] or h.receipt_calls)
        self.assertEqual(pending(conflict), due)

    def test_pause_suspends_lookup_and_resume_never_reposts(self):
        h = self.h
        key = self.start_lost()
        job = self.wait_status(key, "unknown")
        path = "/goals/" + job["goal_id"] + "/pause"
        h.api(path, {"paused": True})
        time.sleep(3)
        self.assertFalse(h.receipt_calls or h.report()["sources"])
        h.api(path, {"paused": False})
        self.wait_status(key, "published")
        self.assertEqual(h.receipt_calls, [key])
        self.assertEqual(h.publish_calls, [key, key])

    def test_conflicting_evidence_stops_queries(self):
        h = self.h
        invalid = [dict(payload_sha256="0"*64), dict(job_id=str(uuid4())), dict(receipt_id="sim-other"),
                   dict(published=False), dict(published_at=1), dict(published_at=int(time.time())+1800),
                   dict(published="true"), "missing_time", dict(unexpected="discard"), 302, 403]
        keys = [self.start_lost([fault]) for fault in invalid]
        h.wait_for(lambda _: set(keys).issubset(h.receipt_calls))
        # A second read would return a valid record. A conflict must stop.
        time.sleep(5)
        self.assertCountEqual(h.receipt_calls, keys)
        self.assertCountEqual(h.publish_calls, keys * 2)
        self.assertFalse(h.report()["sources"])
        for job in h.api("/state")["jobs"]:
            if job["id"] in keys:
                self.assertEqual((job["status"], job["receipt"]), ("unknown", ""))

    def test_transient_failure_retries_only_reads_and_respects_limit_across_restart(self):
        h = self.h
        absent = self.start_lost([404, 404, 404])
        recovered = self.start_lost([503, 429])
        self.wait_status(absent, "unknown")
        h.wait_for(lambda _: absent in h.receipt_calls and recovered in h.receipt_calls)
        h.stop()
        h.start()
        self.wait_status(recovered, "published")
        h.wait_for(lambda _: h.receipt_calls.count(absent) == 3)
        h.stop()
        h.start()
        time.sleep(3)
        self.assertCountEqual(h.publish_calls, [absent, recovered] * 2)
        self.assertCountEqual(h.receipt_calls, [absent, recovered] * 3)
        self.assertEqual([row["source"] for row in h.report()["sources"]], ["sim-"+recovered])
        self.assertFalse(h.report()["orders"])

    def test_inflight_rate_limit_survives_pause_and_cannot_extend_authority(self):
        h = self.h

        class PauseThenLimit(LostAck):
            def reply(self, data):
                if not self.path.startswith("/sim/receipts/"):
                    return super().reply(data)
                # Pause after the GET was issued, before its headers arrive.
                h.api("/pause", {"paused": True})
                self.send_response(429)
                self.send_header("Retry-After", "12")
                self.end_headers()

        cutoff = int(time.time()) + 10
        key = self.start_lost(handler=PauseThenLimit, publish_until=cutoff)

        def check(state):
            job = next(j for j in state["jobs"] if j["id"] == key)
            return job.get("receipt_check", {})

        paused = h.wait_for(lambda s: check(s).get("phase") == "throttled")
        self.assertEqual(check(paused)["status"], "paused")
        earliest = check(paused)["retry_at"]
        self.assertGreater(earliest, cutoff)
        h.checkout("sim-" + key)
        self.assertEqual(h.report()["receipt_reviews"][0]["status"], "paused")
        h.api("/pause", {"paused": False})
        self.assertEqual(h.report()["receipt_reviews"][0]["status"], "no_retry")
        time.sleep(max(0, earliest + 1 - time.time()))
        state = h.api("/state")
        self.assertEqual(check(state)["status"], "expired")
        review, = h.report()["receipt_reviews"]
        self.assertEqual((review["status"], review["review_at"]), ("expired", cutoff))
        self.assertEqual(h.receipt_calls, [key])
        self.assertEqual(h.publish_calls, [key, key])
        self.assertFalse(h.report()["sources"])

    def test_retry_after_preserves_both_payments_and_the_read_budget_across_restart(self):
        h = self.h
        limits, deadlines, reads = {}, {}, {}

        class Throttled(LostAck):
            def reply(self, data):
                if self.path.startswith("/sim/receipts/"):
                    key, now = data["job_id"], time.time()
                    reads.setdefault(key, []).append(now)
                    if key in limits:
                        # Refuse all early reads, even if the caller has restarted.
                        code = limits[key]
                        end = deadlines.setdefault(key, now + 20 if code == 429 else int(now) + 21)
                        if now < end:
                            self.send_response(code)
                            delay = "20" if code == 429 else formatdate(end, usegmt=True)
                            self.send_header("Retry-After", delay)
                            self.end_headers()
                            return
                super().reply(data)

        for code in (429, 503):
            limits[self.start_lost(handler=Throttled)] = code
        outage = self.start_lost([503] * 3, handler=Throttled)
        conflict = self.start_lost([dict(payload_sha256="0" * 64)], handler=Throttled)
        keys = [*limits, outage, conflict]
        purchases = []
        for key in keys:
            self.wait_status(key, "unknown")
            source = "sim-" + key
            for assisted in (False, True):
                route, intent = "/checkout/" + source, h.begin(source, assisted)
                purchases.append((route, intent, h.visit(route, intent)))
        before = h.report()
        self.assertEqual((len(h.posts), len(before["orders"]), len(before["leads"])), (4, 8, 4))
        self.assertFalse(before["sources"])
        self.assertTrue(all(o["status"] == "unverified" for o in before["orders"]))

        def checks(state):
            return {j["id"]: j["receipt_check"] for j in state["jobs"] if j.get("receipt_check")}

        def deferred(state):
            progress = checks(state)
            return (progress.get(conflict, {}).get("phase") == "conflict"
                    and all(k in deadlines and progress.get(k, {}).get("phase") == "throttled"
                            and progress[k]["retry_at"] >= deadlines[k]
                            for k in limits))

        waiting = checks(h.wait_for(deferred))
        # Backoff belongs to the individual source. A later job must still
        # recover its receipt and settle while both deadlines are outstanding.
        healthy = self.start_lost(handler=Throttled)
        source = "sim-" + healthy
        self.wait_status(healthy, "published")
        route, intent = "/checkout/" + source, h.begin(source)
        purchases.append((route, intent, h.visit(route, intent)))
        direct, = (o for o in h.report()["orders"] if o["source"] == source)
        self.assertIsNone(direct["lead"])
        settled = h.settle(direct["order"], direct["paid_at"])
        self.assertLess(time.time(), min(deadlines.values()))
        self.assertEqual((len(settled["orders"]), len(settled["leads"])), (9, 4))
        self.assertEqual(sum(o["status"] == "unverified" for o in settled["orders"]), 8)
        credited, = settled["sources"]
        self.assertEqual((credited["source"], credited["direct"], credited["received_cents"],
                          credited["net_cents"]), (source, 1, 10800, 10000))
        reviews = {r["job_id"]: r for r in settled["receipt_reviews"]}
        self.assertEqual(set(reviews), set(keys))
        for key in limits:
            review = reviews[key]
            self.assertEqual((review["status"], review["review_at"], len(review["orders"])),
                             ("throttled", waiting[key]["retry_at"], 2))
        original = h.posts
        self.assertEqual(len(original), 5)
        h.stop()
        h.start()
        resumed = checks(h.api("/state"))
        for key in limits:
            self.assertEqual(resumed[key]["attempts"], 1)
            self.assertEqual(resumed[key]["retry_at"], waiting[key]["retry_at"])
        self.assertEqual(h.report()["sources"], [credited])

        # The persistent outage exhausts its budget while both limited jobs
        # are still waiting. Neither an outage nor a conflict is a receipt.
        state = h.wait_for(lambda s: checks(s).get(outage, {}).get("phase") == "unavailable")
        for key, phase, attempts in ((outage, "unavailable", 3), (conflict, "conflict", 1)):
            check = checks(state)[key]
            self.assertEqual((check["phase"], check["status"], check["attempts"]),
                             (phase, "stopped", attempts))
        for key in limits:
            job = self.wait_status(key, "published")
            posted = next(t for t, p in original if p["job_id"] == key)
            self.assertEqual(job["sim_published_at"], int(posted))
            self.assertGreaterEqual(reads[key][1], deadlines[key])

        after = h.report()
        self.assertEqual(len(after["sources"]), 3)
        remaining = {r["job_id"]: r for r in after["receipt_reviews"]}
        self.assertEqual(set(remaining), {outage, conflict})
        for key, status, attempts in ((outage, "unavailable", 3), (conflict, "conflict", 1)):
            review = remaining[key]
            self.assertEqual((review["status"], review["attempts"]), (status, attempts))
            self.assertIn("禁止重发", review["next_step"])
            self.assertEqual(review["orders"], reviews[key]["orders"])
            self.assertEqual(review["id"], reviews[key]["id"])
        for private in ("sim_sent_at", "sim_check", "sim_result", "sha256"):
            self.assertNotIn(private, json.dumps([after, h.api("/state")]))
        sources = {s["source"]: s for s in after["sources"]}
        self.assertEqual(sources.pop(source), credited)
        self.assertEqual(set(sources), {"sim-" + k for k in limits})
        for row in sources.values():
            self.assertEqual((row["orders"], row["direct"], row["qualified_leads"],
                              row["estimated_cents"], row["received_cents"]), (2, 1, 1, 21600, 0))
        fields = ("order", "payment", "paid_at", "proof", "source", "lead")
        self.assertCountEqual([tuple(o[f] for f in fields) for o in [*before["orders"], direct]],
                              [tuple(o[f] for f in fields) for o in after["orders"]])
        self.assertEqual(len(after["leads"]), 4)
        for order in after["orders"]:
            if order["source"] in ("sim-" + outage, "sim-" + conflict):
                self.assertEqual((order["status"], order["estimated_cents"], order["received_cents"]),
                                 ("unverified", 0, 0))
        h.stop()
        h.start()
        for route, intent, response in purchases:
            self.assertEqual(h.visit(route, intent), response)
        self.assertEqual(h.report(), after)
        self.assertEqual(h.settle(direct["order"], direct["paid_at"]), after)
        self.assertEqual(h.posts, original)
        self.assertCountEqual(h.publish_calls, [*keys, healthy] * 2)
        self.assertCountEqual(h.receipt_calls, list(limits) * 2 + [outage] * 3 + [conflict, healthy])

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
        entered, release = threading.Barrier(3, timeout=5), threading.Event()

        class Held(demo.PublisherAndMerchant):
            def setup(self):
                super().setup()
                entered.wait()
                release.wait(8)

        h.mock.RequestHandlerClass = Held
        with ThreadPoolExecutor(max_workers=2) as pool:
            old = pool.submit(self.deliver, post, 409)
            stale = pool.submit(h.visit, "/sim/receipts/"+post["job_id"], status=409)
            try:
                entered.wait()
                h.stop()
                h.data = h.data.parent / "other"
                h.start()
            finally:
                release.set()
            old.result(timeout=5)
            stale.result(timeout=5)
        h.mock.RequestHandlerClass = demo.PublisherAndMerchant
        self.assertFalse(h.receipt_calls)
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
