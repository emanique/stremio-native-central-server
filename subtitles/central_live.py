#!/usr/bin/env python3
"""Central Subtitle "ao vivo": Portuguese subtitles made while a film is being watched.

Usage: central_live.py VIDEO_URL SESSION_DIR

The server writes SESSION_DIR/control.json ({"viewers": [seconds, ...], "touched": epoch})
each time a player asks for the subtitles: one place for each person watching this film.
Whoever is closest to running out of subtitles is served first, here and among the sessions
of other films (SESSION_DIR/../*/urgent). This worker keeps the film's audio transcribed and
translated in blocks of 10 s, from the one that holds "t" up to AHEAD seconds after it,
so a seek starts again at the new place. Close to "t" few are made at a time, to be
on the screen soon; further ahead more, which is faster and hears more context. Blocks already made are kept while the
session lives. It writes SESSION_DIR/cues.json and status.json, and stops by itself
IDLE seconds after the last request (the server then deletes the folder).

A film that brings its own English subtitles is not listened to: the same blocks are read
from them, only around the place being watched, because the film may still be downloading.

whisper.cpp runs as whisper-server (model loaded once, GPU build when there is one) and
the translator is loaded once, so each block takes a few seconds.
"""
import glob, json, os, socket, subprocess, sys, tempfile, time, urllib.request, uuid

import central_text
import platform_tools

HOME = os.path.expanduser('~')
BASE = os.path.dirname(os.path.abspath(__file__))
WHISPER = os.environ.get('CENTRAL_WHISPER_DIR') or next(
    (d for d in (os.path.join(BASE, 'whisper'),) if os.path.isdir(d)), os.path.join(HOME, 'whisper.cpp'))
