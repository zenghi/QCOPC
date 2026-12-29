"""One simulated bank transaction may cover multiple partner conversions."""
from concurrent.futures import ThreadPoolExecutor
from itertools import permutations
import shutil
import unittest

import auto_referrals as demo
import partner_sync as sync


def money(cents):
    return f"{cents//100}.{cents%100:02d}"


def evidence(host, *, amounts=(36000, 36000), fee=101):
    """Create orders from two independent, actually published loopback sources."""
    posts = [host.publish(title="模拟选型"+key) for key in ("甲", "乙")]
    t = max(at for _, at in posts)+10
    events, lines = [], []
    for key, (source, _), amount in zip(("a", "b"), posts, amounts):
        lead = "sim-inquiry" if key == "b" else None
        if lead:
            events.extend([dict(type="inquiry", at=t-2, lead=lead, source=source, qualified=True, follow_up=t+60),
                           dict(type="answer", at=t-1, lead=lead, follow_up=t+120)])
        link, order, payment = demo.sale(source, t, "sale-"+key, lead)
        review, payout, _ = demo.settlement(order["order"], t)
        earnings = amount*payment["rate_bps"]//10000
        action = dict(Id="sim-action-"+key, Oid=order["order"], SubId1=source,
                      CampaignId=101, ActionTrackerId=1, Currency="CNY", State="APPROVED",
                      Amount=money(amount), Payout=money(earnings))
        events.extend([link, dict(order, amount_cents=amount), dict(payment, paid_cents=amount),
                       dict(type="partner", at=t, action=action), dict(review, approved_cents=earnings),
                       dict(payout, payout_cents=earnings)])
        lines.append(dict(statement_oid="sim-report-"+key, action=action["Id"], order=order["order"], source=source, campaign_id=101,
                          action_tracker_id=1, sale_cents=amount, earnings_cents=earnings,
                          cost_cents=0, tax_cents=0))
    gross = sum(line["earnings_cents"] for line in lines)
    header = dict(batch="sim-batch", reference="sim-reference", currency="CNY")
    statement = dict(header, type="withdrawal", at=t+33*demo.DAY, lines=lines, gross_cents=gross, fee_cents=fee)
    bank = dict(header, type="bank", at=t+34*demo.DAY, transaction="sim-bank", status="booked",
                credit_cents=gross-fee)
    return events, statement, bank


def make_batch(host):
    """Prepare two disbursements, leaving the statement and bank proof undelivered."""
    events, statement, bank = evidence(host)
    host.emit(events)
    return statement, bank


