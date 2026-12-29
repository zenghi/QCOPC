"""Phone dispatch, node loss and automatic publication via loopback mocks only.

Build qcopc and run python3 tests/paired_flow.py with Playwright and Chromium.
This deliberately waits for a real worker lease to expire and another to renew.
"""
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright

import fleet
import smoke

sys.path.insert(0, str(smoke.ROOT / "node"))
import qcopc_node as node

BRIEF = "面向通勤人群，突出两种配色"


class SlowModel(fleet.Mock):
    def do_POST(self):
        if self.path == "/text" and not self.server.test.release_model.wait(30):
            self.send_error(504)
            return
        super().do_POST()


class PairedFlow(unittest.TestCase):
    def test_phone_mixed_delivery(self):
        host = fleet.Fleet()
        host.bridge_env = {"QCO_PUBLISH_ALLOWLIST": "X,Telegram", "QCO_PUBLISH_SCOPES":
                           json.dumps({"X": "x:98765", "Telegram": "tg:123:-456:0"})}
        self.addCleanup(host.doCleanups)
        host.setUp()
        dialogs, errors = [], []

        def confirm(dialog):
            dialogs.append(dialog.message)
            if len(dialogs) == 2:
                dialog.accept()
            else:
                dialog.dismiss()

        with sync_playwright() as pw:
            browser = pw.chromium.launch(executable_path=shutil.which("chromium"))
            try:
                page = browser.new_page(viewport={"width": 390, "height": 844}, is_mobile=True,
                                        has_touch=True, locale="zh-CN", timezone_id="Asia/Shanghai")
                page.set_default_timeout(10_000)
                page.on("dialog", confirm)
                page.on("pageerror", lambda e: errors.append(str(e)))
                page.goto(host.server)
                page.locator("#login input").fill(host.keys["owner"])
                page.locator("#login button").click()
                new = page.locator('[data-action="new"]:visible').first
                new.click()
                form = page.locator("#create")
                form.locator('[data-action="example"]').click()
                for option in form.locator('[name="platforms"]').all():
                    option.set_checked(option.get_attribute("value") in ("小红书", "Telegram"))
                auto = form.locator('[name="auto_publish"]')
                cutoff = form.locator('[name="publish_until"]')
                telegram = form.locator('[name="publish_platforms"][value="Telegram"]')
                x = form.locator('[name="publish_platforms"][value="X"]')
                expect(auto).not_to_be_checked()
                expect(cutoff).to_be_disabled()
                auto.check()
                expect(cutoff).to_be_visible()
                expect(cutoff).to_have_value("")
                expect(telegram).to_be_checked()
                # New channels and changes to media eligibility cannot add a grant.
                form.locator('[name="platforms"][value="X"]').check()
                expect(x).not_to_be_checked()
                x.check()
                # Half an hour fits one live slot but not two at a one-hour
                # interval. Draft-only channels must not shift the last slot.
                until = int(time.time() // 60 + 30) * 60
                local = datetime.fromtimestamp(until, timezone(timedelta(hours=8)))
                cutoff.fill(local.strftime("%Y-%m-%dT%H:%M"))
                form.locator('[name="interval"]').fill("60")
                submit = form.locator('[type="submit"]')
                submit.click()
                expect(page.locator("#sheet .error")).to_contain_text("最后一个实发渠道")
                self.assertFalse(dialogs)
                form.locator('[name="creative"]').select_option("poster")
                expect(x).to_be_hidden()
                expect(telegram).to_be_checked()
                form.locator('[name="creative"]').select_option("")
                expect(x).not_to_be_checked()
                expect(form.locator(".publishOptions")).to_contain_text("仅草稿 · 小红书、X")
                self.assertTrue(page.locator("#sheet").evaluate("el => el.scrollWidth <= el.clientWidth"))
                submit.click()
                self.assertIn("opctest", dialogs[0])
                self.assertIn("实发截止 · " + local.strftime("%Y-%m-%d %H:%M"), dialogs[0])
                self.assertIn("Telegram · tg:123:-456:0", dialogs[0])
                self.assertIn("仅草稿 · 小红书、X", dialogs[0])
                self.assertNotIn("x:98765", dialogs[0])
                self.assertFalse(host.call("/state")["goals"])
                with page.expect_response(host.server + "/api/goals") as response:
                    submit.click()
                self.assertTrue(response.value.ok)
                request = response.value.request.post_data_json
                self.assertEqual(request["platforms"], ["小红书", "X", "Telegram"])
                self.assertEqual(request["publish_platforms"], ["Telegram"])
                self.assertEqual(request["publish_until"], until)
                host.wait(lambda s: len([j for j in s["jobs"] if j["status"] == "ready"]) == 2
                          and any(j["status"] == "published" for j in s["jobs"]))
                page.locator('a[href="#media"]:visible').first.click()
                expect(page.locator(".toolbar")).to_contain_text("仅草稿 · 小红书、X")
                expect(page.locator(".toolbar")).to_contain_text(local.strftime("%Y-%m-%d %H:%M"))
                card = page.locator(".mediaCard").filter(has_text="小红书")
                expect(card).to_contain_text("已验收")
                expect(card).to_contain_text("仅草稿")
                self.assertTrue(page.evaluate("document.documentElement.scrollWidth <= innerWidth"))
                card.click()
                with page.expect_response(lambda r: r.url.endswith("/draft")) as saved:
                    page.locator('#draft [type="submit"]').click()
                self.assertTrue(saved.value.ok)
                self.assertEqual(len(dialogs), 2, "Draft-only edits must not request publication")
                new.click()
                form.locator('[data-action="reuseCampaign"]').click()
                expect(auto).not_to_be_checked()
                expect(telegram).not_to_be_checked()
                expect(cutoff).to_have_value("")
                expect(cutoff).to_be_disabled()
                self.assertEqual([post["platform"] for post in host.posts], ["Telegram"])
                self.assertFalse(errors)
            finally:
                browser.close()

    def test_single_generation_across_lost_upload_and_ack(self):
        host = fleet.Fleet()
        host.bridge_env = {"QCO_NODES": "[]"}
        self.addCleanup(host.doCleanups)
        host.setUp()
        host.keys["invite"] = host.call("/fleet/invite", dict(
            name="writer", capabilities=["copy"], daily_limit=1))["code"]
        host.keys["writer"] = host.call("/node/join", {}, "invite")["token"]
        host.call("/goals", smoke.plan(node_copy=True, platforms=["Telegram"],
                                        auto_publish=True, publish_target=host.target))
        tool = node.Tool("Local writer", host.tools + "/text", "demo", host.keys["tool"])
        send = node.post
        uploads, receipts, claims = [], [], []

        def unreliable(url, key, body, *args, **kwargs):
            if url == host.server + "/api/node/finish":
                uploads.append(json.dumps(body, ensure_ascii=False))
                if len(uploads) == 1:
                    raise ConnectionResetError("upload interrupted before reaching the host")
                ack = send(url, key, body, *args, **kwargs)
                receipts.append(ack)
                if len(uploads) == 2:
                    # The publication can complete before the worker realizes
                    # its receipt is missing. A retry must not reopen the job.
                    host.wait(lambda s: s["jobs"][-1]["status"] == "published")
                    raise ConnectionResetError("host committed but response was lost")
                return ack
            self.assertIn(url, (host.server + "/api/node/claim", host.server + "/api/node/heartbeat",
                                tool.url))
            reply = send(url, key, body, *args, **kwargs)
            if url.endswith("/claim"):
                claims.append(reply["task"]["id"])
            return reply

        with patch.dict(os.environ, host.env, clear=True), patch.object(node, "post", unreliable):
            self.assertTrue(node.run_once(host.server, host.keys["writer"], {"copy": tool}))
        state = host.call("/state")
        task, = state["fleet"]["tasks"]
        writer, = state["fleet"]["nodes"]
        self.assertEqual(claims, [task["id"]])
        self.assertEqual((len(uploads), len(set(uploads))), (3, 1))
        self.assertEqual(receipts, [{"ok": True, "accepted": True}] * 2)
        self.assertEqual((task["state"], task["attempts"], writer["today"]), ("done", 1, 1))
        self.assertEqual((writer["score"]["accepted"], writer["score"]["failed"]), (1, 0))
        self.assertEqual((len(host.prompts), len(host.posts)), (1, 1))
        job = state["jobs"][-1]
        self.assertEqual((job["status"], job["receipt"]), ("published", "test-msg-1"))

    def phone_goal(self, host, page):
        def confirm(dialog):
            if dialog.type == "confirm" and "Telegram" in dialog.message and "opctest" in dialog.message:
                dialog.accept()
            else:
                dialog.dismiss()

        page.set_default_timeout(10_000)
        page.on("dialog", confirm)
        page.goto(host.server)
        page.locator("#login input").fill(host.keys["owner"])
        page.locator("#login button").click()
        page.locator('[data-action="new"]:visible').first.click()
        form = page.locator("#create")
        form.locator('[data-action="example"]').click()
        form.locator('[name="campaign_brief"]').fill(BRIEF)
        for option in form.locator('[name="platforms"]').all():
            option.set_checked(option.get_attribute("value") == "Telegram")
        form.locator('[data-action="smartTools"]').click()
        expect(form.locator('[name="node_copy"]')).to_be_checked()
        publish = form.locator('[name="auto_publish"]')
        expect(publish).not_to_be_checked()
        publish.check()
        with page.expect_response(host.server + "/api/goals") as response:
            form.locator('[type="submit"]').click()
        self.assertTrue(response.value.ok)
        goal, = response.value.json()["goals"]
        self.assertTrue(goal["node_copy"] and goal["auto_publish"])
        self.assertEqual(goal["platforms"], ["Telegram"])
        self.assertNotIn("publish_until", response.value.request.post_data_json)
        return response.value.request.post_data_json

    def test_phone_dispatch_and_takeover(self):
        host = fleet.Fleet()
        host.bridge_env = {"QCO_NODES": "[]"}
        host.release_model = threading.Event()
        self.addCleanup(host.doCleanups)
        with patch.object(fleet, "Mock", SlowModel):
            host.setUp()
        self.assertEqual(host.call("/state")["fleet"]["nodes"], [])

        def invite(name):
            invitation = host.call("/fleet/invite", dict(name=name, capabilities=["copy"], daily_limit=10))
            host.keys[name + "_invite"] = invitation["code"]
            return invitation["code"]

        # Primary is a protocol fixture. Keep its lease to simulate the old
        # computer returning with a late result during takeover.
        invite("primary")
        host.keys["primary"] = host.call("/node/join", {}, "primary_invite")["token"]
        claim = dict(capabilities=["copy"], tools={"copy": "Demo Primary"}, heartbeat=True)
        self.assertIsNone(host.call("/node/claim", claim, "primary")["task"])

        # The standby computer uses the real CLI, no static node credentials,
        # no manually selected QCO_CAPS and its own isolated profile.
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        profile = Path(folder.name, "node.json")
        env = dict(host.env, QCO_NODE_PROFILE=str(profile), QCO_TEXT_URL=host.tools + "/text",
                   QCO_TEXT_MODEL="demoText", QCO_TEXT_KEY=host.keys["tool"])
        worker = [sys.executable, smoke.ROOT / "node/qcopc_node.py"]
        pairing = host.server + "#" + invite("standby")
        subprocess.run(worker + ["--join", "--once"], input=pairing + "\n", text=True,
                       env=env, check=True, timeout=20, stdout=subprocess.DEVNULL)
        host.keys["standby"] = json.loads(profile.read_text(encoding="utf-8"))["token"]
        nodes = host.call("/state")["fleet"]["nodes"]
        self.assertEqual(len(nodes), 2)
        self.assertTrue(all(n["paired"] and n["active_caps"] == ["copy"] for n in nodes))
        backup = next(n for n in nodes if n["name"] == "standby")
        self.assertIn("demoText", backup["tools"]["copy"])

        with sync_playwright() as pw:
            browser = pw.chromium.launch(executable_path=shutil.which("chromium"))
            try:
                page = browser.new_page(viewport={"width": 390, "height": 844}, is_mobile=True,
                                        has_touch=True, locale="zh-CN")
                request = self.phone_goal(host, page)
            finally:
                browser.close()

        task = host.call("/node/claim", claim, "primary")["task"]
        self.assertIsNotNone(task)
        self.assertEqual(task["campaign_brief"], BRIEF)
        self.assertFalse({"title", "stock", "cost_cents", "margin_pct", "budget_cents"} & task.keys())
        old = {"id": task["id"], "lease": task["lease"]}
        host.call("/node/heartbeat", old, "primary")
        lost_at = time.monotonic()
        deadline = host.call("/state")["fleet"]["tasks"][0]["expires"]
        # No further heartbeats from the primary. The saved profile must be
        # sufficient for the backup to reconnect, discover the model and take over.
        standby = subprocess.Popen(worker, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
        self.addCleanup(fleet.stop, standby)
        self.addCleanup(host.release_model.set)
        host.wait(lambda s: any(n["name"] == "standby" and n["last_seen"] > backup["last_seen"]
                                for n in s["fleet"]["nodes"]))
        state = host.wait(lambda s: s["fleet"]["tasks"][0]["node"] == "standby", 45)
        elapsed = time.monotonic() - lost_at
        self.assertGreaterEqual(time.time(), deadline, "the previous lease was still valid")
        handoff, = state["fleet"]["tasks"]
        self.assertEqual((handoff["id"], handoff["state"], handoff["attempts"]), (task["id"], "running", 2))
        host.call("/node/heartbeat", old, "primary", 400)
        host.call("/node/finish", dict(old, draft=task["draft"]), "primary", 400)
        self.assertFalse(host.posts)

        # Keep the model request pending until the standby's own heartbeat
        # demonstrably extends this exact lease, independent of the phone.
        host.wait(lambda s: s["fleet"]["tasks"][0]["expires"] > handoff["expires"], 16)
        host.release_model.set()
        host.wait(lambda s: any(j["status"] == "published" for j in s["jobs"]))
        replay = host.call("/goals", request)
        result, = replay["fleet"]["tasks"]
        self.assertEqual((result["state"], result["attempts"], result["node"]), ("done", 2, "standby"))
        jobs = {j["kind"]: j for j in replay["jobs"]}
        self.assertEqual({k: v["status"] for k, v in jobs.items()},
                         {"inventory": "done", "quote": "done", "content": "published"})
        self.assertEqual(jobs["content"]["receipt"], "test-msg-1")
        post, = host.posts
        self.assertEqual(post["job_id"], jobs["content"]["id"])
        prompt, = host.prompts
        self.assertEqual(set(prompt), {"platform", "product", "selling_points", "audience",
                                       "price_cents", "draft", "campaign_brief"})
        self.assertEqual(prompt["campaign_brief"], BRIEF)
        self.assertEqual(post["draft"], prompt["draft"])
        self.assertFalse(host.leak)
        print(f"Takeover after {elapsed:.1f}s. One model request and one mock publication.")


if __name__ == "__main__":
    unittest.main(verbosity=2)
