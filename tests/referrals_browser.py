"""Import an anonymous example through the embedded owner UI, using loopback only."""
import json
import shutil

from playwright.sync_api import expect, sync_playwright

import fleet


def check_waiting(page, view, at):
    def merge(events):
        page.locator("#referrals details:not([open]) summary").click()
        data = {"simulation": True, "events": events, "as_of": at + 600}
        view.locator('input[type="file"]').set_input_files({
            "name": "demo.json", "mimeType": "application/json", "buffer": json.dumps(data).encode()
        })
        with page.expect_response("**/api/referrals/import") as res:
            view.locator("[data-merge]").click()
        assert res.value.ok, res.value.text()
        return res.value.json()

    # The maximum anonymous ID and a large estimate must fit a narrow phone.
    lead = "sim-" + "L" * 36
    page.set_viewport_size({"width": 320, "height": 844})
    merge([
        dict(type="inquiry", lead=lead, source="sim-C", at=at, follow_up=at + 60, qualified=True),
        dict(type="answer", lead=lead, at=at + 5, follow_up=at + 300),
        dict(type="order", order="sim-" + "O" * 36, source="sim-A", lead="sim-L1",
             at=at, eligible=True, amount_cents=99_999_999, rate_bps=10000),
    ])
    row = view.locator("article").filter(has_text=lead)
    expect(row).to_contain_text("等待客户回应 · 执行端负责 · 复查")
    expect(view).to_contain_text("待跟进 1")
    expect(view.locator(".ref-funds").first).to_contain_text("预计¥1,000,107.99")
    assert page.locator("#sheet").evaluate("s=>s.scrollWidth<=s.clientWidth")
    result = merge([dict(type="decline", lead=lead, at=at + 500, proof="sim-no-sale")])
    expect(row).to_contain_text("已确认未成交")
    expect(row).to_contain_text("sim-no-sale")
    expect(view).to_contain_text("待跟进 0 · 已处理 2")
    page.set_viewport_size({"width": 1280, "height": 844})
    return result


def run(host, page):
    errors = []
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.set_default_timeout(8000)
    page.goto(host.server + "/#erp")
    page.locator("#login input").fill(host.keys["owner"])
    page.locator("#login button").click()
    enter = page.locator('[data-erp="referrals"]')
    enter.click()
    view = page.locator("#referrals")
    expect(view).to_contain_text("暂无演练记录")
    with page.expect_download() as download:
        view.locator("[data-download]").click()
    sample = download.value.path()
    data = json.loads(sample.read_text(encoding="utf-8"))
    assert data["simulation"] is True
    assert not host.call("/referrals")["orders"]
    with page.expect_response("**/api/referrals/import") as response:
        view.locator("[data-example]").click()
    assert response.value.request.post_data_json == data
    result = response.value.json()
    assert result["totals"]["net_cents"] == 10000
    expect(view.locator(".ref-funds").first).to_contain_text("净佣金¥100")
    for order, values in [
        ("sim-O1", ["sim-A", "已到账", "核销单", "到账凭证", "净佣金¥100"]),
        ("sim-O2", ["sim-B", "已全额退款", "退款凭证", "预计¥0"]),
        ("sim-O3", ["来源待核", "已到账¥0"]),
        ("sim-T1", ["厂商确认", "已回访", "回访凭证"]),
    ]:
        row = view.locator("article").filter(has_text=order).first
        for value in values:
            expect(row).to_contain_text(value)
    expect(view).to_contain_text("已处理 1")
    expect(view.get_by_text("已关联厂商订单", exact=False)).to_have_count(2)
    for width in (320, 390, 1280):
        page.set_viewport_size({"width": width, "height": 844})
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth"), width
        assert page.locator("#sheet").evaluate("s=>s.scrollWidth<=s.clientWidth"), width

    # Fail closed for non-simulation input and round trip the real download.
    view.locator("summary").click()
    upload = view.locator('input[type="file"]')
    sent = []
    page.on("request", lambda r: sent.append(r) if r.url.endswith("/referrals/import") else None)
    for raw, error in [
        (b"x" * 65537, "64 KiB"),
        (b'{"simulation":true,"as_of":1,"events":[{"type":"answer","message":"private"}]}', "仅支持模拟对账单"),
    ]:
        upload.set_input_files({"name": "invalid.json", "mimeType": "application/json", "buffer": raw})
        view.locator("[data-merge]").click()
        expect(page.locator("#sheet .error")).to_contain_text(error)
    assert not sent
    upload.set_input_files(sample)
    with page.expect_response("**/api/referrals/import") as replay:
        view.locator("[data-merge]").click()
    assert replay.value.json() == result == host.call("/referrals")
    result = check_waiting(page, view, data["as_of"])
    page.locator('#sheet [data-action="close"]').click()
    # The owner may close the dialog or log out while its GET is pending.
    # Delay the real response until the login screen has replaced that view.
    held = []
    page.route("**/api/referrals", lambda route: held.append(route))
    with page.expect_request("**/api/referrals"):
        enter.click()
    page.locator('#sheet [data-action="close"]').click()
    page.locator('aside [data-action="logout"]').click()
    expect(page.locator("#login")).to_be_visible()
    with page.expect_response("**/api/referrals") as late:
        held.pop().continue_()
    assert late.value.json() == result
    expect(page.locator("#login")).to_be_visible()
    expect(page.locator("#sheet")).to_be_empty()
    assert page.evaluate("sessionStorage.length") == 0
    assert not host.call("/state")["erp"]["orders"]
    assert not host.posts and not host.prompts and not errors, errors
    print("Referral rehearsal passed: sample, payment, refund, unknown source, support, file replay, 3 widths.")


if __name__ == "__main__":
    case = fleet.Fleet()
    try:
        case.setUp()
        with sync_playwright() as pw:
            browser = pw.chromium.launch(executable_path=shutil.which("chromium"))
            try:
                run(case, browser.new_page(locale="zh-CN", viewport={"width": 390, "height": 844}))
            finally:
                browser.close()
    finally:
        case.doCleanups()
