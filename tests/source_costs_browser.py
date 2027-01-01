"""Check per-article costs and evidence on the read-only simulation sheet."""
import shutil

from playwright.sync_api import expect, sync_playwright

import auto_referrals as demo
from auto_referrals_browser import login
from source_costs import scenario


def run(host, page):
    sales, costs, allocations = scenario(host)
    estimate = dict(costs[2], stage="estimated", proof="sim-quote", amount_cents=1200)
    host.emit([*sales, costs[0], estimate, allocations[0]])
    errors, writes = [], []
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.on("request", lambda r: writes.append(r.method) if r.method != "GET" else None)
    page.goto(host.server + "/#erp")
    login(page, host.keys["owner"])
    page.locator('[data-erp="autoReferrals"]').click()
    view = page.locator("#auto-referrals")
    refresh = view.get_by_role("button", name="立即刷新")
    totals = view.locator(".ref-total")
    first, refunded, empty = [
        view.locator("article").filter(has=page.locator(".ref-cost")).filter(has_text=c["source"])
        for c in costs
    ]
    expect(totals).to_contain_text("现金净入 ¥19.8")
    expect(totals).to_contain_text("3 个来源费用待核")
    expect(first).to_contain_text("按单净佣金¥11.8")
    expect(first).to_contain_text("制作费 · 已发生 ¥8")
    expect(first).to_contain_text("待核分摊 ¥3")
    expect(first).not_to_contain_text("已分摊")
    expect(first).to_contain_text("缺归属凭证的订单 · " + allocations[1]["order"])
    expect(refunded).to_contain_text("已发生 待核")
    expect(empty).to_contain_text("预估 ¥12 · 已发生 待核")
    for row in [first, refunded, empty, totals]:
        expect(row).to_contain_text("扣费后收益 待核")

    # Neither the estimate nor the full refund erases an incurred expense.
    host.emit([*costs, *allocations, *allocations])
    refresh.click()
    expect(totals).to_contain_text("扣费后收益 ¥-4.2")
    expect(first).to_contain_text("按单已分摊 ¥8 · 按篇另扣 ¥0")
    expect(first).not_to_contain_text("缺归属凭证")
    expect(first).to_contain_text("扣费后收益 ¥11.8")
    expect(empty).to_contain_text("0 笔成交")
    expect(empty).to_contain_text("预估凭证 sim-quote")
    for row in [refunded, empty]:
        expect(row).to_contain_text("按单已分摊 ¥0 · 按篇另扣 ¥8")
        expect(row).to_contain_text("扣费后收益 ¥-8")
    first.locator("summary").click()
    expect(first.get_by_text("制作费凭证 " + costs[0]["proof"])).to_be_visible()
    for a in allocations:
        line = first.locator("details p").filter(has_text=a["proof"])
        expect(line).to_be_visible()
        expect(line).to_contain_text(a["order"])

    # Unmatched evidence invalidates the aggregate, never creates a post.
    host.push(dict(costs[0], source="sim-missing-post", proof="sim-unmatched"))
    refresh.click()
    expect(totals).to_contain_text("待核原文 · sim-missing-post")
    expect(totals).to_contain_text("扣费后收益 待核")
    expect(totals).not_to_contain_text("¥-4.2")
    expect(view).to_contain_text("来源收益 · 3 个来源")
    expect(view.locator("details[data-cost-source][open]")).to_have_count(1)
    expect(first.get_by_text("制作费凭证 " + costs[0]["proof"])).to_be_visible()
    for width in (320, 390, 1280):
        page.set_viewport_size({"width": width, "height": 844})
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth"), width
        assert page.locator("#sheet").evaluate("s=>s.scrollWidth<=s.clientWidth"), width

    # A changed amount on the same document must not overwrite cash.
    host.push(dict(costs[0], amount_cents=801))
    refresh.click()
    expect(first).to_contain_text("待核费用凭证")
    expect(first.locator("p").filter(has_text="待核费用凭证")).to_contain_text(costs[0]["proof"])
    expect(first).to_contain_text("现金净入 ¥19.8")
    expect(first).to_contain_text("扣费后收益 待核")
    expect(first).not_to_contain_text("已分摊")
    assert not errors and not writes, (errors, writes)
    print("Source costs UI passed: unknown, estimate, shared costs, refund, no sale and unmatched source.")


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
