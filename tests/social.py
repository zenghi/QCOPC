"""Loopback-only integration tests. The fake provider exists only in the Rust test build."""
import base64
import json
import os
from pathlib import Path
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlsplit, parse_qs
import subprocess
import secrets
import tempfile
import threading
import time
import unittest
import sys
import uuid


sys.dont_write_bytecode = True
if __package__:
    from . import smoke
else:
    import smoke


ROOT = Path(__file__).resolve().parents[1]
LOCAL = '127.0.0.1'
POST, OWNER, BOT, MASTO, WX = [secrets.token_hex(24) for _ in range(5)]
BOT = '321:' + BOT
PNG = base64.b64decode('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=')
MP4 = b'\0\0\0\x18ftypisom' + bytes(32)
CLIENT_ENV = dict(QCO_PUBLISH_TOKEN=POST, QCO_SOCIAL_INBOX_TOKEN=OWNER,
                  QCO_SOCIAL_PORT='0', QCO_TG_BOT_TOKEN=BOT, QCO_TG_CHAT_ID='-10011',
                  QCO_TG_DISCUSSION_ID='-10022', QCO_MASTODON_URL='https://test.invalid',
                  QCO_MASTODON_ACCOUNT_ID='601', QCO_MASTODON_TOKEN=MASTO,
                  QCO_WECHAT_APP_ID='wx1234', QCO_WECHAT_SECRET=WX, QCO_WECHAT_THUMB_ID='cover-1')


SCOPES={"Telegram":"tg:321:-10011:-10022","Mastodon":"md:https://test.invalid:601"}


def job(platform='Telegram', data=None, mime='image/png'):
    item = dict(job_id=str(uuid.uuid4()), platform=platform, product='耳机',
                draft=dict(title='配色介绍', body='蓝色和白色两种配色', asset='使用实拍素材', kind='介绍'))
    if data is not None:
        item['media'] = dict(mime_type=mime, data_base64=base64.b64encode(data).decode())
    return item


def message(num, chat=40, text='商品详情', bot=False):
    return {'update_id': num, 'message': {
        'message_id': num, 'date': int(time.time()),
        'from': {'id': 40, 'is_bot': bot, 'username': 'tester'},
        'text': text, 'chat': {'id': chat, 'type': 'private' if chat > 0 else 'supergroup'}}}


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        self.do_POST()

    def do_POST(self):
        try:
            code, response = self.handle_api()
        except Exception as error:
            self.server.errors.append(type(error).__name__)
            code, response = 500, {}
        self.send_response(code)
        if code == 302:
            self.send_header('Location', '/unexpected')
        self.end_headers()
        self.wfile.write(json.dumps(response).encode())

    def handle_api(self):
        url = urlsplit(self.path)
        data = self.rfile.read(int(self.headers.get('Content-Length', 0)))
        kind = self.headers.get('Content-Type', '')
        auth = self.headers.get('Authorization')
        body = json.loads(data) if 'json' in kind else {}
        endpoint = url.path.split('/')[-1]
        server = self.server
        server.calls.append(endpoint)
        assert POST.encode() not in data and OWNER.encode() not in data
        if url.path == '/api/inbox/permit':
            assert auth == 'Bearer ' + OWNER and self.command == 'GET' and not data and not url.query
            return server.permit
        if url.path.startswith('/bot' + BOT + '/'):
            assert not auth and self.command == 'POST'
            if endpoint == 'getUpdates':
                assert body['allowed_updates'] == ['message']
                server.offsets.append(body['offset'])
                return 200, dict(ok=True, result=server.batch)
            if endpoint == 'sendMessage':
                chat = body['chat_id']
                if chat == -10011:
                    assert 'reply_parameters' not in body
                else:
                    assert chat in (40, -10022) and body['reply_parameters']['message_id'] > 0
                if body['text'] == '模拟未知':
                    return 200, dict(ok=False, description=BOT)
            else:
                chat = -10011
                assert endpoint in ('sendVideo', 'sendPhoto')
                assert 'multipart/form-data' in kind and b'-10011' in data and b'name="caption"' in data
                if endpoint == 'sendVideo':
                    if hasattr(server,'uploads'):
                        server.uploads['Telegram']=data
                    else:
                        assert MP4 in data
                    assert b'video/mp4' in data and b'name="video"' in data
                else:
                    assert PNG in data and b'image/png' in data and b'name="photo"' in data
            return 200, dict(ok=True, result=dict(message_id=10000+len(server.calls), chat=dict(id=chat)))
        if url.path.startswith('/cgi-bin/'):
            assert not auth and self.command == 'POST'
            if endpoint == 'stable_token':
                assert body == dict(appid='wx1234', secret=WX, grant_type='client_credential', force_refresh=False)
                return 200, dict(access_token='local-only')
            assert url.path == '/cgi-bin/draft/add' and parse_qs(url.query) == {'access_token': ['local-only']}
            article, = body['articles']
            assert article['thumb_media_id'] == 'cover-1'
            assert article['content'] == '<p>测试</p><p>&lt;图片&gt;</p>'
            return 200, dict(media_id='draft-1')
        assert auth == 'Bearer ' + MASTO and url.path.startswith('/api/')
        if endpoint == 'verify_credentials':
            return 200, dict(id=server.account)
        if endpoint == 'notifications':
            assert parse_qs(url.query)['types[]'] == ['mention']
            profile = dict(id='111', acct='test@example.org', bot=False)
            note = dict(id='88', visibility='public', in_reply_to_id='77', account=profile,
                        content='<p>Hello!</p>')
            return 200, [dict(id='42', type='mention', account=profile, status=note)]
        if endpoint == 'media':
            assert self.command == 'POST' and b'name="file"' in data
            if hasattr(server,'uploads'):
                assert b'video/mp4' in data
                server.uploads['Mastodon']=data
            else:
                assert PNG in data
            return 202, dict(id='991', url=None)
        if endpoint == '991':
            assert self.command == 'GET'
            return 200, dict(id='991', url='https://test.invalid/img')
        assert endpoint == 'statuses' and self.headers.get('Idempotency-Key')
        if 'in_reply_to_id' in body:
            assert body['in_reply_to_id'] == '88' and body['visibility'] == 'direct'
            assert body['status'].startswith('@test@example.org ')
        else:
            assert body['visibility'] == 'public'
            if 'media_ids' in body:
                assert body['media_ids'] == ['991']
        return 200, dict(id=str(80000+len(server.calls)), account=dict(id='601'),
                         visibility=body['visibility'], in_reply_to_id=body.get('in_reply_to_id'),
                         media_attachments=[{'id': '991'}])


