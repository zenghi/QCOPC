"""A disputed commission must not reopen a paid buyer's completed follow-up."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from itertools import product
import json
import shutil
import sqlite3
import unittest

import auto_referrals as demo
import withdrawals


def scenario(host):
    source, t = host.publish()
    purchase = demo.sale(source, t+2, "main", "sim-closed")
    review, payout, receipt = demo.settlement("sim-main", t)
    service = t + 34*demo.DAY
    events = [
        dict(type="inquiry", at=t, source=source, lead="sim-closed", qualified=True, follow_up=t+15),
        dict(type="answer", at=t+1, lead="sim-closed", follow_up=t+30),
        *purchase, review, payout, receipt,
        dict(type="ticket", at=service, order="sim-main", ticket="sim-service", follow_up=service+2),
        dict(type="accept", at=service+1, ticket="sim-service", follow_up=service+15),
        dict(type="follow_up", at=service+3, ticket="sim-service", proof="sim-visit"),
        # Genuine overdue work on the same source and order must remain visible.
        dict(type="inquiry", at=t+3, source=source, lead="sim-waiting", qualified=True, follow_up=t+20),
        dict(type="ticket", at=service, order="sim-main", ticket="sim-open", follow_up=service+2),
    ]
    extra = {
        "review": dict(review, statement="sim-second-review"),
        "payout": dict(payout, payout="sim-second-payout"),
        "received": dict(receipt, receipt="sim-second-receipt"),
    }
    return events, extra


class SettlementConflicts(unittest.TestCase):
    def setUp(self):
        self.h = demo.Automatic()
        self.addCleanup(self.h.doCleanups)
        self.h.setUp()

    def fork(self, base, name):
        # Start each variant from the identical, stopped pre-sale store.
        self.h.stop()
        self.h.data = base.parent/name
        shutil.copytree(base, self.h.data)
        self.h.start()

    def assert_contacts(self, report, *, complete):
        row = next(o for o in report["orders"] if o["order"] == "sim-main")
        lead = next(l for l in report["leads"] if l["lead"] == "sim-closed")
        ticket = next(t for t in report["tickets"] if t["ticket"] == "sim-service")
        due = ["sim-waiting", "sim-open"]
        if complete:
            self.assertEqual(row["path"], "assisted")
            self.assertEqual(lead["decision_at"], row["paid_at"])
            self.assertEqual((ticket["accepted_at"], ticket["closed_at"], ticket["proof"]),
                             (ticket["at"]+1, ticket["at"]+3, "sim-visit"))
        else:
            due.extend(["sim-closed", "sim-service"])
            self.assertIsNone(lead["decision_at"])
            self.assertIsNone(ticket["accepted_at"])
            self.assertIsNone(ticket["closed_at"])
            self.assertIsNone(ticket["proof"])
        self.assertCountEqual([r["id"] for r in report["reminders"] if not r["resolved"]], due)

    def assert_held(self, report):
        for row in report["orders"]:
            self.assertEqual(row["status"], "unverified")
            self.assertTrue(row["reason"])
        for row in report["orders"] + report["sources"]:
            for field in ("estimated_cents", "approved_cents", "disbursed_cents", "received_cents", "net_cents"):
                self.assertEqual(row[field], 0, field)
        self.assertEqual(report["source_totals"]["cash_cents"], 0)

    def assert_documents(self, order, events):
        evidence = order["settlement_review"]
        self.assertTrue(evidence["payment_confirmed"])
        for stage, collection, key, timestamp, amount in [
            ("review", "reviews", "statement", "reviewed_at", "approved_cents"),
            ("payout", "payouts", "payout", "disbursed_at", "payout_cents"),
            ("received", "receipts", "receipt", "received_at", "received_cents"),
        ]:
            docs = [e for e in events if e["type"] == stage and e["order"] == order["order"]]
            self.assertCountEqual([(d["id"], d["at"], d["cents"]) for d in evidence[collection]],
                                  [(e[key], e["at"], e[amount]) for e in docs])
            # Keep all competing documents for review, select no arbitrary winner.
            expected = (docs[0][key], docs[0]["at"]) if len(docs) == 1 else (None, None)
            self.assertEqual((order[key], order[timestamp]), expected)

    def test_second_settlement_document_before_or_after_payment(self):
        h = self.h
        events, extra = scenario(h)
        payment = next(e for e in events if e["type"] == "paid")
        base = h.data
        self.fork(base, "control")
        control = h.push(*events)
        self.assert_contacts(control, complete=True)
        self.assertEqual(control["source_totals"]["cash_cents"], 10800)
        self.assertEqual(h.push(*reversed(events)), control)
        for stage, conflict in extra.items():
            expected = None
            for first in (False, True):
                with self.subTest(stage=stage, conflict_first=first):
                    self.fork(base, f"{stage}-{first}")
                    if first:
                        h.emit([conflict])
                        partial = h.push(*(e for e in reversed(events) if e != payment))
                        lead = next(l for l in partial["leads"] if l["lead"] == "sim-closed")
                        self.assertIsNone(lead["decision_at"])
                        self.assertFalse(partial["orders"][0]["settlement_review"]["payment_confirmed"])
                        report = h.push(payment)
                    else:
                        self.assertEqual(h.push(*events), control)
                        report = h.push(conflict)
                    self.assert_contacts(report, complete=True)
                    self.assert_held(report)
                    order, = report["orders"]
                    self.assertIn("内部核账", order["reason"])
                    self.assert_documents(order, events+[conflict])
                    self.assertEqual(order["unallocated_cents"], 10800)
                    for key in ("order", "lead", "source", "proof", "payment", "paid_at"):
                        self.assertEqual(order[key], control["orders"][0][key])
                    for key in ("leads", "tickets", "reminders"):
                        self.assertEqual(report[key], control[key])
                    if expected is not None:
                        self.assertEqual(report, expected)
                    expected = report
                    with ThreadPoolExecutor(max_workers=4) as pool:
                        list(pool.map(lambda _: h.emit([conflict, *reversed(events)]), range(4)))
                    h.stop()
                    h.start()
                    self.assertEqual(h.report(), report)
                    self.assertEqual(h.push(*events, conflict), report)

    def test_disagreeing_receipts_do_not_choose_or_sum_amounts(self):
        h = self.h
        events, extra = scenario(h)
        different = dict(extra["received"], received_cents=9900)
        report = h.push(different, *events, different)
        self.assert_contacts(report, complete=True)
        self.assert_held(report)
        order, = report["orders"]
        self.assert_documents(order, events+[different])
        self.assertEqual(order["unallocated_cents"], 0)

    def test_a_second_review_on_one_order_holds_the_whole_bank_deposit(self):
        h = self.h
        events, batch, bank = withdrawals.evidence(h)
        booked = h.push(*events, batch, bank)
        self.assertEqual(booked["source_totals"]["cash_cents"], bank["credit_cents"])
        target = batch["lines"][1]["order"]
        audit = next(e for e in events if e["type"] == "review" and e["order"] == target)
        conflict = dict(audit, statement="sim-second-review")
        report = h.push(conflict)
        held, = report["withdrawals"]
        self.assertEqual((held["status"], held["credit_cents"], held["allocations"]), ("unverified", 0, []))
        self.assertEqual(held["bank_credit_cents"], bank["credit_cents"])
        self.assertEqual(report["leads"], booked["leads"])
        self.assertFalse(report["reminders"])
        for row in report["orders"] + report["sources"]:
            self.assertEqual((row["received_cents"], row["fee_cents"], row["net_cents"]), (0, 0, 0))
        affected = next(o for o in report["orders"] if o["order"] == target)
        self.assertEqual((affected["path"], affected["status"]), ("assisted", "unverified"))
        self.assert_documents(affected, events+[conflict])
        self.assertEqual(h.push(bank, batch, conflict), report)

    def test_conflicting_purchase_facts_still_require_review(self):
        h = self.h
        events, extra = scenario(h)
        by_type = {e["type"]: e for e in events}
        changes = [
            dict(by_type["placed"], amount_cents=40000),
            dict(by_type["paid"], payment="sim-second-payment"),
            dict(by_type["attribution"], source="sim-other", proof="sim-second-link"),
        ]
        base = h.data
        for change in changes:
            with self.subTest(kind=change["type"]):
                self.fork(base, change["type"])
                # A real purchase conflict takes precedence over the accounting hold.
                for report in (h.push(*events, change), h.push(extra["payout"])):
                    self.assert_contacts(report, complete=False)
                    self.assert_held(report)

    def test_shared_document_between_assisted_and_direct_orders(self):
        h = self.h
        events, _ = scenario(h)
        src, t = events[0]["source"], events[0]["at"]
        base = h.data
        # The same identifier can have a different role on each order.
        for assisted_field, direct_field in product(("payout", "payment"), repeat=2):
            with self.subTest(assisted=assisted_field, direct=direct_field):
                self.fork(base, assisted_field+"-"+direct_field)
                direct = demo.sale(src, t+2, "direct") + demo.settlement("sim-direct", t)
                second = next(e for e in direct if direct_field in e)
                second[direct_field] = next(e[assisted_field] for e in events if assisted_field in e)
                report = h.push(*events, *direct)
                self.assert_held(report)
                self.assert_contacts(report, complete=assisted_field == "payout")
                self.assertEqual(len(report["leads"]), 2)
                other = next(o for o in report["orders"] if o["order"] == "sim-direct")
                self.assertIsNone(other["lead"])
                if direct_field == "payout":
                    self.assertEqual(other["path"], "direct")
                    self.assertIn("内部核账", other["reason"])
                else:
                    self.assertEqual(other["path"], "pending")

    def test_direct_purchase_never_creates_a_consultation(self):
        h = self.h
        source, t = h.publish()
        order = h.checkout(source)["orders"][0]["order"]
        docs = demo.settlement(order, t)
        h.emit(docs)
        report = h.push(dict(docs[1], payout="sim-another"))
        self.assert_held(report)
        self.assertEqual(report["orders"][0]["path"], "direct")
        self.assertFalse(report["leads"] or report["tickets"] or report["reminders"])

    def test_upgrade_quarantines_only_preexisting_conflicting_visits(self):
        h = self.h
        events, extra = scenario(h)
        case = next(e for e in events if e.get("ticket") == "sim-service" and e["type"] == "ticket")
        accept = next(e for e in events if e["type"] == "accept")
        visit = next(e for e in events if e["type"] == "follow_up")
        now = case["at"]+30
        clean = [
            *demo.sale(events[0]["source"], events[0]["at"]+2, "other"),
            dict(case, ticket="sim-safe", order="sim-other"),
            dict(accept, ticket="sim-safe"),
            dict(visit, ticket="sim-safe", proof="sim-safe-visit"),
        ]
        base = h.data
        control = h.push(*events, extra["payout"], *clean, as_of=now)
        self.assert_contacts(control, complete=True)
        safe = next(t for t in control["tickets"] if t["ticket"] == "sim-safe")
        self.assertEqual(safe["proof"], "sim-safe-visit")
        variants = {
            "multiple": [dict(visit, proof="sim-other-visit")],
            "shared": [dict(accept, ticket="sim-open"), dict(visit, ticket="sim-open")],
            "clash": [dict(type="refund", at=visit["at"], order="sim-main",
                           proof=visit["proof"], refund_cents=100)],
        }
        for name, old in variants.items():
            with self.subTest(legacy=name):
                # Older hosts skipped visits during settlement disputes, so
                # these facts could coexist. Seed only a stopped test copy.
                h.stop()
                h.data = base.parent/name
                shutil.copytree(base, h.data)
                path = h.data/"automatic-demo"/"simulation.sqlite"
                self.assertTrue(path.is_file())
                with closing(sqlite3.connect(path)) as db, db:
                    stream = json.loads(db.execute("SELECT events FROM vendor_demo WHERE id=1").fetchone()[0])
                    stream["events"].extend(old)
                    db.execute("UPDATE vendor_demo SET events=? WHERE id=1", (json.dumps(stream),))
                h.start()
                report = h.report()
                disputed = [visit] + [e for e in old if e["type"] == "follow_up"]
                self.assertCountEqual(report["visit_reviews"], disputed)
                self.assertEqual(report["leads"], control["leads"])
                main = next(o for o in report["orders"] if o["order"] == "sim-main")
                self.assertEqual(main["path"], "assisted")
                tickets = {t["ticket"]: t for t in report["tickets"]}
                self.assertEqual(tickets["sim-safe"], safe)
                affected = {e["ticket"] for e in disputed}
                for key in affected:
                    ticket = tickets[key]
                    self.assertEqual(ticket["accepted_at"], accept["at"])
                    self.assertIsNone(ticket["closed_at"])
                    self.assertIsNone(ticket["proof"])
                due = [(r["id"], r["due_at"]) for r in report["reminders"] if not r["resolved"]]
                open_due = accept["follow_up"] if name == "shared" else case["follow_up"]
                self.assertCountEqual(due, [("sim-waiting", events[0]["at"]+20),
                                            ("sim-service", accept["follow_up"]),
                                            ("sim-open", open_due)])
                self.assertEqual(h.push(*events, extra["payout"], *old), report)
                invalid = dict(visit, at=now+1, proof="sim-new-visit")
                h.api(demo.EVENTS, dict(simulation=True, as_of=now+1, events=[invalid]), user="vendor", status=400)
                self.assertEqual(h.report(), report)
                answer = dict(type="answer", at=now+1, lead="sim-waiting", follow_up=now+60)
                updated = h.push(answer)
                self.assertEqual(updated["visit_reviews"], report["visit_reviews"])
                self.assertFalse(any(r["id"] == "sim-waiting" and not r["resolved"] for r in updated["reminders"]))
                h.stop()
                h.start()
                self.assertEqual(h.report(), updated)


if __name__ == "__main__":
    unittest.main(verbosity=2)
