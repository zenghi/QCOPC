"""Run the anonymous reconciliation simulation against an isolated QCOPC host."""
from concurrent.futures import ThreadPoolExecutor
import http.client
import json
import secrets
import unittest

import fleet
import smoke


T = 1_700_000_000
DAY = 86_400
READ = "/referrals"
IMPORT = "/referrals/import"


def batch(at, *events):
    return dict(simulation=True, as_of=at, events=events)


def inquiry(key):
    return dict(type="inquiry", at=T, lead="sim-lead-" + key, source="sim-" + key,
                qualified=True, follow_up=T + 60)


def answer(key, at):
    return dict(type="answer", at=at, lead="sim-lead-" + key, follow_up=at + 2 * DAY)


def order(key):
    return dict(type="order", order="sim-order-" + key, at=T + DAY, eligible=True,
                lead="sim-lead-" + key, source="sim-" + key, amount_cents=36000, rate_bps=3000)


REVIEW = dict(type="review", order="sim-order-A", at=T + 32 * DAY,
              statement="sim-statement", approved_cents=10800)
PAYMENT = dict(type="payment", order="sim-order-A", at=T + 33 * DAY,
               receipt="sim-receipt", paid_cents=10800, cost_cents=800, tax_cents=0)


class Referrals(unittest.TestCase):
    def setUp(self):
        host = self.host = fleet.Fleet()
        importer = secrets.token_hex(32)
        host.bridge_env = {"QCO_ERP_IMPORT_TOKEN": importer}
        self.addCleanup(host.doCleanups)
        host.setUp()
        host.keys["erp"] = importer
        self.call = host.call

    def restart(self, expected):
        fleet.stop(self.host.srv)
        self.host.start()
        self.assertEqual(self.call(READ), expected)

    def test_normal_host_has_no_automatic_simulator(self):
        state = self.call("/state")
        self.assertFalse(state["referral_simulation"])
        self.assertNotIn("模拟博客", state["platforms"])
        self.call("/goals", smoke.plan(platforms=["模拟博客"]), status=400)
        for method, route, expected in [("GET", "/api/referrals/auto", 404),
                                        ("POST", "/api/referrals/events", 401)]:
            conn = http.client.HTTPConnection("127.0.0.1", self.host.port, timeout=5)
            try:
                conn.request(method, route, headers={"Authorization": "Bearer "+self.host.keys["owner"]})
                self.assertEqual(conn.getresponse().status, expected, route)
            finally:
                conn.close()

    def test_waiting_for_customer_stays_due_until_evidence_arrives(self):
        reply = answer("A", T + 10)
        due = reply["follow_up"]
        first = batch(due - 1, inquiry("A"), reply, dict(order("A"), source="sim-other"))
        self.assertFalse(self.call(IMPORT, first)["reminders"])
        waiting = self.call(IMPORT, batch(due))
        self.assertEqual(waiting["reminders"], [dict(id="sim-lead-A", due_at=due, resolved=False)])
        self.restart(waiting)
        self.assertEqual(self.call(IMPORT, first), waiting)
        decline = dict(type="decline", lead=reply["lead"], proof="sim-response", at=due+1)
        closed = self.call(IMPORT, batch(due+1, decline))
        self.assertEqual(closed["leads"][0]["declined_proof"], "sim-response")
        self.assertTrue(closed["reminders"][0]["resolved"])
        later = self.call(IMPORT, batch(due+2, dict(order("A"), order="sim-late", at=due+2)))
        self.assertTrue(all(o["status"] == "unverified" for o in later["orders"]))

    def test_source_and_eligibility_cannot_be_inferred(self):
        result = self.call(IMPORT, batch(
            T + DAY,
            inquiry("A"), answer("A", T + 10), dict(order("A"), source="sim-other"),
            inquiry("B"), order("B"),
            dict(inquiry("C"), qualified=False), answer("C", T + 10), order("C"),
            inquiry("D"), answer("D", T + 10), dict(order("D"), eligible=False),
        ))
        self.assertEqual({o["order"]: o["status"] for o in result["orders"]}, {
            "sim-order-A": "unverified", "sim-order-B": "unverified",
            "sim-order-C": "excluded", "sim-order-D": "excluded",
        })
        self.assertEqual(result["totals"]["estimated_cents"], 0)
        self.call(IMPORT, batch(T + DAY, order("A")), status=400)
        self.assertEqual(self.call(READ), result)

    def test_attribution_and_payment_require_both_proofs(self):
        unknown = order("unknown")
        del unknown["source"], unknown["lead"]
        sales = batch(T + DAY, inquiry("A"), answer("A", T + 10), order("A"), unknown)
        with ThreadPoolExecutor(max_workers=4) as pool:
            replies = list(pool.map(lambda _: self.call(IMPORT, sales), range(4)))
        before = self.call(READ)
        self.assertTrue(before["simulation"])
        self.assertEqual(replies, [before] * 4)
        self.assertEqual(len(before["orders"]), 2)
        orders = {o["order"]: o for o in before["orders"]}
        self.assertEqual(orders["sim-order-unknown"]["status"], "unverified")
        self.assertEqual(orders["sim-order-A"]["status"], "estimated")
        self.assertEqual(before["totals"]["estimated_cents"], 10800)
        self.assertEqual(before["totals"]["paid_cents"], 0)
        self.call(IMPORT, batch(REVIEW["at"], dict(REVIEW, order=unknown["order"])), status=400)
        self.call(IMPORT, batch(REVIEW["at"], dict(REVIEW, statement="")), status=400)
        self.call(IMPORT, batch(PAYMENT["at"], PAYMENT), status=400)
        approved = self.call(IMPORT, batch(REVIEW["at"], REVIEW))
        self.assertEqual(approved["totals"]["approved_cents"], 10800)
        self.assertEqual(approved["totals"]["paid_cents"], 0)
        self.call(IMPORT, batch(PAYMENT["at"], dict(PAYMENT, paid_cents=10799)), status=400)
        self.call(IMPORT, batch(PAYMENT["at"], dict(PAYMENT, receipt="")), status=400)
        paid = self.call(IMPORT, batch(PAYMENT["at"], PAYMENT))
        self.assertEqual(paid["totals"]["paid_cents"], 10800)
        self.assertEqual(paid["totals"]["net_cents"], 10000)
        received, = [o for o in paid["orders"] if o["status"] == "paid"]
        self.assertEqual((received["statement"], received["receipt"]), ("sim-statement", "sim-receipt"))
        self.restart(paid)
        self.assertEqual(self.call(IMPORT, sales), paid)
        self.assertEqual(self.call(IMPORT, batch(PAYMENT["at"], REVIEW, PAYMENT)), paid)
        # A receipt may not pay two orders, even inside a fresh statement.
        self.call(IMPORT, batch(PAYMENT["at"], inquiry("B"), answer("B", T + 10), order("B"),
                                dict(REVIEW, order="sim-order-B", statement="sim-other"),
                                dict(PAYMENT, order="sim-order-B")), status=400)
        self.assertEqual(self.call(READ), paid)

    def test_refund_and_follow_up_survive_restart(self):
        self.call(IMPORT, batch(T, inquiry("B")))
        due = self.call(IMPORT, batch(T + 70))
        self.assertEqual(due["reminders"], [dict(id="sim-lead-B", due_at=T + 60, resolved=False)])
        self.restart(due)
        self.assertEqual(self.call(IMPORT, batch(T + 70)), due)
        placed = self.call(IMPORT, batch(T + DAY, answer("B", T + 80), order("B")))
        self.assertTrue(placed["reminders"][0]["resolved"])
        self.assertEqual(placed["totals"]["estimated_cents"], 10800)
        at = order("B")["at"] + 20 * DAY
        refund = dict(type="refund", order="sim-order-B", at=at, proof="sim-return", refund_cents=36000)
        ticket = dict(type="ticket", order="sim-order-B", ticket="sim-case", at=at, follow_up=at + DAY)
        waiting = self.call(IMPORT, batch(at + DAY + 10, refund, ticket))
        self.assertEqual(waiting["orders"][0]["status"], "refunded")
        self.assertEqual(waiting["orders"][0]["refunded_at"], at)
        self.assertEqual(waiting["totals"]["estimated_cents"], 0)
        self.assertEqual(waiting["totals"]["paid_cents"], 0)
        self.assertIsNone(waiting["tickets"][0]["accepted_at"])
        self.assertIn(dict(id="sim-case", due_at=at + DAY, resolved=False), waiting["reminders"])
        close = dict(type="follow_up", at=at + 4 * DAY, ticket="sim-case", proof="sim-visit")
        self.call(IMPORT, batch(close["at"], close), status=400)
        self.call(IMPORT, batch(REVIEW["at"], dict(REVIEW, order="sim-order-B")), status=400)
        accept = dict(type="accept", at=at + 2 * DAY, ticket="sim-case", follow_up=at + 3 * DAY)
        accepted = self.call(IMPORT, batch(at + 3 * DAY + 10, accept))
        self.assertEqual([r["due_at"] for r in accepted["reminders"] if not r["resolved"]],
                         [accept["follow_up"]])
        closed = self.call(IMPORT, batch(close["at"], close))
        self.assertEqual(closed["tickets"][0]["closed_at"], close["at"])
        self.assertEqual(len(closed["reminders"]), 3)
        self.assertTrue(all(r["resolved"] for r in closed["reminders"]))
        self.restart(closed)
        replay = batch(close["at"], order("B"), refund, ticket, accept, close)
        self.assertEqual(self.call(IMPORT, replay), closed)

    def test_owner_only_and_atomic_import(self):
        data = batch(T + DAY, inquiry("A"), answer("A", T + 10), order("A"))
        for user in ("a", "erp"):
            self.call(READ, user=user, status=401)
            self.call(IMPORT, data, user=user, status=401)
        initial = self.call(READ)
        for bad in (dict(data, simulation=False), batch(T, dict(inquiry("A"), message="private")),
                    batch(T, dict(inquiry("A"), lead="non-simulation")),
                    batch(T, dict(inquiry("A"), follow_up=T)), batch(T, inquiry("A"), answer("A", T + 1)),
                    batch(T + DAY, *data["events"], dict(order("A"), amount_cents=36001))):
            with self.subTest(data=bad):
                self.call(IMPORT, bad, status=400)
                self.assertEqual(self.call(READ), initial)
        self.call(IMPORT, data)
        owner = self.call("/state")
        self.assertNotIn("sim-lead-A", json.dumps(owner))
        self.assertFalse(owner["erp"]["orders"] or owner["goals"] or owner["jobs"])
        self.assertFalse(self.host.posts or self.host.prompts)


if __name__ == "__main__":
    unittest.main(verbosity=2)
