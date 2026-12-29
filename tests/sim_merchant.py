"""Isolated loopback seller. Commit each intent and its outbox in one transaction."""
from contextlib import closing, contextmanager
from http.client import HTTPException
import json
import secrets
import sqlite3
import threading
import time


def sale(source, at, key, lead=None, *, checkout_at=None):
    order = "sim-" + key
    attribution = dict(type="attribution", at=at, order=order, source=source, proof="sim-proof-" + key)
    if lead:
        attribution["lead"] = lead
    placed, paid = (at+5, at+6) if checkout_at is None else (checkout_at, checkout_at)
    return [attribution, dict(type="placed", at=placed, order=order, amount_cents=36000),
            dict(type="paid", at=paid, order=order, payment="sim-pay-" + key,
                 paid_cents=36000, eligible=True, rate_bps=3000)]


class Merchant:
    def __init__(self, path, emit, clock=None):
        self.path = path
        self.emit = emit
        self.clock = clock or (lambda: int(time.time()))
        self.lock = threading.Lock()
        self.retry = threading.Event()
        self.stopping = threading.Event()
        self.worker = threading.Thread(target=self._retry, daemon=True)
        with closing(sqlite3.connect(path)) as db:
            db.execute("""CREATE TABLE IF NOT EXISTS intents (
                token TEXT PRIMARY KEY, source TEXT, route TEXT, opened_at INTEGER,
                lead TEXT, events TEXT, response TEXT, acknowledged INTEGER DEFAULT 0
            )""")

    def start(self):
        self.flush()
        self.worker.start()

    def stop(self):
        self.stopping.set()
        # Fence both the worker and an HTTP handler already sending to this
        # host before Automatic can switch its loopback port or data directory.
        with self.lock:
            self.retry.set()
        if self.worker.is_alive():
            self.worker.join()

    @contextmanager
    def _store(self):
        with self.lock:
            if self.stopping.is_set():
                yield None
                return
            with closing(sqlite3.connect(self.path)) as db:
                yield db

    @staticmethod
    def _issue(db, source, route, at, lead=None):
        token = "sim-" + secrets.token_hex(16)
        db.execute("INSERT INTO intents (token, source, route, opened_at, lead) VALUES (?,?,?,?,?)",
                   (token, source, route, at, lead))
        return token

    def issue(self, source, route):
        with self._store() as db:
            if db is not None:
                with db:
                    return self._issue(db, source, route, self.clock())

    def confirm(self, source, route, token):
        with self._store() as db:
            if db is None:
                return None
            # Freeze IDs, business times and the buyer response before any
            # delivery. A concurrent confirmation must see the original result.
            db.execute("BEGIN IMMEDIATE")
            row = db.execute("SELECT opened_at, lead, response FROM intents "
                             "WHERE token=? AND source=? AND route=?", (token, source, route)).fetchone()
            if not row:
                return None
            opened, lead, saved = row
            if saved:
                response = json.loads(saved)
            else:
                at = self.clock()
                if route == "/question":
                    lead = "sim-lead-" + secrets.token_hex(12)
                    events = [dict(type="inquiry", lead=lead, source=source, at=at,
                                   qualified=True, follow_up=at+60),
                              dict(type="answer", lead=lead, at=at, follow_up=at+90)]
                    response = dict(answer="可展示参数表，交易能力请向厂商核实。", lead=lead,
                                    intent=self._issue(db, source, "/checkout", at, lead))
                else:
                    events = sale(source, opened, secrets.token_hex(12), lead, checkout_at=at)
                    response = dict(order=events[-1]["order"])
                db.execute("UPDATE intents SET events=?, response=? WHERE token=?",
                           (json.dumps(events), json.dumps(response), token))
            db.commit()
        self.flush()
        return response

    def flush(self):
        # One sender per simulator. Keep the database unlocked during HTTP.
        # A crash after acceptance but before UPDATE must replay unchanged facts.
        with self._store() as db:
            if db is None:
                return
            pending = db.execute("SELECT token, events FROM intents WHERE events IS NOT NULL "
                                 "AND acknowledged=0 ORDER BY rowid").fetchall()
            for token, events in pending:
                if self.stopping.is_set():
                    return
                try:
                    # Never mark a dropped or negative acknowledgement delivered.
                    receipt = self.emit(json.loads(events))
                    if (not isinstance(receipt, dict) or set(receipt) != {"accepted"}
                            or receipt["accepted"] is not True):
                        self.retry.set()
                        continue
                except (OSError, HTTPException, json.JSONDecodeError, AssertionError):
                    self.retry.set()
                    continue
                with db:
                    db.execute("UPDATE intents SET acknowledged=1 WHERE token=?", (token,))

    def _retry(self):
        delay = 0.1
        while self.retry.wait():
            self.retry.clear()
            if self.stopping.wait(delay):
                return
            self.flush()
            delay = min(delay * 2, 2) if self.retry.is_set() else 0.1
