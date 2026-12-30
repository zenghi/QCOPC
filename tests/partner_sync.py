"""Recovery of read-only statement pages. All HTTP stays on loopback."""
from datetime import datetime, timedelta, timezone
from email.utils import formatdate
import hashlib
import json
import shutil
import threading
import time
import unittest
from urllib.parse import parse_qs, urlsplit

import auto_referrals
from auto_referrals import DAY, EVENTS, PublisherAndMerchant, sale, settlement


class ReaderFixture(PublisherAndMerchant):
    def do_GET(self):
        host = self.server.host
        url = urlsplit(self.path)
        snapshot = self.headers.get("X-QCOPC-Snapshot")
        if url.path.startswith(("/post/", "/checkout/")):
            return super().do_GET()
        if url.path != "/Mediapartners/sim-fixture/Actions" or not snapshot:
            host.unexpected.append(self.path)
            return self.send_error(404)
        if self.headers.get("Authorization") or self.headers.get("Cookie"):
            host.unexpected.append("unexpected credentials")
            return self.send_error(401)
        query = parse_qs(url.query)
        n = int(query["Page"][0])
        size = int(query["PageSize"][0])
        host.reads.append((snapshot, n, size))
        code = host.failures.get((snapshot, n), 200)
        if code != 200:
            self.send_response(code)
            if code == 302:
                self.send_header("Location", "/do-not-follow")
            self.send_header("Retry-After", getattr(host, "retry_after", "2"))
            self.end_headers()
            return
        if snapshot in host.hold:
            host.hold[snapshot].wait(5)
        data = host.files[snapshot][n-1]
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def statement(host, name, rows, size=2, patch=None):
    pages = (len(rows)+size-1)//size
    raw = []
    for n in range(1, pages+1):
        start = (n-1)*size
        stop = min(n*size, len(rows))
        page = {"@page": str(n), "@numpages": str(pages), "@total": str(len(rows)),
                "@pagesize": str(size), "@start": str(start), "@end": str(stop-(n % 2)),
                "@nextpageuri": "/do-not-follow", "Actions": rows[start:stop]}
        if patch and n in patch:
            page.update(patch[n])
        raw.append(json.dumps(page).encode())
    host.files[name] = raw
    return dict(id=name, total=len(rows), page_size=size,
                sha256=[hashlib.sha256(data).hexdigest() for data in raw])


def action(key, src, t, **fields):
    date = datetime.fromtimestamp(t, timezone(timedelta(hours=8))).isoformat()
    return dict(Id="sim-action-"+key, Oid="sim-"+key, SubId1=src, CampaignId=101, ActionTrackerId=1,
                Currency="CNY", Amount="360", Payout="108.00", State="PENDING", ReferringDate=date,
                CustomerCity="discard-this-field", DeltaPayout="108.00") | fields


def attach(host):
    host.files, host.failures, host.hold = {}, {}, {}
    host.reads, host.unexpected = [], []
    host.mock.RequestHandlerClass = ReaderFixture


def announce(host, batch, at, *, status=200, user="vendor", events=()):
    return host.api(EVENTS, dict(simulation=True, as_of=at, events=events, statement=batch),
                    user=user, status=status)


def wait(host, *, done=None, retry=None):
    until = time.monotonic()+12
    while time.monotonic() < until:
        report = host.report()
        sync = report["statement_sync"]
        pending = sync["pending"]
        if done and sync["completed"] == done and not pending:
            return report
        if pending and pending["id"] == retry and pending["retry_at"]:
            return report
        time.sleep(0.05)
    raise AssertionError((sync, host.reads))


