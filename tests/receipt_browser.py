"""Read-only publication recovery in an open task on phone and desktop."""
from datetime import datetime, timezone
import shutil
import threading

from playwright.sync_api import expect, sync_playwright

import auto_referrals as demo
from auto_referrals_browser import login
from publisher_recovery import LostAck


def check_width(page, sheet, width):
    page.set_viewport_size({"width": width, "height": 844})
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth"), width
    assert sheet.evaluate("s=>s.scrollWidth <= s.clientWidth"), width


def run(h, page):
    errors, writes = [], []
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.on("request", lambda r: writes.append(r.method) if r.method != "GET" else None)
    h.mock.RequestHandlerClass = LostAck
    h.drop_all = True
    h.committed, h.release = threading.Event(), threading.Event()
    h.release.set()
    h.faults = {}
    state = h.api("/goals", h.plan())
    job, = (j for j in state["jobs"] if j["platform"])
    key = job["id"]
    # A temporary failure makes the retry progress observable on the phone.
    h.faults[key] = [503]
    h.wait_for(lambda s: any(j["status"] == "unknown" for j in s["jobs"]))
    pause = "/goals/" + job["goal_id"] + "/pause"
    h.api(pause, {"paused": True})
    paused = h.api("/state")
    assert not h.receipt_calls
    page.goto(h.server + "/#erp")
    login(page, h.keys["owner"])
    page.goto(h.server + "/#agent")
    task = page.locator(f'[data-action="job"][data-id="{key}"]')
    task.click()
    sheet = page.locator("#sheet")
    facts = sheet.locator("[data-sim-job]")
    expect(facts).to_contain_text("待核实回执")
    expect(facts).to_contain_text("已暂停")
    expect(facts).to_contain_text("0 / 3")
    expect(sheet.locator("#resolve")).to_have_count(0)
    check_width(page, sheet, 320)

    # The owner does not have to dismiss the dialog or request a refresh.
    h.api(pause, {"paused": False})
    expect(facts).to_contain_text("自动核对中", timeout=8000)
    expect(facts).to_contain_text("1 / 3", timeout=8000)
    expect(facts).to_contain_text("下次查询")
    expect(facts).to_contain_text("已只读核实", timeout=12000)
    expect(facts).to_contain_text("sim-" + key)
    posted = datetime.fromtimestamp(h.posts[0][0], timezone.utc)
    stamp = posted.strftime("%Y-%m-%d %H:%M" + (":%S" if posted.second else ""))
    expect(facts).to_contain_text("原始发布时间" + stamp)
    expect(facts).not_to_contain_text("下次查询")
    assert h.receipt_calls == h.publish_calls == [key, key] and len(h.posts) == 1
    for width in (320, 390, 1280):
        check_width(page, sheet, width)

    # Replay other server states without contacting a real publisher.
    response = h.api("/state")
    simulated, = (j for j in response["jobs"] if j["id"] == key)
    simulated.pop("sim_recovered")
    simulated["detail"] = "发布桥已返回成功回执"
    page.route("**/api/state", lambda route: route.fulfill(json=response))

    def refresh(label):
        # Exercise the normal visibility refresh instead of waiting a full
        # polling interval for every recorded state.
        page.evaluate("document.dispatchEvent(new Event('visibilitychange'))")
        expect(facts).to_contain_text(label)
        expect(sheet.locator("#resolve")).to_have_count(0)

    refresh("已核实原回执")
    expect(facts).not_to_contain_text("已只读核实")
    expect(facts).to_contain_text("原始发布时间" + stamp)
    response = paused
    simulated, = (j for j in response["jobs"] if j["id"] == key)
    check = simulated["receipt_check"]
    retry = int(posted.timestamp()) + 120
    for phase, label, attempts in [("throttled", "按服务要求等待", 2),
                                   ("conflict", "回执证据冲突", 1),
                                   ("unavailable", "服务仍不可用", 3)]:
        waiting = phase == "throttled"
        check.update(phase=phase, status="pending" if waiting else "stopped",
                     attempts=attempts, limit=3, retry_at=retry)
        refresh(label)
        expect(facts).to_contain_text(f"查询次数{attempts} / 3")
        if waiting:
            expect(facts).to_contain_text("最早可查时间" + datetime.fromtimestamp(
                retry, timezone.utc).strftime("%Y-%m-%d %H:%M"))
        else:
            expect(facts).to_contain_text("已停止查询")
            expect(facts).to_contain_text("人工核对")
            expect(facts).to_contain_text("禁止重发")
            expect(facts).not_to_contain_text("最早可查时间")
            expect(facts).not_to_contain_text("下次")
        for width in (320, 390, 1280):
            check_width(page, sheet, width)

    check.update(phase="throttled", attempts=2, status="paused")
    refresh("已暂停")
    expect(facts).not_to_contain_text("最早可查时间")
    goal, = (g for g in response["goals"] if g["id"] == job["goal_id"])
    check.update(status="pending", retry_at=goal["publish_until"])
    refresh("超出授权期")
    expect(facts).not_to_contain_text("最早可查时间")
    check.pop("phase")  # Older hosts report just the initial query budget.
    for status, label in [("target_changed", "发布目标已变更"), ("expired", "授权已截止"),
                          ("stopped", "已停止查询")]:
        check["status"] = status
        refresh(label)
        expect(facts).not_to_contain_text("下次")
    simulated.pop("receipt_check")
    refresh("无法手工登记")

    # A different workspace must clear the old sheet. A normal owner's
    # manual receipt input must survive background updates to that job.
    paused["referral_simulation"] = False
    expect(sheet).to_be_empty()
    task.click()
    manual = sheet.locator('#resolve input[name="receipt"]')
    manual.fill("mock-owner-check")
    simulated["detail"] = "更新了普通任务"
    expect(task).to_contain_text(simulated["detail"])
    expect(manual).to_have_value("mock-owner-check")
    paused["referral_simulation"] = True
    expect(sheet).to_be_empty()
    assert not writes and not errors, (writes, errors)
    print("Receipt UI passed: pause, retry, original time, scope, manual input and mobile layout.")


if __name__ == "__main__":
    host = demo.Automatic()
    try:
        host.setUp()
        with sync_playwright() as pw:
            browser = pw.chromium.launch(executable_path=shutil.which("chromium"))
            try:
                run(host, browser.new_page(locale="zh-CN", timezone_id="UTC", viewport={"width": 390, "height": 844}))
            finally:
                browser.close()
    finally:
        host.doCleanups()
