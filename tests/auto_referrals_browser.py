"""Read-only automatic referral feedback against a loopback publisher and vendor."""
import secrets
import shutil
import time

from playwright.sync_api import expect, sync_playwright

import auto_referrals as demo
import partner_sync as pages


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
        initial = host.report()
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
        assert before["orders"] == initial["orders"]
        assert len(before["leads"]) == len(initial["leads"])+int(assisted)
        confirm = page.get_by_role("button", name="确认模拟购买")
        intent = confirm.get_attribute("value")
        confirm.click()
        expect(page.locator("main")).to_contain_text("模拟厂商已收款")
        order = page.locator("output").inner_text()
        after = host.report()
        assert len(after["orders"]) == len(initial["orders"])+1
        row = next(o for o in after["orders"] if o["order"] == order)
        assert (row["source"], bool(row["lead"])) == (source, assisted)
        # Re-submit the exact form as on a duplicate tap or lost response.
        replay = page.request.post(page.url, form={"intent": intent})
        assert replay.ok and order in replay.text()
        repeated = host.report()
        # A background receipt read can fall between the two checkouts.
        # Only advance its clock if the original deadline passed and the
        # independent scheduler confirms the new attempt and retry time.
        for old, new in zip(after["receipt_reviews"], repeated["receipt_reviews"], strict=True):
            if old == new:
                continue
            assert old["status"] == new["status"] == "waiting"
            assert old["review_at"] <= time.time() and old["review_at"] < new["review_at"]
            assert old["attempts"] < new["attempts"] <= old["limit"]
            job = next(j for j in host.api("/state")["jobs"] if j["id"] == old["job_id"])
            check = job["receipt_check"]
            assert new == dict(old, attempts=check["attempts"], review_at=check["retry_at"])
        assert repeated == dict(after, receipt_reviews=repeated["receipt_reviews"])
        return row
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
    direct_id = reader_checkout(host, page.context.browser, source, False)["order"]
    buyer = reader_checkout(host, page.context.browser, source, True)
    host.settle(direct_id, t)

    # A new statement must appear without opening a file or pressing refresh.
    summary = view.locator("article").filter(has_text=source).first
    expect(summary).to_contain_text("直接成交 1", timeout=12000)
    for label in ["咨询后成交 1", "有效咨询 1", "净佣金¥100", "成本 ¥8"]:
        expect(summary).to_contain_text(label)
    # Source cost reviews also list order IDs. Match the actual order heading.
    def order_card(key):
        return view.locator("article").filter(has=page.get_by_text(key, exact=True))

    direct = order_card(direct_id)
    assisted = order_card(buyer["order"])
    expect(assisted).to_contain_text("咨询 "+buyer["lead"])
    expect(assisted).to_contain_text("已支付 · 待审核")
    expect(direct).to_contain_text("直接下单")
    direct.locator("summary").click()
    for label in ["归因凭证", "支付凭证", "审核凭证", "拨款凭证", "到账凭证"]:
        expect(direct.get_by_text(label)).to_be_visible()
    at = t + 34 * demo.DAY
    host.push(dict(type="refund", order=direct_id, at=at, proof="sim-return", refund_cents=12000),
              dict(type="ticket", order=direct_id, ticket="sim-ticket", at=at, follow_up=at+5),
              as_of=at+10)
    refresh = view.get_by_role("button", name="立即刷新")
    refresh.click()
    expect(summary).to_contain_text("待扣回¥36")
    expect(direct.get_by_text("到账凭证")).to_be_visible()
    expect(view).to_contain_text("待跟进 1")
    expect(view).to_contain_text("等待厂商确认接手")
    expect(view).to_contain_text("执行端负责")
    host.push(dict(type="reversal", at=at+30, order=direct_id, proof="sim-back", reversal_cents=3600),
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

    # The vendor announces a read-only batch. The phone can see the
    # outstanding page and the evidence without doing a manual import.
    pages.attach(host)
    current = host.report()
    rows = [pages.action(str(i), source, o["attributed_at"], Oid=o["order"])
            for i, o in enumerate(current["orders"])]
    batch = pages.statement(host, "sim-ui", rows, 1)
    host.failures["sim-ui", 2] = 503
    pages.announce(host, batch, current["as_of"])
    pages.wait(host, retry="sim-ui")
    refresh.click()
    expect(view).to_contain_text("第 2/2 页待自动重试")
    expect(summary).to_contain_text("净佣金¥64")
    host.failures.clear()
    pages.wait(host, done="sim-ui")
    refresh.click()
    expect(view).to_contain_text("最近核对的模拟账单 · sim-ui")
    expect(direct.get_by_text("联盟转化凭证")).to_be_visible()
    expect(assisted).to_contain_text("咨询 "+buyer["lead"])
    expect(summary).to_contain_text("净佣金¥64")
    assert not host.unexpected

    # Disputed receipts stay visible but do not benefit either source.
    host.push(dict(type="attribution", order=direct_id, source="sim-other", proof="sim-different", at=t))
    refresh.click()
    expect(direct).to_contain_text("争议入账 ¥108")
    expect(summary).to_contain_text("净佣金¥0")
    expect(direct.get_by_text("扣回凭证")).to_be_visible()

    # A read-only conversion gives an article, not a checkout path. The
    # order and source must agree before and after the late merchant proof.
    link, placed, paid = pages.sale(source, t, "pending-path")
    pending = pages.statement(host, "sim-path", [pages.action("pending-path", source, t)])
    pages.announce(host, pending, host.report()["as_of"], events=[placed, paid])
    pages.wait(host, done=pending["id"])
    page.set_viewport_size({"width": 320, "height": 844})
    refresh.click()
    late = order_card(placed["order"])
    expect(late).to_contain_text("路径待核")
    expect(late).not_to_contain_text("直接下单")
    expect(summary).to_contain_text("直接成交 0 · 咨询后成交 1 · 路径待核 1")
    assert page.locator("#sheet").evaluate("s=>s.scrollWidth <= s.clientWidth")
    host.push(link, link)
    refresh.click()
    expect(late).to_contain_text("直接下单")
    expect(summary).to_contain_text("直接成交 1 · 咨询后成交 1")
    expect(summary).not_to_contain_text("路径待核")
    expect(summary).to_contain_text("净佣金¥0")
    page.set_viewport_size({"width": 1280, "height": 900})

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
