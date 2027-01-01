"""Reconcile a one-time article expense against independently evidenced order costs."""
from concurrent.futures import ThreadPoolExecutor
import shutil
import unittest

import auto_referrals as demo
import partner_sync as sync
import withdrawals


def expense(source, at, key, amount=800):
    return dict(type="source_cost", at=at, source=source, stage="incurred",
                proof="sim-cost-"+key, amount_cents=amount)


def allocation(cost, order, at, amount):
    return dict(type="cost_allocation", at=at, source=cost["source"], order=order,
                proof=order+"-split", cost_proof=cost["proof"], allocated_cents=amount)


def scenario(host):
    """Two paid sales from A, a refund before payout from B and no sale from C."""
    posts = [host.publish(title="模拟选型"+key, price_cents=9900, cost_cents=1800) for key in "甲乙丙"]
    t = max(at for _, at in posts)+10
    costs = [expense(source, t, key) for (source, _), key in zip(posts, "abc")]
    sales, allocations = [], []
    for key, index, cost in [("first", 0, 300), ("second", 0, 500), ("cancel", 1, 0)]:
        link, placed, paid = demo.sale(costs[index]["source"], t, key)
        order = placed["order"]
        sales.extend([link, dict(placed, amount_cents=9900), dict(paid, paid_cents=9900, rate_bps=1000)])
        if index == 1:
            sales.append(dict(type="refund", order=order, proof="sim-early", at=t+demo.DAY, refund_cents=9900))
            continue
        review, payout, receipt = demo.settlement(order, t)
        sales.extend([dict(review, approved_cents=990), dict(payout, payout_cents=990),
                      dict(receipt, received_cents=990, cost_cents=cost)])
        allocations.append(allocation(costs[0], order, receipt["at"]+1, cost))
    return sales, costs, allocations


def rows(report):
    return {row["source"]: row for row in report["sources"]}


