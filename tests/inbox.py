"""Check the owner-only inbox against one local, fake social bridge."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
import threading
import unittest
import uuid

sys.dont_write_bytecode = True
if __package__:
    from . import smoke
else:
    import smoke


OWNER, BRIDGE = secrets.token_hex(32), secrets.token_hex(32)
MID = str(uuid.uuid4())
SUMMARY = dict(at=1700000000, Telegram=dict(added=4), Mastodon=dict(failed=True))
BODY = '<img src=x onerror="window.inboxBad=1"> 价格？'


class Bridge(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        self.handle_api()

    def do_POST(self):
        self.handle_api()

    def handle_api(self):
        raw = self.rfile.read(int(self.headers.get('Content-Length', 0)))
        self.server.calls.append((self.command, self.path, json.loads(raw) if raw else None))
        if (self.headers.get('Authorization') != 'Bearer '+BRIDGE or
                self.headers.get('Host') != f'127.0.0.1:{self.server.server_port}' or
                any(self.headers.get(k) for k in ('Cookie', 'X-Test', 'X-Forwarded-Host', 'Origin'))):
            self.send_error(403)
            return
        mode = self.server.mode
        if mode == 'redirect':
            self.send_response(302)
            self.send_header('Location', '/unapproved')
            self.end_headers()
            return
        if mode == 'error':
            self.send_response(401)
            data = {'error': 'upstream-private '+BRIDGE}
        elif mode == 'oversized':
            self.send_response(200)
            data = {'unexpected': 'x' * (4*1024*1024)}
        elif self.path.startswith('/inbox?page='):
            self.send_response(200)
            def item(text, key):
                return dict(id=key, sender='sender@private.example', platform='Telegram',
                            kind='私信', text=text, receipt='tg:456789123:998', sent_at=1765000000,
                            reply_status='open', extra='upstream-private')
            data = dict(last_sync=SUMMARY, auto_reply=False, interval=None, internal=BRIDGE,
                        items=[item(BODY, MID), item(BRIDGE, str(uuid.uuid4())),
                               item('联系电话 13812345678', str(uuid.uuid4()))])
        elif self.path == '/sync':
            self.send_response(200)
            data = dict(SUMMARY, private=BRIDGE)
        elif self.path == '/inbox/'+MID+'/reply':
            self.send_response(200)
            data = dict(replied=True, receipt_id='tg:456789123:114', internal=BRIDGE)
        else:
            self.send_error(404)
            return
        self.end_headers()
        try:
            self.wfile.write(json.dumps(data).encode())
        except (BrokenPipeError, ConnectionResetError):
            pass


class Inbox(unittest.TestCase):
    def setUp(self):
        self.bridge = b = ThreadingHTTPServer(('127.0.0.1', 0), Bridge)
        b.calls, b.mode = [], ''
        self.addCleanup(b.server_close)
        threading.Thread(target=b.serve_forever, daemon=True).start()
        self.addCleanup(b.shutdown)
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.data = Path(tmp.name)
        self.addCleanup(self.check_private)
        self.addCleanup(self.stop)
        self.proc = None
        self.start()

    def check_private(self):
        for file in self.data.glob('*.sqlite*'):
            data = file.read_bytes()
            self.assertFalse(any(k.encode() in data for k in (OWNER, BRIDGE, MID, 'upstream-private', 'inboxBad')))

    def stop(self):
        if self.proc is not None:
            self.proc.terminate()
            self.proc.wait(timeout=10)
            self.proc.stdout.close()
            self.proc = None

    def start(self, enabled=True):
        self.stop()
        env = {k: v for k, v in os.environ.items() if not k.startswith('QCO_')}
        env.update(QCO_BIND='127.0.0.1:0', QCO_DATA_DIR=str(self.data), QCO_TOKEN=OWNER,
                   QCO_SOCIAL_PORT=str(self.bridge.server_port))
        if enabled:
            env['QCO_SOCIAL_INBOX_TOKEN'] = BRIDGE
        self.proc = subprocess.Popen([str(smoke.BINARY)], env=env, text=True, stdout=subprocess.PIPE)
        self.port = int(self.proc.stdout.readline().strip().split(':')[-1])

    def api(self, route, payload=None, code=200, token=OWNER, method=None):
        headers = {'Authorization': 'Bearer '+token, 'Content-Type': 'application/json',
                   'Cookie': 'junk', 'X-Forwarded-Host': 'example.invalid', 'X-Test': 'must-not-pass'}
        conn = HTTPConnection('127.0.0.1', self.port, timeout=10)
        try:
            conn.request(method or ('GET' if payload is None else 'POST'), '/api/'+route,
                         json.dumps(payload).encode() if payload is not None else None, headers)
            res = conn.getresponse()
            text = res.read().decode()
        finally:
            conn.close()
        self.assertEqual(res.status, code)
        self.assertFalse(any(k in text for k in (BRIDGE, OWNER, 'upstream-private', 'sender@private',
                                                 '13812345678', 'tg:456789123')))
        return json.loads(text) if text else {}

    def test_assignment_boundary(self):
        self.assertTrue(self.api('state')['inbox'])
        self.assertEqual(self.bridge.calls, [])
        data = self.api('inbox')
        self.assertEqual(data['items'][0]['text'], BODY)
        self.assertEqual([m['reply_status'] for m in data['items']], ['open', 'hidden', 'hidden'])
        self.api('inbox/page/3')
        self.assertEqual(self.api('inbox/sync', {})['Telegram']['added'], 4)
        msg = {'text': '您好'}
        self.assertEqual(self.api(f'inbox/{MID}/reply', msg), {'replied': True})
        self.assertEqual(self.bridge.calls, [('GET','/inbox?page=0',None), ('GET','/inbox?page=3',None),
            ('POST','/sync',{}), ('POST',f'/inbox/{MID}/reply',msg)])
        state = json.dumps(self.api('state'))
        self.assertNotIn('inboxBad', state)
        self.assertNotIn(MID, state)

    def test_pause_permit(self):
        self.api('inbox/permit',code=401)
        self.assertEqual(self.api('inbox/permit',token=BRIDGE),{'enabled':True})
        self.api('emergency-pause',{},token=BRIDGE,code=401)
        self.assertEqual(self.api('emergency-pause',{}),{'paused':True})
        self.assertEqual(self.api('inbox/permit',token=BRIDGE),{'enabled':False})
        self.start(False)
        self.api('inbox/permit',token=BRIDGE,code=401)

    def test_disabled_and_paused(self):
        self.api('inbox', token=BRIDGE, code=401)
        self.api('pause', {'paused':True})
        self.api('inbox/sync', {}, code=409)
        self.api(f'inbox/{MID}/reply', {'text':'回复'}, code=409)
        self.assertEqual(self.bridge.calls, [])
        self.assertTrue(self.api('inbox')['paused'])
        self.start(False)
        self.assertFalse(self.api('state')['inbox'])
        self.api('inbox', code=503)
        self.assertEqual(len(self.bridge.calls), 1)

    def test_rejected_requests(self):
        for path in ('inbox?target=example.invalid','inbox/page/999999','inbox/page/%31','inbox/page/0?extra=1'):
            self.api(path, code=400)
        self.api('inbox/sync', {'token': OWNER}, code=400)
        self.api('inbox/invalid/reply', {'text':'测试'}, code=400)
        self.api('inbox', {}, code=405)
        self.api('inbox', code=400, method='HEAD')
        for message in ({'text':'回复','chat_id':1}, {'text':OWNER}, {'text':BRIDGE}, {'text':'\t'}, {'text':'x'*501}):
            self.api(f'inbox/{MID}/reply', message, code=400)
        self.assertEqual(self.bridge.calls, [])

    def test_errors_and_redirects(self):
        for mode in ('redirect','error','oversized'):
            self.bridge.mode = mode
            self.api('inbox', code=502)
        self.assertEqual(len(self.bridge.calls), 3)


if __name__ == '__main__':
    unittest.main()