class Withdrawals(unittest.TestCase):
    def setUp(self):
        self.h = demo.Automatic()
        self.addCleanup(self.h.doCleanups)
        self.h.setUp()

    def restart_copy(self, base, name):
        # Copy a stopped store so one conflict cannot mask a later failure.
        self.h.stop()
        self.h.data = base.parent/name
        shutil.copytree(base, self.h.data)
        self.h.start()

    def assert_held(self, report, status="unverified"):
        self.assertTrue(report["withdrawals"])
        for batch in report["withdrawals"]:
            self.assertEqual(batch["status"], status)
            self.assertTrue(batch["reason"])
            self.assertFalse(batch["credit_cents"])
            self.assertFalse(batch["allocations"])
        for row in report["orders"]+report["sources"]:
            self.assertEqual((row["received_cents"], row["fee_cents"], row["net_cents"]), (0, 0, 0))

    def assert_credited(self, report, statement, bank, fees=(51, 50)):
        batch, = report["withdrawals"]
        self.assertEqual((batch["status"], batch["batch"], batch["reference"], batch["transaction"]),
                         ("credited", statement["batch"], statement["reference"], bank["transaction"]))
        self.assertEqual((batch["gross_cents"], batch["fee_cents"], batch["credit_cents"]),
                         (statement["gross_cents"], statement["fee_cents"], bank["credit_cents"]))
        self.assertEqual((batch["currency"], batch["booked_at"], batch["withdrawn_at"]),
                         ("CNY", bank["at"], statement["at"]))
        self.assertEqual(len(batch["allocations"]), len(statement["lines"]))
        shares = {r["action"]: r for r in batch["allocations"]}
        orders = {r["order"]: r for r in report["orders"]}
        sources = {r["source"]: r for r in report["sources"]}
        for line, fee in zip(statement["lines"], fees):
            share = shares[line["action"]]
            credit = line["earnings_cents"]-fee
            cost, tax = line["cost_cents"], line["tax_cents"]
            self.assertEqual((share["order"], share["source"], share["gross_cents"]),
                             (line["order"], line["source"], line["earnings_cents"]))
            self.assertEqual((share["fee_cents"], share["received_cents"]), (fee, credit))
            order = orders[line["order"]]
            self.assertIsNone(order["receipt"])  # No invented per-order bank receipt.
            self.assertEqual(order["withdrawal"], statement["batch"])
            for row in [order, sources[line["source"]]]:
                self.assertEqual((row["fee_cents"], row["received_cents"]), (fee, credit))
                self.assertEqual((row["cost_cents"], row["tax_cents"], row["net_cents"]),
                                 (cost, tax, credit-cost-tax))
        for rows in [report["sources"], report["orders"], batch["allocations"]]:
            self.assertEqual(sum(r["received_cents"] for r in rows), bank["credit_cents"])
            self.assertEqual(sum(r["fee_cents"] for r in rows), statement["fee_cents"])

    def test_one_receipt_two_sources_replay_and_restart(self):
        h = self.h
        statement, bank = make_batch(h)
        before = h.report()
        self.assertEqual(sum(s["disbursed_cents"] for s in before["sources"]), 21600)
        self.assertFalse(any(o["received_cents"] for o in before["orders"]))
        self.assert_held(h.push(statement), "awaiting_bank")
        pending = dict(bank, at=bank["at"]-1, status="pending")
        self.assert_held(h.push(pending), "awaiting_bank")
        booked = h.push(bank)
        self.assert_credited(booked, statement, bank)
        self.assertEqual(len(booked["leads"]), 1)
        self.assertCountEqual([(s["direct"], s["qualified_leads"], s["net_cents"]) for s in booked["sources"]],
                              [(1, 0, 10749), (0, 1, 10750)])
        reordered = dict(statement, lines=statement["lines"][::-1])
        with ThreadPoolExecutor(max_workers=4) as workers:
            list(workers.map(lambda _: h.emit([bank, pending, reordered]), range(8)))
        self.assertEqual(h.report(), booked)
        h.stop()
        h.start()
        self.assertEqual(h.push(reordered, statement, pending, bank), booked)
        self.assertFalse(h.api("/referrals")["orders"])
        self.assertFalse(h.api("/state")["erp"]["orders"])

    def test_report_oid_is_not_a_merchant_order_or_a_conversion_key(self):
        h = self.h
        statement, bank = make_batch(h)
        for line in statement["lines"]:
            line["statement_oid"] = "sim-shared-oid"
        a, b = statement["lines"]
        self.assertNotEqual(a["order"], b["order"])
        self.assertNotEqual(a["action"], b["action"])
        original = h.push(statement)
        self.assert_held(original, "awaiting_bank")
        self.assertEqual(original["withdrawals"][0]["gross_cents"], 21600)
        # Exact row overlap is safe, including when the report OID is
        # identical across conversions. The payout alone never credits cash.
        for lines in permutations([a, b, dict(a)]):
            self.assertEqual(h.push(dict(statement, lines=lines)), original)
        final = h.push(bank)
        self.assert_credited(final, statement, bank)
        parts = final["withdrawals"][0]["allocations"]
        self.assertEqual({row["statement_oid"] for row in parts}, {"sim-shared-oid"})
        self.assertEqual(len({row["action"] for row in parts}), 2)
        # A changed row for the same conversion is not a replay.
        self.assert_held(h.push(dict(statement, lines=[a, b, dict(a, statement_oid="sim-other")])))

    def test_two_page_statement_auto_matches_after_second_page_recovers(self):
        h = self.h
        sync.attach(h)
        events, statement, bank = evidence(h)
        rows = [sync.action("stub", e["action"]["SubId1"], e["at"], **e["action"])
                for e in events if e["type"] == "partner"]
        # Reverse the ordering of action IDs relative to order IDs. Only the
        # former may break a tie when allocating the last cent.
        rows[0]["Id"] = statement["lines"][0]["action"] = "sim-action-z"
        merchant = [e for e in events if e["type"] != "partner"]
        self.assert_held(h.push(bank, statement, *merchant))
        snapshot = sync.statement(h, "sim-actions", rows, size=1)
        h.failures[snapshot["id"], 2] = 503
        sync.announce(h, snapshot, bank["at"])
        partial = sync.wait(h, retry=snapshot["id"])
        self.assert_held(partial)
        pending = partial["statement_sync"]["pending"]
        self.assertEqual((pending["next_page"], pending["staged"]), (2, 1))
        self.assertFalse(any(o["action_id"] for o in partial["orders"]))
        h.stop()
        h.failures.clear()
        h.start()
        full = sync.wait(h, done=snapshot["id"])
        self.assert_credited(full, statement, bank, fees=(50, 51))
        sync.announce(h, snapshot, bank["at"])
        self.assertEqual(h.report(), full)
        self.assertEqual(h.reads, [(snapshot["id"], page, 1) for page in (1, 2, 2)])
        self.assertFalse(h.unexpected)

    def test_bank_first_missing_action_then_uneven_fee(self):
        h = self.h
        events, statement, bank = evidence(h, amounts=(36000, 18000), fee=2)
        self.assert_held(h.push(bank))
        self.assert_held(h.push(statement))
        # An approved conversion and a paid sale cannot stand in for either
        # the per-order review or the disbursement.
        order = statement["lines"][0]["order"]
        review, payout = [e for e in events if e.get("order") == order and e["type"] in ("review", "payout")]
        missing = next(e for e in events if e["type"] == "partner" and e["action"]["Id"] == "sim-action-b")
        self.assert_held(h.push(*(e for e in reversed(events) if e not in (review, payout, missing))))
        pending = dict(missing, action=dict(missing["action"], State="PENDING"))
        self.assert_held(h.push(pending))
        self.assert_held(h.push(missing))
        self.assert_held(h.push(payout))
        h.stop()
        h.start()
        booked = h.push(review)
        # The smaller line gets the remaining cent (2/3 versus 1/3).
        self.assert_credited(booked, statement, bank, fees=(1, 1))
        self.assertEqual(h.push(*events, statement, bank), booked)
        cancelled = dict(missing, action=dict(missing["action"], State="REVERSED"))
        self.assert_held(h.push(cancelled))

    def test_declared_costs_and_taxes_reduce_only_their_own_source_net(self):
        h = self.h
        statement, bank = make_batch(h)
        statement["lines"][0].update(cost_cents=800, tax_cents=139)
        result = h.push(statement, bank)
        self.assert_credited(result, statement, bank)
        self.assertCountEqual([s["net_cents"] for s in result["sources"]], [9810, 10750])
        self.assertEqual(sum(s["received_cents"] for s in result["sources"]), 21499)
        self.assertEqual(h.push(bank, statement), result)

    def test_bank_return_and_old_booked_replay(self):
        h = self.h
        statement, bank = make_batch(h)
        self.assert_credited(h.push(statement, bank), statement, bank)
        returned = dict(bank, status="returned", at=bank["at"]+1)
        held = h.push(returned)
        self.assert_held(held)
        h.stop()
        h.start()
        self.assertEqual(h.push(bank, returned), held)

    def test_refund_and_clawback_apply_to_gross_not_bank_share(self):
        h = self.h
        statement, bank = make_batch(h)
        self.assert_credited(h.push(statement, bank), statement, bank)
        first, second = statement["lines"]
        refund = dict(type="refund", order=first["order"], at=bank["at"]+1, proof="sim-refund", refund_cents=36000)
        result = h.push(refund)
        source = next(s for s in result["sources"] if s["source"] == first["source"])
        self.assertEqual((source["outstanding_cents"], source["net_cents"]), (10800, 10749))
        reversal = dict(type="reversal", at=refund["at"]+1, order=first["order"],
                        proof="sim-clawback", reversal_cents=10800)
        result = h.push(refund, reversal, reversal)
        sources = {s["source"]: s for s in result["sources"]}
        source = sources[first["source"]]
        self.assertEqual((source["outstanding_cents"], source["reversed_cents"], source["net_cents"]),
                         (0, 10800, -51))
        self.assertEqual(sources[second["source"]]["net_cents"], 10750)
        self.assertEqual(result["withdrawals"][0]["credit_cents"], 21499)
        self.assertEqual(h.push(statement, bank), result)

    def test_independent_conflicts_hold_the_entire_batch(self):
        h = self.h
        statement, bank = make_batch(h)
        a, b = statement["lines"]
        base = h.data
        cases = {
            "duplicate-line": [dict(statement, lines=[a, a]), bank],
            "unknown-action": [dict(statement, lines=[a, dict(b, action="sim-wrong")]), bank],
            "wrong-source": [dict(statement, lines=[a, dict(b, source=a["source"])]), bank],
            "wrong-tracker": [dict(statement, lines=[a, dict(b, action_tracker_id=2)]), bank],
            "wrong-program": [dict(statement, lines=[a, dict(b, campaign_id=102)]), bank],
            "wrong-sale": [dict(statement, lines=[a, dict(b, sale_cents=35999)]), bank],
            "wrong-share": [dict(statement, lines=[dict(a, earnings_cents=10799), dict(b, earnings_cents=10801)]), bank],
            "wrong-total": [dict(statement, gross_cents=21601), dict(bank, credit_cents=21500)],
            "wrong-reference": [statement, dict(bank, reference="sim-different")],
            "wrong-credit": [statement, dict(bank, credit_cents=21500)],
            "early-credit": [statement, dict(bank, at=statement["at"]-1)],
            "early-withdrawal": [dict(statement, at=statement["at"]-2*demo.DAY), bank],
            "pending-after-booked": [statement, bank, dict(bank, at=bank["at"]+1, status="pending")],
            "conflicting-bank": [statement, bank, dict(bank, credit_cents=21500)],
            "conflicting-statement": [statement, bank, dict(statement, fee_cents=100)],
        }
        for name, events in cases.items():
            with self.subTest(name=name):
                self.restart_copy(base, name)
                self.assert_held(h.push(*events))

    def test_one_action_cannot_back_two_withdrawals(self):
        h = self.h
        statement, bank = make_batch(h)
        self.assert_credited(h.push(statement, bank), statement, bank)
        other = dict(batch="sim-other", reference="sim-other-ref")
        self.assert_held(h.push(statement | other, dict(bank | other, transaction="sim-other-bank")))

    def test_transaction_and_reference_reuse_with_disjoint_orders(self):
        h = self.h
        statement, bank = make_batch(h)
        base = h.data
        for key in ["transaction", "reference", "independent"]:
            with self.subTest(reused=key):
                self.restart_copy(base, key)
                for i, line in enumerate(statement["lines"]):
                    ids = dict(batch=f"sim-b-{i}", reference="sim-r" if key == "reference" else f"sim-r-{i}")
                    transaction = "sim-t" if key == "transaction" else f"sim-t-{i}"
                    detail = dict(statement, **ids, lines=[line], gross_cents=10800, fee_cents=50)
                    receipt = dict(bank, **ids, transaction=transaction, credit_cents=10750)
                    result = h.push(detail, receipt)
                    if i == 0:
                        self.assertEqual(result["withdrawals"][0]["status"], "credited")
                    elif key == "independent":
                        self.assertEqual(sum(o["received_cents"] for o in result["orders"]), 21500)
                        result = h.push(dict(receipt, at=receipt["at"]+1, status="returned"))
                        self.assertCountEqual([b["status"] for b in result["withdrawals"]], ["credited", "unverified"])
                        self.assertEqual(sum(o["received_cents"] for o in result["orders"]), 10750)
                    else:
                        self.assertEqual(len(result["withdrawals"]), 2)
                        self.assert_held(result)

    def test_single_order_receipt_and_whole_batch_cannot_both_credit(self):
        h = self.h
        statement, bank = make_batch(h)
        first = statement["lines"][0]
        old = dict(type="received", order=first["order"], receipt="sim-old", at=bank["at"],
                   received_cents=10800, cost_cents=0, tax_cents=0)
        self.assertEqual(sum(o["received_cents"] for o in h.push(old)["orders"]), 10800)
        self.assert_held(h.push(statement, bank))

    def test_batch_transaction_already_claimed_by_an_unrelated_order(self):
        h = self.h
        statement, bank = make_batch(h)
        first, second = statement["lines"]
        statement = dict(statement, lines=[second], gross_cents=10800)
        bank = dict(bank, credit_cents=10800-statement["fee_cents"])
        booked = h.push(statement, bank)
        self.assert_credited(booked, statement, bank, fees=(101,))
        old = dict(type="received", order=first["order"], receipt=bank["transaction"], at=bank["at"],
                   received_cents=10800, cost_cents=0, tax_cents=0)
        self.assert_held(h.push(old))

    def test_invalid_input_is_atomic(self):
        h = self.h
        statement, bank = make_batch(h)
        before = h.report()
        first, second = statement["lines"]
        h.api(demo.EVENTS, dict(simulation=False, as_of=bank["at"], events=[statement, bank]),
              user="vendor", status=400)
        self.assertEqual(h.report(), before)
        bad_lines = [dict(second, statement_oid="real"),
                     *({k: v for k, v in second.items() if k != field} for field in ("statement_oid", "action")),
                     dict(second, source="real"), dict(second, action="real"), dict(second, buyer="discard"),
                     dict(second, sale_cents=0), dict(second, earnings_cents=100000001)]
        for field in ("cost_cents", "tax_cents"):
            bad_lines.extend([{k: v for k, v in second.items() if k != field},
                              second | {field: -1}, second | {field: 100000001}])
        for bad in [dict(bank, transaction="real"), dict(bank, currency="USD"), dict(bank, credit_cents=-1),
                    dict(bank, customer_name="discard"), dict(statement, batch="not-sim"),
                    dict(statement, reference="real"), dict(statement, gross_cents=100000001),
                    dict(statement, fee_cents=-1), dict(statement, currency="USD"),
                    dict(statement, lines=[]), dict(statement, lines=[second]*101),
                    *(dict(statement, lines=[first, line]) for line in bad_lines)]:
            with self.subTest(bad=bad):
                h.api(demo.EVENTS, dict(simulation=True, as_of=bank["at"], events=[statement, bad]),
                      user="vendor", status=400)
                self.assertEqual(h.report(), before)


if __name__ == "__main__":
    unittest.main(verbosity=2)
