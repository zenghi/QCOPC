"""A local publisher and merchant drive the real scheduler and order event API.

Run after cargo build --locked --bin qcopc. No user account, model, external
service, browser cookie or persistent business data is used.
"""
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
from html import escape
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import tempfile
import threading
import time
import unittest

import smoke


EVENTS = "/referrals/events"
AUTO = "/referrals/auto"
DAY = 86400


def sale(source, at, key, lead=None):
    order = "sim-" + key
    attribution = dict(type="attribution", at=at, order=order, source=source, proof="sim-proof-" + key)
    if lead:
        attribution["lead"] = lead
    return [attribution, dict(type="placed", at=at+5, order=order, amount_cents=36000),
            dict(type="paid", at=at+6, order=order, payment="sim-pay-" + key,
                 paid_cents=36000, eligible=True, rate_bps=3000)]


def settlement(order, at):
    return [
        dict(type="review", order=order, at=at+31*DAY, statement=order+"-audit", approved_cents=10800),
        dict(type="payout", order=order, at=at+32*DAY, payout=order+"-out", payout_cents=10800),
        dict(type="received", order=order, at=at+33*DAY, receipt=order+"-bank",
             received_cents=10800, cost_cents=800, tax_cents=0),
    ]


class PublisherAndMerchant(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, data):
        raw = json.dumps(data).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def html(self, body):
        raw = ('<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width">'
               '<main lang="zh-CN"><small>本地演练 · 无真实交易</small>' + body + '</main>').encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Security-Policy", "default-src 'none'; form-action 'self'")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def do_GET(self):
        host = self.server.host
        if self.headers.get("Authorization"):
            return self.send_error(403)
        if self.path == "/Mediapartners/sim-fixture/Actions":
            return self.reply({"@page": "1", "@numpages": "1", "Actions": host.actions})
        prefix, _, source = self.path.rpartition("/")
        if source not in host.receipts:
            return self.send_error(404)
        post = next(p for _, p in host.posts if p["source"] == source)
        path = escape(post["checkout_path"])
        if prefix == "/post":
            draft = post["draft"]
            return self.html(f'<h1>{escape(draft["title"])}</h1><article>{escape(draft["body"])}</article>'
                             f'<a href="{path}">前往模拟厂商</a>'
                             f'<form method="post" action="/question/{escape(source)}">'
                             '<button name="topic" value="catalog">咨询产品展示</button></form>')
        if prefix == "/checkout":
            return self.html(f'<p>{escape(post["product"])} · 请核对厂商条款与价格</p>'
                             f'<form method="post" action="{path}">'
                             '<button name="confirm" value="yes">确认模拟购买</button></form>')
        self.send_error(404)

    def do_POST(self):
        host = self.server.host
        raw = self.rfile.read(int(self.headers["Content-Length"]))
        form = self.headers.get_content_type() == "application/x-www-form-urlencoded"
        if form:
            body = {b"topic=catalog": {"topic": "catalog"}, b"confirm=yes": {},
                    b"lead=sim-lead": {"lead": "sim-lead"}}.get(raw)
            if body is None:
                return self.send_error(400)
        else:
            body = json.loads(raw)
        auth = self.headers.get("Authorization")
        if self.path == "/sim/publish" and auth == "Bearer " + host.keys["publisher"]:
            source = "sim-" + self.headers["Idempotency-Key"]
            host.posts.append((time.time(), body))
            self.reply({"published": True, "receipt_id": host.bad_receipt or source})
            return
        # Only a buyer's explicit mock checkout triggers payment. The vendor
        # obtains the source from the link, never from buyer-supplied JSON.
        prefix, _, source = self.path.rpartition("/")
        if auth or source not in host.receipts:
            self.send_error(403)
            return
        at = host.receipts[source]
        if prefix == "/question" and body == {"topic": "catalog"}:
            host.emit([dict(type="inquiry", lead="sim-lead", source=source, at=at,
                            qualified=True, follow_up=at+60)])
            host.emit([dict(type="answer", lead="sim-lead", at=at+1, follow_up=at+90)])
            answer = "可展示参数表，交易能力请向厂商核实。"
            if form:
                return self.html(f'<p>{answer}请核对厂商条款与价格。</p>'
                                 f'<form method="post" action="/checkout/{escape(source)}">'
                                 '<button name="lead" value="sim-lead">确认模拟购买</button></form>')
            self.reply({"lead": "sim-lead", "answer": answer})
            return
        if prefix == "/checkout" and body in ({}, {"lead": "sim-lead"}):
            lead = body.get("lead")
            events = sale(source, at, "assisted" if lead else "direct", lead)
            host.emit(events)
            if form:
                return self.html(f'<p>模拟厂商已收款 · {escape(events[-1]["order"])}</p>')
            self.reply({"order": events[-1]["order"]})
            return
        self.send_error(403)


