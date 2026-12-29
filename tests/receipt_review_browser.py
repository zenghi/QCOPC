"""Trace unverified mock payments without prompting a buyer or retrying a post."""
import shutil

from playwright.sync_api import expect, sync_playwright

from auto_referrals_browser import check_session_change, login
from publisher_recovery import PublisherRecovery
from receipt_browser import check_width


def run(fixture, page):
    h = fixture.h
    key = fixture.start_lost()
    job = fixture.wait_status(key, "unknown")
    pause = "/goals/" + job["goal_id"] + "/pause"
    h.api(pause, {"paused": True})
    source = "sim-" + key
    h.checkout(source)
    h.checkout(source, assisted=True)
    h.begin(source, assisted=True)  # A different reader has not checked out.
    paused = h.report()
    review, = paused["receipt_reviews"]
    direct, assisted = sorted(paused["orders"], key=lambda o: bool(o["lead"]))
    assert review["status"] == "paused" and review["source"] == source
    assert not paused["sources"] and len(paused["leads"]) == 2
    assert all(o["status"] == "unverified" and not o["estimated_cents"] for o in paused["orders"])

    errors, writes = [], []
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.on("request", lambda r: writes.append(r.method) if r.method != "GET" else None)
    page.goto(h.server + "/#erp")
    login(page, h.keys["owner"])
    enter = page.locator('[data-erp="autoReferrals"]')
    enter.click()
    sheet = page.locator("#sheet")
    view = sheet.locator("#auto-referrals")
    refresh = view.get_by_role("button", name="立即刷新")
    card = view.locator(".ref-review")
    when = page.evaluate("s => new Date(s*1000).toLocaleString('zh-CN',{hour12:false})", review["review_at"])
    for text in (review["id"], key, source, review["label"], "执行端负责",
                 review["next_step"], "复查 " + when, "0 / 3"):
        expect(card).to_contain_text(text)
    expect(view).to_contain_text("暂不计成交和收益")
    expect(view.get_by_text("等待客户回应", exact=False)).to_have_count(1)
    buyer = view.locator("article").filter(has_text=assisted["lead"]).filter(has_text="首次复查")
    expect(buyer).to_contain_text("请勿催单")
    expect(buyer).not_to_contain_text("等待客户回应")
    for width in (320, 390, 1280):
        check_width(page, sheet, width)
    check_width(page, sheet, 320)
    for row in (direct, assisted):
        expect(card).to_contain_text(row["payment"])
        order = view.locator("article").filter(has_text=row["order"])
        expect(order).to_have_count(1)
        card.get_by_role("button", name="定位凭证 · " + row["order"], exact=True).click()
        expect(order.locator("summary")).to_be_focused()
        expect(order.get_by_text("支付凭证 " + row["payment"], exact=False)).to_be_visible()
        check_width(page, sheet, 320)
    assert not h.receipt_calls

    # The open report updates without creating a second publication or losing
    # the proof being read. The other reader still needs an ordinary review.
    h.api(pause, {"paused": False})
    fixture.wait_status(key, "published")
    expect(view).to_contain_text("直接成交 1 · 咨询后成交 1", timeout=12000)
    expect(card).to_have_count(0)
    expect(buyer).to_contain_text("已关联厂商订单")
    expect(view.get_by_text("等待客户回应", exact=False)).to_have_count(1)
    expect(view.locator("details[data-order][open]")).to_have_count(2)
    assert h.receipt_calls == [key] and h.publish_calls == [key, key] and len(h.posts) == 1

    # Simulate a stopped check, an older server and loss of the simulation flag.
    response = dict(paused)
    page.route("**/api/referrals/auto", lambda route: route.fulfill(json=response))
    response["receipt_reviews"] = [dict(review, status="conflict", label="回执冲突",
                                       next_step="人工复查 <b>禁止重发</b>")]
    refresh.click()
    expect(card).to_contain_text("回执冲突")
    expect(card).to_contain_text("人工复查 <b>禁止重发</b>")
    response.pop("receipt_reviews")
    refresh.click()
    expect(card).to_have_count(0)
    expect(view.locator("details[data-order]")).to_have_count(2)
    response.update(paused, simulation=False)
    refresh.click()
    expect(view).to_contain_text("暂时无法核对模拟数据")
    expect(view.locator("[data-report]")).to_be_empty()
    page.unroute("**/api/referrals/auto")
    check_width(page, sheet, 1280)
    sheet.locator('[data-action="close"]').click()
    check_session_change(page, h, enter)
    assert not writes and not errors, (writes, errors)
    print("Receipt reviews passed: two payment paths, proof navigation, recovery and session isolation.")


if __name__ == "__main__":
    fixture = PublisherRecovery()
    try:
        fixture.setUp()
        with sync_playwright() as pw:
            browser = pw.chromium.launch(executable_path=shutil.which("chromium"))
            try:
                run(fixture, browser.new_page(locale="zh-CN", timezone_id="UTC",
                                              viewport={"width": 390, "height": 844}))
            finally:
                browser.close()
    finally:
        fixture.doCleanups()
