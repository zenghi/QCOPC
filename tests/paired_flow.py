"""Phone dispatch, node loss and automatic publication via loopback mocks only.

Build qcopc and run python3 tests/paired_flow.py with Playwright and Chromium.
This deliberately waits for a real worker lease to expire and another to renew.
"""
import json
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

BRIEF = "面向通勤人群，突出两种配色"


class SlowModel(fleet.Mock):
    def do_POST(self):
        if self.path == "/text" and not self.server.test.release_model.wait(30):
            self.send_error(504)
            return
        super().do_POST()


class PairedFlow(unittest.TestCase):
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
