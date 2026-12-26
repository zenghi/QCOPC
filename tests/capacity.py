"""Existing orders can finish even when the ledger has outgrown admission."""
from contextlib import closing
import http.client
import json
import sqlite3
import sys
import unittest

sys.dont_write_bytecode = True
if __package__:
    from . import erp
else:
    import erp


class Capacity(unittest.TestCase):
    setUp = erp.Inventory.setUp
    start = erp.Inventory.start
    stop = erp.Inventory.stop
    api = erp.Inventory.api
    private = erp.Inventory.private
    check_files = erp.Inventory.check_files

    def test_oversized_existing_ledger(self):
        self.api("items", erp.write(sku="A", name="耳机", on_hand=1))
        self.api("items", erp.write(sku="B", name="包装", on_hand=10))
        order = erp.sale("SO-1", A=5)
        pending = self.api("orders", order)["orders"][0]
        self.assertEqual(pending["status"], "waiting")
        self.stop()
        # Pad a private fixture in this isolated database while the writer is
        # stopped. Avoid creating thousands of records or huge HTTP responses.
        with closing(sqlite3.connect(self.data / "qcopc.sqlite")) as db:
            state, = db.execute("SELECT state FROM ledger WHERE id=1").fetchone()
            ledger = json.loads(state)
            ledger["erp"]["requests"]["owner:fixture"] = "x" * (16 * 1024 * 1024)
            db.execute("UPDATE ledger SET state=? WHERE id=1", (json.dumps(ledger),))
            db.commit()
        self.start()
        for path, data, role in (
            ("items", erp.write(sku="C", name="标签", on_hand=1), "owner"),
            ("orders", erp.sale("SO-2", A=1), "owner"),
            ("import", erp.sale("SO-3", B=1), "import"),
            ("purchases", erp.write(number="PO-0", sku="B", qty=5), "owner"),
        ):
            error = self.api(path, data, auth=role, status=400)
            self.assertIn("容量不足", error["error"])
        self.assertEqual(self.api("orders", order)["orders"], [pending])
        buy = erp.write(number="PO-1", sku="A", qty=4)
        purchase = self.api("purchases", buy)["purchases"][0]
        self.api("purchases", erp.write(number="PO-2", sku="A", qty=1), status=400)
        receive = f"purchases/{purchase['id']}/receive"
        receipt = erp.write(receipt="R-1", qty=4)
        reserved = self.api(receive, receipt)
        self.assertEqual(reserved["orders"][0]["status"], "reserved")
        self.assertEqual(self.api(receive, receipt), reserved)
        shipment = self.api(f"orders/{pending['id']}/ship", erp.write())
        self.assertEqual(shipment["orders"][0]["status"], "shipped")
        self.assertEqual(shipment["items"][0]["on_hand"], 0)
        with closing(http.client.HTTPConnection(erp.smoke.HOST, self.port, timeout=10)) as client:
            client.request("POST", "/api/emergency-pause", b"{}", {
                "Content-Type": "application/json", "Authorization": "Bearer " + self.keys["owner"]
            })
            response = client.getresponse()
            self.assertEqual(response.status, 200)
            self.assertEqual(json.loads(response.read()), {"paused": True})
        self.stop()
        self.start()
        self.assertEqual(self.api(), shipment)


if __name__ == "__main__":
    unittest.main(verbosity=2)
