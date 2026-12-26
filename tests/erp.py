"""Local inventory integration tests. Run after cargo build --locked --bin qcopc."""
from concurrent.futures import ThreadPoolExecutor
import http.client
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
import tempfile
import time
import unittest

sys.dont_write_bytecode = True
if __package__:
    from . import smoke
else:
    import smoke


def write(**values):
    return {"request_id": secrets.token_hex(16), **values}


def sale(number, **lines):
    return write(number=number, lines=[{"sku": k, "qty": v} for k, v in lines.items()])


class Inventory(unittest.TestCase):
    stop = smoke.Smoke.stop

    def setUp(self):
        self.assertTrue(smoke.BINARY.is_file(), "Run cargo build --locked --bin qcopc")
        tmp = tempfile.TemporaryDirectory(prefix="qcopc-erp-")
        self.addCleanup(tmp.cleanup)
        self.data = Path(tmp.name)
        self.keys = {k: secrets.token_hex(32) for k in ["owner", "import"]}
        self.addCleanup(self.check_files)
        self.addCleanup(self.stop)
        self.start()

    def private(self, raw):
        if any(token.encode() in raw for token in self.keys.values()):
            self.fail("Credential appeared in ERP response, log or database")

    def check_files(self):
        for path in self.data.iterdir():
            if path.is_file():
                self.private(path.read_bytes())

    def start(self, imported=True):
        env = {k: v for k, v in os.environ.items() if not k.startswith("QCO_")}
        env.update(QCO_TOKEN=self.keys["owner"], QCO_BIND=smoke.HOST + ":0",
                   QCO_DATA_DIR=str(self.data))
        if imported:
            env["QCO_ERP_IMPORT_TOKEN"] = self.keys["import"]
        log_path = self.data / "erp.log"
        with log_path.open("ab") as log:
            start = log.tell()
            self.process = subprocess.Popen([str(smoke.BINARY)], cwd=smoke.ROOT, env=env,
                                            stdin=subprocess.DEVNULL, stdout=log, stderr=log)
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            self.assertIsNone(self.process.poll(), "QCOPC failed to start")
            port = re.search(rb"http://127\.0\.0\.1:(\d+)\s", log_path.read_bytes()[start:])
            if port:
                self.port = int(port[1])
                return
            time.sleep(0.03)
        self.fail("QCOPC failed to announce its loopback port")

    def api(self, path="", data=None, *, auth="owner", status=200):
        conn = http.client.HTTPConnection(smoke.HOST, self.port, timeout=8)
        try:
            headers = {"Authorization": "Bearer " + self.keys[auth], "Content-Type": "application/json"}
            conn.request("POST" if data is not None else "GET",
                         "/api/erp/" + path if path else "/api/state",
                         None if data is None else json.dumps(data).encode(), headers)
            result = conn.getresponse()
            raw = result.read()
        finally:
            conn.close()
        self.private(raw)
        body = json.loads(raw)
        self.assertEqual(result.status, status, (path, body.get("error")))
        if status != 200:
            self.assertTrue(body["error"])
        elif auth == "owner":
            self.assertNotIn("requests", body["erp"])
            return body["erp"]
        return body

    def test_concurrent_orders_never_oversell_and_survive_restart(self):
        self.api("items", write(sku="A1", name="耳机", on_hand=25))
        orders = [sale(f"SO-{i}", A1=4) for i in range(12)]
        with ThreadPoolExecutor(max_workers=8) as pool:
            list(pool.map(lambda req: self.api("orders", req), orders * 2))
        snapshot = self.api()
        self.assertEqual(len(snapshot["orders"]), 12)
        reserved = [o for o in snapshot["orders"] if o["status"] == "reserved"]
        waiting = [o for o in snapshot["orders"] if o["status"] == "waiting"]
        self.assertEqual((len(reserved), len(waiting)), (6, 6))
        item = snapshot["items"][0]
        self.assertEqual((item["on_hand"], item["reserved"], item["available"]), (25, 24, 1))
        self.assertEqual(item["suggested"], 23)
        self.api(f"orders/{waiting[0]['id']}/ship", write(), status=400)
        self.api("adjust", write(sku="A1", delta=-2, note="盘亏"), status=400)
        self.api("orders", {**orders[0], "number": "different"}, status=400)
        self.assertEqual(self.api(), snapshot)

        first = f"orders/{reserved[0]['id']}/cancel"
        state = self.api(first, write())
        self.assertEqual(state["items"][0]["reserved"], 24)
        self.assertEqual(sum(o["status"] == "waiting" for o in state["orders"]), 5)
        self.api(first, write(), status=400)
        ship = f"orders/{reserved[1]['id']}/ship"
        request = write()
        with ThreadPoolExecutor(max_workers=4) as pool:
            list(pool.map(lambda _: self.api(ship, request), range(4)))
        saved = self.api()
        self.assertEqual(saved["items"][0]["on_hand"], 21)
        self.assertEqual(sum(m["delta"] for m in saved["movements"]), 21)
        self.assertEqual(sum(m["reserved_delta"] for m in saved["movements"]), 20)
        self.stop()
        self.start()
        self.assertEqual(saved, self.api(ship, request))
        self.assertEqual(saved, self.api("orders", orders[0]))
        self.api(ship, write(), status=400)

    def test_multi_sku_shortage_partial_receipt_and_reallocation(self):
        self.api("items", write(sku="A", name="机壳", on_hand=10))
        self.api("items", write(sku="B", name="耳罩", on_hand=1, safety_stock=3))
        state = self.api("orders", sale("O1", A=8, B=6))
        self.assertEqual(state["orders"][0]["status"], "waiting")
        self.assertTrue(all(i["reserved"] == 0 for i in state["items"]))
        self.assertEqual(state["suggestions"][0]["suggested"], 8)
        state = self.api("purchases", write(number="PO-01", sku="B", qty=8, supplier="一厂"))
        po = state["purchases"][0]["id"]
        self.assertEqual(state["suggestions"], [])
        self.assertEqual(state["orders"][0]["status"], "waiting")
        receive = f"purchases/{po}/receive"
        first = write(receipt="GR-01", qty=2)
        state = self.api(receive, first)
        self.assertEqual(self.api(receive, first), state)
        self.assertEqual(self.api(receive, write(receipt="GR-01", qty=2)), state)
        self.api(receive, write(receipt="GR-01", qty=1), status=400)
        self.api(receive, write(receipt="GR-02", qty=7), status=400)
        self.assertEqual(self.api(), state)
        state = self.api(receive, write(receipt="GR-02", qty=3))
        self.assertEqual(state["orders"][0]["status"], "reserved")
        self.assertEqual([i["reserved"] for i in state["items"]], [8, 6])
        state = self.api(f"purchases/{po}/cancel", write())
        self.assertEqual(state["suggestions"][0]["suggested"], 3)
        self.assertEqual(state["purchases"][0]["received"], 5)
        self.api(receive, write(receipt="GR-03", qty=3), status=400)
        state = self.api(f"orders/{state['orders'][0]['id']}/ship", write())
        self.assertEqual([i["on_hand"] for i in state["items"]], [2, 0])
        self.assertTrue(all(i["reserved"] == 0 for i in state["items"]))

    def test_scoped_import_only_receives_own_ack(self):
        opening = write(sku="SKU", name="灯罩", on_hand=2)
        self.api("items", opening)
        order = sale("Taobao-168", SKU=3)
        # Import and owner action idempotency keys have separate scopes.
        order["request_id"] = opening["request_id"]
        self.api(auth="import", status=401)
        self.api("items", opening, auth="import", status=401)
        self.api("orders", order, auth="import", status=401)
        self.api("import", order, status=401)
        with ThreadPoolExecutor(max_workers=4) as pool:
            replies = list(pool.map(lambda _: self.api("import", order, auth="import"), range(4)))
        receipt = replies[0]
        self.assertTrue(all(r == receipt for r in replies))
        self.assertEqual(set(receipt), {"accepted", "order_id", "number", "status"})
        self.assertTrue(receipt["accepted"])
        self.assertEqual(receipt["status"], "waiting")
        self.api("import", sale("Taobao-168", SKU=4), auth="import", status=400)
        self.api("orders", order, status=400)
        self.api("adjust", write(sku="SKU", delta=1, note="盘点补录"))
        self.stop()
        self.start()
        receipt = self.api("import", sale("Taobao-168", SKU=3), auth="import")
        self.assertEqual(receipt["status"], "reserved")
        self.assertEqual(len(self.api()["orders"]), 1)
        self.stop()
        self.start(imported=False)
        self.api("import", order, auth="import", status=401)

    def test_invalid_input_rollback(self):
        self.api("items", write(sku="A", name="样件", on_hand=1))
        saved = self.api()
        for bad in (sale("A"), sale("B", A=0), sale("C", A=1, other=1),
                    sale("D", A=-1), sale("D", A=2**63-1),
                    write(number="E", lines=[{"sku":"A","qty":1}] * 2),
                    {**sale("F", A=1), "request_id":""},
                    {**sale("G", A=1), "status":"shipped"}):
            with self.subTest(bad=bad):
                self.api("orders", bad, status=400)
        self.api("adjust", write(sku="A", delta=-(2**63), note="无效"), status=400)
        self.api("items", write(sku="B",name=self.keys["import"],on_hand=1),status=400)
        self.assertEqual(self.api(), saved)


if __name__ == "__main__":
    unittest.main(verbosity=2)
