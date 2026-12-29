"""Real owner UI, coordinator and production workers on an isolated loopback network.

Build qcopc, install Playwright/Chromium and run python3 tests/fleet_browser.py.
Set QCO_TEST_IMAGES to keep screenshots of the desktop and phone layouts.
"""
from datetime import datetime, timedelta, timezone
import os
from pathlib import Path
import shutil
import sys

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import fleet


PRODUCT = "青屿便携音箱"
TITLE = "新品宣发与海报制作"


def run(case, page):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.set_default_timeout(10_000)
    page.on("dialog", lambda dialog: dialog.accept() if dialog.type == "confirm" else dialog.dismiss())

    def capture(name):
        folder = os.environ.get("QCO_TEST_IMAGES")
        if folder:
            # Let transient confirmation messages disappear before capture.
            expect(page.locator("#toast")).to_have_text("", timeout=7000)
            output = Path(folder)
            output.mkdir(parents=True, exist_ok=True)
            page.screenshot(path=output / f"fleet-{name}.png", animations="disabled")

    def click(action):
        page.locator(f'[data-action="{action}"]:visible').first.click()

    def visit(route):
        page.goto(f"{case.server}/#{route}")
        page.locator(f'a[aria-current="page"][href="#{route}"]').first.wait_for(state="attached")
        page.locator(".fleetRow").first.wait_for()
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth"), (
            route, page.viewport_size
        )
        assert page.locator(".fleetRow, .fleetNode").evaluate_all(
            "rows => rows.every(e => e.getBoundingClientRect().right <= innerWidth + 1)"
        ), (route, page.viewport_size)

    def inspect_preview():
        click("previewAsset")
        image = page.locator(".fleetPreview img")
        image.wait_for()
        image.evaluate("img => img.decode()")
        assert image.evaluate("img => [img.naturalWidth, img.naturalHeight]") == [720, 1280]
        assert page.locator("#sheet").evaluate("el => el.scrollWidth <= el.clientWidth")
        # Verify that the worker used the uploaded fixture, not the fallback
        # artwork. Its center pixel in fleet.png() is exactly #003480.
        pixel = image.evaluate("""img => {
            const canvas = document.createElement('canvas');
            const ctx = canvas.getContext('2d');
            ctx.drawImage(img, 360, 418, 1, 1, 0, 0, 1, 1);
            return Array.from(ctx.getImageData(0, 0, 1, 1).data);
        }""")
        assert pixel == [0, 52, 128, 255], pixel

    page.goto(case.server)
    page.locator("#login input").fill(case.keys["owner"])
    page.locator("#login button").click()
    click("new")
    form = page.locator("#create")
    for key, value in {
        "title": TITLE, "product": PRODUCT, "audience": "日常通勤人群",
        "selling_points": "轻便机身，双声道立体声", "price": "399",
        "cost": "120", "stock": "100",
    }.items():
        form.locator(f'[name="{key}"]').fill(value)
    for option in form.locator('[name="platforms"]').all():
        option.set_checked(option.get_attribute("value") == "小红书")
    # Only smart selections can drop an incompatible asset. The publication
    # checkbox never grants a channel that the server hasn't authorized.
    form.locator('[data-action="smartTools"]').click()
    expect(form.locator('[name="node_copy"]')).to_be_checked()
    expect(form.locator('[name="creative"]')).to_have_value("poster")
    form.locator('[name="auto_publish"]').check()
    expect(form.locator('[name="creative"]')).to_have_value("")
    form.locator('[name="auto_publish"]').uncheck()
    form.locator('[name="creative"]').select_option("poster")
    upload = form.locator('[name="source"]')
    expect(upload).to_be_visible()
    upload.set_input_files({"name": "fixture.png", "mimeType": "image/png", "buffer": fleet.png()})
    form.locator('[name="auto_publish"]').check()
    expect(form.locator('[name="creative"]')).to_have_value("poster")
    form.locator('[name="auto_publish"]').uncheck()
    expect(form.locator('[name="auto_publish"]')).not_to_be_checked()
    with page.expect_response(case.server + "/api/fleet/upload") as uploaded, \
            page.expect_response(case.server + "/api/goals") as created:
        form.locator('[type="submit"]').click()
    assert uploaded.value.ok and created.value.ok, (uploaded.value.status, created.value.status)
    source = uploaded.value.json()["id"]
    goal, = created.value.json()["goals"]
    assert goal["node_copy"] and goal["creative"] == "poster" and goal["source_id"] == source
    assert not goal["auto_publish"]
    expect(page.locator("#sheet")).not_to_be_visible()

    state = case.wait(lambda s: len(s["fleet"]["tasks"]) == 2 and
                      all(t["state"] == "done" for t in s["fleet"]["tasks"]) and
                      any(j["kind"] == "content" and j["status"] == "ready" for j in s["jobs"]), 60)
    tasks = {t["cap"]: t for t in state["fleet"]["tasks"]}
    assert tasks["copy"]["node"] == "a" and tasks["poster"]["node"] == "studio"
    assert len(case.prompts) == 1 and case.images == 0 and not case.posts
    assert not {"cost_cents", "source_id", "source_base64"} & case.prompts[0].keys()

    visit("agent")
    expect(page.locator(".fleetRow")).to_have_count(2)
    expect(page.locator(".fleetRow .stamp")).to_have_text(["已交付", "已交付"])
    capture("tasks")
    visit("media")
    page.locator(".mediaCard").click()
    expect(page.locator("#draft textarea[name=body]")).to_have_value(case.prompts[0]["draft"]["body"])
    click("close")
    inspect_preview()
    capture("preview")
    with page.expect_download() as download:
        page.locator("#sheet a[download]").click()
    asset = tasks["poster"]
    result = download.value
    assert result.suggested_filename.endswith(".png")
    saved = result.path().read_bytes()
    assert len(saved) == asset["size"]
    assert saved == case.call("/fleet/assets/" + asset["id"])
    if page.locator("#sheet").is_visible():
        click("close")

    visit("devices")
    studio = page.locator(".fleetNode").filter(has=page.get_by_text("studio", exact=True))
    capture("nodes")
    studio.locator('[data-action="disableNode"]').click()
    expect(studio.get_by_text("已停用", exact=True)).to_be_visible()
    assert next(n for n in case.call("/state")["fleet"]["nodes"] if n["name"] == "studio")["score"]["disabled"]
    studio.locator('[data-action="enableNode"]').click()
    expect(studio.locator('[data-action="disableNode"]')).to_be_visible()
    assert not next(n for n in case.call("/state")["fleet"]["nodes"] if n["name"] == "studio")["score"]["disabled"]

    for width in (320, 390, 768):
        page.set_viewport_size({"width": width, "height": 850})
        for route in ("agent", "devices", "media"):
            visit(route)
            if width == 390:
                capture("phone-" + route)
        inspect_preview()
        if width == 390:
            capture("phone-preview")
        click("close")

    assert not errors, errors
    assert not case.posts and not case.leak
    print("Fleet browser passed: PNG upload, copy and poster workers, preview, download, "
          "node suspension and resumption, desktop and mobile layouts.")


