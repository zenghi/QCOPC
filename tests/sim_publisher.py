"""Loopback-only publishing fixture. The committed post is also its receipt."""
from contextlib import closing
import hashlib
import json
import re
import sqlite3
import time


class Publisher:
    def __init__(self, path):
        self.path = path
        with closing(sqlite3.connect(path)) as db:
            db.execute("""CREATE TABLE IF NOT EXISTS posts(
                job TEXT PRIMARY KEY, posted REAL NOT NULL,
                payload TEXT NOT NULL, receipt TEXT NOT NULL UNIQUE)""")

    @staticmethod
    def valid(key, post):
        if not key or not re.fullmatch(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}", key):
            return False
        if not isinstance(post, dict) or set(post) != {
                "job_id", "platform", "simulation", "source", "checkout_path", "draft", "product"}:
            return False
        draft = post["draft"]
        source = "sim-" + key
        return (post["simulation"] is True and post["platform"] == "模拟博客"
                and post["job_id"] == key and post["source"] == source
                and post["checkout_path"] == "/checkout/" + source
                and isinstance(post["product"], str) and post["product"]
                and isinstance(draft, dict) and set(draft) == {"title", "kind", "body", "asset"}
                and all(isinstance(x, str) for x in draft.values())
                and draft["body"].startswith("广告") and "佣金" in draft["body"]
                and post["product"] in draft["body"])

    def publish(self, key, post):
        if not self.valid(key, post):
            return 400, None
        payload = json.dumps(post, sort_keys=True)
        # SQLite serializes competing inserts. Commit before acknowledging
        # even the first request, and never overwrite the original draft.
        with closing(sqlite3.connect(self.path)) as db, db:
            db.execute("INSERT INTO posts VALUES(?,?,?,?) ON CONFLICT(job) DO NOTHING",
                       (key, time.time(), payload, post["source"]))
            original, receipt = db.execute("SELECT payload, receipt FROM posts WHERE job=?", (key,)).fetchone()
            if original != payload or receipt != post["source"]:
                return 409, None
        # A late response or idempotent replay must not move the start
        # of the attribution window. Both endpoints use the committed row.
        return 200, self.receipt(key)

    def lookup(self, source):
        with closing(sqlite3.connect(self.path)) as db:
            row = db.execute("SELECT job,payload FROM posts WHERE receipt=?", (source,)).fetchone()
        if row:
            post = json.loads(row[1])
            if self.valid(row[0], post) and post["source"] == source:
                return post
        return None

    def receipt(self, key):
        # Return only evidence from the original committed row. This path
        # cannot create a post, issue a buyer intent or accept replacement text.
        with closing(sqlite3.connect(self.path.as_uri() + "?mode=ro", uri=True)) as db:
            row = db.execute("SELECT posted,payload,receipt FROM posts WHERE job=?", (key,)).fetchone()
        if not row:
            return None
        posted, payload, receipt = row
        post = json.loads(payload)
        if not self.valid(key, post) or receipt != post["source"]:
            return None
        canonical = json.dumps(post, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()
        return dict(published=True, receipt_id=receipt, job_id=key, published_at=int(posted),
                    payload_sha256=hashlib.sha256(canonical).hexdigest())

    def posts(self):
        with closing(sqlite3.connect(self.path)) as db:
            return [(at, json.loads(body)) for at, body in db.execute(
                "SELECT posted,payload FROM posts ORDER BY rowid")]
