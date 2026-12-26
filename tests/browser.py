"""Optional UI smoke test. Install Playwright for Python and its Chromium runtime."""
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import tempfile

from playwright.sync_api import sync_playwright


def run(page, url, token):
    failures = []
    page.on("pageerror", lambda e: failures.append(str(e)))
    page.set_default_timeout(8000)

    def click(name):
        page.locator(f'[data-action="{name}"]:visible').first.click()

    def capture(name):
        if "QCO_TEST_IMAGES" in os.environ:
            dest = Path(os.environ["QCO_TEST_IMAGES"])
            dest.mkdir(parents=True, exist_ok=True)
            page.screenshot(path=dest / (name + ".png"))

    def visit(route):
        page.goto(url + "/#" + route)
        page.wait_for_function("() => location.hash === '#' + document.querySelector('a[aria-current=page]').hash.slice(1)")
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth"), (route, page.viewport_size)

    page.goto(url)
    page.locator("#login input").fill(token)
    page.locator("#login button").click()
    page.locator('[data-action=demo]').wait_for()
    page.wait_for_load_state('load')
    page.wait_for_function("() => document.querySelector('.orbit')?.naturalWidth>0")
    capture("start")
    click("demo")
    page.get_by_text("目前无需你处理", exact=True).wait_for()
    page.wait_for_timeout(500)
    capture("home")
    for width in (320, 390, 768, 1280):
        page.set_viewport_size({"width": width, "height": 850})
        for route in ("agent", "desk", "erp", "media", "rules", "history", "sales", "devices", "home"):
            visit(route)
            if width in (390, 1280) and route in ("home", "media", "agent"):
                capture(route + "-" + str(width))
    visit("media")
    assert page.locator(".mediaCard").count() == 7
    with page.expect_download() as download:
        click("export")
    result = download.value.path().read_text(encoding="utf-8-sig")
    assert all(p in result for p in ("小红书", "抖音", "微博", "亚马逊", "拼多多"))
    visit("sales")
    click("confirm")
    page.locator("#order button[type=submit]").click()
    click("collect")
    page.locator('#order input[name=amount]').fill("84000")
    page.locator("#order button[type=submit]").click()
    page.get_by_text("¥196,000", exact=True).wait_for()
    page.reload()
    page.get_by_text("¥196,000", exact=True).wait_for()
    click("pause")
    page.get_by_text("恢复全部", exact=True).first.wait_for()
    click("pause")
    page.get_by_text("暂停全部", exact=True).first.wait_for()
    visit("desk")
    with page.expect_download() as download:
        click("daily")
    report = download.value.path().read_text(encoding="utf-8-sig")
    assert "经营日报" in report and "196,000" in report
    assert not failures, failures
    print("Browser: owner login, four widths, nine pages, export, order, receipt and pause OK")


if __name__ == "__main__":
    binary = Path(__file__).resolve().parents[1] / "target/debug" / ("qcopc.exe" if os.name=="nt" else "qcopc")
    with tempfile.TemporaryDirectory() as data:
        token = secrets.token_hex(32)
        env = {k:v for k,v in os.environ.items() if not k.startswith("QCO_")}
        env.update(QCO_DATA_DIR=data, QCO_TOKEN=token, QCO_BIND="127.0.0.1:0")
        proc = subprocess.Popen([binary], stdout=subprocess.PIPE, env=env, text=True)
        try:
            url = proc.stdout.readline().strip().split()[-1]
            assert url.startswith("http://127.0.0.1:")
            with sync_playwright() as pw:
                browser = pw.chromium.launch(executable_path=shutil.which("chromium"))
                run(browser.new_page(viewport={"width":1440,"height":900}, locale="zh-CN"),url,token)
                browser.close()
        finally:
            proc.terminate()
            proc.wait(timeout=10)
