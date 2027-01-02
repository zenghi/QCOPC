"""A financial hold has its own read-only drill-down, separate from follow-ups."""
import shutil

from playwright.sync_api import expect, sync_playwright

import auto_referrals as demo
from auto_referrals_browser import login
from settlement_conflicts import scenario


def run(host, page):
    events, extra = scenario(host)
    host.emit(events)
    errors, writes = [], []
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.on("request", lambda r: writes.append(r.method) if r.method != "GET" else None)
    page.goto(host.server + "/#erp")
    login(page, host.keys["owner"])
    page.locator('[data-erp="autoReferrals"]').click()
    view = page.locator("#auto-referrals")
    refresh = view.get_by_role("button", name="立即刷新")
    locate = view.get_by_role("button", name="定位结算凭证 · sim-main")
    details = view.locator('details[data-order="sim-main"]')
    pending = view.locator("p.erp-warn").filter(has_text="· 应于")
    cash = view.locator(".ref-total")
    expect(cash).to_contain_text("现金净入 ¥108")
    expect(locate).to_have_count(0)
    expect(pending).to_have_count(2)

    host.emit(list(extra.values()))
    refresh.click()
    expect(view).to_contain_text("内部核账 · 1 笔")
    expect(view).to_contain_text("已确认支付，无需催单")
    expect(cash).to_contain_text("现金净入 ¥0")
    expect(view).to_contain_text("争议入账 ¥108")
    expect(view).to_contain_text("已关联厂商订单")
    expect(view).to_contain_text("回访凭证 sim-visit")
    expect(view).not_to_contain_text("等待客户回应")
    expect(view.get_by_text("等待厂商确认接手", exact=False)).to_have_count(1)
    expect(pending).to_have_count(2)
    for identifier in ("sim-waiting", "sim-open"):
        expect(pending.filter(has_text=identifier)).to_have_count(1)
    locate.click()
    expect(details.locator("summary")).to_be_focused()
    for name in ("main-audit", "second-review", "main-out", "second-payout", "main-bank", "second-receipt"):
        expect(details.get_by_text(f"凭证 sim-{name} · ¥108")).to_be_visible()

    # With conflicting amounts, neither pick one nor add both. Keep the detail open.
    host.push(dict(extra["received"], receipt="sim-correction", received_cents=9900))
    refresh.click()
    expect(view).to_contain_text("回单金额不一致")
    expect(view).not_to_contain_text("争议入账")
    expect(details.get_by_text("到账凭证 sim-correction · ¥99")).to_be_visible()
    expect(cash).to_contain_text("现金净入 ¥0")
    for width in (320, 390, 1280):
        page.set_viewport_size({"width": width, "height": 844})
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth"), width
        assert page.locator("#sheet").evaluate("s=>s.scrollWidth<=s.clientWidth"), width

    # A conflicting payment takes precedence over the finance-only notice.
    paid = next(e for e in events if e["type"] == "paid")
    host.push(dict(paid, payment="sim-second-payment"))
    refresh.click()
    expect(view).to_contain_text("订单、来源或支付凭证冲突")
    expect(locate).to_have_count(0)
    expect(view).not_to_contain_text("已确认支付")
    expect(pending).to_have_count(4)
    assert not errors and not writes, (errors, writes)
    print("Settlement UI passed: two open follow-ups, full evidence, amount and payment conflicts.")


if __name__ == "__main__":
    host = demo.Automatic()
    try:
        host.setUp()
        with sync_playwright() as pw:
            browser = pw.chromium.launch(executable_path=shutil.which("chromium"))
            try:
                run(host, browser.new_page(locale="zh-CN", viewport={"width": 390, "height": 844}))
            finally:
                browser.close()
    finally:
        host.doCleanups()