class Statements(unittest.TestCase):
    def setUp(self):
        h = self.h = auto_referrals.Automatic()
        self.addCleanup(h.doCleanups)
        h.setUp()
        attach(h)
        self.a, self.t = h.publish()

    def tearDown(self):
        self.assertFalse(self.h.unexpected)
        for event in self.h.hold.values():
            event.set()

    def test_statement_waits_for_checkout_path_evidence(self):
        h, src, t = self.h, self.a, self.t
        # Same article, time and amount. The Actions feed establishes the
        # source but cannot say which order followed the anonymous inquiry.
        direct, x, px = sale(src, t, "x")
        assisted, y, py = sale(src, t, "y", "sim-reader")
        inquiry = dict(type="inquiry", at=t, source=src, lead="sim-reader", qualified=True, follow_up=t+10)
        answer = dict(type="answer", at=t+1, lead="sim-reader", follow_up=t+20)
        batch = statement(h, "sim-paths", [action(k, src, t, State="APPROVED") for k in ("y", "x")])
        clock = t+35*DAY
        facts = [inquiry, answer, x, px, y, py, *settlement("sim-x", t), *settlement("sim-y", t)]
        announce(h, batch, clock, events=facts)

        def check(report, first, second):
            source, = report["sources"]
            self.assertEqual(source["orders"], 2)
            paths = (first, second)
            for path, field in (("direct", "direct"), ("assisted", "assisted"), ("pending", "path_pending")):
                self.assertEqual(source[field], paths.count(path), field)
            self.assertEqual({o["order"]: o["path"] for o in report["orders"]},
                             {"sim-x": first, "sim-y": second})
            self.assertEqual((source["estimated_cents"], source["received_cents"], source["net_cents"]),
                             (21600, 21600, 20000))
            lead, = report["leads"]
            self.assertEqual(lead["decision_at"], py["at"] if second == "assisted" else None)
            due = [(r["id"], r["due_at"]) for r in report["reminders"] if not r["resolved"]]
            self.assertEqual(due, [] if second == "assisted" else [("sim-reader", t+20)])

        check(wait(h, done=batch["id"]), "pending", "pending")
        check(h.push(direct), "direct", "pending")
        final = h.push(assisted)
        check(final, "direct", "assisted")
        h.stop()
        h.start()
        announce(h, batch, clock, events=[assisted, direct, *facts])
        self.assertEqual(h.report(), final)
        self.assertEqual(h.reads, [("sim-paths", 1, 2)])

    def test_second_page_restart_overlap_reversal_and_concurrent_payment(self):
        h = self.h
        b, t = h.publish(title="另一来源")
        t = max(t, self.t)
        clock = t+35*DAY
        x, y, z = action("x", self.a, t), action("y", self.a, t), action("z", b, t)
        rows = [x, y, dict(y), z, dict(x, State="APPROVED")]
        cancelled = dict(z, State="REVERSED", Amount="0", Payout="0")
        facts = [e for key, source in [("x", self.a), ("y", self.a), ("z", b)]
                 for e in sale(source, t, key)[1:]]
        pay = settlement("sim-x", t)
        # Save exactly the same two published sources for the control run.
        h.stop()
        original = h.data
        h.data = original.parent/"control"
        shutil.copytree(original, h.data)
        h.start()
        control = [dict(type="partner", at=t, action={k: v for k, v in row.items()
                   if k not in ("ReferringDate", "CustomerCity", "DeltaPayout")})
                   for row in rows+[cancelled]]
        expected = h.push(*control, *facts, *pay, as_of=clock)
        h.stop()
        h.data = original
        h.start()

        batch = statement(h, "sim-batch", rows)
        h.failures["sim-batch", 2] = 429
        announce(h, batch, clock, events=facts)
        interrupted = wait(h, retry=batch["id"])
        p = interrupted["statement_sync"]["pending"]
        self.assertEqual((p["next_page"], p["staged"]), (2, 2))
        self.assertTrue(all(o["status"] == "unverified" for o in interrupted["orders"]))
        self.assertFalse(sum(s["orders"] for s in interrupted["sources"]))
        self.assertEqual(h.reads, [("sim-batch", 1, 2), ("sim-batch", 2, 2)])
        # Already delivered evidence must survive both the restart and final page.
        h.emit(pay)
        announce(h, batch, clock, events=facts)
        h.stop()
        h.failures.clear()
        h.start()
        full = wait(h, done=batch["id"])
        self.assertEqual(h.reads, [("sim-batch", n, 2) for n in (1, 2, 2, 3)])
        self.assertEqual(sum(s["orders"] for s in full["sources"]), 3)
        self.assertEqual(sum(s["net_cents"] for s in full["sources"]), 10000)
        late = statement(h, "sim-reversal", [cancelled, z])
        announce(h, late, clock)
        actual = wait(h, done=late["id"])
        self.assertEqual(actual["orders"][-1]["action_state"], "REVERSED")
        self.assertEqual(actual["orders"][-1]["reversed_cents"], 0)
        for key in expected.keys()-{"statement_sync"}:
            self.assertEqual(actual[key], expected[key], key)
        h.stop()
        h.start()
        for item in (batch, late, batch):
            self.assertEqual(announce(h, item, clock), {"accepted": True})
        self.assertEqual(h.report(), actual)
        self.assertEqual(len(h.reads), 5)
        db = h.data/"automatic-demo"/"simulation.sqlite"
        for f in db.parent.glob("simulation.sqlite*"):
            self.assertNotIn(b"discard-this-field", f.read_bytes())

    def test_invalid_page_is_atomic_until_corrected_by_vendor(self):
        h, t = self.h, self.t
        rows = [action("x", self.a, t), action("y", self.a, t)]
        bad = statement(h, "sim-bad", rows, 1, {2: {"@page": "1"}})
        announce(h, bad, t)
        first = wait(h, retry=bad["id"])
        self.assertEqual(first["as_of"], 0)
        self.assertFalse(first["orders"])
        self.assertEqual(first["statement_sync"]["pending"]["staged"], 1)
        fixed = statement(h, "sim-fix", rows)
        announce(h, fixed, t, status=400)
        announce(h, dict(fixed, id="sim-bad"), t, status=400)
        self.assertEqual(first, h.report())
        announce(h, dict(fixed, replaces="sim-bad"), t)
        after = wait(h, done="sim-fix")
        self.assertEqual(len(after["orders"]), 2)
        self.assertTrue(all(o["status"] == "unverified" for o in after["orders"]))
        announce(h, bad, t)
        self.assertEqual(h.report(), after)

    def test_late_page_from_replaced_snapshot_cannot_commit(self):
        h, t = self.h, self.t
        old = statement(h, "sim-old", [action("x", self.a, t)])
        h.hold["sim-old"] = threading.Event()
        announce(h, old, t)
        deadline = time.monotonic()+5
        while not h.reads and time.monotonic() < deadline:
            time.sleep(0.02)
        self.assertEqual(h.reads, [("sim-old", 1, 2)])
        new = statement(h, "sim-new", [action("y", self.a, t)])
        announce(h, dict(new, replaces="sim-old"), t)
        h.hold["sim-old"].set()
        result = wait(h, done="sim-new")
        self.assertEqual([row["order"] for row in result["orders"]], ["sim-y"])

    def test_retry_after_date_duplicate_state_and_conflict(self):
        h, t = self.h, self.t
        rows = [action("x", self.a, t)]
        limit = int(time.time())+90
        h.retry_after = formatdate(limit, usegmt=True)
        limited = statement(h, "sim-delay", rows)
        h.failures["sim-delay", 1] = 429
        announce(h, limited, t)
        pending = wait(h, retry="sim-delay")["statement_sync"]["pending"]
        self.assertGreaterEqual(pending["retry_at"], limit)
        duplicate = statement(h, "sim-duplicate", rows)
        raw = h.files["sim-duplicate"][0].replace(b'"State": "PENDING"', b'"State": "REVERSED", "State": "APPROVED"')
        self.assertNotEqual(raw, h.files["sim-duplicate"][0])
        h.files["sim-duplicate"][0] = raw
        duplicate["sha256"] = [hashlib.sha256(raw).hexdigest()]
        announce(h, dict(duplicate, replaces="sim-delay"), t)
        self.assertFalse(wait(h, retry="sim-duplicate")["orders"])
        # A vendor click on a different source cannot silently replace the
        # merchant's own verified order attribution.
        other, when = h.publish(title="另一来源")
        h.push(*sale(other, when, "x"))
        mismatch = statement(h, "sim-conflict", [action("x", self.a, when)])
        announce(h, dict(mismatch, replaces="sim-duplicate"), when+10)
        result = wait(h, done="sim-conflict")
        self.assertEqual(result["orders"][0]["status"], "unverified")
        self.assertEqual(sum(s["orders"] for s in result["sources"]), 0)

    def test_agreeing_merchant_and_network_evidence_preserves_both_paths(self):
        h, src = self.h, self.a
        h.checkout(src)
        before = h.checkout(src, assisted=True)
        rows = [action(str(i), src, o["attributed_at"], Oid=o["order"]) for i, o in enumerate(before["orders"])]
        batch = statement(h, "sim-checked", rows, 1)
        announce(h, batch, before["as_of"])
        checked = wait(h, done=batch["id"])
        for key in ("sources", "tickets", "leads", "reminders"):
            self.assertEqual(checked[key], before[key])
        for i, (old, new) in enumerate(zip(before["orders"], checked["orders"])):
            self.assertEqual(new, old | {"action_id": "sim-action-"+str(i), "action_state": "PENDING"})
        # A late void may zero the provider amounts. It remains a hold,
        # never a bank reversal, and replay of an older page cannot revive it.
        buyer = next(i for i, o in enumerate(before["orders"]) if o["lead"])
        removed = dict(rows[buyer], State="REVERSED", Amount="0", Payout="0")
        late = statement(h, "sim-rolled", [removed])
        announce(h, late, before["as_of"]+240)
        after = wait(h, done=late["id"])
        self.assertEqual(after["orders"][buyer]["status"], "unverified")
        self.assertEqual(after["leads"], before["leads"])
        self.assertFalse(any(not r["resolved"] for r in after["reminders"]))
        self.assertEqual(after["sources"][0]["orders"], 1)
        self.assertEqual(after["sources"][0]["estimated_cents"], 10800)
        self.assertEqual(after["sources"][0]["reversed_cents"], 0)

    def test_restart_does_not_send_partial_snapshot_to_changed_merchant(self):
        h, t = self.h, self.t
        other = auto_referrals.Automatic()
        self.addCleanup(other.doCleanups)
        other.setUp()
        attach(other)
        batch = statement(h, "sim-first", [action("one", self.a, t), action("two", self.a, t)], 1)
        other.files.update(h.files)
        h.failures["sim-first", 2] = 503
        announce(h, batch, t)
        pending = wait(h, retry=batch["id"])["statement_sync"]["pending"]
        self.assertEqual(pending["next_page"], 2)
        h.stop()
        original = h.config()
        h.config = lambda: original | dict(QCO_PUBLISH_URL=other.config()["QCO_PUBLISH_URL"])
        h.start()
        deadline = time.monotonic()+10
        while time.monotonic() < deadline:
            result = h.report()
            current = result["statement_sync"]["pending"]
            if not current or current["retry_at"] > pending["retry_at"]:
                break
            time.sleep(0.05)
        self.assertFalse(other.reads or other.unexpected)
        self.assertFalse(result["orders"])
        self.assertEqual(current["next_page"], 2)
        self.assertGreater(current["retry_at"], pending["retry_at"])

    def test_permissions_content_pin_no_redirect_and_no_foreign_data(self):
        h, t = self.h, self.t
        rows = [action("x", self.a, t)]
        first = statement(h, "sim-first", rows)
        announce(h, first, t, status=401, user="owner")
        for patch in [dict(id="outside"), dict(page_size=0), dict(total=1001), dict(sha256=[]),
                      dict(url="http://127.0.0.1/other"), dict(sha256=["x"*64])]:
            announce(h, first | patch, t, status=400)
        self.assertFalse(h.reads)
        h.failures["sim-first", 1] = 302
        announce(h, first, t)
        wait(h, retry="sim-first")
        previous = "sim-first"
        for i, change in enumerate([None, dict(Currency="USD"), dict(SubId1="foreign"),
                                    dict(ReferringDate="2026-04-31T00:00:00Z"), dict(Amount="2.345")]):
            name = "sim-invalid-"+str(i)
            bad = statement(h, name, [rows[0] | (change or {})])
            if change is None:
                h.files[name][0] += b" "
            announce(h, dict(bad, replaces=previous), t)
            state = wait(h, retry=name)
            self.assertEqual(state["statement_sync"]["pending"]["staged"], 0)
            self.assertFalse(state["orders"])
            previous = name


if __name__ == "__main__":
    unittest.main(verbosity=2)
