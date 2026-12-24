#!/usr/bin/env python3
"""Central Subtitle: Portuguese subtitles for a film of the streaming server's cache.

Usage: central_subs.py VIDEO OUTDIR STATUS_JSON

0. A film that brings its own English subtitles is only translated: steps 1 and 2 are skipped.
1. ffmpeg takes the first audio track (16 kHz mono).
2. whisper.cpp (English model, with voice detection) transcribes it in the film's language.
3. If that language is not Portuguese, OPUS or NLLB (CTranslate2, on the CPU) translates it,
   sentence by sentence while the film is still being transcribed.
OUTDIR gets whisper-<lang>.srt and whisper-pt.srt. STATUS_JSON is kept up to date
for the server (stage, progress 0-100, language, error).
"""
import glob, json, os, queue, re, subprocess, sys, tempfile, textwrap, threading, time

import platform_tools

HOME = os.path.expanduser('~')
BASE = os.path.dirname(os.path.abspath(__file__))
WHISPER = os.environ.get('CENTRAL_WHISPER_DIR') or next(
    (d for d in (os.path.join(BASE, 'whisper'),) if os.path.isdir(d)), os.path.join(HOME, 'whisper.cpp'))
# base.en: 3 times faster than small on an integrated GPU, with nearly the same text.
MODEL = os.environ.get('CENTRAL_WHISPER_MODEL') or next(
    (m for m in ('base.en', 'small') if os.path.exists(os.path.join(WHISPER, 'models', f'ggml-{m}.bin'))), 'small')
