"""Enrollment and tool discovery tests. All requests terminate on a loopback fixture."""
import http.client
import io
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import secrets
import ssl
import stat
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "node"))
import qcopc_node as node


class Service(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, data, status=200):
        body = json.dumps(data).encode()
        self.send_response(status)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        test = self.server.test
        test.requests.append((self.path, self.headers.get("Authorization"), None))
        self.reply(test.catalog.get(self.path, {}))

    def do_POST(self):
        test = self.server.test
        raw = self.rfile.read(int(self.headers["Content-Length"]))
        body = json.loads(raw)
        auth = self.headers.get("Authorization")
        test.requests.append((self.path, auth, body))
        if self.path == "/api/node/join" and auth == "Bearer " + test.code:
            return self.reply(dict(name="A", token=test.token, capabilities=["copy"]))
        if self.path == "/api/node/claim" and auth == "Bearer " + test.token:
            return self.reply(dict(task=test.work))
        if self.path == "/v1/chat/completions":
            response = dict(message=dict(content=json.dumps(test.work["draft"])))
            return self.reply(dict(choices=[response]))
        if self.path == "/api/node/finish":
            test.deliveries.append(raw)
            if test.faults:
                fault = test.faults.pop(0)
                if fault == "drop":
                    self.close_connection = True
                    return
                if fault == "partial":
                    self.send_response(200)
                    self.send_header("Content-Length", "12")
                    self.end_headers()
                    self.wfile.write(b'{"ok":tr')
                    self.close_connection = True
                    return
                if fault == "retry-later":
                    self.send_response(503)
                    self.send_header("Retry-After", "60")
                    self.end_headers()
                    return
                return self.reply({}, fault)
        if self.path in ("/api/node/heartbeat", "/api/node/finish"):
            return self.reply(dict(ok=True))
        self.reply({}, 401)