def check_tool_recovery(case, page):
    # The real renderer has stopped. Simulate a video encoder outage with
    # the same node credential, without requiring FFmpeg on the test machine.
    case.regs["studio"] = ["poster", "video"]
    case.call("/goals", fleet.smoke.plan(platforms=["微博"], creative="video"))
    for _ in range(2):
        task = case.claim("studio")
        assert task["capability"] == "video"
        case.call("/node/finish", {"id": task["id"], "lease": task["lease"], "failed": True}, "studio")

    # A fast phone clock must not appear to end a server-side cooldown early.
    page.clock.set_fixed_time(datetime.now(timezone.utc) + timedelta(minutes=5))
    page.goto(case.server + "/#devices")
    studio = page.locator(".fleetNode").filter(has=page.get_by_text("studio", exact=True))
    recover = studio.get_by_role("button", name="恢复竖屏短片")
    for width in (1440, 390, 320):
        page.set_viewport_size({"width": width, "height": 850})
        expect(studio.get_by_text("部分停派", exact=True)).to_be_visible()
        expect(studio.get_by_text("商品海报", exact=True)).to_be_visible()
        expect(studio.get_by_text("竖屏短片 · 冷却中", exact=True)).to_be_visible()
        expect(recover).to_be_visible()
        assert studio.evaluate("el => el.scrollWidth <= el.clientWidth")
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")

    studio.locator('[data-action="disableNode"]').click()
    expect(studio.get_by_text("已停用", exact=True)).to_be_visible()
    expect(recover).to_have_count(0)
    studio.locator('[data-action="enableNode"]').click()
    expect(recover).to_be_visible()
    with page.expect_response(case.server + "/api/fleet/nodes/studio") as response:
        recover.click()
    assert response.value.ok
    assert response.value.request.post_data_json == {"enabled": True, "capability": "video"}
    expect(studio.get_by_text("可接单", exact=True)).to_be_visible()
    expect(recover).to_have_count(0)
    tools = next(n for n in case.call("/state")["fleet"]["nodes"] if n["name"] == "studio")["score"]["tools"]
    assert tools["poster"]["accepted"] == 1
    assert tools["video"]["cooldown"] == 0 and tools["video"]["failed"] == 2
    assert not case.posts and not case.leak
    print("Tool recovery passed: mixed capability health, machine isolation and mobile recovery.")