THREADS = os.environ.get('CENTRAL_THREADS') or str(max(1, min(8, (os.cpu_count() or 4) // 2)))
EXE = '.exe' if os.name == 'nt' else ''
BATCH = 32
WHISPER_ARGS = os.environ.get('CENTRAL_WHISPER_ARGS', '').split()
NLLB = os.path.join(BASE, 'models', 'nllb-600m')
# Helsinki-NLP/opus-mt-tc-big-en-pt (int8), only English -> Portuguese: 4 times faster than NLLB.
OPUS = os.path.join(BASE, 'models', 'opus-en-pt')
NLLB_CODES = {
    'en': 'eng_Latn', 'es': 'spa_Latn', 'fr': 'fra_Latn', 'de': 'deu_Latn', 'it': 'ita_Latn',
    'ja': 'jpn_Jpan', 'ko': 'kor_Hang', 'zh': 'zho_Hans', 'ru': 'rus_Cyrl', 'hi': 'hin_Deva',
    'ar': 'arb_Arab', 'tr': 'tur_Latn', 'nl': 'nld_Latn', 'pl': 'pol_Latn', 'sv': 'swe_Latn',
    'uk': 'ukr_Cyrl', 'id': 'ind_Latn', 'th': 'tha_Thai', 'vi': 'vie_Latn', 'he': 'heb_Hebr',
}

video, outdir, status_path = sys.argv[1], sys.argv[2], sys.argv[3]
state = {'stage': 'starting', 'progress': 0, 'language': None, 'error': None, 'started': int(time.time())}


# GPU (Vulkan) when there is one: faster and no repetition loops seen on CPU.
WHISPER_CLI = next((c for c in (
    os.environ.get('CENTRAL_WHISPER_CLI') or '',
    os.path.join(WHISPER, 'bin', 'whisper-cli' + EXE),
    os.path.join(WHISPER, 'build-vk', 'bin', 'whisper-cli'),
    os.path.join(WHISPER, 'build', 'bin', 'whisper-cli'),
) if c and os.path.exists(c)), os.path.join(WHISPER, 'build', 'bin', 'whisper-cli'))


def status(**kw):
    state.update(kw)
    tmp = status_path + '.tmp'
    with open(tmp, 'w') as f:
        json.dump(state, f)
    os.replace(tmp, status_path)


def parse_srt(text, joiner=' '):
    cues = []
    for block in re.split(r'\n\s*\n', text.strip()):
        lines = block.strip().split('\n')
        for i, l in enumerate(lines):
            if '-->' in l:
                cues.append((l.strip(), joiner.join(x.strip() for x in lines[i + 1:]).strip()))
                break
    return cues


def write_srt(path, cues):
    with open(path, 'w', encoding='utf-8') as f:
        for n, (timing, text) in enumerate(cues, 1):
            f.write(f'{n}\n{timing}\n' + '\n'.join([w for part in text.split('\n') for w in textwrap.wrap(part, 42)[:3]] or ['']) + '\n\n')


def tidy(source, text):
    """Takes out the dash or the speaker's name that the model sometimes adds by itself."""
    text = re.sub(r'\s+', ' ', text.replace('\u2581', ' ')).strip()
    if not source.startswith('-'):
        text = re.sub(r'^-\s*', '', text)
    if ':' not in source:
        text = re.sub(r"^(- )?(?:(?:Sr|Sra|Dr|Dra)\. )?[A-Z\u00c0-\u00da][\w']+(?: [A-Z\u00c0-\u00da][\w']+)?: (?=\S)", r'\1', text)
    return text or source


class Translator:
    """Translates sentences on the CPU while whisper is still hearing the film on the GPU."""

    def __init__(self, lang, threads=int(THREADS)):
        self.threads = threads
        self.code = NLLB_CODES.get(lang, 'eng_Latn')
        self.done, self.todo, self.thread = {}, queue.Queue(), None
        self.sp = self.out = self.tr = None
        self.opus = lang == 'en' and os.path.exists(os.path.join(OPUS, 'target.spm')) and not os.environ.get('CENTRAL_NLLB')

    def _load(self):
        if self.tr is None:
            import ctranslate2, sentencepiece as spm
            if self.opus:
                self.sp = spm.SentencePieceProcessor(model_file=os.path.join(OPUS, 'source.spm'))
                self.out = spm.SentencePieceProcessor(model_file=os.path.join(OPUS, 'target.spm'))
                self.tr = ctranslate2.Translator(OPUS, device='cpu', compute_type='int8', intra_threads=self.threads)
                return
            self.sp = spm.SentencePieceProcessor(model_file=glob.glob(NLLB + '/*.model')[0])
            self.tr = ctranslate2.Translator(NLLB, device='cpu', compute_type='int8', intra_threads=self.threads)

    def _batch(self, texts):
        self._load()
        texts = [t for t in dict.fromkeys(texts) if t and t not in self.done]
        if not texts:
            return
        if self.opus:
            # '>>por<<' asks for European Portuguese.
            src = [['>>por<<'] + self.sp.encode(t, out_type=str) + ['</s>'] for t in texts]
            res = self.tr.translate_batch(src, beam_size=4, max_batch_size=BATCH)
            for t, r in zip(texts, res):
                self.done[t] = tidy(t, self.out.decode(r.hypotheses[0]))
            return
        src = [self.sp.encode(t, out_type=str) + ['</s>', self.code] for t in texts]
        res = self.tr.translate_batch(src, target_prefix=[['por_Latn']] * len(src), beam_size=4, max_batch_size=BATCH)
        for t, r in zip(texts, res):
            self.done[t] = self.sp.decode(r.hypotheses[0][1:])

    def _work(self):
        ended = False
        try:
            while not ended:
                texts = []
                while len(texts) < BATCH and not ended:
                    t = self.todo.get()
                    ended = t is None
                    if t:
                        texts.append(t)
                self._batch(texts)
        except Exception:  # noqa: BLE001
            pass  # finish() translates whatever is missing, and reports the error if it persists

    def start(self):
        # Both models at once need about 1.5 GB; without it the translation waits for the end.
        if platform_tools.free_memory() > 2_000_000_000:
            self.thread = threading.Thread(target=self._work, daemon=True)
            self.thread.start()

    def add(self, text):
        if self.thread:
            self.todo.put(text)

    def finish(self, cues):
        if self.thread:
            self.todo.put(None)
            self.thread.join()
        missing = [p for _, t in cues for p in t.split('\n') if p and p not in self.done]
        for i in range(0, len(missing), BATCH):
            status(stage='translate', progress=round(i / len(missing) * 100))
            self._batch(missing[i:i + BATCH])
        return [(timing, '\n'.join(self.done[p] for p in t.split('\n') if p)) for timing, t in cues]


TEXT_SUBS = ('subrip', 'ass', 'ssa', 'mov_text', 'webvtt', 'text')
COMMON_EN = set('the you and to is that it of what i a in we not have this for are me'.split())


def clean(text):
    """A subtitle's text without styles or sound descriptions; one line per speaker."""
    text = re.sub(r'<[^>]*>|\{[^}]*\}', '', text)
    text = re.sub(r'\[[^\]]*\]|\([^)]*\)|[\u266a\u266b#]', ' ', text)
    out = []
    for line in text.split('\n'):
        line = re.sub(r"^\s*(-?)\s*[A-Z][A-Z .'0-9]+:\s*", r'\1 ', line).strip()
        speaker = line.startswith('-')
        line = re.sub(r'\s+', ' ', line.lstrip('- ')).strip()
        if not re.search(r'\w', line):
            continue
        if out and not speaker:
            out[-1] += ' ' + line
        else:
            out.append(('- ' if speaker else '') + line)
    if len(out) == 1:
        out[0] = out[0].lstrip('- ')
    return '\n'.join(out)


def embedded_english(tmpd):
    """The film's own English subtitles, when it has them as text: no need to listen to it."""
    try:
        info = json.loads(subprocess.run(
            ['ffprobe', '-v', 'error', '-show_entries', 'format=duration:stream=index,codec_name:stream_tags=language,title:stream_disposition=forced,hearing_impaired',
             '-select_streams', 's', '-of', 'json', video], check=True, capture_output=True, text=True, timeout=120).stdout)
        found = []
        for s in info.get('streams', []):
            tags, disp = s.get('tags', {}), s.get('disposition', {})
            title = (tags.get('title') or '').lower()
            if s.get('codec_name') not in TEXT_SUBS or (tags.get('language') or '').lower() not in ('eng', 'en', '', 'und'):
                continue
            if disp.get('forced') or 'forced' in title or 'comment' in title or 'sign' in title:
                continue
            found.append((not tags.get('language') or tags['language'].lower() == 'und', bool(disp.get('hearing_impaired')) or 'sdh' in title or 'cc' in title.split(), s['index']))
        if not found:
            return []
        found.sort()
        cmd = ['ffmpeg', '-y', '-loglevel', 'error', '-i', video]
        for *_, index in found:
            cmd += ['-map', f'0:{index}', '-c:s', 'srt', os.path.join(tmpd, f'sub{index}.srt')]
        subprocess.run(cmd, check=True, timeout=900)
        minutes = float(info.get('format', {}).get('duration') or 0) / 60
        for *_, index in found:
            text = open(os.path.join(tmpd, f'sub{index}.srt'), encoding='utf-8', errors='replace').read()
            cues = [(t, clean(x)) for t, x in parse_srt(text, '\n')]
            cues = [c for c in cues if c[1]]
            words = re.findall(r'[a-z]+', ' '.join(x for _, x in cues).lower())
            # Enough lines for the whole film, and really in English.
            if len(cues) >= max(20, 2 * minutes) and sum(w in COMMON_EN for w in words) > 0.12 * len(words):
                return cues
    except Exception:  # noqa: BLE001
        pass  # the film is listened to instead
    return []


def finish(cues, translator):
    write_srt(os.path.join(outdir, 'whisper-en.srt'), cues)
    status(stage='translate', progress=0)
    write_srt(os.path.join(outdir, 'whisper-pt.srt'), translator.finish(cues))


def listen(tmpd):
    wav = os.path.join(tmpd, 'audio.wav')
    status(stage='audio', progress=0)
    subprocess.run(['ffmpeg', '-y', '-loglevel', 'error', '-i', video, '-map', '0:a:0', '-vn', '-ac', '1', '-ar', '16000', wav], check=True)
    status(stage='transcribe', progress=0)
    cmd = [WHISPER_CLI, '-m', MODEL if os.path.isabs(MODEL) else os.path.join(WHISPER, 'models', f'ggml-{MODEL}.bin'),
           '-f', wav, '-t', THREADS, '-l', 'en', '-osrt', '-of', os.path.join(tmpd, 'out'), '-pp', *WHISPER_ARGS]
    vad = sorted(glob.glob(os.path.join(WHISPER, 'models', 'ggml-silero-*.bin')))
    if vad:
        cmd += ['--vad', '--vad-model', vad[-1]]
    p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors='replace')
    lang = None
    translator = Translator('en')
    translator.start()
    for line in p.stdout:
        m = re.match(r'\[[\d:.]+ --> [\d:.]+\]\s*(.*)', line)
        if m:
            translator.add(clean(m.group(1).strip()))
        m = re.search(r'progress\s*=\s*(\d+)%', line)
        if m:
            status(progress=int(m.group(1)))
        m = re.search(r'auto-detected language:\s*(\w+)', line)
        if m:
            lang = m.group(1)
            status(language=lang)
    if p.wait() != 0:
        raise RuntimeError('whisper failed')
    cues = parse_srt(open(os.path.join(tmpd, 'out.srt'), encoding='utf-8', errors='replace').read())
    cues = [(t, x) for t, x in ((t, clean(x)) for t, x in cues) if x]
    # The films are in English: always English -> Portuguese.
    finish(cues, translator)


def main():
    os.makedirs(outdir, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmpd:
        status(stage='audio', progress=0, language='en')
        cues = [] if os.environ.get('CENTRAL_LISTEN') else embedded_english(tmpd)
        if cues:
            finish(cues, Translator('en', os.cpu_count() or int(THREADS)))
        else:
            listen(tmpd)
    status(stage='done', progress=100, finished=int(time.time()))


try:
    main()
except Exception as e:  # noqa: BLE001
    status(stage='failed', error=str(e), finished=int(time.time()))
    sys.exit(1)
