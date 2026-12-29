"""Real process tests of the node and coordinator. No account or public network."""
import base64
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import http.client
import json
import os
from pathlib import Path
import secrets
import sqlite3
from contextlib import closing
import shutil
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import zlib
import smoke


def png():
    def chunk(k,b):
        return struct.pack(">I",len(b))+k+b+struct.pack(">I",zlib.crc32(k+b))
    return (b"\x89PNG\r\n\x1a\n"+chunk(b'IHDR',struct.pack(">IIBBBBB",128,128,8,2,0,0,0))
            +chunk(b'IDAT',zlib.compress((b'\0'+b'\x00\x34\x80'*128)*128))+chunk(b'IEND',b''))


class Mock(BaseHTTPRequestHandler):
    def log_message(self,*a):
        pass

    def do_POST(self):
        test = self.server.test
        raw=self.rfile.read(int(self.headers['Content-Length']))
        body=json.loads(raw)
        expected = test.keys["bridge" if self.path == "/posts" else "tool"]
        if self.headers.get('Authorization') != 'Bearer '+expected or any(s.encode() in raw for s in test.keys.values()):
            test.leak=True
            self.send_error(401)
            return
        if self.path=="/posts":
            test.posts.append(body)
            data={"published":True,"receipt_id":"test-msg-"+str(len(test.posts))}
        elif self.path=="/image":
            test.images+=1
            data={"data":[{"b64_json":base64.b64encode(png()).decode()}]}
        else:
            item=json.loads(body["messages"][1]["content"])
            test.prompts.append(item)
            data={"choices":[{"message":{"content":json.dumps(item['draft'])}}]}
        out=json.dumps(data).encode()
        self.send_response(200)
        self.send_header("Content-Length",str(len(out)))
        self.end_headers()
        self.wfile.write(out)


def stop(p):
    if p.poll() is None:
        p.terminate()
        p.wait(timeout=8)


