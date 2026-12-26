"""After cargo build --locked --bins, run python3 tests/shopify.py.

Only loopback traffic. The sender is simulated. Both the Shopify adapter and
the QCOPC inventory API are real processes with a temporary database.
"""
import base64
from concurrent.futures import ThreadPoolExecutor
import hmac
import http.client
import json
import os
import re
import secrets
import subprocess
import sys
import time
import unittest

sys.dont_write_bytecode = True
if __package__:
    from . import erp, smoke
else:
    import erp
    import smoke

BINARY = smoke.BINARY.with_name("qcopc-shopify" + smoke.BINARY.suffix)
PATH = "/webhooks/shopify/orders/create"
SHOP = "fixture-one.myshopify.com"
PRIVATE = ("private-user@example.org", "PrivateCustomerFixture", "PrivateAddressFixture",
           "private-note-fixture", "private-order-name", "private-order-token")


def event(**changes):
    return {
        "id": 12345678901,
        "order_number": 1001,
        "line_items": [{"sku": "A1", "quantity": 2, "title": "earphones"},
                       {"sku": "B2", "quantity": 2}, {"sku": "A1", "quantity": 3}],
        "email": PRIVATE[0], "customer": {"first_name": PRIVATE[1]},
        "shipping_address": {"address1": PRIVATE[2]}, "note": PRIVATE[3],
        "name": PRIVATE[4], "token": PRIVATE[5], "cancelled_at": None, "test": False,
        **changes,
    }


class Shopify(unittest.TestCase):
    # Reuse the actual ERP integration fixture without inheriting its test cases.
    setUpInventory = erp.Inventory.setUp
    start = erp.Inventory.start
    stop = erp.Inventory.stop
    check_files = erp.Inventory.check_files
    api = erp.Inventory.api

    def setUp(self):
        self.assertTrue(BINARY.is_file(), "Run cargo build --locked --bins")
        self.setUpInventory()
        self.keys["signature"] = secrets.token_hex(32)
        self.api("items", erp.write(sku="A1", name="耳机", on_hand=5))
        self.api("items", erp.write(sku="B2", name="耳罩", on_hand=3))
        self.addCleanup(self.stop_adapter)
        self.start_adapter()

    def private(self, raw):
        erp.Inventory.private(self, raw)
        self.assertFalse(any(phrase.encode() in raw for phrase in PRIVATE),
                         "Customer data appeared in an output or persisted record")

    def start_adapter(self, token=None):
        env = {k: v for k, v in os.environ.items() if not k.startswith("QCO_")}
        env.update(QCO_SHOPIFY_BIND=smoke.HOST + ":0", QCO_SHOPIFY_SHOP=SHOP,
                   QCO_SHOPIFY_SECRET=self.keys["signature"],
                   QCO_ERP_IMPORT_TOKEN=token or self.keys["import"],
                   QCO_SERVER=f"http://{smoke.HOST}:{self.port}")
        log = self.data / "shopify.log"
        with log.open("ab") as out:
            start = out.tell()
            self.adapter = subprocess.Popen(
                [str(BINARY)], cwd=self.data, env=env, stdin=subprocess.DEVNULL,
                stdout=out, stderr=subprocess.STDOUT,
            )
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            self.assertIsNone(self.adapter.poll(), "Adapter exited at startup")
            port = re.search(rb"http://127\.0\.0\.1:(\d+)/", log.read_bytes()[start:])
            if port:
                self.adapter_port = int(port[1])
                return
            time.sleep(0.04)
        self.fail("Adapter failed to announce a port")

    def stop_adapter(self):
        if hasattr(self, "adapter") and self.adapter.poll() is None:
            self.adapter.terminate()
            try:
                self.adapter.wait(timeout=4)
            except subprocess.TimeoutExpired:
                self.adapter.kill()
                self.adapter.wait(timeout=4)

    def notify(self, payload, *, expected=200, shop=SHOP, topic="orders/create",
               invalid=False, no_signature=False):
        raw = payload if isinstance(payload, bytes) else json.dumps(
            payload, indent=2, ensure_ascii=False).encode()
        tag = hmac.digest(self.keys["signature"].encode(), raw, "sha256")
        headers = {
            "Content-Type": "application/json", "X-Shopify-Shop-Domain": shop,
            "X-Shopify-Topic": topic, "X-Shopify-Webhook-Id": secrets.token_hex(16),
        }
        if not no_signature:
            headers["X-Shopify-Hmac-Sha256"] = base64.b64encode(tag).decode()
        if invalid:
            raw += b" "  # Equivalent JSON, different authenticated bytes.
        conn = http.client.HTTPConnection(smoke.HOST, self.adapter_port, timeout=6)
        try:
            conn.request("POST", PATH, raw, headers)
            response = conn.getresponse()
            data = response.read()
        finally:
            conn.close()
        self.private(data)
        self.assertEqual(response.status, expected)
        self.assertEqual(data, b"", "Webhook response must not expose warehouse information")

    def test_real_import_only_reserves_once_after_redelivery_and_restart(self):
        with ThreadPoolExecutor(max_workers=6) as pool:
            list(pool.map(self.notify, [event()] * 10))
        saved = self.api()
        order, = saved["orders"]
        self.assertEqual(order["source"], "import")
        self.assertEqual(order["status"], "reserved")
        self.assertEqual(order["number"], "SHP-fixture-one-1001-12345678901")
        self.assertEqual(order["lines"], [{"sku": "A1", "qty": 5}, {"sku": "B2", "qty": 2}])
        self.assertEqual([i["reserved"] for i in saved["items"]], [5, 2])
        self.stop_adapter()
        self.stop()
        self.start()
        self.start_adapter()
        # Different delivery IDs, item order and non-stock fields do not change the order.
        self.notify(event(line_items=event()["line_items"][::-1], note="re-delivery"))
        self.assertEqual(self.api(), saved)
        self.notify(event(line_items=[{"sku": "A1", "quantity": 1}]), expected=422)
        self.assertEqual(self.api(), saved)
        self.notify(event(id=12345678902, order_number=1002))
        second = self.api()["orders"][0]
        self.assertEqual(second["status"], "waiting")

    def test_rejects_untrusted_forbidden_and_invalid_orders(self):
        initial = self.api()
        self.notify(event(), invalid=True, expected=401)
        self.notify(event(), no_signature=True, expected=401)
        self.notify(event(), shop="other.myshopify.com", expected=403)
        self.notify(event(), topic="orders/updated", expected=400)
        self.notify(b"not JSON", expected=400)
        self.notify(event(test=True), expected=204)
        self.notify(event(cancelled_at="2026-01-01T10:00:00Z"), expected=204)
        for lines in ([], [{"sku": "", "quantity": 1}], [{"sku": "A1", "quantity": 0}],
                      [{"sku": "A1", "quantity": 1}, {"sku": "unregistered", "quantity": 1}],
                      [{"sku": "A1", "quantity": 600000}] * 2):
            self.notify(event(line_items=lines), expected=422)
        self.assertEqual(self.api(), initial)

    def test_import_requires_scoped_authentication_and_confirmed_receipt(self):
        self.stop_adapter()
        self.start_adapter(token=secrets.token_hex(32))
        self.notify(event(), expected=503)
        self.assertEqual(self.api()["orders"], [])
        self.stop_adapter()
        self.start_adapter()
        self.notify(event())
        self.assertEqual(len(self.api()["orders"]), 1)
        self.stop()
        self.notify(event(id=1111), expected=503)


if __name__ == "__main__":
    unittest.main(verbosity=2)
