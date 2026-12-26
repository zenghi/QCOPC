"""Run python3 tests/assignments.py after cargo build --locked --bin qcopc.

Exercise the real scheduler, HTTP client, owner API and SQLite ledger. The
model below is a scripted Chat Completions endpoint on loopback only.
"""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
import tempfile
import threading
import time
import unittest

sys.dont_write_bytecode = True
if __package__:
    from . import bridge, smoke
else:
    import bridge
    import smoke


ROUTE = "/assignments"
MODEL_PATH = "/v1/chat/completions"
LABEL = "本机模拟模型"
PLAN = "一、列出拣货前需要核对的信息。\n二、写清数量不符时的处理方式。"
FIRST = "出库前请对照订单逐项核验商品型号和数量。\n全部一致后，由复核员登记。"
REDO = "返工。请明确遇到订单数量不符时的处理步骤。"
FINAL = "拣货后逐项核验订单型号和数量。\n发现差异时先暂停出库，通知仓库主管复核并记录差异。"
PASS = "通过。清单包括核对步骤和数量不符时的处理流程。"
FAILURE = object()
INTERRUPT = object()


def task(**changes):
    return {
        "request_id": secrets.token_hex(16),
        "kind": "文档",
        "title": "仓库出库清单",
        "brief": "给仓库同事写一份出库清单。\n包含拣货复核和数量差异处理方式。",
        **changes,
    }


class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        case = self.server.case
        raw = self.rfile.read(int(self.headers["Content-Length"]))
        key = case.keys["model"]
        if (self.path != MODEL_PATH or self.headers.get("Authorization") != "Bearer " + key
                or case.has_secret(raw)):
            case.invalid_request.set()
            self.send_error(403)
            return

        try:
            obj = json.loads(raw)
            messages = obj["messages"]
            user = json.loads(messages[1]["content"])
            if (obj["model"] != "test-model" or obj.get("stream")
                    or [m["role"] for m in messages] != ["system", "user"]
                    or not messages[0]["content"].strip()
                    or set(user) != {"kind", "title", "brief", "plan", "result", "feedback"}):
                raise ValueError("unexpected prompt")
        except (KeyError, TypeError, ValueError, IndexError, AttributeError):
            case.invalid_request.set()
            self.send_error(400)
            return

        with case.lock:
            turn = len(case.calls)
            case.calls.append(user)
            if turn >= len(case.script):
                case.invalid_request.set()
                self.send_error(500)
                return
            reply = case.script[turn]

        if reply is INTERRUPT:
            case.awaiting_reply.set()
            case.release.wait(timeout=10)
            return

        # Even if a failing provider reflects its own secret, it must not
        # appear in the owner API, log file, or durable ledger.
        if reply is FAILURE:
            status, output = 503, {"error": key}
        else:
            status = 200
            output = {"choices": [{"message": {"content": reply}, "finish_reason": "stop"}]}
        encoded = json.dumps(output).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(encoded)))
        self.end_headers()
        self.wfile.write(encoded)