class SourceCosts(unittest.TestCase):
    def setUp(self):
        self.h = demo.Automatic()
        self.addCleanup(self.h.doCleanups)
        self.h.setUp()

    def fork(self, base, name):
        # Only copy a stopped store. Each branch sees the same immutable receipts.
        self.h.stop()
        self.h.data = base.parent/name
        shutil.copytree(base, self.h.data)
        self.h.start()

    def assert_pending(self, report, source):
        cost = rows(report)[source]["source_cost"]
        self.assertEqual(cost["status"], "pending")
        self.assertTrue(cost["reason"])
        self.assertIsNone(cost["net_cents"])
        self.assertIsNone(report["source_totals"]["net_cents"])
        self.assertGreater(report["source_totals"]["pending"], 0)

    def test_same_cash_different_proof_then_refund_and_reversal(self):
        h = self.h
        sales, costs, splits = scenario(h)
        keys = [c["source"] for c in costs]
        base = h.data
        refund = dict(type="refund", at=splits[0]["at"]+1, order=splits[0]["order"],
                      proof="sim-refund", refund_cents=9900)
        reversal = dict(type="reversal", at=refund["at"]+1, order=refund["order"],
                        proof="sim-reversal", reversal_cents=990)
        baseline = h.push(*sales)
        self.assertEqual([rows(baseline)[k]["net_cents"] for k in keys], [1180, 0, 0])
        self.assertEqual([rows(baseline)[k]["orders"] for k in keys], [2, 1, 0])
        self.assertEqual(rows(baseline)[keys[1]]["refunded_cents"], 9900)
        self.assertEqual(baseline["source_totals"]["pending"], 3)
        for key in keys:
            self.assert_pending(baseline, key)
        for amounts, net in [((0, 0), -1220), ((300, 0), -920), ((300, 500), -420)]:
            with self.subTest(allocations=amounts):
                self.fork(base, "case-"+str(sum(amounts)))
                evidence = [dict(e, allocated_cents=n) for e, n in zip(splits, amounts)]
                missing = h.push(*costs, evidence[0])
                self.assert_pending(missing, keys[0])
                self.assertEqual(missing["source_totals"]["pending"], 1)
                self.assertEqual(missing["orders"], baseline["orders"])
                with ThreadPoolExecutor(max_workers=4) as pool:
                    list(pool.map(lambda _: h.emit(evidence + costs + sales), range(8)))
                booked = h.report()
                self.assertEqual(booked["orders"], baseline["orders"])
                held = h.push(refund)
                reversed_sale = h.push(reversal)
                for report, cash, result, due in [(booked, 1980, net, 0),
                                                  (held, 1980, net, 990),
                                                  (reversed_sale, 990, net-990, 0)]:
                    summary = report["source_totals"]
                    self.assertEqual((summary["cash_cents"], summary["net_cents"], summary["pending"]),
                                     (cash, result, 0))
                    article = rows(report)[keys[0]]
                    self.assertEqual((article["cost_cents"], article["net_cents"], article["outstanding_cents"]),
                                     (800, cash-800, due))
                    costs_by_source = [rows(report)[k]["source_cost"] for k in keys]
                    self.assertEqual([c["net_cents"] for c in costs_by_source], [result+1600, -800, -800])
                    self.assertEqual([c["cash_cents"] for c in costs_by_source], [cash, 0, 0])
                    self.assertEqual([c["proof"] for c in costs_by_source], [c["proof"] for c in costs])
                    for c in costs_by_source:
                        self.assertEqual((c["status"], c["incurred_cents"]), ("verified", 800))
                    first = costs_by_source[0]
                    self.assertEqual((first["allocated_cents"], first["extra_cents"]),
                                     (sum(amounts), 800-sum(amounts)))
                    self.assertCountEqual([(s["proof"], s["order"], s["allocated_cents"]) for s in first["allocations"]],
                                          [(e["proof"], e["order"], e["allocated_cents"]) for e in evidence])
                h.stop()
                h.start()
                self.assertEqual(h.push(reversal, refund, *reversed(evidence+costs+sales)), reversed_sale)
                self.assertFalse(h.api("/referrals")["orders"])
                self.assertFalse(h.api("/state")["erp"]["orders"])

    def test_estimate_explicit_zero_and_unmatched_charge(self):
        h = self.h
        source, at = h.publish()
        estimate = dict(expense(source, at, "quote", 950), stage="estimated")
        pending = h.push(estimate)
        self.assert_pending(pending, source)
        quote = rows(pending)[source]["source_cost"]
        self.assertEqual(quote["estimate_cents"], 950)
        self.assertIsNone(quote["incurred_cents"])
        actual = expense(source, at+1, "free", 0)
        verified = h.push(actual, estimate)
        cost = rows(verified)[source]["source_cost"]
        self.assertEqual((cost["estimate_cents"], cost["incurred_cents"], cost["net_cents"]), (950, 0, 0))
        self.assertEqual(verified["source_totals"]["net_cents"], 0)
        orphan = expense("sim-missing", at, "orphan")
        report = h.push(orphan, orphan)
        self.assertEqual(report["sources"], verified["sources"])
        self.assertEqual(report["source_totals"]["unmatched"], ["sim-missing"])
        self.assertEqual(report["source_totals"]["pending"], 1)
        self.assertIsNone(report["source_totals"]["net_cents"])

    def test_shared_bank_fees_tax_and_out_of_order_supporting_documents(self):
        h = self.h
        sales, statement, bank = withdrawals.evidence(h)
        first, second = statement["lines"]
        first.update(cost_cents=500, tax_cents=139)
        charge = expense(first["source"], sales[0]["at"], "batch")
        other = expense(second["source"], sales[0]["at"], "other", 0)
        split = allocation(charge, first["order"], bank["at"]+1, 300)
        self.assert_pending(h.push(split, bank, other), first["source"])
        h.stop()
        h.start()
        missing = h.push(*reversed(sales), statement)
        self.assert_pending(missing, first["source"])
        self.assertEqual(missing["source_totals"]["cash_cents"], 21499)
        prior = rows(missing)[first["source"]]
        self.assertEqual((prior["tax_cents"], prior["cost_cents"], prior["net_cents"]), (139, 500, 10110))
        final = h.push(charge)
        self.assertEqual(final["orders"], missing["orders"])
        self.assertEqual(final["withdrawals"], missing["withdrawals"])
        article = rows(final)[first["source"]]
        self.assertEqual((article["received_cents"], article["fee_cents"], article["tax_cents"],
                          article["cost_cents"], article["net_cents"]), (10749, 51, 139, 500, 10110))
        self.assertEqual(article["source_cost"]["net_cents"], 9610)
        self.assertEqual(final["source_totals"]["net_cents"], 20360)
        self.assertEqual(h.push(split, bank, statement, other, charge), final)
        # A bank transaction or a report line cannot double as an independent
        # expense voucher. Even late conflicts must preserve the cash allocation.
        base = h.data
        for token in (bank["transaction"], first["statement_oid"]):
            self.fork(base, token)
            disputed = h.push(dict(expense(second["source"], bank["at"], "quote"),
                                   stage="estimated", proof=token))
            self.assert_pending(disputed, second["source"])
            self.assertEqual(disputed["withdrawals"], final["withdrawals"])
            self.assertEqual(disputed["source_totals"]["cash_cents"], 21499)

    def test_conflicting_evidence_holds_costs_without_rewriting_cash(self):
        h = self.h
        sales, costs, splits = scenario(h)
        first, second, third = costs
        a, b = splits
        base = h.data
        original = h.push(*sales)
        cases = {
            "over-order": [first, dict(a, allocated_cents=301), dict(b, allocated_cents=0)],
            "over-article": [dict(first, amount_cents=799), a, b],
            "wrong-proof": [first, dict(a, cost_proof=second["proof"]), b],
            "wrong-order": [first, dict(a, order="sim-cancel"), b],
            "other-source": [first, dict(a, source=second["source"]), b],
            "double-link": [first, a, b, dict(a, proof="sim-another")],
            "changed-split": [first, a, b, dict(a, allocated_cents=0)],
            "changed-cost": [first, a, b, dict(first, amount_cents=900)],
            "double-charge": [first, a, b, dict(first, proof="sim-different")],
            "reused-proof": [first, a, dict(b, proof=a["proof"])],
            "receipt-as-proof": [first, dict(a, proof="sim-first-bank"), b],
        }
        for name, events in cases.items():
            with self.subTest(name=name):
                self.fork(base, name)
                result = h.push(*events, second, third)
                self.assert_pending(result, first["source"])
                self.assertEqual(result["orders"], original["orders"])
                self.assertEqual(result["source_totals"]["cash_cents"], 1980)
                self.assertEqual(rows(result)[third["source"]]["source_cost"]["net_cents"], -800)
        self.fork(base, "shared-proof")
        result = h.push(first, a, b, dict(second, proof=first["proof"]), third)
        for charge in (first, second):
            self.assert_pending(result, charge["source"])
        self.assertEqual(result["source_totals"]["pending"], 2)

    def test_late_statement_id_cannot_double_as_a_cost_document(self):
        h = self.h
        source, at = h.publish()
        cost = expense(source, at, "manifest")
        self.assertEqual(h.push(cost)["source_totals"]["net_cents"], -800)
        sync.attach(h)
        batch = sync.statement(h, cost["proof"], [sync.action("a", source, at)])
        sync.announce(h, batch, at)
        report = sync.wait(h, done=batch["id"])
        self.assert_pending(report, source)
        self.assertEqual(rows(report)[source]["source_cost"]["conflict_proofs"], [cost["proof"]])
        self.assertFalse(h.unexpected)

    def test_invalid_or_unauthorized_batch_is_atomic(self):
        h = self.h
        source, at = h.publish()
        cost = expense(source, at, "article")
        split = allocation(cost, "sim-order", at, 0)
        original = h.report()
        batch = dict(simulation=True, as_of=at, events=[cost, split])
        for role in ("owner", "publisher"):
            h.api(demo.EVENTS, batch, user=role, status=401)
        h.api(demo.EVENTS, dict(batch, simulation=False), user="vendor", status=400)
        for invalid in [dict(cost, stage="budget"), dict(cost, amount_cents=-1),
                        dict(cost, amount_cents=100000001), dict(cost, proof="external"),
                        dict(cost, source="external"), dict(split, order="external"),
                        dict(split, source="external"), dict(split, cost_proof="external"),
                        dict(split, proof="external"), dict(split, allocated_cents=-1),
                        dict(split, allocated_cents=100000001), dict(split, buyer="discard"),
                        {k: v for k, v in split.items() if k != "allocated_cents"}]:
            with self.subTest(invalid=invalid):
                h.api(demo.EVENTS, dict(batch, events=[cost, invalid]), user="vendor", status=400)
                self.assertEqual(h.report(), original)


if __name__ == "__main__":
    unittest.main(verbosity=2)
