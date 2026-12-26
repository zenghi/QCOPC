"""Optional local load check. Build qcopc in release mode before running.

The 12 workers use the same local mock text service, each with its own grant.
The output reports wall time for this machine, not a performance guarantee.
"""
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import json
import os
import secrets
import subprocess
import sys
import time

if __package__:
    from . import fleet, smoke
else:
    import fleet
    import smoke


class Batch(fleet.Fleet):
    def start(self):
        self.regs = {f"copy{i:02d}": ["copy"] for i in range(12)}
        self.keys.update({n: secrets.token_hex(32) for n in self.regs})
        self.limits = {n: 20 for n in self.regs}
        super().start()

    def exercise(self):
        self.call('/pause', {'paused': True})
        for name in self.regs:
            env = dict(self.env, QCO_SERVER=self.server, QCO_NODE_TOKEN=self.keys[name],
                       QCO_CAPS='copy', QCO_TEXT_URL=self.tools+'/text',
                       QCO_TEXT_MODEL='demo', QCO_TEXT_KEY=self.keys['tool'])
            worker = subprocess.Popen([sys.executable, smoke.ROOT / "node/qcopc_node.py"],
                                      env=env, stdout=subprocess.DEVNULL)
            self.addCleanup(fleet.stop, worker)
        self.wait(lambda s: all(n['online'] for n in s['fleet']['nodes']), 30)
        channels = ['小红书', '微博', 'Telegram', 'Mastodon', '抖音', '淘宝']
        items = [smoke.plan(node_copy=True, platforms=channels, product=f'青屿音箱 A{i:02d}',
                            title=f'春季活动 {i:02d}') for i in range(24)]

        def submit(p):
            self.call('/goals', p)

        with ThreadPoolExecutor(max_workers=4) as pool:
            list(pool.map(submit, items + items[:6]))
        state = self.call('/state')
        self.assertEqual(len(state['goals']), 24)
        self.assertEqual(len(state['fleet']['tasks']), 144)
        self.assertFalse(self.prompts)
        started = time.monotonic()
        self.call('/pause', {'paused': False})
        s = self.wait(lambda s: all(j['status'] in ['done', 'ready', 'blocked']
                                    for j in s['jobs']), 150)
        summary = dict(goals=len(s['goals']), jobs=Counter(j['status'] for j in s['jobs']),
                       assigned=Counter(t['node'] for t in s['fleet']['tasks']),
                       fleet=Counter(t['state'] for t in s['fleet']['tasks']),
                       prompts=len(self.prompts), published=len(self.posts),
                       seconds=round(time.monotonic() - started, 1))
        print(json.dumps(summary, ensure_ascii=False))
        self.assertEqual(len(self.prompts), 144)
        self.assertEqual(len(set((p['product'], p['platform']) for p in self.prompts)), 144)
        self.assertEqual(summary['published'], 0)
        self.assertEqual(summary['jobs'], {'ready': 144, 'done': 48})
        self.assertEqual(summary['fleet'], {'done': 144})
        self.assertEqual(set(summary['assigned']), set(self.regs))
        self.assertLessEqual(max(summary['assigned'].values()), 20)
        self.assertFalse(self.leak)


if __name__ == '__main__':
    smoke.BINARY = smoke.ROOT / "target/release" / ("qcopc.exe" if os.name == "nt" else "qcopc")
    case = Batch()
    try:
        case.setUp()
        case.exercise()
    finally:
        case.doCleanups()