class Fleet(unittest.TestCase):
    def setUp(self):
        self.keys={n:secrets.token_hex(32) for n in ["a","b","gpu","studio","owner","tool","bridge"]}
        self.tmp=tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.folder=Path(self.tmp.name)
        self.posts=[]
        self.prompts=[]
        self.images=0
        self.leak=False
        server=ThreadingHTTPServer(("127.0.0.1",0),Mock)
        server.test=self
        self.tools='http://127.0.0.1:'+str(server.server_port)
        threading.Thread(target=server.serve_forever,args=(.1,),daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.addCleanup(lambda:self.assertFalse(self.leak))
        self.env={k:v for k,v in os.environ.items() if not k.startswith("QCO_")}
        self.regs={"a":["copy"],"b":["copy"],"studio":["poster","video"],"gpu":["illustrate"]}
        self.start()

    def start(self):
        regs=[{"name":n,"key_env":"QCO_NODE_KEY_"+n.upper(),"capabilities":caps} for n,caps in self.regs.items()]
        for reg in regs:
            if reg["name"] in getattr(self,"limits",{}):reg["daily_limit"]=self.limits[reg["name"]]
        keys={r["key_env"]:self.keys[r["name"]] for r in regs}
        env=dict(self.env,**keys,QCO_BIND="127.0.0.1:0",QCO_TOKEN=self.keys["owner"],
                 QCO_DATA_DIR=self.tmp.name,QCO_NODES=json.dumps(regs),
                 QCO_PUBLISH_TOKEN=self.keys["bridge"],QCO_PUBLISH_ACCOUNT="opctest",
                 QCO_PUBLISH_SCOPES=json.dumps({"Telegram":"tg:123:-456:0"}), QCO_PUBLISH_ALLOWLIST="Telegram",QCO_PUBLISH_URL=self.tools+"/posts")
        env.update(getattr(self,"bridge_env",{}))
        self.srv=subprocess.Popen([smoke.BINARY],env=env,stdout=subprocess.PIPE)
        self.addCleanup(self.srv.stdout.close)
        self.addCleanup(stop,self.srv)
        self.server=self.srv.stdout.readline().split()[-1].decode()
        self.port=int(self.server.split(':')[-1])
        self.target=self.call('/state')['publish_target']

    def call(self,path,body=None,user="owner",status=200):
        conn=http.client.HTTPConnection("127.0.0.1",self.port,timeout=10)
        try:
            conn.request("GET" if body is None else "POST","/api"+path,
                         json.dumps(body) if body is not None else None,
                         {"Authorization":"Bearer "+self.keys[user],"Content-Type":"application/json"})
            resp=conn.getresponse()
            raw=resp.read()
            self.assertEqual(resp.status,status,(path,raw[:120]))
            for k in self.keys.values():
                self.assertNotIn(k.encode(),raw)
            if path.startswith("/fleet/assets/") and status==200:
                return raw
            if path=="/state":
                self.assertNotIn(b'"lease"',raw)
            return json.loads(raw)
        finally:
            conn.close()

    def claim(self,user):
        return self.call('/node/claim',{"capabilities":self.regs[user]},user)["task"]

    def worker(self,name):
        env=dict(self.env,QCO_SERVER=self.server,QCO_NODE_TOKEN=self.keys[name],QCO_CAPS=','.join(self.regs[name]))
        if name in ('a','b'):
            env.update(QCO_TEXT_URL=self.tools+'/text',QCO_TEXT_MODEL='demo',QCO_TEXT_KEY=self.keys['tool'])
        if name=="gpu":
            env.update(QCO_IMAGE_URL=self.tools+'/image',QCO_IMAGE_MODEL='demo',QCO_IMAGE_KEY=self.keys['tool'])
        p=subprocess.Popen([sys.executable,smoke.ROOT/"node/qcopc_node.py"],env=env,stdout=subprocess.DEVNULL)
        self.addCleanup(stop,p)
        return p

    def wait(self,pred,seconds=16):
        deadline=time.monotonic()+seconds
        while time.monotonic()<deadline:
            state=self.call('/state')
            if pred(state):
                return state
            time.sleep(.15)
        self.fail([(x['cap'],x['state'],x['node'],x['detail']) for x in state["fleet"]["tasks"]])

    def test_lease_reassignment_restart_and_identity(self):
        self.call('/state',user="a",status=401)
        self.call('/node/claim',{"capabilities":["copy"]},"owner",401)
        self.call('/node/claim',{"capabilities":["video"]},"a",400)
        self.call('/goals',smoke.plan(node_copy=True,platforms=["微博"]))
        a=self.claim("a")
        self.assertNotIn("cost_cents",a)
        self.assertIsNone(self.claim("b"))
        old={"id":a["id"],"lease":a["lease"],"draft":a["draft"]}
        self.call("/node/finish",old,"b",400)
        stop(self.srv)
        self.start()
        b=self.claim("b")
        self.assertEqual(a["id"],b["id"])
        self.assertNotEqual(a["lease"],b["lease"])
        self.call("/node/finish",old,"a",400)
        self.call("/node/finish",{**old,"lease":b["lease"]},"b")
        self.call("/node/finish",{**old,"lease":b["lease"]},"b",400)
        final=self.wait(lambda s:s["jobs"][-1]["status"]=="ready")
        self.assertEqual(final["jobs"][-1]["worker"],"b")

    def test_concurrent_media_delivery_and_receipt_after_restart(self):
        self.call("/goals", smoke.plan(platforms=["微博"], creative="poster"))
        claim = {"capabilities": ["poster"], "heartbeat": True}
        task = self.call("/node/claim", claim, "studio")["task"]
        self.assertIs(task["retry_delivery"], True)
        result = dict(id=task["id"], lease=task["lease"], data_base64=base64.b64encode(png()).decode())
        accepted = {"ok": True, "accepted": True}
        with ThreadPoolExecutor(max_workers=6) as pool:
            replies = list(pool.map(lambda _: self.call("/node/finish", result, "studio"), range(6)))
        self.assertEqual(replies, [accepted] * 6)
        self.call("/node/finish", result, "a", 400)
        for change in ({"failed": True}, {"data_base64": "bm90LXBuZw=="}, {"lease": "wrong"}):
            self.call("/node/finish", {**result, **change}, "studio", 400)
        stop(self.srv)
        self.start()
        self.assertEqual(self.call("/node/finish", result, "studio"), accepted)
        state = self.call("/state")
        self.assertNotIn("deliveries", state["fleet"])
        self.assertNotIn("fingerprint", json.dumps(state["fleet"]))
        device = next(n for n in state["fleet"]["nodes"] if n["name"] == "studio")
        self.assertEqual((device["today"], device["score"]["accepted"], device["score"]["failed"]),
                         (1, 1, 0))
        self.assertEqual(len(list((self.folder / "assets").glob("out-*"))), 1)
        self.assertEqual(self.call("/fleet/assets/" + task["id"]), png())
        self.call("/fleet/nodes/studio", {"enabled": False})
        self.call("/node/finish", result, "studio", 400)
        self.assertFalse(self.posts)

    def test_uncommitted_upload_does_not_leave_a_file_or_receipt(self):
        self.call("/goals", smoke.plan(platforms=["微博"], creative="poster"))
        task = self.call("/node/claim", {"capabilities": ["poster"], "heartbeat": True}, "studio")["task"]
        self.call("/pause", {"paused": True})
        result = dict(id=task["id"], lease=task["lease"], data_base64=base64.b64encode(png()).decode())
        # An unavailable directory is a coordinator error, not a failed render.
        assets = self.folder / "assets"
        assets.write_bytes(b"fixture")
        self.call("/node/finish", result, "studio", 503)
        assets.rename(self.folder / "fixture")
        # Reject the final transaction after the file has been written.
        with closing(sqlite3.connect(self.folder / "qcopc.sqlite")) as db:
            db.execute("CREATE TRIGGER refuse_delivery BEFORE UPDATE ON ledger "
                       "BEGIN SELECT RAISE(ABORT, 'test failure'); END")
            self.call("/node/finish", result, "studio", 503)
            db.execute("DROP TRIGGER refuse_delivery")
        self.assertFalse(list((self.folder / "assets").glob("out-*")))
        state = self.call("/state")
        self.assertEqual(state["fleet"]["tasks"][0]["state"], "running")
        device = next(n for n in state["fleet"]["nodes"] if n["name"] == "studio")
        self.assertEqual((device["today"], device["score"]["failed"]), (1, 0))
        self.assertTrue(self.call("/node/finish", result, "studio")["accepted"])
        self.assertEqual(self.call("/fleet/assets/" + task["id"]), png())
        self.assertEqual(len(list((self.folder / "assets").glob("out-*"))), 1)

    def test_repeat_rejection_is_not_another_strike_and_reassignment_fences_it(self):
        self.call("/goals", smoke.plan(node_copy=True, platforms=["微博"]))
        claim = {"capabilities": ["copy"], "heartbeat": True}
        task = self.call("/node/claim", claim, "a")["task"]
        key = {"id": task["id"], "lease": task["lease"]}
        bad = dict(key, draft={**task["draft"], "body": task["product"] + " ¥1"})
        for _ in range(3):
            self.assertEqual(self.call("/node/finish", bad, "a"), {"ok": True, "accepted": False})
        self.call("/node/finish", dict(key, draft=task["draft"]), "a", 400)
        device = next(n for n in self.call("/state")["fleet"]["nodes"] if n["name"] == "a")
        self.assertEqual((device["today"], device["score"]["failed"]), (1, 1))
        self.assertFalse(device["score"]["tools"]["copy"]["cooling"])
        replacement = self.call("/node/claim", claim, "b")["task"]
        self.assertEqual(replacement["id"], task["id"])
        self.call("/node/finish", bad, "a", 400)
        self.call("/node/finish", dict(id=task["id"], lease=replacement["lease"],
                                       draft=replacement["draft"]), "b")
        state = self.wait(lambda s: s["jobs"][-1]["status"] == "ready")
        self.assertEqual(state["jobs"][-1]["worker"], "b")
        self.assertEqual(state["fleet"]["tasks"][0]["attempts"], 2)

    def test_suspension_review_and_fallback(self):
        self.call('/pause',{"paused":True})
        self.call('/goals',smoke.plan(node_copy=True,platforms=["微博"]))
        self.assertIsNone(self.claim("a"))
        self.call('/pause',{"paused":False})
        task=self.claim("a")
        self.call("/fleet/nodes/a",{"enabled":False})
        self.call("/node/finish",{"id":task["id"],"lease":task["lease"],"draft":task["draft"]},"a",400)
        self.assertIsNone(self.claim("a"))
        for attempt,name in enumerate(("b","b","a")):
            if attempt==2:
                self.call("/fleet/nodes/a",{"enabled":True})
            task=self.claim(name)
            bad={**task["draft"],"body":task["product"]+" ¥1"}
            self.call("/node/finish",{"id":task["id"],"lease":task["lease"],"draft":bad},name)
        state=self.wait(lambda s:s["jobs"][-1]["status"]=="ready")
        self.assertEqual(state["fleet"]["tasks"][0]["state"],"fallback")
        self.assertIn("本地模板",state["jobs"][-1]["model"])
        score = next(n for n in state["fleet"]["nodes"] if n["name"] == "b")["score"]
        self.assertGreater(score["tools"]["copy"]["cooldown"], time.time())

    def test_tool_cooldown_survives_restart_and_preserves_shared_budget(self):
        stop(self.srv)
        self.regs["a"] = ["copy", "poster"]
        self.limits = {"a": 4}
        self.start()

        def node():
            return next(n for n in self.call('/state')['fleet']['nodes'] if n['name'] == 'a')

        self.call('/goals', smoke.plan(node_copy=True, platforms=['微博']))
        for _ in range(2):
            copy = self.claim('a')
            self.assertEqual(copy['capability'], 'copy')
            self.call('/node/finish', dict(id=copy['id'], lease=copy['lease'], failed=True), 'a')
        self.assertIsNone(self.claim('a'))
        self.call('/goals', smoke.plan(creative='poster', platforms=['微博']))
        stop(self.srv)
        self.start()

        # The same machine must render while its text service is cooling down.
        poster = self.claim('a')
        self.assertIsNotNone(poster, 'copy cooldown blocked a healthy poster tool')
        self.assertEqual(poster['capability'], 'poster')
        raw = base64.b64encode(png()).decode()
        self.call('/node/finish', dict(id=poster['id'], lease=poster['lease'], data_base64=raw), 'a')
        self.assertIsNone(self.claim('a'))
        score = node()['score']
        self.assertFalse(score['disabled'])
        tools = score['tools']
        self.assertEqual(tools['poster']['accepted'], 1)
        self.assertEqual((tools['copy']['streak'], tools['copy']['failed']), (2, 2))
        self.assertGreater(tools['copy']['cooldown'], time.time())

        # A node cannot lift its own suspension. The owner's machine-wide
        # power switch cannot silently clear the tool's failure history.
        wake = dict(enabled=True, capability='copy')
        self.call('/fleet/nodes/a', wake, 'a', 401)
        self.call('/fleet/nodes/a', dict(enabled=True, capability='video'), status=400)
        self.call('/fleet/nodes/a', dict(enabled=False))
        self.call('/fleet/nodes/a', wake, status=400)
        self.assertTrue(node()['score']['disabled'])
        self.call('/fleet/nodes/a', dict(enabled=True))
        self.assertEqual(node()['score']['tools'], tools)
        self.assertIsNone(self.claim('a'))
        self.call('/fleet/nodes/a', wake)
        recovered = node()['score']['tools']
        self.assertEqual(recovered['poster'], tools['poster'])
        self.assertEqual(recovered['copy']['failed'], 2)
        self.assertEqual((recovered['copy']['streak'], recovered['copy']['cooldown']), (0, 0))
        retry = self.claim('a')
        self.assertEqual(retry['id'], copy['id'])
        self.call('/node/finish', dict(id=retry['id'], lease=retry['lease'], draft=retry['draft']), 'a')

        # Both tools and the failed attempts count against one machine-wide cap.
        self.assertEqual(node()['today'], 4)
        self.call('/goals', smoke.plan(creative='poster', platforms=['微博']))
        self.assertIsNone(self.claim('a'))
        self.assertEqual(self.claim('studio')['capability'], 'poster')

    def test_manual_node_stop_blocks_every_tool(self):
        stop(self.srv)
        self.regs["a"] = ["copy", "poster"]
        self.start()
        self.call('/goals', smoke.plan(node_copy=True, creative='poster', platforms=['微博']))
        task = self.claim('a')
        self.call('/fleet/nodes/a', dict(enabled=False))
        self.call('/node/finish', dict(id=task['id'], lease=task['lease'], failed=True), 'a', 400)
        stop(self.srv)
        self.start()
        for cap in self.regs['a']:
            self.assertIsNone(self.call('/node/claim', dict(capabilities=[cap]), 'a')['task'])
        self.call('/fleet/nodes/a', dict(enabled=True))
        replacement = self.claim('a')
        self.assertEqual(replacement['id'], task['id'])
        self.assertNotEqual(replacement['lease'], task['lease'])

    def test_flexible_worker_keeps_both_videos_schedulable(self):
        stop(self.srv)
        self.regs = {"a": ["copy", "video"], "b": ["copy"], "studio": ["video"]}
        self.limits = {name: 1 for name in self.regs}
        self.start()
        for name in self.regs:
            self.assertIsNone(self.claim(name))

        # Both tools have two bidders. Taking the oldest task on A would
        # exhaust its daily quota and strand a video while B sits idle.
        self.call("/goals", smoke.plan(node_copy=True, platforms=["微博"]))
        for _ in range(2):
            self.call("/goals", smoke.plan(creative="video", platforms=["微博"]))
        ids = []
        for name, expected in [("a", "video"), ("b", "copy"), ("studio", "video")]:
            task = self.claim(name)
            self.assertIsNotNone(task)
            self.assertEqual(task["capability"], expected)
            ids.append(task["id"])
        self.assertEqual(len(set(ids)), 3)
        state = self.call("/state")["fleet"]
        self.assertTrue(all(node["today"] == 1 for node in state["nodes"]))
        self.assertTrue(all(task["state"] == "running" for task in state["tasks"]))

    def test_mixed_campaign_saves_the_last_render_slot_while_waiting_for_art(self):
        stop(self.srv)
        self.regs = {"a": ["copy", "poster"], "b": ["copy"], "gpu": ["illustrate"]}
        self.limits = {"a": 1, "b": 2, "gpu": 1}
        self.bridge_env = {"QCO_PUBLISH_ALLOWLIST": "X,Telegram", "QCO_PUBLISH_SCOPES":
                           json.dumps({"X": "x:98765", "Telegram": "tg:123:-456:0"})}
        self.start()
        for name in self.regs:
            self.assertIsNone(self.claim(name))
        goal = smoke.plan(platforms=["X", "Telegram"], creative="ai_poster", node_copy=True,
                          auto_publish=True, publish_target=self.target, publish_platforms=["Telegram"])
        # X may receive text, never the media in this campaign.
        self.call("/goals", dict(goal, publish_platforms=["X"]), status=400)
        self.call("/goals", goal)
        image = self.claim("gpu")
        self.assertEqual(image["capability"], "illustrate")
        # Rendering isn't runnable yet. Only A can render, while B has enough
        # remaining credit for both texts. Do not spend A's slot on copy.
        self.assertIsNone(self.claim("a"))
        for platform in goal["platforms"]:
            task = self.claim("b")
            self.assertEqual(task["platform"], platform)
            self.assertNotIn("publish_platforms", task)
            self.call("/node/finish", {k: task[k] for k in ("id", "lease", "draft")}, "b")
        self.assertFalse(self.posts)
        raw = base64.b64encode(png()).decode()
        self.call("/node/finish", dict(id=image["id"], lease=image["lease"], data_base64=raw), "gpu")
        poster = self.claim("a")
        self.assertEqual((poster["capability"], poster["source_base64"]), ("poster", raw))
        self.call("/node/finish", dict(id=poster["id"], lease=poster["lease"], data_base64=raw), "a")
        state = self.wait(lambda s: [j["status"] for j in s["jobs"] if j["kind"] == "content"]
                          == ["ready", "published"])
        self.assertEqual({n["name"]: n["today"] for n in state["fleet"]["nodes"]}, self.limits)
        self.assertTrue(all(t["state"] == "done" for t in state["fleet"]["tasks"]))
        self.assertEqual([p["platform"] for p in self.posts], ["Telegram"])

    def test_busy_specialist_can_finish_the_backlog_with_its_remaining_quota(self):
        stop(self.srv)
        self.regs = {"a": ["copy", "video"], "b": ["copy"], "studio": ["video"]}
        self.limits = {"a": 1, "b": 2, "studio": 1}
        self.start()
        for name in self.regs:
            self.assertIsNone(self.claim(name))
        self.call("/goals", smoke.plan(node_copy=True, platforms=["微博", "小红书"]))
        for _ in range(2):
            self.call("/goals", smoke.plan(creative="video", platforms=["微博"]))
        first = self.claim("b")
        self.assertEqual(first["capability"], "copy")
        self.assertIsNone(self.claim("b"))
        # B is busy but can take the second copy later. Spending A's last
        # credit on that copy would leave just one slot for two videos.
        self.assertEqual(self.claim("a")["capability"], "video")
        self.assertEqual(self.claim("studio")["capability"], "video")
        self.call("/node/finish", dict(id=first["id"], lease=first["lease"],
                                       draft=first["draft"]), "b")
        second = self.claim("b")
        self.assertEqual(second["capability"], "copy")
        self.assertNotEqual(first["id"], second["id"])

    def test_successful_worker_does_not_starve_equally_reliable_peers(self):
        self.call('/pause', {'paused':True})
        self.call('/goals', smoke.plan(node_copy=True, platforms=["微博","小红书","抖音","淘宝"]))
        self.assertIsNone(self.claim('a'))
        self.assertIsNone(self.claim('b'))
        self.call('/pause', {'paused':False})
        # B polls first. On an equal bid it should get the lease immediately
        # even though its name sorts last. A must then have priority.
        for i in range(4):
            t=self.claim("b")
            name="b"
            if i%2:
                self.assertIsNone(t)
                t=self.claim("a")
                name="a"
            self.assertIsNotNone(t)
            self.call('/node/finish', dict(id=t['id'],lease=t['lease'],draft=t['draft']),name)
        tasks=self.call('/state')['fleet']['tasks']
        self.assertEqual(sorted(t['node'] for t in tasks),['a','a','b','b'])
        self.assertTrue(all(t['state']=='done' for t in tasks))

    def test_daily_budget_follows_node_across_restarts_and_routes_elsewhere(self):
        stop(self.srv)
        self.limits={"a":1}
        self.start()
        self.call('/goals',smoke.plan(node_copy=True,platforms=["微博","抖音"]))
        task=self.claim("a")
        self.call('/node/finish',dict(id=task['id'],lease=task['lease'],failed=True),'a')
        stop(self.srv)
        self.start()
        self.assertIsNone(self.claim("a"))
        s=next(n for n in self.call('/state')['fleet']['nodes'] if n["name"]=="a")
        self.assertEqual((s["daily_limit"],s["today"]),(1,1))
        self.assertIsNotNone(self.claim("b"))

    def test_bad_source_or_price_never_reaches_node(self):
        raw=base64.b64encode(png()).decode()
        source=self.call('/fleet/upload',{"data_base64":raw})["id"]
        p=smoke.plan(platforms=["Telegram"],creative="poster",source_id=source)
        self.call('/goals',dict(p,selling_points="清仓价 ¥1"),status=400)
        self.call('/goals',p)
        (self.folder/"assets"/("in-"+source)).write_bytes(b"altered")
        self.assertIsNone(self.claim("studio"))
        task,=self.call('/state')['fleet']['tasks']
        self.assertEqual((task["state"],task["attempts"]),("blocked",0))
        self.assertFalse(self.posts)

    def test_corrupt_assets_block_and_recover_without_sending(self):
        raw=base64.b64encode(png()).decode()
        p=smoke.plan(platforms=["Telegram"],creative="ai_poster",auto_publish=True,publish_target=self.target)
        self.call('/goals',p)
        def finish(name):
            t=self.claim(name)
            self.assertIsNotNone(t)
            self.call('/node/finish',dict(id=t["id"],lease=t["lease"],data_base64=raw),name)
            return next(w for w in self.call('/state')['fleet']['tasks'] if w["id"]==t["id"])
        original=finish('gpu')
        (self.folder/"assets"/original['asset']).write_bytes(b"altered")
        self.assertIsNone(self.claim("studio"))
        self.call('/fleet/retry/'+original['id'],{})
        finish('gpu')
        task=self.claim('studio')
        self.assertEqual(task['source_base64'],raw)
        self.call('/pause',{'paused':True})
        self.call('/node/finish',dict(id=task['id'],lease=task['lease'],data_base64=raw),'studio')
        output=self.call('/state')['fleet']['tasks'][1]
        (self.folder/"assets"/output['asset']).write_bytes(b"altered")
        self.call('/pause',{'paused':False})
        self.wait(lambda s:s["fleet"]["tasks"][1]["state"]=="blocked")
        self.assertFalse(self.posts)
        self.call('/fleet/retry/'+output['id'],{})
        finish('studio')
        self.wait(lambda s:s['jobs'][-1]['status']=='published')
        self.assertEqual(len(self.posts),1)

    def test_two_nodes_and_publishing_gate(self):
        request=smoke.plan(platforms=["Telegram"],creative="poster",node_copy=True,auto_publish=True,publish_target=self.target)
        self.call('/goals',request)
        self.call('/goals',request)
        self.worker('a')
        self.wait(lambda s:s["jobs"][-1]["status"]=="scheduled")
        self.assertFalse(self.posts)
        task=self.claim('studio')
        self.call('/node/finish',dict(id=task["id"],lease=task["lease"],data_base64="bm90LXBuZw=="),'studio')
        self.assertFalse(self.posts)
        task=self.claim('studio')
        self.call('/node/finish',dict(id=task["id"],lease=task["lease"],data_base64=base64.b64encode(png()).decode()),'studio')
        state=self.wait(lambda s:s['jobs'][-1]['status']=='published')
        self.assertEqual(len(self.posts),1)
        self.assertEqual(len(self.prompts),1)
        self.assertEqual(base64.b64decode(self.posts[0]['media']['data_base64']),png())
        self.assertNotIn('cost_cents',self.prompts[0])
        self.assertEqual(len(state['fleet']['tasks']),2)
        self.call('/fleet/assets/'+task['id'],user="studio",status=401)

    @unittest.skipUnless(os.environ.get("QCO_TEST_MEDIA"),"requires Chromium, Playwright and FFmpeg")
    def test_production_nodes(self):
        self.worker("studio")
        self.worker("gpu")
        self.worker("b")
        self.call('/goals',smoke.plan(platforms=['Telegram'],creative="ai_video",node_copy=True,
                                      auto_publish=True,publish_target=self.target))
        self.call('/goals',smoke.plan(platforms=['小红书'],creative="poster",node_copy=True,product="青屿 · 随行音箱",
                  selling_points="轻便机身，双声道立体声",price_cents=39900))
        s=self.wait(lambda s:all(t["state"]=="done" for t in s["fleet"]["tasks"]) and self.posts,90)
        self.assertEqual(self.images,1)
        self.assertEqual(len(self.prompts),2)
        self.assertEqual(len(self.posts),1)
        self.assertEqual(self.posts[0]['media']['mime_type'],'video/mp4')
        for t in s['fleet']['tasks']:
            if t["cap"] not in ("video","poster"):continue
            data=self.call("/fleet/assets/"+t["id"])
            self.assertEqual(t['size'],len(data))
            path=Path(os.getenv("QCO_TEST_IMAGES",self.tmp.name))
            path.mkdir(parents=True,exist_ok=True)
            out=path/("demo.mp4" if t['cap']=="video" else "poster.png")
            out.write_bytes(data)
            if t["cap"]=="video":
                self.assertEqual(base64.b64decode(self.posts[0]["media"]["data_base64"]),data)
                stream=json.loads(subprocess.check_output(["ffprobe","-v","error","-show_streams","-of","json",out]))['streams'][0]
                self.assertEqual((stream["width"],stream["height"],stream["nb_frames"]),(720,1280,"144"))


if __name__=="__main__":
    unittest.main(verbosity=2)