def check_pairing(case, page):
    page.goto(case.server + "/#devices")
    page.set_viewport_size({"width": 320, "height": 850})
    sheet = page.locator("#sheet")
    code = sheet.locator("#fleetCode")
    invite = page.locator('[data-action="inviteNode"]')
    form = sheet.locator("#inviteNode")
    name = "工作室-2"
    invite.click()
    expect(form.locator(".warning")).to_contain_text("HTTPS")
    assert sheet.evaluate("el => el.scrollWidth <= el.clientWidth")
    form.locator('[name="name"]').fill(name)
    form.locator('[name="daily_limit"]').fill("6")
    for item in form.locator('[name="capabilities"]').all():
        item.set_checked(item.get_attribute("value") == "copy")
    with page.expect_response(case.server + "/api/fleet/invite") as response:
        form.locator('[type="submit"]').click()
    assert response.value.ok
    assert response.value.request.post_data_json == {
        "name": name, "capabilities": ["copy"], "daily_limit": 6
    }
    case.keys["invite"] = response.value.json()["code"]
    assert code.input_value() == case.server + "#" + case.keys["invite"]
    assert sheet.evaluate("el => el.scrollWidth <= el.clientWidth")
    assert page.evaluate("""() => ![location.href, JSON.stringify(sessionStorage),
        JSON.stringify(localStorage)].some(v => v.includes('qci_'))""")
    # Dismissal clears the secret, but the code can still be redeemed once.
    sheet.locator('[data-action="close"]').first.click()
    expect(code).to_have_count(0)
    joined = case.call("/node/join", {}, "invite")
    case.keys[name] = joined["token"]
    label = "Ollama · " + "Q" * 69
    case.call("/node/claim", {"capabilities": ["copy"], "tools": {"copy": label},
                              "standby_models": ["LM Studio · Backup"]}, name)
    card = page.locator(".fleetNode").filter(has_text=name)
    expect(card).to_contain_text(label)
    expect(card).to_contain_text("LM Studio · Backup")
    expect(card).to_contain_text("0 / 6")
    expect(page.locator('.fleetNode').filter(has=page.get_by_text("studio", exact=True)).locator(
        '[data-action="revokeNode"]')).to_have_count(0)
    for width in (320, 390, 1440):
        page.set_viewport_size({"width": width, "height": 850})
        assert card.evaluate("el => el.scrollWidth <= el.clientWidth")
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    card.locator('[data-action="revokeNode"]').click()
    expect(card).to_have_count(0)
    case.call("/node/claim", {"capabilities": ["copy"]}, name, 401)
    print("Pairing passed: mobile invitation, tools, model names, credential dismissal and revocation.")


def check_repeat_campaign(case, page):
    page.set_viewport_size({"width": 320, "height": 820})
    studio = page.locator(".fleetNode").filter(has=page.get_by_text("studio", exact=True))
    studio.locator('[data-action="disableNode"]').click()
    expect(studio.get_by_text("已停用", exact=True)).to_be_visible()
    page.locator('[data-action="new"]:visible').first.click()
    form = page.locator("#create")
    old = next(g for g in case.call("/state")["goals"] if g["title"] == TITLE)
    form.locator(".campaignReuse select").select_option(old["id"])
    form.locator('[data-action="reuseCampaign"]').click()
    expect(form.locator(".campaignReview")).to_contain_text(PRODUCT)
    expect(form.locator('[name="node_copy"]')).to_be_checked()
    expect(form.locator('[name="creative"]')).to_have_value("")
    expect(form.locator('[name="auto_publish"]')).not_to_be_checked()
    brief = "向通勤人群介绍轻便机身"
    form.locator('[name="campaign_brief"]').fill(brief)
    assert page.locator("#sheet").evaluate("el => el.scrollWidth <= el.clientWidth")
    with page.expect_response(case.server + "/api/goals") as response:
        form.locator('[type="submit"]').click()
    assert response.value.ok
    goal = response.value.json()["goals"][0]
    assert goal["title"] == goal["campaign_brief"] == brief
    assert goal["product"] == PRODUCT and goal["platforms"] == ["小红书"]
    assert not goal["auto_publish"] and not goal["source_id"] and not goal["qty"]
    case.wait(lambda s: any(t["goal"] == goal["id"] and t["state"] == "done" for t in s["fleet"]["tasks"]))
    assert case.prompts[-1]["campaign_brief"] == brief
    assert not case.posts and not case.leak
    print("Repeat campaign passed: mobile brief, automatic eligible tools, no old image or publish grant.")