def test_binary():
    cmd = ['cargo', 'test', '--locked', '--bin', 'qcopc-social', '--no-run', '--message-format=json']
    records = subprocess.check_output(cmd, text=True, cwd=ROOT)
    for record in map(json.loads, records.splitlines()):
        if record.get('executable') and record['target']['name'] == 'qcopc-social':
            return record['executable']
    raise RuntimeError('missing test binary')


class Social(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.binary = test_binary()

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.provider = p = ThreadingHTTPServer((LOCAL, 0), Provider)
        p.calls, p.errors, p.offsets, p.batch, p.account = [], [], [], [], '601'
        self.addCleanup(self.assertEqual, p.errors, [])
        self.addCleanup(p.server_close)
        threading.Thread(target=p.serve_forever, daemon=True).start()
        self.addCleanup(p.shutdown)
        self.env = {k: v for k, v in os.environ.items() if not k.startswith('QCO_')}
        self.env.update(CLIENT_ENV, QCO_DATA_DIR=tmp.name,
                        QCO_SOCIAL_ENABLE='1', QCO_TEST_SOCIAL_PORT=str(p.server_port))
        self.proc = None
        self.addCleanup(self.check_disk)
        self.addCleanup(self.stop)

    def check_disk(self):
        for file in Path(self.env["QCO_DATA_DIR"]).glob("social.sqlite*"):
            raw = file.read_bytes()
            self.assertFalse(any(key.encode() in raw for key in (POST, OWNER, BOT, MASTO, WX)),
                             "credential stored in the bridge database")

    def stop(self):
        if self.proc is not None:
            self.proc.terminate()
            self.proc.wait(timeout=10)
            self.proc.stdout.close()
            self.proc = None

    def start(self, **changes):
        self.stop()
        self.env.update(changes)
        self.proc = subprocess.Popen([self.binary, '--exact', 'local_test_server', '--nocapture'],
                                     env=self.env, stdout=subprocess.PIPE, text=True)
        for line in self.proc.stdout:
            if 'http://127.0.0.1:' in line:
                self.port = int(line.strip().split(':')[-1])
                return
        self.fail('bridge exited before announcing port')

    def api(self, path, data=None, token=OWNER, code=200, **headers):
        conn = HTTPConnection(LOCAL, self.port, timeout=15)
        headers.update(Authorization='Bearer '+token)
        if data is not None:
            headers['Content-Type'] = 'application/json'
        conn.request('POST' if data is not None else 'GET', path,
                     json.dumps(data).encode() if data is not None else None, headers=headers)
        res = conn.getresponse()
        text = res.read().decode()
        conn.close()
        self.assertEqual(res.status, code, text[:100])
        self.assertFalse(any(k in text for k in (POST, OWNER, BOT, MASTO, WX)))
        return json.loads(text) if text else {}

    def post(self, payload, code=200, key=None):
        return self.api('/posts', payload, POST, code, **{'Idempotency-Key': key or payload['job_id'],'X-QCOPC-Scope': SCOPES.get(payload['platform'],'invalid')})

    def test_changed_channel_cannot_consume_prior_consent(self):
        self.start(QCO_TG_CHAT_ID="-10099")
        self.post(job(),412)
        self.assertFalse(self.provider.calls)

    def test_host_dispatch(self):
        self.start()
        self.assertTrue(smoke.BINARY.is_file(), "Build qcopc before running this test")
        host = smoke.Smoke()
        host.token = secrets.token_hex(32)
        env = {k: v for k, v in os.environ.items() if not k.startswith('QCO_')}
        env.update(QCO_BIND=LOCAL + ':0', QCO_DATA_DIR=self.env['QCO_DATA_DIR'], QCO_TOKEN=host.token,
                   QCO_PUBLISH_URL=f'http://{LOCAL}:{self.port}/posts', QCO_PUBLISH_ACCOUNT='brand',
                   QCO_PUBLISH_TOKEN=POST, QCO_PUBLISH_SCOPES=json.dumps(SCOPES), QCO_PUBLISH_ALLOWLIST='Telegram,Mastodon')
        host.process = subprocess.Popen([str(smoke.BINARY)], stdout=subprocess.PIPE, env=env, text=True)
        try:
            host.port = int(host.process.stdout.readline().strip().split(':')[-1])
            state = host.api('/state')
            host.api('/goals', smoke.plan(platforms=['Telegram', 'Mastodon'], auto_publish=True,
                                          publish_target=state['publish_target']))
            result = host.wait_for(lambda st: sum(j['status'] == 'published' for j in st['jobs']) == 2)
            ids = {j['platform']: j['receipt'] for j in result['jobs']}
            self.assertTrue(ids['Telegram'].startswith('tg:-10011:'))
            self.assertTrue(ids['Mastodon'].startswith('mastodon:'))
            self.assertEqual(self.provider.calls.count('statuses'), 1)
            self.assertEqual(self.provider.calls.count('sendMessage'), 1)
        finally:
            host.stop()
            host.process.stdout.close()

    def test_media_and_receipts(self):
        self.start()
        p = self.provider
        for item in [job(), job(data=PNG), job(data=MP4 + bytes(512*1024), mime='video/mp4'),
                     job('Mastodon'), job('Mastodon', PNG)]:
            result = self.post(item)
            self.assertTrue(result['published'] and result['receipt_id'])
            count = len(p.calls)
            self.assertEqual(result, self.post(item))
            self.assertEqual(count, len(p.calls))
        self.start()
        self.assertEqual(result, self.post(item))
        self.post(dict(item, product='改动'), 409)
        self.assertEqual(count, len(p.calls))
        for target in ['sendPhoto', 'sendVideo', 'sendMessage', 'media', '991']:
            self.assertEqual(p.calls.count(target), 1)
        self.assertEqual(p.calls.count('statuses'), 2)
        p.account = '602'
        self.post(job('Mastodon'), 502)
        self.assertEqual(p.calls.count('statuses'), 2)

    def test_refusals(self):
        self.start()
        self.api('/inbox', token=POST, code=401)
        self.api('/inbox', code=403, Origin='https://test.invalid')
        self.api('/posts', job(), code=401)
        self.post(job(), key='mismatch', code=400)
        self.post(job('X'), 400)
        self.post(job(data=b'not-a-png'), 400)
        self.post(job(data=PNG + bytes(2*1024*1024)), 400)
        self.post(job(data=MP4 + bytes(8*1024*1024), mime='video/mp4'), 400)
        self.post(dict(job(), product=MASTO), 400)
        self.assertEqual(self.provider.calls, [])
        item = job()
        item['draft']['body'] = '模拟未知'
        self.post(item, 502)
        self.start()
        self.post(item, 409)
        self.assertEqual(self.provider.calls, ['sendMessage'])

    def test_inbox(self):
        self.start()
        p = self.provider
        p.batch = [message(11), message(12, -10022), message(13, bot=True), message(14, -99)]
        self.api('/sync', {})
        rows = self.api('/inbox')['items']
        self.assertEqual(len(rows), 3)
        self.assertEqual({x['kind'] for x in rows}, {'私信', '讨论组', '评论'})
        self.start()
        self.api('/sync', {})
        self.assertEqual(p.offsets, [0, 15])
        self.assertEqual(len(self.api('/inbox')['items']), 3)
        self.assertNotIn('sendMessage', p.calls)
        for row in rows:
            path = '/inbox/' + row['id'] + '/reply'
            self.api(path, {'text': '测试', 'chat_id': 40}, code=400)
            approved = self.api(path, {'text': '收到'})
            self.assertEqual(approved, self.api(path, {'text': '收到'}))
            self.api(path, {'text': '再次'}, code=409)
        self.assertEqual(p.calls.count('sendMessage'), 2)
        self.assertEqual(p.calls.count('statuses'), 1)
        self.assertTrue(all(i['reply_status']=='sent' for i in self.api('/inbox')['items']))

    def test_auto_reply(self):
        self.start(QCO_TG_AUTO_REPLY=json.dumps(dict(trigger='帮助', reply='请告知具体型号')))
        time.sleep(1.1)
        p = self.provider
        p.batch = [message(15, text='帮助'), message(16, text='帮助'), message(17, -10022, '帮助'),
                   message(18, text='我需要帮助')]
        self.api('/sync', {})
        self.api('/sync', {})
        self.assertEqual(p.calls.count('sendMessage'), 1)

    def test_auto_reply_permit(self):
        p = self.provider
        self.start(QCO_SOCIAL_CONTROL_PORT=str(p.server_port),
                   QCO_TG_AUTO_REPLY=json.dumps(dict(trigger='帮助', reply='请告知具体型号')))
        time.sleep(1.1)
        decisions = [(200, {'enabled':False}), (401, {'enabled':True}),
                     (302, {'enabled':True}), (200, {'enabled':'true'}),
                     (200, {'enabled':True,'extra':True}), (200, {'enabled':True})]
        for i, permit in enumerate(decisions):
            p.permit = permit
            p.batch = [message(70+i, text='帮助')]
            self.api('/sync', {})
            self.assertEqual(p.calls.count('permit'), i+1)
            self.assertEqual(p.calls.count('sendMessage'), int(i==len(decisions)-1))
        items = [m for m in self.api('/inbox')['items'] if m['platform']=='Telegram']
        self.assertEqual(sum(m['reply_status']=='open' for m in items), len(decisions)-1)
        self.assertNotIn('unexpected', p.calls)
        # A withheld auto-answer can still be handled explicitly by the owner.
        entry = next(m for m in items if m['reply_status']=='open')
        self.api('/inbox/'+entry['id']+'/reply', {'text':'人工回复'})
        self.assertEqual(p.calls.count('sendMessage'), 2)
        self.assertEqual(p.calls.count('permit'), len(decisions))

    def test_control_offline_never_replies(self):
        import socket
        with socket.socket() as offline:
            offline.bind((LOCAL, 0))
            self.start(QCO_SOCIAL_CONTROL_PORT=str(offline.getsockname()[1]),
                       QCO_TG_AUTO_REPLY=json.dumps(dict(trigger='帮助', reply='说明')))
            time.sleep(1.1)
            self.provider.batch = [message(61, text='帮助')]
            result = self.api('/sync', {})
            self.assertEqual(result['Telegram']['answered'], 0)
            self.assertNotIn('sendMessage', self.provider.calls)
            entries = self.api('/inbox')['items']
            self.assertTrue(any(m['platform']=='Telegram' and m['reply_status']=='open' for m in entries))

    def test_wechat_draft(self):
        self.start()
        article = dict(request_id=str(uuid.uuid4()), title='新品介绍', content='测试\n<图片>')
        for _ in range(2):
            saved = self.api('/wechat/drafts', article)
            self.assertEqual(saved, dict(draft_saved=True, media_id='draft-1'))
        self.assertEqual(self.provider.calls, ['stable_token', 'add'])


if __name__ == '__main__':
    unittest.main()
