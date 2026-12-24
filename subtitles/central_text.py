"""Text side of Central Subtitle, used by central_live.py: a film's own English subtitles
and the English -> Portuguese translation (OPUS, or NLLB when OPUS is not installed)."""
import glob, json, os, re, subprocess

BASE = os.path.dirname(os.path.abspath(__file__))
NLLB = os.path.join(BASE, 'models', 'nllb-600m')
OPUS = os.path.join(BASE, 'models', 'opus-en-pt')
TEXT_SUBS = ('subrip', 'ass', 'ssa', 'mov_text', 'webvtt', 'text')
COMMON_EN = set('the you and to is that it of what i a in we not have this for are me'.split())


def looks_english(text):
    words = re.findall(r'[a-z]+', text.lower())
    return sum(w in COMMON_EN for w in words) > 0.12 * len(words)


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


def tidy(source, text):
    """Takes out the dash or the speaker's name that the model sometimes adds by itself."""
    text = re.sub(r'\s+', ' ', text.replace('\u2581', ' ')).strip()
    if not source.startswith('-'):
        text = re.sub(r'^-\s*', '', text)
    if ':' not in source:
        text = re.sub(r"^(- )?(?:(?:Sr|Sra|Dr|Dra)\. )?[A-Z\u00c0-\u00da][\w']+(?: [A-Z\u00c0-\u00da][\w']+)?: (?=\S)", r'\1', text)
    return text or source


def english_tracks(video, timeout=15):
    """The film's text subtitles that are, or may be, English: [index, said to be English], best first;
    None when the film could not be read in time.
    Forced and nearly empty ones do not count."""
    try:
        info = json.loads(subprocess.run(
            ['ffprobe', '-v', 'error', '-show_entries', 'format=duration:stream=index,codec_name:stream_tags:stream_disposition=forced,hearing_impaired',
             '-select_streams', 's', '-of', 'json', video], check=True, capture_output=True, text=True, timeout=timeout).stdout)
    except Exception:  # noqa: BLE001
        return None
    minutes = float(info.get('format', {}).get('duration') or 0) / 60
    found = []
    for s in info.get('streams', []):
        tags = {k.lower(): v for k, v in s.get('tags', {}).items()}
        disp, title = s.get('disposition', {}), (tags.get('title') or '').lower()
        language = (tags.get('language') or '').lower()
        if s.get('codec_name') not in TEXT_SUBS or language not in ('eng', 'en', '', 'und'):
            continue
        if disp.get('forced') or any(w in title for w in ('forced', 'comment', 'sign')):
            continue
        lines = next((v for k, v in tags.items() if k.startswith('number_of_frames')), None)
        if lines and lines.isdigit() and int(lines) < max(20, 2 * minutes):
            continue
        found.append((language not in ('eng', 'en'), bool(disp.get('hearing_impaired')) or 'sdh' in title or 'cc' in title.split(), s['index']))
    return [(index, not unknown) for unknown, _, index in sorted(found)]


def read_srt(path):
    """[start, end, text] of each line, in seconds."""
    out = []
    with open(path, encoding='utf-8', errors='replace') as f:
        blocks = re.split(r'\n\s*\n', f.read().strip())
    for block in blocks:
        m = re.search(r'(-?)(\d+):(\d+):(\d+)[,.](\d+)\s*-->\s*(-?)(\d+):(\d+):(\d+)[,.](\d+)[^\n]*\n?([\s\S]*)', block)
        if not m or m[1] or m[6]:
            continue
        a = int(m[2]) * 3600 + int(m[3]) * 60 + int(m[4]) + int(m[5]) / 1000
        b = int(m[7]) * 3600 + int(m[8]) * 60 + int(m[9]) + int(m[10]) / 1000
        text = clean(m[11])
        if text:
            out.append((a, b, text))
    return out


class Translator:
    def __init__(self, threads):
        import ctranslate2, sentencepiece as spm
        self.opus = os.path.exists(os.path.join(OPUS, 'target.spm')) and not os.environ.get('CENTRAL_NLLB')
        path = OPUS if self.opus else NLLB
        self.sp = spm.SentencePieceProcessor(model_file=os.path.join(OPUS, 'source.spm') if self.opus else glob.glob(NLLB + '/*.model')[0])
        self.out = spm.SentencePieceProcessor(model_file=os.path.join(OPUS, 'target.spm')) if self.opus else self.sp
        self.tr = ctranslate2.Translator(path, device='cpu', compute_type='int8', intra_threads=threads)

    def __call__(self, texts):
        """Each text in Portuguese; lines of different speakers are translated apart."""
        parts = list(dict.fromkeys(p for t in texts for p in t.split('\n') if p))
        if not parts:
            return list(texts)
        pieces = [self.sp.encode(p, out_type=str) for p in parts]
        if self.opus:
            res = self.tr.translate_batch([['>>por<<'] + x + ['</s>'] for x in pieces], beam_size=4)
            done = {p: tidy(p, self.out.decode(r.hypotheses[0])) for p, r in zip(parts, res)}
        else:
            res = self.tr.translate_batch([x + ['</s>', 'eng_Latn'] for x in pieces], target_prefix=[['por_Latn']] * len(pieces), beam_size=2)
            done = {p: self.sp.decode(r.hypotheses[0][1:]) for p, r in zip(parts, res)}
        return ['\n'.join(done[p] for p in t.split('\n') if p) for t in texts]
