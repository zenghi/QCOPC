"""Read the embedded dashboard, its open exception list and real daily downloads."""
from email.utils import formatdate
import shutil
import time

from playwright.sync_api import expect, sync_playwright

from auto_referrals_browser import login
from publisher_recovery import LostAck, PublisherRecovery


class RateLimit(LostAck):
    def reply(self, data):
        if self.path.startswith("/sim/receipts/"):
            self.send_response(429)
            self.send_header("Retry-After", "120")
            self.end_headers()
            return
        super().reply(data)


def observe(page, server, name):
    page.goto(f"{server}/?case={name}#home")
    metrics = page.locator(".hero .metrics > div b")
    expect(metrics).to_have_count(3)
    _, active, count = [int(s.removesuffix("项")) for s in metrics.all_text_contents()]
    alerts = page.locator('[data-action="alerts"]')
    ids = []
    if count:
        alerts.click()
        ids = page.locator("#sheet .jobrow").evaluate_all("rows=>rows.map(r=>r.dataset.id)")
        page.locator('#sheet [data-action="close"]').click()
    else:
        expect(alerts).to_have_count(0)
    page.goto(server + "/#desk")
    with page.expect_download() as download:
        page.locator('[data-action="daily"]').click()
    text = download.value.path().read_text(encoding="utf-8-sig")
    pending = text.split("\n待处理事项\n", 1)[1].split("\n\n今日经营记录", 1)[0]
    exported = [] if pending == "无" else [s.rsplit(" [", 1)[1][:-1] for s in pending.splitlines()]
    assert count == len(ids) == len(set(ids)) and sorted(ids) == sorted(exported), (name, ids, exported)
    print(name, "home/list/download", count, "active", active, flush=True)
    return sorted(ids), active


def run(fixture, page):
    h = fixture.h
    key = fixture.start_lost(handler=RateLimit)
    state = h.wait_for(lambda s: any(j.get("receipt_check", {}).get("phase") == "throttled"
                                     for j in s["jobs"]))
    job, = (j for j in state["jobs"] if j["id"] == key)
    goal, = state["goals"]
    errors, writes = [], []
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.on("request", lambda r: writes.append(r.method) if r.method != "GET" else None)
    page.goto(h.server + "/#erp")
    login(page, h.keys["owner"])
    assert observe(page, h.server, "throttled") == ([], 1)

    # Keep the original grant and query budget from the live host. Vary only
    # the evidence under test, with deterministic host time for every poll.
    now = int(time.time())
    response = dict(state)
    page.route("**/api/state", lambda r: r.fulfill(json=response, headers={"Date": formatdate(now, usegmt=True)}))

    def check(name, **fields):
        return dict(job, id=name, receipt_check=job["receipt_check"] | fields)

    waiting = check("waiting")
    lookup = check("lookup", phase="lookup", attempts=0)
    blocked = dict(job, id="blocked", status="blocked")
    mixed = [waiting, lookup, check("conflict", status="stopped", phase="conflict"),
             check("outage", status="stopped", phase="unavailable", attempts=3), blocked]
    invalid = [check("expired", status="expired"), check("paused", status="paused"),
               check("target", status="target_changed"), check("unproven", retry_at=goal["publish_until"]),
               dict(job, id="missing", receipt_check=None)]
    stale = [check("late", retry_at=now-1), check("no-time"), check("spent", attempts=3), waiting]
    del stale[1]["receipt_check"]["retry_at"]
    for name, jobs, expected in [
        ("mixed", mixed, ["blocked", "conflict", "outage"]),
        ("invalid", invalid, [j["id"] for j in invalid]),
        ("ordinary", [waiting], ["waiting"]),
        ("published", [dict(job, status="published")], []),
        ("stale", stale, ["late", "no-time", "spent"]),
    ]:
        response.update(jobs=jobs, referral_simulation=name != "ordinary")
        active = len(jobs) - len(expected) if name != "published" else 0
        assert observe(page, h.server, name) == (sorted(expected), active), name

    # A pending flag in a stale reply is not sufficient if scope was lost.
    grants = [dict(goal, id="paused", paused=True), dict(goal, id="moved", publish_target="other"),
              dict(goal, id="cutoff", publish_expired=True), dict(goal, id="revoked", publish_platforms=[])]
    guarded = [dict(waiting, id=g["id"], goal_id=g["id"]) for g in grants]
    guarded += [check("missing-phase", phase=None), check("no-budget", limit=None),
                check("invalid-time", retry_at=str(now+1)), dict(waiting, id="other", platform="微博")]
    response.update(goals=grants + [goal], jobs=guarded + [waiting])
    assert observe(page, h.server, "scope") == (sorted(j["id"] for j in guarded), 1)

    response.update(goals=[goal], jobs=mixed)
    page.goto(h.server + "/?case=filters#agent")
    for group, ids in (("active", ["lookup", "waiting"]), ("alert", ["blocked", "conflict", "outage"])):
        page.locator(f'[data-action="filter"][data-id="{group}"]').click()
        results = page.locator('[data-action="job"].jobrow').evaluate_all("rows=>rows.map(r=>r.dataset.id)")
        assert sorted(results) == ids, (group, results)

    # Let the next lookup become due while the same JSON keeps arriving.
    # A stale body must not hide stalled work in a sheet that is already open.
    response.update(jobs=[blocked, check("due", retry_at=now+10)])
    page.set_viewport_size({"width": 1280, "height": 900})
    page.goto(h.server + "/?case=open#home")
    count = page.locator(".hero .metrics > div").last
    expect(count).to_have_text("待处理1项")
    page.locator('[data-action="alerts"]').click()
    rows = page.locator("#sheet .jobrow")
    expect(rows).to_have_count(1)
    now += 10
    expect(count).to_have_text("待处理2项", timeout=7000)
    expect(rows).to_have_count(2)
    assert observe(page, h.server, "due") == (["blocked", "due"], 0)
    response.update(jobs=[waiting], paused=True)
    assert observe(page, h.server, "paused") == (["waiting"], 0)
    # Loss of the host cannot leave an apparently self-healing item hidden.
    response.update(paused=False)
    page.goto(h.server + "/?case=offline#home")
    expect(count).to_have_text("待处理0项")
    page.route("**/api/state", lambda r: r.abort())
    page.evaluate("document.dispatchEvent(new Event('visibilitychange'))")
    expect(count).to_have_text("待处理1项")
    page.locator('[data-action="alerts"]').click()
    expect(rows).to_have_count(1)
    assert h.receipt_calls == [key] and h.publish_calls == [key, key] and len(h.posts) == 1
    assert not errors and not writes, (errors, writes)


if __name__ == "__main__":
    fixture = PublisherRecovery()
    try:
        fixture.setUp()
        with sync_playwright() as pw:
            browser = pw.chromium.launch(executable_path=shutil.which("chromium"))
            try:
                run(fixture, browser.new_page(locale="zh-CN", viewport={"width": 390, "height": 844}))
            finally:
                browser.close()
    finally:
        fixture.doCleanups()