class AssignmentTest(unittest.TestCase):
    api = bridge.BridgeTest.api
    has_secret = bridge.BridgeTest.has_secret
    check_private = bridge.BridgeTest.check_private
    stop = smoke.Smoke.stop

    def setUp(self):
        self.assertTrue(smoke.BINARY.is_file(), "Run cargo build --locked --bin qcopc")
        self.keys = {k: secrets.token_hex(32) for k in ("owner", "model")}
        self.lock = threading.Lock()
        self.invalid_request = threading.Event()
        self.awaiting_reply = threading.Event()
        self.release = threading.Event()
        self.script = []
        self.calls = []
        tmp = tempfile.TemporaryDirectory(prefix="qcopc-assignments-")
        self.addCleanup(tmp.cleanup)
        self.data = Path(tmp.name)
        self.log = self.data / "server.log"
        model = ThreadingHTTPServer((smoke.HOST, 0), Model)
        self.base = f"http://{smoke.HOST}:{model.server_port}/v1"
        model.case = self
        self.addCleanup(self.check_private)
        self.addCleanup(model.server_close)
        thread = threading.Thread(target=model.serve_forever, args=(0.05,), daemon=True)
        thread.start()
        self.addCleanup(thread.join, 2)
        self.addCleanup(model.shutdown)
        self.addCleanup(self.release.set)
        self.addCleanup(self.stop)

    def start(self, with_model=True, model="test-model"):
        env = {k: v for k, v in os.environ.items() if not k.startswith("QCO_")}
        env.update(QCO_BIND=smoke.HOST + ":0", QCO_TOKEN=self.keys["owner"],
                   QCO_DATA_DIR=str(self.data))
        if with_model:
            config = [{"label": LABEL, "base_url": self.base,
                       "model": model, "key_env": "QCO_TEST_MODEL_KEY"}]
            env.update(QCO_MODELS=json.dumps(config), QCO_TEST_MODEL_KEY=self.keys["model"])
        with self.log.open("ab") as log:
            offset = log.tell()
            self.process = subprocess.Popen(
                [str(smoke.BINARY)], env=env, cwd=smoke.ROOT, stdin=subprocess.DEVNULL,
                stdout=log, stderr=subprocess.STDOUT,
            )
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            self.assertIsNone(self.process.poll(), "QCOPC exited at startup")
            port = re.search(rb"http://127\.0\.0\.1:(\d+)\s", self.log.read_bytes()[offset:])
            if port:
                self.port = int(port[1])
                state = self.api("/state")
                self.assertEqual(state["models"], [LABEL] if with_model else [])
                self.assertIn("assignments", state)
                return state
            time.sleep(0.04)
        self.fail("Server failed to announce an ephemeral port")

    def finish(self, expected_stage, attempts):
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            assignment, = self.api("/state")["assignments"]
            if assignment["stage"] in ("blocked", "done"):
                self.assertEqual(assignment["stage"], expected_stage, assignment["detail"])
                self.assertEqual(assignment["attempts"], attempts)
                return assignment
            time.sleep(0.07)
        self.fail(f"Assignment still in {assignment['stage']} after {assignment['attempts']} turns")

    def test_validation_and_missing_model(self):
        self.start(with_model=False)
        self.api(ROUTE, task(), reject=True)
        self.assertEqual(self.api("/state")["assignments"], [])
        self.stop()
        self.start()
        self.api(ROUTE, task(), auth="model")
        for invalid in ({"title": ""}, {"title": "题" * 81}, {"brief": " "},
                        {"brief": "文" * 8001}, {"kind": "其他"}, {"stage": "done"},
                        {"request_id": ""}, {"title": "含换行\n的标题"},
                        {"brief": "客户邮箱 test@example.org"}):
            with self.subTest(field=next(iter(invalid))):
                self.api(ROUTE, task(**invalid), reject=True)
        self.api(ROUTE + "/missing/pause", {"paused": True}, reject=True)
        self.api(ROUTE + "/missing/retry", {}, reject=True)
        self.assertEqual(self.api("/state")["assignments"], [])
        self.assertEqual(self.calls, [])

    def test_pause_restart_and_revision_with_history(self):
        self.script = [PLAN, FIRST, REDO, FINAL, PASS]
        self.start()
        self.api("/pause", {"paused": True})
        request = task()
        original, = self.api(ROUTE, request)["assignments"]
        path = f"{ROUTE}/{original['id']}"
        self.assertEqual(original["stage"], "planning")
        self.assertEqual(original["attempts"], 0)
        self.assertEqual(self.api(ROUTE, request)["assignments"], [original])
        self.api(ROUTE, {**request, "title": "不同目标"}, reject=True)
        self.api(path + "/retry", {}, reject=True)
        time.sleep(0.8)
        self.assertEqual(self.calls, [])
        self.api(path + "/pause", {"paused": True})
        self.stop()
        state = self.start()
        self.assertTrue(state["paused"] and state["assignments"][0]["paused"])
        self.api("/pause", {"paused": False})
        time.sleep(0.8)
        self.assertEqual(self.calls, [])
        self.api(path + "/pause", {"paused": False})
        done = self.finish("done", 5)
        self.assertEqual(done["result"], FINAL)
        self.assertEqual(done["plan"], PLAN)
        self.assertEqual(done["model"], LABEL)
        self.assertTrue(done["updated_at"] > 0)
        self.assertEqual(len(self.calls), 5)
        for prompt in self.calls:
            for field in ("title", "kind", "brief"):
                self.assertEqual(prompt[field], request[field])
            for field in ("plan", "result", "feedback"):
                self.assertIsInstance(prompt[field], str)
        self.assertEqual(self.calls[0]["plan"], "")
        self.assertEqual(self.calls[1]["plan"], PLAN)
        self.assertEqual(self.calls[2]["result"], FIRST)
        self.assertEqual(self.calls[3]["result"], FIRST)
        self.assertIn("数量不符", self.calls[3]["feedback"])
        self.assertEqual(self.calls[4]["result"], FINAL)
        self.api(path + "/retry", {}, reject=True)
        self.stop()
        self.assertEqual(self.start()["assignments"], [done])
        self.assertEqual(self.api(ROUTE, request)["assignments"], [done])
        self.assertEqual(len(self.calls), 5)

    def test_restart_resumes_interrupted_writing_without_replanning(self):
        self.script = [PLAN, INTERRUPT, FINAL, PASS]
        self.start()
        self.api(ROUTE, task())
        self.assertTrue(self.awaiting_reply.wait(timeout=8))
        pending, = self.api("/state")["assignments"]
        self.assertEqual((pending["stage"], pending["plan"]), ("writing", PLAN))
        self.assertEqual((pending["attempts"], pending["result"]), (2, ""))
        # Interrupt the real process before it receives a model response.
        self.process.kill()
        self.process.wait(timeout=4)
        self.release.set()
        self.start()
        done = self.finish("done", 4)
        self.assertEqual(done["id"], pending["id"])
        self.assertEqual((done["plan"], done["result"]), (PLAN, FINAL))
        self.assertEqual(self.calls[1], self.calls[2])
        self.assertEqual(self.calls[3]["result"], FINAL)

    def test_second_rejection_stops_automatic_revisions(self):
        self.script = [PLAN, FIRST, REDO, FINAL, "返工。仍缺少异常登记示例。"]
        self.start()
        self.api(ROUTE, task(kind="运营"))
        blocked = self.finish("blocked", 5)
        self.assertEqual(blocked["result"], FINAL)
        self.assertIn("异常登记", blocked["feedback"])
        time.sleep(0.8)
        self.assertEqual(len(self.calls), 5)
        self.assertEqual(self.api("/state")["assignments"], [blocked])

    def test_model_change_requires_new_consent(self):
        self.start()
        self.api("/pause", {"paused": True})
        self.api(ROUTE, task())
        self.stop()
        self.start(model="replacement")
        self.api("/pause", {"paused": False})
        blocked = self.finish("blocked", 0)
        self.assertEqual(self.calls, [])
        self.assertIn("模型配置", blocked["detail"])

    def test_empty_verdict_cannot_approve(self):
        self.script = [PLAN, FIRST, "通过。"]
        self.start()
        self.api(ROUTE, task())
        self.finish("blocked", 3)
        self.assertEqual(len(self.calls), 3)

    def test_malformed_review_cannot_approve(self):
        self.script = [PLAN, FIRST, "建议通过，但需要进一步核对。"]
        self.start()
        self.api(ROUTE, task(kind="调研"))
        self.finish("blocked", 3)
        self.assertEqual(len(self.calls), 3)

    def test_model_failure_requires_explicit_retry(self):
        self.script = [FAILURE, PLAN, FINAL, PASS]
        self.start()
        self.api(ROUTE, task(kind="开发"))
        failed = self.finish("blocked", 1)
        time.sleep(0.8)
        self.assertEqual(len(self.calls), 1)
        self.api(f"{ROUTE}/{failed['id']}/retry", {})
        done = self.finish("done", 4)
        self.assertEqual(done["id"], failed["id"])
        self.assertEqual(done["result"], FINAL)
        self.assertEqual(len(self.calls), 4)


if __name__ == "__main__":
    unittest.main(verbosity=2)