class Node(unittest.TestCase):
    def setUp(self):
        self.code = "qci_" + secrets.token_hex(32)
        self.token = "qcn_" + secrets.token_hex(32)
        self.api_key = secrets.token_hex(32)
        self.catalog, self.requests, self.work = {}, [], None
        self.deliveries, self.faults = [], []
        fixture = ThreadingHTTPServer(("127.0.0.1", 0), Service)
        fixture.test = self
        threading.Thread(target=fixture.serve_forever, args=(.05,), daemon=True).start()
        self.addCleanup(fixture.server_close)
        self.addCleanup(fixture.shutdown)
        self.port = fixture.server_port
        self.url = f"http://127.0.0.1:{self.port}"
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.profile = Path(tmp.name, "agent", "node.json")
        self.env = {k: v for k, v in os.environ.items() if not k.startswith("QCO_")}
        self.env.update(QCO_NODE_PROFILE=str(self.profile), QCO_TEXT_KEY=self.api_key)
        env = patch.dict(os.environ, self.env, clear=True)
        env.start()
        self.addCleanup(env.stop)

    def cli(self, *args, code=0, text=""):
        run = subprocess.run([sys.executable, "-B", node.__file__, *args], input=text,
                             capture_output=True, encoding="utf-8", env=self.env, timeout=12)
        for secret in (self.code, self.token, self.api_key, self.url):
            self.assertNotIn(secret, run.stdout + run.stderr)
        self.assertEqual(run.returncode, code, run.stdout + run.stderr)
        return run.stdout

    def test_pair_once_resume_and_minimum_grant(self):
        self.env.update(QCO_TEXT_URL=self.url + "/text", QCO_TEXT_MODEL="demo",
                        QCO_IMAGE_URL=self.url + "/image", QCO_IMAGE_MODEL="studio")
        invite = self.url + "#" + self.code
        self.cli("--start", "--once", text=invite)
        profile = json.loads(self.profile.read_text())
        self.assertEqual(profile, dict(server=self.url, token=self.token, capabilities=["copy"]))
        if os.name != "nt":
            self.assertEqual(stat.S_IMODE(self.profile.stat().st_mode), 0o600)
        self.cli("--once")
        self.cli("--join", "--once", text=invite, code=2)
        self.assertEqual(self.requests[0], ("/api/node/join", "Bearer " + self.code, {}))
        claim = dict(capabilities=["copy"], tools={"copy": "Chat Completions · demo"}, heartbeat=True)
        self.assertEqual(self.requests[1:], [("/api/node/claim", "Bearer " + self.token, claim)] * 2)
        self.token = "qcn_" + secrets.token_hex(32)
        run = self.cli("--start", code=2)
        self.assertIn("节点身份已失效", run)
        self.assertNotIn(profile["token"], run)
        if os.name != "nt":
            self.profile.chmod(0o644)
            self.cli("--start", "--once", code=2)
            self.assertEqual(len(self.requests), 4)

    def test_reject_unsafe_or_failed_invites_without_saving(self):
        for root in ("http://example.invalid", self.url + "/path", self.url + "?a=3",
                     self.url.replace("://", "://user@")):
            self.cli("--join", "--once", text=root + "#" + self.code, code=2)
        self.assertFalse(self.requests)
        self.cli("--join", "--once", text=self.url + "#qci_" + "0" * 64, code=2)
        self.assertFalse(self.profile.exists())
        self.assertEqual(len(self.requests), 1)

    def test_discover_only_lists_tools_and_never_redeems_argument(self):
        self.env.update(QCO_CAPS="copy,illustrate", QCO_TEXT_URL=self.url, QCO_TEXT_MODEL="demo",
                        QCO_IMAGE_URL=self.url, QCO_IMAGE_MODEL="image")
        self.assertEqual(json.loads(self.cli("--discover")),
                         {"copy": "Chat Completions · demo", "illustrate": "Images · image"})
        self.cli("--join", self.url + "#" + self.code, code=2)
        self.assertFalse(self.requests)
        self.assertFalse(self.profile.exists())

    def test_local_models_auto_selection_and_secret_boundaries(self):
        # Capture the actual hosts/ports the node would use, but service all
        # requests on an ephemeral fixture. Never contact a developer's tools.
        original = http.client.HTTPConnection
        destinations = []

        def fixture(host, port, **kwargs):
            destinations.append((host, port))
            return original("127.0.0.1", self.port, **kwargs)

        self.catalog["/api/tags"] = dict(models=[
            {"name": "my-embed"}, {"name": "assistant:cloud"}, {"name": "q", "remote_model": "q"},
            {"name": "https://invalid"}, {"name": self.api_key}, {"name": "qwen3:4b"}])
        self.catalog["/v1/models"] = dict(data=[{"id": "publisher/instruct-7b"}])
        self.work = dict(id="task", lease="lease", capability="copy", platform="站点", product="商品",
                         selling_points="特点", audience="受众", price_cents=1200, campaign_brief="春季",
                         draft=dict(title="春季", body="商品介绍", asset="图片", kind="文案"))
        with patch.object(http.client, "HTTPConnection", fixture):
            tools = node.discover({"copy"}, self.token, True)
            self.assertEqual(node.labels(tools), {"copy": "Ollama · qwen3:4b"})
            node.run_once(self.url, self.token, tools)
            del self.catalog["/api/tags"]
            tools = node.discover({"copy"}, self.token, True)
            self.assertEqual(node.labels(tools), {"copy": "LM Studio · publisher/instruct-7b"})
            self.catalog.clear()
            self.assertFalse(node.discover({"copy"}, self.token, True))

        self.assertEqual(destinations, [("127.0.0.1", n) for n in
                                        (11434, 1234, self.port, 11434, self.port, 11434, 1234, 11434, 1234)])
        self.assertNotIn(self.api_key, json.dumps(self.requests))
        for path, auth, _ in self.requests:
            self.assertEqual(auth, "Bearer " + self.token if path.startswith("/api/node/") else None)
        self.assertEqual(self.requests[2][2]["standby_models"], ["LM Studio · publisher/instruct-7b"])
        _, _, payload = self.requests[3]
        self.assertEqual(payload["model"], "qwen3:4b")
        source = json.loads(payload["messages"][1]["content"])
        self.assertEqual(source["campaign_brief"], "春季")
        self.assertNotIn("lease", source)
        self.assertEqual(self.requests[4][2], dict(id="task", lease="lease", draft=self.work["draft"]))

    def test_standby_list_filters_deduplicates_and_survives_catalog_refresh(self):
        os.environ["QCO_CAPS"] = "copy"
        names = ["../private", self.token, "secret-qci_123", "tiny", "tiny", "text-embed"]
        names += [f"alt-{i}" for i in range(9)]
        catalog = {11434: dict(models=[{"name": n} for n in names]),
                   1234: dict(data=[{"id": "writer"}])}
        with patch.object(node, "local_catalog", side_effect=lambda port, path: catalog[port]), \
                patch.object(node, "post") as post, patch.object(sys, "argv", ["node", "--discover"]), \
                patch.object(sys, "stdout", new_callable=io.StringIO) as out:
            self.assertEqual(node.main(), 0)
            post.assert_not_called()
            report = json.loads(out.getvalue())
            self.assertEqual(report["copy"], "Ollama · tiny")
            self.assertEqual(report["standby_models"],
                             ["LM Studio · writer"] + [f"Ollama · alt-{i}" for i in range(4)])
            catalog[1234] = {}
            only_ollama = node.discover({"copy"}, self.token, True)["copy"]
            self.assertEqual(len(only_ollama.standby), 5)
            catalog[1234] = dict(data=[{"id": "writer"}])
            current = node.discover({"copy"}, self.token, True, only_ollama)["copy"]
            self.assertIn("writer", [m.model for m in current.standby])
            catalog[11434]["models"].reverse()
            refreshed = node.discover({"copy"}, self.token, True, current)
            self.assertEqual(refreshed["copy"], current)
            catalog[11434]["models"] = []
            self.assertEqual(node.discover({"copy"}, self.token, True, current)["copy"].model, "writer")

    def test_retry_only_the_finished_result_with_its_original_lease(self):
        self.work = dict(id="task", lease="original", capability="copy", retry_delivery=True,
                         platform="站点", product="商品", selling_points="特点", audience="受众",
                         price_cents=1200, draft=dict(title="春季", body="商品介绍", asset="图片", kind="文案"))
        self.faults = [502, "partial"]
        tools = {"copy": node.Tool("demo", self.url + "/v1/chat/completions", "local")}
        with patch.object(node.time, "sleep") as delay:
            self.assertTrue(node.run_once(self.url, self.token, tools))
        self.assertEqual([path for path, _, _ in self.requests],
                         ["/api/node/claim", "/v1/chat/completions"] + ["/api/node/finish"] * 3)
        self.assertEqual([c.args[0] for c in delay.call_args_list], [0.5, 1.0])
        self.assertEqual(len(set(self.deliveries)), 1)
        self.assertEqual(json.loads(self.deliveries[0]),
                         dict(id="task", lease="original", draft=self.work["draft"]))

    def test_delivery_retry_bound_and_non_retryable_errors(self):
        self.work = dict(id="task", lease="original", capability="video")
        tools = {"video": node.Tool("video")}
        for flag, faults, exception, attempts in [
            (True, ["drop", 503, 504], ValueError, 3),
            (False, [502], ValueError, 1), ("true", [502], ValueError, 1),
            (True, [401], node.Unauthorized, 1), (True, [400], ValueError, 1),
            (True, [403], ValueError, 1), (True, [429], ValueError, 1),
            (True, [200], ValueError, 1), (True, ["retry-later"], ValueError, 1),
        ]:
            self.work["retry_delivery"] = flag
            self.deliveries.clear()
            self.faults = list(faults)
            render = unittest.mock.Mock(return_value={"data_base64": "video"})
            with self.subTest(flag=flag, faults=faults), patch.dict(node.TOOLS, video=render), \
                    patch.object(node.time, "sleep") as delay:
                with self.assertRaises(exception):
                    node.run_once(self.url, self.token, tools)
                render.assert_called_once()
                self.assertEqual(delay.call_count, attempts - 1)
                self.assertEqual(len(self.deliveries), attempts)
                self.assertEqual(len(set(self.deliveries)), 1)

    def test_delivery_requires_ack_before_changing_models(self):
        task = dict(id="task", lease="lease", capability="copy", retry_delivery=True)
        main = node.Tool("a", standby=(node.Tool("b"),))
        for errors, final in [
            ([TimeoutError(), {"ok": True, "accepted": False}], "b"),
            ([OSError()] * 3, "a"), ([ssl.SSLCertVerificationError()], "a"),
        ]:
            tools = {"copy": main}
            generate = unittest.mock.Mock(side_effect=ValueError("failed"))
            with patch.object(node, "post", side_effect=[{"task": task}, *errors]) as send, \
                    patch.object(node.time, "sleep"), patch.dict(node.TOOLS, copy=generate):
                if final == "a":
                    with self.assertRaises(OSError):
                        node.run_once(self.url, self.token, tools)
                else:
                    node.run_once(self.url, self.token, tools)
                self.assertEqual(send.call_count, 1 + len(errors))
                self.assertEqual(tools["copy"].label, final)
                generate.assert_called_once()
                for request in send.call_args_list[1:]:
                    self.assertEqual(request.args[2], dict(id="task", lease="lease", failed=True))

    def test_rotate_after_acknowledged_failure_only_on_next_lease(self):
        catalog = {11434: dict(models=[{"name": "a"}, {"name": "c"}]),
                   1234: dict(data=[{"id": "b"}])}
        leases, calls, claims = [], [], []

        def send(url, key, payload, *args, **kwargs):
            if url.endswith("/claim"):
                claims.append(payload)
                return {"task": dict(id="task", lease=str(len(claims)), capability="copy")}
            self.assertTrue(url.endswith("/finish"))
            leases.append(payload["lease"])
            if len(leases) == 1:
                raise OSError("lost response")
            if len(leases) == 2:
                self.assertTrue(payload["failed"])
                return {"ok": True}
            return {"ok": True, "accepted": len(leases) != 3}

        def generate(task, tool):
            calls.append((task["lease"], tool.model))
            if len(calls) <= 2:
                raise ValueError("local failure")
            return {"draft": {"title": "文案"}}

        with patch.object(node, "local_catalog", side_effect=lambda port, path: catalog[port]), \
                patch.object(node, "post", side_effect=send), patch.dict(node.TOOLS, copy=generate):
            tools = node.discover({"copy"}, self.token, True)
            with self.assertRaises(OSError):
                node.run_once(self.url, self.token, tools)
            self.assertEqual(tools["copy"].model, "a")
            for expected in ("b", "c", "c"):
                node.run_once(self.url, self.token, tools)
                tools = node.discover({"copy"}, self.token, True, tools["copy"])
                self.assertEqual(tools["copy"].model, expected)
            self.assertEqual(calls, [("1", "a"), ("2", "a"), ("3", "b"), ("4", "c")])
            self.assertEqual(claims[2]["standby_models"], ["Ollama · c", "Ollama · a"])
            os.environ.update(QCO_TEXT_URL=self.url + "/text", QCO_TEXT_MODEL="fixed")
            tools = node.discover({"copy"}, self.token, True)
            self.assertFalse(node.standby_models(tools))
            self.assertIs(tools["copy"].rotate(), tools["copy"])

    def test_image_auto_detect_only_current_local_checkpoint(self):
        os.environ["QCO_IMAGE_KEY"] = self.api_key
        name = "QStudio v2.safetensors [af38ce1670]"
        with patch.object(node, "local_catalog", return_value=dict(
                sd_model_checkpoint=name, private_setting=self.api_key)) as catalog:
            self.assertFalse(node.discover(set(), self.token, True))
            catalog.assert_not_called()
            tools = node.discover({"illustrate"}, self.token, True)
            catalog.assert_called_once_with(7860, "/sdapi/v1/options")
        self.assertEqual(node.labels(tools), {"illustrate": "AUTOMATIC1111 · QStudio v2.safetensors"})
        tool = tools["illustrate"]
        self.assertEqual((tool.api, tool.key, tool.model), ("a1111", "", ""))
        with patch.object(node, "post", return_value=dict(images=["iVBORw0KGgo="])) as call:
            node.illustrate(dict(product="商品"), tool)
            url, key, payload = call.call_args.args[:3]
            self.assertEqual((url, key), ("http://127.0.0.1:7860/sdapi/v1/txt2img", ""))
            self.assertNotIn("override_settings", payload)
            self.assertNotIn(name, json.dumps(payload))
        for hidden in (None, "None", "../private.ckpt", "C:\\Ai\\model.ckpt",
                       "model-qci_dead", "model-qcn_dead", self.api_key):
            with patch.object(node, "local_catalog", return_value=dict(sd_model_checkpoint=hidden)):
                self.assertFalse(node.discover({"illustrate"}, self.token, True))
        os.environ.update(QCO_IMAGE_URL=self.url + "/image", QCO_IMAGE_MODEL="paint-1")
        with patch.object(node, "local_catalog") as catalog:
            tools = node.discover({"illustrate"}, self.token, True)
            catalog.assert_not_called()
        self.assertEqual(node.labels(tools), {"illustrate": "Images · paint-1"})

    def test_media_dependencies_and_credential_isolation(self):
        with patch.object(node, "chromium_available", return_value=True), \
                patch.object(node, "x264_available", return_value=False):
            self.assertEqual(set(node.discover({"video", "poster"}, self.token, True)), {"poster"})
        os.environ.update(QCO_TEXT_URL=self.url, QCO_TEXT_MODEL="x", QCO_TEXT_KEY=self.token,
                          QCO_IMAGE_API="a1111", QCO_IMAGE_URL=self.url + "/image")
        self.assertEqual(node.labels(node.discover({"copy", "illustrate"}, self.token, True)),
                         {"illustrate": "AUTOMATIC1111"})
        self.assertFalse(self.requests)

    def test_config_rejects_other_role_credentials_before_any_request(self):
        other = secrets.token_hex(32)
        os.environ.update(QCO_TEXT_URL=self.url, QCO_TEXT_MODEL="local", QCO_TOKEN=other)
        for key in (other, self.code, "qcn_" + secrets.token_hex(32)):
            os.environ["QCO_TEXT_KEY"] = key
            with self.assertRaises(ValueError):
                node.discover({"copy"}, self.token, False)
        os.environ.update(QCO_TEXT_KEY=self.api_key, QCO_TEXT_URL=self.url + "/" + self.token)
        with self.assertRaises(ValueError):
            node.discover({"copy"}, self.token, False)
        self.assertFalse(self.requests)

    def test_heartbeat_only_uses_lease_fields(self):
        wait = unittest.mock.Mock()
        wait.wait.side_effect = [False, True]
        lease = dict(id="task-id", lease="lease-id")
        node.heartbeat(wait, self.url, self.token, lease)
        wait.wait.assert_called_with(5)
        self.assertEqual(self.requests, [("/api/node/heartbeat", "Bearer " + self.token, lease)])


if __name__ == "__main__":
    unittest.main(verbosity=2)
