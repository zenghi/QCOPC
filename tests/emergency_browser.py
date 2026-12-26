"""Mobile owner emergency controls. Playwright intercepts every request locally."""
from pathlib import Path
import secrets
import shutil

from playwright.sync_api import expect, sync_playwright


WEB = Path(__file__).resolve().parents[1] / "web"
ORIGIN = "http://127.0.0.1:3900"
ERRORS = {
    402: "企业订阅未生效或已到期，请联系管理员",
    507: "企业数据响应超过网关 32 MiB 上限。请先核对上次操作结果，避免重复提交，并联系管理员归档历史数据。仍可使用紧急暂停。",
}


def run(page, status):
    token = secrets.token_hex(32)
    errors, requests = [], []
    restricted = True

    def gateway(route):
        req = route.request
        if not req.url.startswith(ORIGIN + "/"):
            errors.append("Unexpected nonlocal request")
            return route.abort()
        path = req.url[len(ORIGIN):]
        if not path.startswith("/api/"):
            file = WEB / ("index.html" if path == "/" else path[1:])
            if file.parent == WEB and file.is_file():
                return route.fulfill(path=file)
            return route.fulfill(status=404)
        if req.headers.get("authorization") != "Bearer " + token:
            return route.fulfill(status=401, json={"error": "请登录"})
        if path == "/api/state" and req.method == "GET":
            if restricted:
                return route.fulfill(status=status, json={"error": ERRORS[status]})
            return route.fulfill(json={"paused": True, "jobs": [], "events": [], "goals": [],
                                       "assignments": [], "fleet": {"tasks": [], "nodes": []}})
        if path == "/api/emergency-pause" and req.method == "POST":
            requests.append(req.post_data_json)
            if len(requests) == 1:
                return route.fulfill(status=502, json={"error": "主机暂不可用"})
            if len(requests) == 2:
                return route.fulfill(json={"paused": False})
            return route.fulfill(json={"paused": True})
        errors.append("Unexpected business API")
        return route.fulfill(status=404)

    page.set_default_timeout(5000)
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.route("**/*", gateway)
    page.goto(ORIGIN)
    page.locator("#login input").fill(token)
    page.locator("#login button").tap()
    expect(page.get_by_text(ERRORS[status], exact=True)).to_be_visible()
    stop = page.get_by_role("button", name="紧急暂停主机")
    result = page.locator("#stopResult")
    expect(stop).to_be_in_viewport(ratio=1)
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    assert not requests
    stop.tap()
    expect(result).to_have_text("主机暂不可用")
    expect(stop).to_be_enabled()
    stop.tap()
    expect(result).to_contain_text("急停结果不明")
    expect(stop).to_be_enabled()
    stop.tap()
    expect(result).to_have_text("主机已确认暂停新派工。")
    expect(stop).to_be_disabled()
    assert requests == [{}, {}, {}]
    assert token not in page.locator("body").inner_text()
    # Billing restored. Reconnecting must never send a resume request.
    restricted = False
    page.get_by_role("button", name="重新连接").tap()
    expect(page.locator("[data-action=pause]")).to_have_attribute("aria-label", "恢复全部")
    assert not errors, errors
    print(f"Mobile {page.viewport_size['width']}px HTTP {status} emergency pause OK")


if __name__ == "__main__":
    with sync_playwright() as pw:
        browser = pw.chromium.launch(executable_path=shutil.which("chromium"))
        for width, height in ((320, 568), (390, 844)):
            for code in ERRORS:
                page = browser.new_page(viewport={"width": width, "height": height},
                                        locale="zh-CN", is_mobile=True, has_touch=True)
                run(page, code)
                page.close()
        browser.close()