class Automatic(unittest.TestCase):
    stop = smoke.Smoke.stop
    wait_for = smoke.Smoke.wait_for

    def setUp(self):
        self.keys = {k: secrets.token_hex(32) for k in ("owner", "publisher", "vendor")}
        self.posts, self.receipts, self.actions = [], {}, []
        self.bad_receipt = None
        mock = self.mock = ThreadingHTTPServer((smoke.HOST, 0), PublisherAndMerchant)
        mock.host = self
        self.addCleanup(mock.server_close)
        thread = threading.Thread(target=mock.serve_forever, args=(0.05,), daemon=True)
        thread.start()
        self.addCleanup(thread.join, 2)
        self.addCleanup(mock.shutdown)
        data = tempfile.TemporaryDirectory(prefix="qcopc-auto-")
        self.addCleanup(data.cleanup)
        self.data = Path(data.name) / "data"
        self.log = Path(data.name) / "stdout"
        self.addCleanup(self.stop)
        self.start()

    def config(self):
        env = {k: v for k, v in os.environ.items() if not k.startswith("QCO_")}
        env.update(QCO_BIND=smoke.HOST + ":0", QCO_TOKEN=self.keys["owner"],
                   QCO_DATA_DIR=str(self.data), QCO_SIM_VENDOR_TOKEN=self.keys["vendor"],
                   QCO_PUBLISH_ACCOUNT="sim-channel", QCO_PUBLISH_ALLOWLIST="模拟博客",
                   QCO_PUBLISH_URL=f"http://{smoke.HOST}:{self.mock.server_port}/sim/publish",
                   QCO_PUBLISH_TOKEN=self.keys["publisher"])
        return env

    def start(self):
        with self.log.open("wb") as log:
            self.process = subprocess.Popen([smoke.BINARY], cwd=smoke.ROOT, env=self.config(),
                                            stdin=subprocess.DEVNULL, stdout=log, stderr=log)
        timeout = time.monotonic()+10
        while time.monotonic() < timeout:
            self.assertIsNone(self.process.poll(), "Demo host failed to start")
            match = re.search(rb"http://127\.0\.0\.1:(\d+)\s", self.log.read_bytes())
            if match:
                self.port = int(match[1])
                self.server = f"http://{smoke.HOST}:{self.port}"
                state = self.api("/state")
                self.assertTrue(state["referral_simulation"])
                self.target = state["publish_target"]
                return
            time.sleep(0.04)
        self.fail("Demo host did not listen on loopback")

    def api(self, route, data=None, *, user="owner", status=200):
        conn = http.client.HTTPConnection(smoke.HOST, self.port, timeout=5)
        try:
            conn.request("GET" if data is None else "POST", "/api"+route,
                         None if data is None else json.dumps(data).encode(),
                         {"Content-Type": "application/json", "Authorization": "Bearer " + self.keys[user]})
            result = conn.getresponse()
            raw = result.read()
        finally:
            conn.close()
        self.assertFalse(any(v.encode() in raw for v in self.keys.values()))
        self.assertEqual(result.status, status, (route, raw[:160]))
        return json.loads(raw)

    def report(self):
        return self.api(AUTO)

    def emit(self, events, as_of=None):
        if as_of is None:
            as_of = max(e["at"] for e in events)
        payload = dict(simulation=True, as_of=as_of, events=events)
        self.assertEqual(self.api(EVENTS, payload, user="vendor"), {"accepted": True})

    def push(self, *events, as_of=None):
        self.emit(events, as_of)
        return self.report()

    def plan(self, **changes):
        return smoke.plan(platforms=["模拟博客"], product="展示网站年费版", audience="制造企业",
                          selling_points="可展示参数表", price_cents=36000, cost_cents=10000,
                          offer_cents=0, qty=0, auto_publish=True, publish_target=self.target,
                          publish_platforms=["模拟博客"], publish_until=int(time.time())+600) | changes

    def publish(self, **changes):
        goal = self.api("/goals", self.plan(**changes))["goals"][0]

        def published(state):
            return next((j for j in state["jobs"] if j["goal_id"] == goal["id"]
                         and j["status"] == "published"), None)

        job = published(self.wait_for(published))
        source = "sim-" + job["id"]
        self.assertEqual(job["receipt"], source)
        when, post = self.posts[-1]
        self.assertGreaterEqual(when, job["due_at"])
        self.assertFalse(any(secret in json.dumps(post) for secret in self.keys.values()))
        self.assertTrue(post["simulation"])
        self.assertEqual(post["source"], source)
        self.assertEqual(post["checkout_path"], "/checkout/"+source)
        self.assertTrue(post["draft"]["body"].startswith("广告"))
        self.assertIn("佣金", post["draft"]["body"])
        self.assertIn(goal["product"], post["draft"]["body"])
        self.receipts[source] = job["updated_at"]
        return source, job["updated_at"]

    def visit(self, path, data):
        conn = http.client.HTTPConnection(smoke.HOST, self.mock.server_port, timeout=5)
        try:
            conn.request("POST", path, json.dumps(data).encode())
            result = conn.getresponse()
            self.assertEqual(result.status, 200)
            return json.loads(result.read())
        finally:
            conn.close()

    def checkout(self, source, assisted=False):
        post = next(p for _, p in self.posts if p["source"] == source)
        payload = {}
        if assisted:
            answer = self.visit("/question/" + source, {"topic": "catalog"})
            self.assertIn("参数表", answer["answer"])
            payload["lead"] = answer["lead"]
        result = self.visit(post["checkout_path"], payload)
        self.assertEqual(result["order"], "sim-assisted" if assisted else "sim-direct")
        return self.report()

    def settle(self, order, at):
        return self.push(*settlement(order, at))

    def test_two_paths_and_proof_separation(self):
        source, t = self.publish(start_at=int(time.time())+2)
        self.assertFalse(self.report()["orders"])
        direct = self.checkout(source)
        self.assertFalse(direct["leads"])
        row, = direct["orders"]
        self.assertEqual((row["status"], row["estimated_cents"], row["received_cents"]),
                         ("estimated", 10800, 0))
        second = self.checkout(source, assisted=True)
        self.assertEqual(len(second["leads"]), 1)
        summary, = second["sources"]
        self.assertEqual((summary["orders"], summary["direct"], summary["qualified_leads"]), (2, 1, 1))
        for event, status in zip(settlement("sim-direct", t), ("approved", "disbursed", "received")):
            report = self.push(event)
            row = next(o for o in report["orders"] if o["order"] == "sim-direct")
            self.assertEqual(row["status"], status)
            self.assertEqual(row["received_cents"], 10800 if status == "received" else 0)
        self.assertEqual(report["sources"][0]["net_cents"], 10000)
        self.assertFalse(self.api("/referrals")["orders"])
        self.assertFalse(self.api("/state")["erp"]["orders"])

    def test_late_attribution_concurrent_replay_and_conflict(self):
        source, t = self.publish()
        link, placed, paid = sale(source, t, "late")
        missing = self.push(paid, placed)["orders"][0]
        self.assertEqual((missing["status"], missing["estimated_cents"]), ("unverified", 0))
        self.stop()
        self.start()
        matched, = self.push(link)["orders"]
        self.assertEqual((matched["status"], matched["estimated_cents"]), ("estimated", 10800))
        events = [*reversed(settlement(placed["order"], t)), link, paid, placed]
        with ThreadPoolExecutor(max_workers=4) as pool:
            list(pool.map(lambda _: self.emit(events), range(4)))
        result = self.report()
        row, = result["orders"]
        self.assertEqual((row["status"], row["net_cents"]), ("received", 10000))
        self.stop()
        self.start()
        self.assertEqual(self.push(*reversed(events)), result)
        self.assertEqual(len(self.posts), 1)
        other = self.push(dict(link, source="sim-other", proof="sim-duplicate"))
        disputed, = other["orders"]
        self.assertEqual(disputed["status"], "unverified")
        self.assertEqual(disputed["unallocated_cents"], 10800)
        self.assertEqual(disputed["receipt"], row["receipt"])
        self.assertEqual(other["sources"][0]["net_cents"], 0)

    def test_bank_event_alone_cannot_prove_a_purchase(self):
        source, t = self.publish()
        link, placed, paid = sale(source, t, "early-bank")
        review, payout, received = settlement(placed["order"], t)
        for event in [received, payout, review, placed, link]:
            row, = self.push(event)["orders"]
            self.assertEqual((row["estimated_cents"], row["received_cents"], row["net_cents"]), (0, 0, 0))
        row, = self.push(paid)["orders"]
        self.assertEqual((row["status"], row["net_cents"]), ("received", 10000))

    def test_unpaid_and_ineligible_receipts_are_visible_but_not_credited(self):
        source, t = self.publish()
        inquiry = dict(type="inquiry", lead="sim-check", source=source, at=t, qualified=True, follow_up=t+15)
        answer = dict(type="answer", lead="sim-check", at=t+1, follow_up=t+30)
        link, placed, paid = sale(source, t, "check", inquiry["lead"])
        report = self.push(inquiry, answer, link, placed, *settlement(placed["order"], t))
        row, = report["orders"]
        self.assertEqual((row["status"], row["unallocated_cents"]), ("unverified", 10800))
        self.assertFalse(report["reminders"][0]["resolved"])
        result = self.push(dict(paid, eligible=False))
        row, = result["orders"]
        self.assertEqual((row["status"], row["unallocated_cents"], row["net_cents"]), ("unverified", 10800, 0))
        self.assertEqual(result["leads"][0]["decision_at"], paid["at"])
        self.assertFalse(any(not r["resolved"] for r in result["reminders"]))

    def sync_actions(self):
        # Local single-page fixture only. Never follow a link or forward raw data.
        conn = http.client.HTTPConnection(smoke.HOST, self.mock.server_port, timeout=5)
        try:
            conn.request("GET", "/Mediapartners/sim-fixture/Actions")
            response = conn.getresponse()
            self.assertEqual(response.status, 200)
            page = json.loads(response.read())
        finally:
            conn.close()
        self.assertEqual((page["@page"], page["@numpages"]), ("1", "1"))
        keys = ("Id", "Oid", "SubId1", "CampaignId", "ActionTrackerId", "Currency", "State", "Amount", "Payout")
        return self.push(*(dict(type="partner", action={k: a[k] for k in keys},
                                at=int(datetime.fromisoformat(a["ReferringDate"]).timestamp()))
                           for a in page["Actions"]))

    def test_partner_snapshots_are_attribution_only(self):
        source, t = self.publish()
        _, placed, paid = sale(source, t, "snapshot")
        action = dict(Id="sim-action", Oid=placed["order"], SubId1=source, CampaignId=101, ActionTrackerId=1,
                      Amount="360.00", Currency="CNY", State="PENDING", Payout="108.00")
        self.actions = [dict(action, ReferringDate=datetime.fromtimestamp(t, timezone.utc).isoformat(),
                             CustomerCity="discard", DeltaPayout="108.00")]
        self.emit([placed])
        self.assertEqual(self.sync_actions()["orders"][0]["status"], "placed")
        self.actions[0].update(State="APPROVED", Amount="360")
        pending = self.sync_actions()
        self.assertEqual(pending["orders"][0]["status"], "placed")
        self.assertFalse(pending["sources"][0]["orders"])
        verified = self.push(paid)
        row, = verified["orders"]
        self.assertEqual((row["action_state"], row["estimated_cents"], row["approved_cents"],
                          row["received_cents"]), ("APPROVED", 10800, 0, 0))
        self.stop()
        self.start()
        self.assertEqual(self.sync_actions(), verified)
        for change in [dict(Id="real"), dict(Oid="real"), dict(SubId1="real"), dict(Currency="USD"),
                       dict(CampaignId=9), dict(ActionTrackerId=2), dict(Amount=360.0), dict(Payout="1.345"),
                       dict(CustomerCity="discard"), dict(State="PAID")]:
            payload = dict(simulation=True, as_of=t, events=[dict(type="partner", action=action | change, at=t)])
            self.api(EVENTS, payload, user="vendor", status=400)
        self.assertEqual(self.report(), verified)
        self.actions[0]["State"] = "REVERSED"
        result = self.sync_actions()
        self.assertEqual((result["orders"][0]["status"], result["sources"][0]["orders"]), ("unverified", 0))
        self.assertEqual(result["orders"][0]["reversed_cents"], 0)
        self.actions[0]["State"] = "APPROVED"
        self.assertEqual(self.sync_actions(), result)

    def test_partner_amounts_and_proofs_must_agree(self):
        source, t = self.publish()
        events = []
        for key, change in [("one", dict(Amount="300")), ("two", dict(Payout="100")),
                            ("three", dict(Id="sim-shared")), ("four", dict(Id="sim-shared"))]:
            _, placed, paid = sale(source, t, key)
            a = dict(Id="sim-proof-"+key, Oid=placed["order"], SubId1=source, CampaignId=101, ActionTrackerId=1,
                     Amount="360", Currency="CNY", State="APPROVED", Payout="108") | change
            events.extend([dict(type="partner", at=t, action=a), placed, paid])
        result = self.push(*events)
        self.assertEqual(len(result["orders"]), 4)
        self.assertTrue(all(row["status"] == "unverified" for row in result["orders"]))
        self.assertEqual(result["sources"][0]["estimated_cents"], 0)

    def test_refund_clawback_and_handoff(self):
        source, t = self.publish()
        self.checkout(source)
        self.settle("sim-direct", t)
        first = dict(type="refund", order="sim-direct", at=t+34*DAY, proof="sim-part", refund_cents=12000)
        report = self.push(first, first)
        row, = report["orders"]
        self.assertEqual((row["estimated_cents"], row["outstanding_cents"], row["net_cents"]),
                         (7200, 3600, 10000))
        self.assertEqual(row["status"], "clawback_due")
        clawback = dict(type="reversal", order="sim-direct", at=t+35*DAY, proof="sim-back",
                        reversal_cents=3600)
        result = self.push(clawback)
        self.assertEqual(result["sources"][0]["net_cents"], 6400)
        full = dict(first, at=t+36*DAY, proof="sim-rest", refund_cents=24000)
        back = dict(clawback, at=t+37*DAY, proof="sim-final", reversal_cents=7200)
        settled = self.push(back, full, clawback, first)
        summary, = settled["sources"]
        self.assertEqual((summary["refunded_cents"], summary["reversed_cents"],
                          summary["outstanding_cents"], summary["net_cents"]), (36000, 10800, 0, -800))
        now = t+38*DAY
        ticket = dict(type="ticket", order="sim-direct", ticket="sim-ticket", at=now, follow_up=now+10)
        waiting = self.push(ticket, as_of=now+20)
        self.assertIsNone(waiting["tickets"][0]["accepted_at"])
        self.assertEqual(len(waiting["reminders"]), 1)
        self.assertEqual(self.push(ticket, as_of=now+20), waiting)
        ack = dict(type="accept", ticket="sim-ticket", at=now+30, follow_up=now+40)
        accepted = self.push(ack, as_of=now+50)
        self.assertEqual(accepted["tickets"][0]["accepted_at"], now+30)
        self.assertEqual(len([r for r in accepted["reminders"] if not r["resolved"]]), 1)
        visited = self.push(dict(type="follow_up", ticket="sim-ticket", at=now+60, proof="sim-visit"))
        self.assertEqual(visited["tickets"][0]["closed_at"], now+60)
        self.assertEqual(len(visited["reminders"]), 2)
        self.assertTrue(all(r["resolved"] for r in visited["reminders"]))

    def test_no_premature_handoff_or_reuse_of_visit_proof(self):
        source, t = self.publish()
        ticket = dict(type="ticket", order="sim-support", ticket="sim-first", at=t+10, follow_up=t+20)
        ack = dict(type="accept", ticket="sim-first", at=t+30, follow_up=t+40)
        visit = dict(type="follow_up", ticket="sim-first", at=t+50, proof="sim-visit")
        orphan = self.push(visit, ack, ticket)
        self.assertIsNone(orphan["tickets"][0]["accepted_at"])
        self.assertIsNone(orphan["tickets"][0]["closed_at"])
        self.assertEqual(len(orphan["reminders"]), 1)
        complete = self.push(*sale(source, t, "support"))
        self.assertEqual(complete["tickets"][0]["closed_at"], t+50)
        self.assertEqual(len(complete["reminders"]), 2)
        self.assertTrue(all(r["resolved"] for r in complete["reminders"]))
        for invalid in [
            [dict(e, ticket="sim-other") for e in (ticket, ack, visit)],
            [dict(type="inquiry", lead=ticket["ticket"], source=source, at=t, qualified=True, follow_up=t+15)],
        ]:
            self.api(EVENTS, dict(simulation=True, as_of=t+60, events=invalid), user="vendor", status=400)
            self.assertEqual(self.report(), complete)

        ambiguous = self.push(dict(sale(source, t, "support")[1], amount_cents=50000))
        self.assertIsNone(ambiguous["tickets"][0]["accepted_at"])
        self.assertIsNone(ambiguous["tickets"][0]["closed_at"])
        self.assertFalse(ambiguous["reminders"][0]["resolved"])

    def test_early_answer_does_not_block_follow_up(self):
        source, t = self.publish()
        question = dict(type="inquiry", lead="sim-late", at=t+5, source=source, qualified=True, follow_up=t+10)
        early = dict(type="answer", lead="sim-late", at=t, follow_up=t+30)
        self.api(EVENTS, dict(simulation=True, as_of=t+20, events=[early, question]), user="vendor", status=400)
        self.assertFalse(self.report()["leads"])
        self.push(early)
        record = self.push(question, as_of=t+12)
        self.assertIsNone(record["leads"][0]["answered_at"])
        self.assertFalse(record["reminders"][0]["resolved"])
        correct = dict(early, at=t+13)
        report = self.push(correct)
        self.assertEqual(report["leads"][0]["answered_at"], t+13)
        self.assertTrue(report["reminders"][0]["resolved"])
        self.assertEqual(self.push(correct, early, question), report)

    def test_events_guard_sources_permissions_and_fields(self):
        source, t = self.publish()
        data = dict(simulation=True, as_of=t, events=[])
        self.api(EVENTS, data, status=401)
        self.api(AUTO, user="vendor", status=401)
        self.api(EVENTS, data, user="publisher", status=401)
        event = dict(type="placed", at=t, order="sim-ok", amount_cents=36000)
        for change in [dict(simulation=False), dict(events=[dict(event, order="real")]),
                       dict(events=[dict(event, message="private")]), dict(events=[event, dict(event, at=t+1)]),
                       dict(events=[event] * 101), dict(events=[dict(event, amount_cents=0)])]:
            self.api(EVENTS, data | change, user="vendor", status=400)
        self.assertFalse(self.report()["orders"])
        until = self.api("/state")["goals"][0]["publish_until"]
        for name, identifier, at in (("early", source, t-1), ("late", source, until),
                                     ("unknown", "sim-missing", t)):
            row = next(r for r in self.push(*sale(identifier, at, name))["orders"]
                       if r["order"] == "sim-" + name)
            self.assertEqual((row["status"], row["estimated_cents"]), ("unverified", 0))
        link, placed, paid = sale(source, t, "excluded")
        opened = self.push(link, placed)
        unpaid = next(o for o in opened["orders"] if o["order"] == placed["order"])
        self.assertEqual((unpaid["status"], unpaid["estimated_cents"]), ("placed", 0))
        result = self.push(dict(paid, eligible=False))
        self.assertFalse(any(o["estimated_cents"] for o in result["orders"]))

    def test_two_sources_do_not_share_leads_or_money(self):
        first, t = self.publish()
        second, t2 = self.publish(title="第二篇")
        self.assertNotEqual(first, second)
        self.checkout(first)
        self.checkout(second, assisted=True)
        self.settle("sim-direct", t)
        refund = dict(type="refund", order="sim-assisted", proof="sim-return", at=t2+20*DAY+6,
                      refund_cents=36000)
        report = self.push(refund)
        grouped = {r["source"]: r for r in report["sources"]}
        self.assertEqual(set(grouped), {first, second})
        self.assertEqual((grouped[first]["qualified_leads"], grouped[first]["net_cents"]), (0, 10000))
        self.assertEqual((grouped[second]["qualified_leads"], grouped[second]["net_cents"]), (1, 0))
        self.assertEqual((grouped[first]["refunded_cents"], grouped[second]["refunded_cents"]), (0, 36000))
        self.assertEqual(grouped[second]["estimated_cents"], 0)
        # The lead belongs to the other post and cannot sponsor this order.
        wrong = self.push(*sale(first, max(t, t2)+10, "mixed", "sim-lead"))
        mixed = next(o for o in wrong["orders"] if o["order"] == "sim-mixed")
        self.assertEqual((mixed["status"], mixed["estimated_cents"]), ("unverified", 0))

    def test_demo_cannot_reuse_business_settings_or_data(self):
        self.assertFalse(self.api("/state")["fleet"]["pairing"])
        self.stop()
        prod = self.data.parent / "other"
        prod.mkdir()
        existing = prod / "qcopc.sqlite"
        existing.write_bytes(b"untouched")
        for change in [
            dict(QCO_PUBLISH_URL=f"http://{smoke.HOST}:{self.mock.server_port}/other"),
            dict(QCO_PUBLISH_ACCOUNT="another"), dict(QCO_DATA_DIR=str(prod)),
            dict(QCO_WORKER_TOKEN=secrets.token_hex(32)), dict(QCO_SIM_VENDOR_TOKEN=self.keys["owner"]),
        ]:
            env = self.config() | change
            result = subprocess.run([smoke.BINARY], cwd=smoke.ROOT, env=env, capture_output=True, timeout=5)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(any(v.encode() in result.stderr for v in self.keys.values()))
        self.assertEqual(existing.read_bytes(), b"untouched")
        self.assertFalse(self.posts)

    def test_mismatched_publisher_receipt_is_not_attribution(self):
        self.bad_receipt = "sim-wrong"
        self.api("/goals", self.plan())
        state = self.wait_for(lambda s: any(j["status"] == "unknown" for j in s["jobs"]))
        job = next(j for j in state["jobs"] if j["status"] == "unknown")
        source = "sim-" + job["id"]
        self.api("/jobs/"+job["id"]+"/resolve", {"receipt": source}, status=400)
        row, = self.push(*sale(source, job["updated_at"], "uncertain"))["orders"]
        self.assertEqual((row["status"], row["estimated_cents"]), ("unverified", 0))

    def test_pause_and_expiry(self):
        self.api("/pause", {"paused": True})
        end = int(time.time())+3
        self.api("/goals", self.plan(publish_until=end))
        self.wait_for(lambda s: s["goals"][0].get("publish_expired"))
        self.assertFalse(self.posts)
        self.api("/pause", {"paused": False})
        for field in ["publish_until", "publish_platforms"]:
            plan = self.plan()
            del plan[field]
            self.api("/goals", plan)
        self.wait_for(lambda s: sum(j["status"] == "ready" for j in s["jobs"]) == 3)
        self.assertFalse(self.posts)


if __name__ == "__main__":
    unittest.main(verbosity=2)