def check_daily_download(case, page):
    # Feed the same anonymous fixture to every poll. Only the snapshot is
    # mocked: exercise the embedded UI and read back the actual download.
    state = case.call("/state")
    state.update(goals=[fleet.smoke.plan(id="g1", title="春季上新"),
                        fleet.smoke.plan(id="g2", title="夏季预告")], events=[])
    page.route("**/api/state", lambda route: route.fulfill(json=state))
    page.set_viewport_size({"width": 390, "height": 844})
    entries = {
        "poster-1": ["春季上新", "商品海报", "待处理", "图片校验失败"],
        "copy-2": ["夏季预告", "AI 文案", "微博", "等候节点", "尚无可用设备"],
        "stock-1": ["春季上新", "库存核对", "可用库存不足"],
        "work-2": ["调研", "整理反馈", "缺少资料"],
    }
    for scenario, expected in [
        ("blocked", ["poster-1"]), ("waiting", ["copy-2"]),
        ("mixed", list(entries)), ("resolved", []),
    ]:
        state["jobs"] = [
            dict(id="stock-1", goal_id="g1", kind="inventory", detail="可用库存不足",
                 status="blocked" if "stock-1" in expected else "done"),
            dict(id="post-2", goal_id="g2", kind="content", platform="微博", status="ready"),
        ]
        state["assignments"] = [
            dict(id="work-2", title="整理反馈", kind="调研", detail="缺少资料",
                 stage="blocked" if "work-2" in expected else "done")
        ]
        state["fleet"]["tasks"] = [
            dict(id="poster-1", goal="g1", cap="poster", detail="图片校验失败",
                 state="blocked" if "poster-1" in expected else "done"),
            dict(id="copy-2", goal="g2", cap="copy", job="post-2", detail="尚无可用设备",
                 state="queued" if "copy-2" in expected else "fallback", waiting="copy-2" in expected),
        ]
        page.goto(f"{case.server}/?case={scenario}#home")
        expect(page.locator(".hero .metrics > div").last).to_have_text(f"待处理{len(expected)}项")
        alerts = page.locator('[data-action="alerts"]')
        if expected:
            alerts.click()
            rows = page.locator('#sheet .jobrow, #sheet [data-action="work"], #sheet .fleetRow')
            expect(rows).to_have_count(len(expected))
            for key in expected:
                row = page.locator(f'#sheet [data-id="{key}"]').first
                for part in entries[key]:
                    expect(row).to_contain_text(part)
            page.locator('#sheet [data-action="close"]').click()
        else:
            expect(alerts).to_have_count(0)
        page.goto(case.server + "/#desk")
        with page.expect_download() as download:
            page.locator('[data-action="daily"]').click()
        text = download.value.path().read_text(encoding="utf-8-sig")
        issues = text.split("\n待处理事项\n", 1)[1].split("\n\n今日经营记录", 1)[0].splitlines()
        wanted = [" · ".join(entries[key]) + f" [{key}]" for key in expected]
        assert sorted(issues) == sorted(wanted or ["无"]), (scenario, issues)
    print("Daily downloads matched dashboard and exception list: 1, 1, 4, 0.")


def main():
    case = fleet.Fleet()
    try:
        case.setUp()
        # Only poster capability is needed here, so FFmpeg is optional.
        case.regs["studio"] = ["poster"]
        case.worker("a")
        studio_worker = case.worker("studio")
        case.wait(lambda s: {"a", "studio"} <= {
            n["name"] for n in s["fleet"]["nodes"] if n["online"]
        })
        with sync_playwright() as pw:
            browser = pw.chromium.launch(executable_path=shutil.which("chromium"))
            try:
                page = browser.new_page(viewport={"width": 1440, "height": 950}, locale="zh-CN")
                run(case, page)
                check_pairing(case, page)
                fleet.stop(studio_worker)
                check_tool_recovery(case, page)
                check_repeat_campaign(case, page)
                check_daily_download(case, page)
            finally:
                browser.close()
    finally:
        case.doCleanups()


if __name__ == "__main__":
    main()
