"""Read-only withdrawal splits for two simulated sources on mobile and desktop."""
import shutil

from playwright.sync_api import expect, sync_playwright

import auto_referrals as demo
from auto_referrals_browser import check_session_change, login
from withdrawals import make_batch


def run(host, page):
    statement, bank = make_batch(host)
    host.push(statement)
    errors, writes = [], []
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.on("request", lambda r: writes.append(r.method) if r.method != "GET" else None)
    page.goto(host.server + "/#erp")
    login(page, host.keys["owner"])
    enter = page.locator('[data-erp="autoReferrals"]')
    enter.click()
    view = page.locator("#auto-referrals")
    refresh = view.get_by_role("button", name="立即刷新")
    articles = view.locator("article")
    batch = articles.filter(has=page.get_by_text(statement["batch"], exact=True))

    def check_no_credit():
        expect(batch).to_contain_text("银行实收 ¥0")
        expect(batch.locator("details")).to_have_count(0)
        for label in ("已到账", "净佣金"):
            values = view.locator(".ref-funds>div").filter(has_text=label).locator("b")
            expect(values).to_have_text(["¥0"] * 4)

    expect(view).to_contain_text("不计入真实收入")
    expect(batch).to_contain_text("待银行回单")
    expect(batch).to_contain_text(statement["reference"])
    check_no_credit()
    host.push(bank)
    # Leave the phone unattended until the automatic refresh completes.
    expect(batch).to_contain_text("银行实收 ¥214.99", timeout=12000)
    expect(batch).to_contain_text("提现金额 ¥216 · 手续费 ¥1.01")
    batch.locator("summary").click()
    expect(batch.locator("li")).to_have_count(2)
    for line, fee, paid, path in zip(statement["lines"], ("0.51", "0.5"), ("107.49", "107.5"),
                                     ("直接成交 1", "咨询后成交 1")):
        split = batch.locator("li").filter(has_text=line["order"])
        expect(split).to_be_visible()
        for value in [line["source"], line["action"], line["statement_oid"], f"拨款 ¥108 · 分摊手续费 ¥{fee} · 到账 ¥{paid}"]:
            expect(split).to_contain_text(value)
        order = articles.filter(has=page.get_by_text(line["order"], exact=True))
        source = articles.filter(has_text=path).filter(has_text=line["source"])
        expect(order).to_contain_text("提现批次 " + statement["batch"])
        expect(order).not_to_contain_text("到账凭证")
        for row in (order, source):
            expect(row).to_contain_text("到账金额已扣提现手续费 ¥" + fee)
            for label in ("已到账", "净佣金"):
                expect(row.locator(".ref-funds>div").filter(has_text=label).locator("b")).to_have_text("¥" + paid)

    # A replay at a newer report time retains the open split and a single receipt.
    host.push(statement, bank, as_of=bank["at"]+1)
    refresh.click()
    expect(refresh).to_be_enabled()
    expect(batch.locator("li")).to_have_count(2)
    expect(batch.locator("ol")).to_be_visible()
    assert view.text_content().count(bank["transaction"]) == 1
    for width in (320, 390, 1280):
        page.set_viewport_size({"width": width, "height": 844})
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth"), width
        assert page.locator("#sheet").evaluate("s=>s.scrollWidth<=s.clientWidth"), width

    # A report missing its simulation marker must clear even an expanded bank receipt.
    unsafe = host.report()
    unsafe.pop("simulation")
    page.route("**/api/referrals/auto", lambda route: route.fulfill(json=unsafe), times=1)
    refresh.click()
    expect(view).to_contain_text("暂时无法核对模拟数据")
    expect(articles).to_have_count(0)
    refresh.click()
    expect(batch).to_contain_text("银行实收 ¥214.99")

    returned = host.push(dict(bank, status="returned", at=bank["at"]+2))
    refresh.click()
    expect(batch).to_contain_text("待核实")
    reason = returned["withdrawals"][0]["reason"]
    assert reason
    expect(batch.get_by_text(reason)).to_be_visible()
    check_no_credit()
    expect(view).not_to_contain_text("¥214.99")

    # When money arrives first the unknown payout and fees are not zeroes.
    host.push(dict(bank, batch="sim-late", reference="sim-late-ref", transaction="sim-late-bank", at=bank["at"]+3))
    refresh.click()
    late = articles.filter(has_text="sim-late-bank")
    expect(late).to_contain_text("待提现批次明细")
    expect(late).to_contain_text("银行参考号 sim-late-ref")
    expect(late).to_contain_text("待核回单金额 ¥214.99，尚未分摊")
    expect(late).to_contain_text("银行实收 ¥0")
    expect(late).not_to_contain_text("提现金额")
    expect(late).not_to_contain_text("手续费")
    page.locator('#sheet [data-action="close"]').click()
    check_session_change(page, host, enter)
    assert not errors and not writes, (errors, writes)
    print("Withdrawal UI passed: pending, shared receipt, fee splits, replay, return and isolation.")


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
