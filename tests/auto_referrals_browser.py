"""Read-only automatic referral feedback against a loopback publisher and vendor."""
import secrets
import shutil

from playwright.sync_api import expect, sync_playwright

import auto_referrals as demo


def login(page, token):
    page.locator("#login input").fill(token)
    page.locator("#login button").click()
    expect(page.locator('[data-erp="referrals"]')).to_be_visible()


def check_session_change(page, host, enter):
    # Hold an old request while switching to a new, non-simulation session.
    # Neither the late body nor a stale 401 may change the new owner's view.
    held = []
    page.route("**/api/referrals/auto", lambda route: held.append(route))
    with page.expect_request("**/api/referrals/auto"):
        enter.click()
    page.locator('#sheet [data-action="close"]').click()
    page.locator('aside [data-action="logout"]').click()
    new_token = secrets.token_hex(32)
    state = host.api("/state") | {"referral_simulation": False}
    page.route("**/api/state", lambda route: route.fulfill(json=state))
    login(page, new_token)
    expect(enter).to_have_count(0)
    with page.expect_response("**/api/referrals/auto") as response:
        held.pop().fulfill(status=401, json={"error": "sim-stale"})
    assert response.value.status == 401 and response.value.json()["error"] == "sim-stale"
    expect(page.locator("#login")).to_have_count(0)
    expect(page.locator("#sheet")).to_be_empty()
    expect(page.locator('[data-erp="referrals"]')).to_be_visible()
    assert page.evaluate("sessionStorage.getItem('qcopcToken')") == new_token


def reader_checkout(host, browser, source, assisted):
    # Each reader starts in a separate mobile context with no owner session.
    page = browser.new_page(locale="zh-CN", viewport={"width": 390, "height": 844})
    try:
        page.set_default_timeout(5000)
        page.goto(f"http://127.0.0.1:{host.mock.server_port}/post/{source}")
        expect(page.locator("article")).to_contain_text("广告")
        expect(page.locator("article")).to_contain_text("佣金")
        if assisted:
            page.get_by_role("button", name="咨询产品展示").click()
            expect(page.locator("main")).to_contain_text("可展示参数表")
        else:
            page.get_by_role("link", name="前往模拟厂商").click()
        expect(page.locator("main")).to_contain_text("核对厂商条款与价格")
        before = host.report()
        assert len(before["orders"]) == int(assisted)
        assert len(before["leads"]) == int(assisted)
        page.get_by_role("button", name="确认模拟购买").click()
        expected = "sim-assisted" if assisted else "sim-direct"
        expect(page.locator("main")).to_contain_text("模拟厂商已收款 · "+expected)
        assert len(host.report()["orders"]) == int(assisted)+1
    finally:
        page.close()


def run(host, page):
    errors, writes = [], []
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.on("request", lambda r: writes.append(r.method) if r.method != "GET" else None)
    page.set_default_timeout(10000)
    page.goto(host.server + "/#erp")
    login(page, host.keys["owner"])
    enter = page.locator('[data-erp="autoReferrals"]')
    enter.click()
    view = page.locator("#auto-referrals")
    expect(view).to_contain_text("不计入真实收入")
    expect(view).to_contain_text("等待本地模拟厂商")
    source, t = host.publish()
    reader_checkout(host, page.context.browser, source, False)
    reader_checkout(host, page.context.browser, source, True)
    host.settle("sim-direct", t)

    # A new statement must appear without opening a file or pressing refresh.
    summary = view.locator("article").filter(has_text=source).first
    expect(summary).to_contain_text("直接成交 1", timeout=12000)
    for label in ["咨询后成交 1", "有效咨询 1", "净佣金¥100", "成本 ¥8"]:
        expect(summary).to_contain_text(label)
    direct = view.locator("article").filter(has_text="sim-direct").first
    assisted = view.locator("article").filter(has_text="sim-assisted").first
    expect(assisted).to_contain_text("咨询 sim-lead")
    expect(assisted).to_contain_text("已支付 · 待审核")
    expect(direct).to_contain_text("直接下单")
    direct.locator("summary").click()
    for label in ["归因凭证", "支付凭证", "审核凭证", "拨款凭证", "到账凭证"]:
        expect(direct.get_by_text(label)).to_be_visible()
    at = t + 34 * demo.DAY
    host.push(dict(type="refund", order="sim-direct", at=at, proof="sim-return", refund_cents=12000),
              dict(type="ticket", order="sim-direct", ticket="sim-ticket", at=at, follow_up=at+5),
              as_of=at+10)
    refresh = view.get_by_role("button", name="立即刷新")
    refresh.click()
    expect(summary).to_contain_text("待扣回¥36")
    expect(direct.get_by_text("到账凭证")).to_be_visible()
    expect(view).to_contain_text("待跟进 1")
    expect(view).to_contain_text("等待厂商确认接手")
    expect(view).to_contain_text("执行端负责")
    host.push(dict(type="reversal", at=at+30, order="sim-direct", proof="sim-back", reversal_cents=3600),
              dict(type="accept", ticket="sim-ticket", at=at+30, follow_up=at+60))
    refresh.click()
    expect(summary).to_contain_text("净佣金¥64")
    expect(summary).to_contain_text("订单退款 ¥120 · 佣金扣回 ¥36")
    expect(direct).to_contain_text("退款凭证 sim-return · ¥120")
    expect(direct).to_contain_text("扣回凭证 sim-back · ¥36")
    expect(view).to_contain_text("厂商已接手")
    expect(view).to_contain_text("待跟进 0")
    for width in (320, 390, 1280):
        page.set_viewport_size({"width": width, "height": 844})
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth"), width
        assert page.locator("#sheet").evaluate("s=>s.scrollWidth<=s.clientWidth"), width

    # Disputed receipts stay visible but do not benefit either source.
    host.push(dict(type="attribution", order="sim-direct", source="sim-other", proof="sim-different", at=t))
    refresh.click()
    expect(direct).to_contain_text("争议入账 ¥108")
    expect(summary).to_contain_text("净佣金¥0")
    expect(direct.get_by_text("扣回凭证")).to_be_visible()

    # A report without the explicit simulation marker must clear prior values.
    page.route("**/api/referrals/auto", lambda r: r.fulfill(json=host.report() | {"simulation": False}), times=1)
    refresh.click()
    expect(view).to_contain_text("暂时无法核对模拟数据")
    expect(view.locator("article")).to_have_count(0)
    page.locator('#sheet [data-action="close"]').click()
    check_session_change(page, host, enter)
    assert not errors and not writes, (errors, writes)
    print("Automatic referral UI passed: two paths, evidence, payout, refund, handoff, session isolation.")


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