MODEL = os.environ.get('CENTRAL_WHISPER_MODEL', 'small')
# Three times faster, with more mistakes, and it needs long parts: only for a viewer short of
# subtitles while other films are being listened to as well. MODEL alone keeps up with two films.
QUICK_MODEL = os.environ.get('CENTRAL_WHISPER_QUICK', 'base.en')
THREADS = os.environ.get('CENTRAL_THREADS') or str(max(1, min(8, (os.cpu_count() or 4) // 2)))
EXE = '.exe' if os.name == 'nt' else ''
BLOCK = 10
# Whisper hears 30 s at a time and a shorter part takes almost as long: 2 blocks and their PAD
# fill one of those, 5 fill two.
TOGETHER_NEAR = 2  # blocks heard at once close to the place being watched
TOGETHER = 5  # the same, when there is time
READ_TOGETHER = 6  # the same, when they are read from the film's own subtitles
SHIFT = 100  # seconds added while a part is cut, taken off when it is read
READ_AFTER = 4  # seconds read after a block: -shortest can leave out a line that goes past the end
READ_PAD = 8  # seconds read before a block, for a subtitle that is already on the screen
SILENT = 120  # seconds without a line after which the film's own subtitles are given up
NEAR = 20  # seconds after the place being watched in which a session goes before the others
SAFE = 60  # the same, in which QUICK_MODEL is used when other films are being listened to
SOON = 5  # the same, in which blocks are read one by one, to be on the screen sooner
AHEAD = int(os.environ.get('CENTRAL_LIVE_AHEAD', '180'))
# The films are in English: no language detection, always English -> Portuguese.
PAD = 3  # seconds of audio taken on each side of a block, so a sentence across the edge is not cut
IDLE = int(os.environ.get('CENTRAL_LIVE_IDLE', '300'))

video, sdir = sys.argv[1], sys.argv[2]
os.makedirs(sdir, exist_ok=True)
state = {'stage': 'starting', 'block': BLOCK, 'language': None, 'done': [], 'working': None, 'error': None}
cues = []  # [start, end, text_pt]


def write_json(name, value):
    tmp = os.path.join(sdir, name + '.tmp')
    with open(tmp, 'w', encoding='utf-8') as f:
        json.dump(value, f, ensure_ascii=False)
    os.replace(tmp, os.path.join(sdir, name))


def status(**kw):
    state.update(kw)
    write_json('status.json', state)


def control():
    try:
        with open(os.path.join(sdir, 'control.json')) as f:
            c = json.load(f)
        return [float(t) for t in c.get('viewers') or [c.get('t') or 0]], float(c.get('touched') or 0)
    except Exception:  # noqa: BLE001
        return [0.0], time.time()


def urgent(on):
    """Tells the sessions of other films that somebody here is about to have no subtitles."""
    path = os.path.join(sdir, 'urgent')
    if on:
        open(path, 'w').close()
    elif os.path.exists(path):
        os.remove(path)


def others(name, seconds):
    """Whether the session of another film left this mark in the last seconds."""
    here = os.path.abspath(sdir)
    for path in glob.glob(os.path.join(glob.escape(os.path.dirname(here)), '*', name)):
        try:
            if os.path.dirname(path) != here and time.time() - os.path.getmtime(path) < seconds:
                return True
        except OSError:
            pass  # just finished
    return False


def next_block(places, done, retry_at, cost):
    """(block, place of the viewer it is for), or None. A block takes `cost` seconds to make: one
    that would be ready only after it was watched waits for the next two, or the subtitles would
    run behind the film for ever."""
    best = None
    for t in places:
        now, last = int(t // BLOCK), int(t // BLOCK) + AHEAD // BLOCK
        first = int((t + cost) // BLOCK)
        order = [first, first + 1, *range(now, first), *range(first + 2, last + 1)]
        todo = next((k for k in order if k not in done and retry_at.get(k, 0) <= time.time()), None)
        if todo is not None and (best is None or todo * BLOCK - t < best[0] * BLOCK - best[1]):
            best = (todo, t)
    return best


def free_port():
    s = socket.socket()
    s.bind(('127.0.0.1', 0))
    p = s.getsockname()[1]
    s.close()
    return p


def model_path(model):
    return os.path.join(WHISPER, 'models', f'ggml-{model}.bin')


def whisper_cmd(port, model):
    exe = next((c for c in (
        os.environ.get('CENTRAL_WHISPER_SERVER') or '',
        os.path.join(WHISPER, 'bin', 'whisper-server' + EXE),
        os.path.join(WHISPER, 'build-vk', 'bin', 'whisper-server'),
        os.path.join(WHISPER, 'build', 'bin', 'whisper-server'),
    ) if c and os.path.exists(c)), None)
    if not exe:
        raise RuntimeError('whisper-server not found')
    cmd = [exe, '-m', model_path(model), '-t', THREADS,
           '--host', '127.0.0.1', '--port', str(port), '-l', 'en']
    vad = sorted(glob.glob(os.path.join(WHISPER, 'models', 'ggml-silero-*.bin')))
    if vad:
        cmd += ['--vad', '-vm', vad[-1]]
    return cmd


def inference(port, wav, seconds, quick=False):
    boundary = uuid.uuid4().hex
    fields = {'response_format': 'verbose_json', 'language': 'en', 'temperature': '0.0',
              # Without this the server also listens to everything once more to guess the language.
              'no_language_probabilities': 'true'}
    if seconds <= 17:
        fields['audio_ctx'] = '850'  # 17 s instead of 30: short audio takes almost half the time
    if quick:
        fields['temperature_inc'] = '0.0'  # no second and third try on a difficult part
    body = b''
    for k, v in fields.items():
        body += f'--{boundary}\r\nContent-Disposition: form-data; name="{k}"\r\n\r\n{v}\r\n'.encode()
    with open(wav, 'rb') as f:
        data = f.read()
    body += (f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="a.wav"\r\n'
             'Content-Type: audio/wav\r\n\r\n').encode() + data + f'\r\n--{boundary}--\r\n'.encode()
    req = urllib.request.Request(f'http://127.0.0.1:{port}/inference', data=body,
                                 headers={'Content-Type': f'multipart/form-data; boundary={boundary}'})
    with urllib.request.urlopen(req, timeout=120) as r:
        return json.loads(r.read().decode('utf-8', 'replace'))


def wait_ready(port, proc):
    for _ in range(120):
        if proc.poll() is not None:
            raise RuntimeError('whisper-server stopped')
        try:
            socket.create_connection(('127.0.0.1', port), timeout=1).close()
            return
        except OSError:
            time.sleep(0.5)
    raise RuntimeError('whisper-server did not start')


def play_position(start, end):
    """False when what is being heard is no longer needed: the player went to another place."""
    places, touched = control()
    return any(end > t and start <= t + AHEAD for t in places) and time.time() - touched <= IDLE


def cut(args, out, needed):
    """Runs ffmpeg for a part of the film. The film may still be downloading: ffmpeg then waits for it."""
    if os.path.exists(out):
        os.remove(out)
    proc = subprocess.Popen(['ffmpeg', '-y', '-loglevel', 'error', *args, out], stdin=subprocess.DEVNULL)
    began = time.time()
    while proc.poll() is None:
        waited = time.time() - began
        if waited > 60 or not needed():
            proc.kill()
            proc.wait()
            return False
        if waited > 3 and state['stage'] != 'waiting':
            status(stage='waiting')
            urgent(False)  # it is the download that is late: the others need not wait
        time.sleep(0.1 if waited < 2 else 0.5)
    return proc.returncode == 0 and os.path.exists(out)


def cut_audio(start, seconds, wav, needed):
    return cut(['-ss', str(start), '-t', str(seconds), '-i', video, '-map', '0:a:0', '-vn', '-ac', '1', '-ar', '16000'],
               wav, needed) and os.path.getsize(wav) >= 2000


def cut_subtitles(track, start, seconds, srt, needed):
    # Subtitles alone would make ffmpeg read on until the next line after the end, which may be
    # minutes away and not downloaded yet: with the sound beside them, -shortest stops it in time.
    # SHIFT keeps a line that began before the part above zero, or ffmpeg would move all of them.
    part = srt + '.mkv'
    if not cut(['-ss', str(start), '-t', str(seconds), '-i', video, '-map', '0:a:0', '-map', f'0:{track}',
                '-c:a', 'pcm_s16le', '-ac', '1', '-ar', '8000', '-c:s', 'srt', '-shortest', '-output_ts_offset', str(SHIFT)], part, needed):
        return False
    return cut(['-copyts', '-i', part, '-map', '0:s:0', '-c:s', 'srt'], srt, needed)


class Whisper:
    """whisper-server, started only when the film has to be listened to."""

    def __init__(self, model):
        self.model = model
        self.port = free_port()
        self.proc = platform_tools.start_bound(whisper_cmd(self.port, model))
        wait_ready(self.port, self.proc)

    def stop(self):
        self.proc.terminate()
        try:
            self.proc.wait(5)
        except Exception:  # noqa: BLE001
            self.proc.kill()


def listen(whisper, start, length, tmpd, needed):
    """English lines of a block from its audio, or None when it is not there."""
    wav = os.path.join(tmpd, 'block.wav')
    first = max(0, start - PAD)
    seconds = length + PAD + (start - first)
    if not cut_audio(first, seconds, wav, needed):
        return None
    status(stage='running')
    # Each sentence belongs to the block that holds its middle: the padding on
    # each side only lets a sentence across the edge be heard whole, once.
    lines = []
    # One film at a time in the GPU: together each of them would take twice as long.
    with open(os.path.join(os.path.dirname(os.path.abspath(sdir)), 'gpu.lock'), 'w') as lock:
        platform_tools.lock(lock)
        if not needed():
            return None
        open(os.path.join(sdir, 'listening'), 'w').close()
        heard = inference(whisper.port, wav, seconds, whisper.model == QUICK_MODEL)
    for x in heard.get('segments', []):
        text = central_text.clean((x.get('text') or '').strip())
        a, b = first + float(x['start']), first + float(x['end'])
        if text and start <= (a + b) / 2 < start + length:
            lines.append((a, b, text))
    return lines


def read(track, start, length, tmpd, needed):
    """English lines of a block from the film's own subtitles, or None when it is not there."""
    srt = os.path.join(tmpd, 'block.srt')
    first = max(0, start - READ_PAD)
    if not cut_subtitles(track, first, start + length + READ_AFTER - first, srt, needed):
        return None
    status(stage='running')
    # A line already on the screen when the block starts comes with it, once.
    lines = [(first + a - SHIFT, first + b - SHIFT, text) for a, b, text in central_text.read_srt(srt)]
    return [x for x in lines if x[1] > start and x[0] < start + length]


def add(line, whole):
    """Whisper can split a sentence at the edge differently in two blocks (one long line
    here, two short ones there). Keep whichever side covers the overlap with more speech,
    so the same words are not shown twice."""
    if whole:
        if not any(abs(c[0] - line[0]) < 0.05 for c in cues):
            cues.append(line)
        return

    def ov(c):
        o = min(c[1], line[1]) - max(c[0], line[0])
        return o > 0 and (o > 0.6 or o >= 0.5 * min(c[1] - c[0], line[1] - line[0]))
    clash = [c for c in cues if ov(c)]
    if not clash:
        cues.append(line)
    elif line[1] - line[0] > sum(c[1] - c[0] for c in clash):
        for c in clash:
            cues.remove(c)
        cues.append(line)


def find_tracks():
    """The film's own subtitles. Its first bytes may not be downloaded yet: tries until they are."""
    while True:
        tracks = central_text.english_tracks(video)
        if tracks is not None or time.time() - control()[1] > IDLE:
            return tracks or []
        status(stage='waiting')
        time.sleep(1)


def main():
    status(stage='loading')
    translate = central_text.Translator(int(THREADS))
    tracks = [] if os.environ.get('CENTRAL_LISTEN') else find_tracks()
    track, tagged = tracks.pop(0) if tracks else (None, False)
    whisper = None
    done, retry_at = set(), {}
    english, silent = '', 0
    cost = 3  # seconds a block close to a viewer takes, measured as they are made
    try:
        with tempfile.TemporaryDirectory() as tmpd:
            while True:
                if track is None and whisper is None:
                    open(os.path.join(sdir, 'listening'), 'w').close()
                    whisper = Whisper(MODEL)
                if 'source' not in state or state['stage'] == 'loading':
                    status(stage='ready', source='audio' if track is None else 'subtitles')
                places, touched = control()
                if time.time() - touched > IDLE:
                    status(stage='stopped')
                    return
                pick = next_block(places, done, retry_at, cost)
                if pick is None:
                    time.sleep(1)
                    continue
                todo, t = pick
                start = todo * BLOCK
                near = start < t + NEAR
                if not near and others('urgent', 20):
                    time.sleep(0.3)
                    continue
                urgent(near)
                quick = track is None and start < t + SAFE and others('listening', 60) and os.path.exists(model_path(QUICK_MODEL))
                began = time.time()
                count = 1
                if track is None or start >= t + SOON:
                    together = READ_TOGETHER if track is not None else TOGETHER_NEAR if near and not quick else TOGETHER
                    while count < together and todo + count not in done and start + count * BLOCK <= t + AHEAD:
                        count += 1
                length = count * BLOCK
                if track is None and quick != (whisper.model == QUICK_MODEL):
                    whisper.stop()  # one at a time: the server is short of memory
                    whisper = Whisper(QUICK_MODEL if quick else MODEL)
                status(working=start)
                needed = lambda: play_position(start, start + length)  # noqa: E731
                lines = listen(whisper, start, length, tmpd, needed) if track is None else read(track, start, length, tmpd, needed)
                if lines is None:
                    # Past the end, or this part is not downloaded yet: the next ones go first and
                    # this one is tried again soon.
                    if needed():
                        retry_at[todo] = time.time() + 10
                    elif near and state['stage'] != 'waiting':
                        cost = min(30, max(cost, time.time() - began))  # it came too late
                    status(working=None)
                    urgent(False)
                    continue
                if track is not None:
                    english = (english + ' ' + ' '.join(x[2] for x in lines))[-4000:]
                    silent = 0 if lines else silent + length
                    if silent >= SILENT or (len(english) > (400 if tagged else 60) and not central_text.looks_english(english)):
                        # Not the film's dialogue in English: the next one, or else it is listened to.
                        track, tagged = tracks.pop(0) if tracks else (None, False)
                        done, english, silent = set(), '', 0
                        cues.clear()
                        write_json('cues.json', cues)
                        status(stage='loading', done=[], working=None)
                        continue
                for (a, b, _), text in zip(lines, translate([x[2] for x in lines])):
                    add((a, b, text), track is not None)
                cues.sort()
                if near and state['stage'] != 'waiting':
                    cost = min(30, (cost + time.time() - began) / 2)
                urgent(False)
                done.update(range(todo, todo + count))
                write_json('cues.json', cues)
                status(stage='running', language='en', done=sorted(k * BLOCK for k in done), working=None)
    finally:
        if whisper:
            whisper.stop()


try:
    main()
except Exception as e:  # noqa: BLE001
    status(stage='failed', error=str(e))
    sys.exit(1)
