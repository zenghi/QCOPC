"""Start the packaged QCOPC host and a local-only rendering node."""
import http.client
import json
import os
from pathlib import Path
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
HOST = ROOT / ("qcopc.exe" if os.name == "nt" else "qcopc")
NODE = ROOT / "node" / "qcopc_node.py"
ADDRESS = ("127.0.0.1", 3000)
BIND = "%s:%d" % ADDRESS
URL = "http://" + BIND
DATA = ROOT / "studio-data"
STOP = threading.Event()


def check_port():
    # Avoid opening a live studio's database if the address is already occupied.
    with socket.socket() as probe:
        if os.name == "nt":
            probe.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
        else:
            probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        try:
            probe.bind(ADDRESS)
        except OSError:
            raise RuntimeError("本机 3000 端口不可用。请关闭占用该端口的服务后再启动。") from None


def capabilities():
    try:
        from playwright.sync_api import sync_playwright
        with sync_playwright() as runtime:
            browser = runtime.chromium.launch(executable_path=shutil.which("chromium"), timeout=15000)
            browser.close()
    except Exception:
        raise RuntimeError("无法启动 Chromium。请检查当前 Python 环境的 Playwright 和浏览器，参阅 docs/studio.md。") from None
    ffmpeg = shutil.which("ffmpeg")
    if ffmpeg:
        try:
            codecs = subprocess.check_output([ffmpeg, "-hide_banner", "-encoders"],
                                             stderr=subprocess.DEVNULL, timeout=5)
            if b"libx264" in codecs.split():
                return ["poster", "video"]
        except (OSError, subprocess.SubprocessError):
            pass
    print("未检测到支持 libx264 的 FFmpeg，本次只制作海报。", flush=True)
    return ["poster"]


def launch(command, env, *, stdout=None):
    return subprocess.Popen(
        command, env=env, cwd=ROOT, stdin=subprocess.DEVNULL, stdout=stdout,
        start_new_session=os.name != "nt",
        creationflags=subprocess.CREATE_NEW_PROCESS_GROUP if os.name == "nt" else 0,
    )


def stop(child):
    if child is None:
        return
    try:
        if os.name == "nt":
            if child.poll() is None:
                child.terminate()
        else:
            # Also stop an encoder or browser driver still processing a task.
            os.killpg(child.pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
    try:
        child.wait(timeout=4)
    except subprocess.TimeoutExpired:
        child.kill()
        child.wait()


def check_running(*children):
    if STOP.is_set():
        raise KeyboardInterrupt
    if any(p.poll() is not None for p in children):
        raise RuntimeError("主机或制作节点已退出。请检查端口、运行包、目录权限和可用空间。")


def await_binding(host):
    # Only this particular child can write to this pipe. qcopc prints the
    # bound address *after* acquiring its socket. Never probe a stranger with
    # the owner credential, even if the port was taken after check_port().
    bound = threading.Event()

    def reader():
        with host.stdout as stream:
            if stream.readline().strip() == ("QCOPC · " + URL).encode():
                bound.set()
            for _ in stream:
                pass

    threading.Thread(target=reader, daemon=True).start()
    deadline = time.monotonic() + 15
    while not bound.wait(.05):
        check_running(host)
        if time.monotonic() >= deadline:
            raise RuntimeError("主机未确认监听本机地址，已取消启动。")
    check_running(host)


def state(owner=None):
    # Direct loopback only. No redirects, environment proxies or query secrets.
    con = http.client.HTTPConnection(*ADDRESS, timeout=5)
    try:
        headers = {"Authorization": "Bearer " + owner} if owner else {}
        con.request("GET", "/api/state", headers=headers)
        response = con.getresponse()
        if response.status != (200 if owner else 401):
            raise RuntimeError("本机服务身份验证异常。")
        return json.loads(response.read()) if owner else None
    finally:
        con.close()


def studio_node(owner, caps):
    info = state(owner)
    nodes = info["fleet"]["nodes"]
    if (info["publishable"] or info["models"] or len(nodes) != 1 or
            nodes[0]["name"] != "studio" or sorted(nodes[0]["capabilities"]) != caps):
        raise RuntimeError("本机服务的工具或发布配置不符合离线模式。")
    return nodes[0]


def run():
    if sys.version_info < (3, 10):
        raise RuntimeError("需要 Python 3.10 或更新版本。")
    if not all(p.is_file() for p in (HOST, NODE, NODE.with_name("studio.html"))):
        raise RuntimeError("缺少主机或制作节点文件。请解压完整运行包，保留 node 目录。")
    # Scrub before *any* subprocess, including the Chromium and FFmpeg checks.
    for name in list(os.environ):
        if name.upper().startswith("QCO_"):
            del os.environ[name]
    check_port()
    caps = capabilities()
    if STOP.is_set():
        return
    owner = secrets.token_urlsafe(32)
    token = secrets.token_urlsafe(32)
    nodes = [{"name": "studio", "key_env": "QCO_NODE_KEY_STUDIO", "capabilities": caps}]
    host = worker = None
    try:
        host = launch([HOST], dict(os.environ, QCO_BIND=BIND, QCO_DATA_DIR=str(DATA),
                                  QCO_TOKEN=owner, QCO_NODES=json.dumps(nodes),
                                  QCO_NODE_KEY_STUDIO=token), stdout=subprocess.PIPE)
        await_binding(host)
        state()  # Anonymous requests must be rejected.
        check_running(host)
        studio_node(owner, caps)
        worker = launch([sys.executable, NODE], dict(os.environ, QCO_SERVER=URL,
                        QCO_NODE_TOKEN=token, QCO_CAPS=",".join(caps)))
        deadline = time.monotonic() + 15
        while True:
            check_running(host, worker)
            node = studio_node(owner, caps)
            if node["online"] and sorted(node["active_caps"]) == caps:
                break
            if time.monotonic() >= deadline:
                raise RuntimeError("制作节点未能连接到主机。请检查 Python 环境。")
            STOP.wait(.15)
        check_running(host, worker)
        print(f"本机工作台 {URL}  主机 PID {host.pid}  节点 PID {worker.pid}")
        print("按 Ctrl+C 结束本次运行。请勿分享或保存以下临时令牌。")
        print("老板登录令牌", owner, flush=True)
        while not STOP.wait(.3):
            check_running(host, worker)
    finally:
        try:
            stop(worker)
        finally:
            stop(host)


if __name__ == "__main__":
    for sig in (signal.SIGINT, signal.SIGTERM, getattr(signal, "SIGBREAK", signal.SIGINT)):
        signal.signal(sig, lambda *_: STOP.set())
    try:
        run()
    except KeyboardInterrupt:
        pass
    except RuntimeError as exc:
        print(exc, file=sys.stderr)
        sys.exit(1)
    except (OSError, ValueError, KeyError, TypeError, http.client.HTTPException):
        print("启动失败，请检查本机服务、运行包版本和目录权限。", file=sys.stderr)
        sys.exit(1)
