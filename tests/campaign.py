"""Full loopback campaign, including both Rust services and real media.

Only the upstream model and platform endpoints are simulated. Needs the same
local dependencies as the optional QCO_TEST_MEDIA=1 fleet test.
"""
import json
import time
import unittest

if __package__:
    from . import fleet, smoke, social
else:
    import fleet
    import smoke
    import social


class Campaign(unittest.TestCase):
    def test_video_distribution_inbox_and_replay(self):
        bridge = social.Social()
        bridge.setUpClass()
        self.addCleanup(bridge.doCleanups)
        bridge.setUp()
        bridge.provider.uploads = {}
        bridge.start(QCO_TG_AUTO_REPLY=json.dumps(dict(trigger='产品介绍', reply='请告知产品型号')))
        host = fleet.Fleet()
        self.addCleanup(host.doCleanups)
        host.bridge_env = dict(
            QCO_PUBLISH_TOKEN=social.POST,
            QCO_PUBLISH_SCOPES=json.dumps(social.SCOPES),
            QCO_PUBLISH_ALLOWLIST="Telegram,Mastodon",
            QCO_PUBLISH_URL=f"http://127.0.0.1:{bridge.port}/posts",
            QCO_SOCIAL_INBOX_TOKEN=social.OWNER, QCO_SOCIAL_PORT=str(bridge.port))
        host.setUp()
        for node in ('a', 'b', 'studio'):
            host.worker(node)
        host.wait(lambda s: sum(n['online'] for n in s['fleet']['nodes']) == 3)
        goal = smoke.plan(platforms=['Telegram', 'Mastodon'], node_copy=True,
                          creative='video', auto_publish=True, publish_target=host.target)
        host.call('/goals', goal)
        host.call('/goals', goal)
        state = host.wait(lambda s: sum(j['status'] == 'published' for j in s['jobs']) == 2, 110)
        video, = [t for t in state['fleet']['tasks'] if t['cap'] == 'video']
        data = host.call('/fleet/assets/' + video['id'])
        self.assertEqual(data[4:8], b'ftyp')
        self.assertEqual(len(host.prompts), 2)
        self.assertEqual(set(bridge.provider.uploads), {'Telegram', 'Mastodon'})
        for raw in bridge.provider.uploads.values():
            self.assertTrue(data in raw, 'published bytes differ from the owner preview')
        self.assertFalse(host.leak)
        self.assertEqual(bridge.provider.errors, [])
        self.assertTrue(bridge.provider.calls.count('sendVideo') == bridge.provider.calls.count('statuses') == 1)

        # A new inbound message can only receive one automatic response, even
        # if the provider redelivers the update on the next sync.
        time.sleep(1.1)
        bridge.provider.batch = [social.message(10, text='产品介绍')]
        for _ in range(2):
            host.call('/inbox/sync', {})
        rows = host.call('/inbox')['items']
        self.assertEqual(next(r for r in rows if r['platform'] == 'Telegram')['reply_status'], 'sent')
        self.assertEqual(bridge.provider.calls.count('sendMessage'), 1)
        self.assertEqual(bridge.provider.errors, [])
        self.assertEqual(state['events'], host.call('/state')['events'])


if __name__ == '__main__':
    unittest.main(verbosity=2)
