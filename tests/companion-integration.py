"""Run with a built Anima binary. Uses isolated state and a fake model transport."""
import datetime
import json
import http.server
import threading
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

binary = str(Path(sys.argv[1]).resolve())
with tempfile.TemporaryDirectory(prefix='anima-companion-test-') as directory:
    root = Path(directory)
    config = root / 'config/anima'
    state = root / 'state/anima'
    config.mkdir(parents=True)
    state.mkdir(parents=True)
    embedding_requests = []
    class Model(http.server.BaseHTTPRequestHandler):
        def do_POST(self):
            body = self.rfile.read(int(self.headers['Content-Length']))
            if self.path.endswith('/embeddings'):
                embedding_requests.append(json.loads(body)['input'])
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b'{"data":[{"embedding":[1,0]}]}')
                return
            (root / 'request.json').write_bytes(body)
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.end_headers()
            self.wfile.write(json.dumps({'choices':[{'message':{'content':'我在，慢慢说。'}}]}).encode())
        def log_message(self, *args):
            pass
    server = http.server.HTTPServer(('127.0.0.1', 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    env = dict(os.environ, XDG_CONFIG_HOME=str(root / 'config'),
               XDG_STATE_HOME=str(root / 'state'), NO_PROXY='127.0.0.1')
    (config / 'config.json').write_text(json.dumps({'llm': {
        'url': f'http://127.0.0.1:{server.server_port}', 'model': 'test', 'wire_api': 'chat'}}))
    timestamp = datetime.datetime.now().astimezone().isoformat()
    records = [dict(time=timestamp, kind=kind, text=text) for kind, text in
               [('preference','PRIVATE_PREFERENCE'),('task-started','PRIVATE_TASK'),
                ('failed','PRIVATE_FAILURE'),('done','PRIVATE_DONE')]]
    (state / 'memory.jsonl').write_text('\n'.join(map(json.dumps, records))+'\n')
    context = json.loads(subprocess.check_output([binary, 'context'], env=env))
    assert context['event_counts']['done'] == 1
    assert context['event_counts']['failed'] == 1
    assert context['event_counts']['task-started'] == 1
    assert len(context['recent_events']) == 3
    for share in [False, True]:
        settings = json.loads((config / 'config.json').read_text())
        settings['embedding'] = dict(url=settings['llm']['url'], model='test')
        settings['persona'] = dict(personality='lover', share_memory=share, share_system_context=True)
        (config / 'config.json').write_text(json.dumps(settings))
        (state / 'conversation.json').unlink(missing_ok=True)
        with (root / 'output').open('w') as output:
            process = subprocess.Popen([binary,'chat','今天想安静地待一会儿'],env=env,
                                       stdout=output,stderr=output)
            try:
                deadline = time.monotonic()+10
                while not (state / 'conversation.json').exists():
                    assert time.monotonic()<deadline, 'chat did not save reply: '+(root / 'output').read_text()
                    time.sleep(.05)
            finally:
                process.terminate()
                process.wait(timeout=5)
        assert embedding_requests == (['今天想安静地待一会儿'] if share else [])
        request = json.loads((root / 'request.json').read_text())
        payload = json.dumps(request, ensure_ascii=False)
        for secret in ['PRIVATE_PREFERENCE','PRIVATE_TASK','PRIVATE_FAILURE','PRIVATE_DONE']:
            assert (secret in payload) == share, (share,secret)
        history = json.loads((state / 'conversation.json').read_text())
        assert history[-1]['content'] == '我在，慢慢说。'
    print('PASS context aggregation, memory privacy gates, preferences, lover prompt, chat persistence')

    def invoke(*args):
        return subprocess.check_output([binary, *args], env=env, text=True, timeout=10)

    def preview():
        return json.loads(invoke('initiative'))['candidate']

    def seed(entries):
        now = datetime.datetime.now().astimezone()
        rows = [dict(time=(now - datetime.timedelta(minutes=age)).isoformat(), kind=kind, text=text)
                for age, kind, text in entries]
        (state / 'memory.jsonl').write_text(''.join(json.dumps(row)+'\n' for row in rows))

    seed([(35, 'failed', 'PRIVATE_JOB · 耗时 2 秒'),
          (25, 'failed', 'PRIVATE_JOB · 耗时 1 秒'),
          (10, 'done', 'PRIVATE_JOB · 耗时 9 秒')])
    assert json.loads(invoke('context'))['phase'] == 'completed'
    candidate = preview()
    assert candidate['source'] == 'task' and '2 次，这次成功' in candidate['question']
    assert 'PRIVATE_JOB' not in candidate['question']
    assert preview() == candidate
    invoke('task-result', 'PRIVATE_JOB', '1', '1')
    assert preview() is None
    assert json.loads(invoke('context'))['phase'] == 'recovering'
    invoke('task-result', 'PRIVATE_JOB', '0', '1')
    assert json.loads(invoke('context'))['phase'] == 'completed'
    seed([(120, 'goal', 'PRIVATE_GOAL')])
    assert preview()['source'] == 'goal'
    assert 'PRIVATE_GOAL' not in preview()['question']
    invoke('goal', 'done', 'PRIVATE_GOAL')
    assert preview() is None
    print('PASS initiative preview, retry recovery, silent short tasks, goal completion')

    def scheduler(entries):
        seed(entries)
        status = state / 'schedule.json'
        status.unlink(missing_ok=True)
        settings = {'persona':dict(interaction_mode='companion', quiet_start=23, quiet_end=7,
                                   model_decisions=False, daily_memory=False)}
        (config / 'config.json').write_text(json.dumps(settings))
        bus = 'unix:path=' + str(root / 'absent-bus')
        isolated = dict(env, WAYLAND_DISPLAY=str(root / 'absent'), ANIMA_MUTE='1',
                        DBUS_SESSION_BUS_ADDRESS=bus, DBUS_SYSTEM_BUS_ADDRESS=bus,
                        XDG_RUNTIME_DIR=str(root))
        isolated.pop('WAYLAND_SOCKET', None)
        process = subprocess.Popen([binary, 'daemon'], env=isolated, stderr=subprocess.DEVNULL)
        try:
            deadline = time.monotonic() + 15
            while not status.exists():
                assert process.poll() is None and time.monotonic() < deadline, 'scheduler did not report status'
                time.sleep(.05)
            return json.loads(invoke('schedule-status'))
        finally:
            process.terminate()
            process.wait(timeout=5)

    pending = scheduler([(55, 'companion-contact', 'chat'), (1, 'companion-contact', 'return')])
    assert pending['pending'] and pending['reason'] in ('inactive', 'quiet-hours'), pending
    assert not pending['stale'] and pending['night_at'] == '22:30'
    assert 210 <= pending['minimum_wait_seconds'] <= 240, pending
    paused = scheduler([(55, 'companion-contact', 'affection'), (10, 'feedback', 'affection:11')])
    assert 2970 <= paused['paused_seconds'] <= 3000, paused
    recent = scheduler([(1, 'companion-contact', 'chat')])
    assert not recent['pending'] and 2610 <= recent['minimum_wait_seconds'] <= 2640, recent
    print('PASS scheduler restart, return conflict, night timing, snooze and recent chat')
