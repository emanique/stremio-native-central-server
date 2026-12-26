// Server Config: Dashboard and Cache Config of the server this web player runs on.
// Every value (pins, cache size) is saved on the server itself, shared with the apps.

import React, { useCallback, useEffect, useRef, useState } from 'react';
import { MultiselectMenu } from 'stremio/components';
import { Group, Row, RowButton } from '../components';
import useStreamingOptions from '../Streaming/useStreamingOptions';
import ServerSettings from './ServerSettings';
import IptvConfig from './IptvConfig';
import PackageUpdate from './PackageUpdate';
import styles from './ServerConfig.less';

type Props = {
    mode: 'dashboard' | 'cache' | 'settings' | 'iptv',
    profile: Profile,
    streamingServer: StreamingServer,
};

const serverBase = (profile: Profile) => {
    if (window.location.pathname.startsWith('/web')) return window.location.origin;
    return (profile.settings.streamingServerUrl || '').replace(/\/+$/, '');
};

const bytes = (b: number) => {
    const gb = b / 1024 / 1024 / 1024;
    return gb >= 1 ? `${gb.toFixed(1)} GB` : `${(b / 1024 / 1024).toFixed(0)} MB`;
};

const speed = (b: number) => {
    const mb = b / 1024 / 1024;
    return mb >= 1 ? `${mb.toFixed(1)} MB/s` : `${(b / 1024).toFixed(0)} KB/s`;
};

const uptime = (s: number) => {
    const d = Math.floor(s / 86400), h = Math.floor((s % 86400) / 3600), m = Math.floor((s % 3600) / 60);
    return d > 0 ? `up ${d}d ${h}h` : h > 0 ? `up ${h}h ${m}m` : `up ${m}m`;
};

const ago = (iso: string | null) => {
    if (!iso) return '';
    const s = Math.max(0, (Date.now() - new Date(iso).getTime()) / 1000);
    if (s < 120) return 'now';
    if (s < 7200) return `${Math.floor(s / 60)} min ago`;
    if (s < 172800) return `${Math.floor(s / 3600)} h ago`;
    return `${Math.floor(s / 86400)} days ago`;
};

const profileName = (c: number | undefined) => c === undefined ? '?' : c >= 400 ? `Ultra Fast (${c} connections)` : c >= 200 ? `Fast (${c} connections)` : `Default (${c} connections)`;

const Bar = ({ value, second }: { value: number, second?: number }) => (
    <div className={styles['bar']}>
        <div className={styles['fill']} style={{ width: `${Math.min(100, value * 100)}%` }} />
        {second ? <div className={styles['pinned']} style={{ width: `${Math.min(100, second * 100)}%` }} /> : null}
    </div>
);

const SAMPLES = 60;

type Sample = { cpu: number, mem: number, gpu: number | null, disk: number | null, io: number | null, temp: number | null };

// Line chart of the last samples (2 s apart), scaled to max (or to the highest value).
const Spark = ({ values, max, color }: { values: (number | null)[], max?: number, color: string }) => {
    const w = 240, h = 64;
    const nums = values.map((v) => v ?? 0);
    const top = max ?? Math.max(1, ...nums) * 1.15;
    const step = w / (SAMPLES - 1);
    const offset = SAMPLES - nums.length;
    const pts = nums.map((v, i) => `${((offset + i) * step).toFixed(1)},${(h - (Math.min(v, top) / top) * (h - 4) - 2).toFixed(1)}`);
    const first = `${(offset * step).toFixed(1)},${h}`;
    return (
        <svg className={styles['spark']} viewBox={`0 0 ${w} ${h}`} preserveAspectRatio={'none'}>
            {[0.25, 0.5, 0.75].map((g) => <line key={g} x1={0} x2={w} y1={h * g} y2={h * g} className={styles['grid']} />)}
            {pts.length > 1 && <polygon points={`${first} ${pts.join(' ')} ${w},${h}`} fill={color} opacity={0.18} />}
            {pts.length > 1 && <polyline points={pts.join(' ')} fill={'none'} stroke={color} strokeWidth={2} vectorEffect={'non-scaling-stroke'} />}
        </svg>
    );
};

const ChartTile = ({ label, value, sub, values, max, color }: { label: string, value: string, sub?: string, values: (number | null)[], max?: number, color: string }) => (
    <div className={styles['tile']}>
        <div className={styles['label']}>{label}</div>
        <div className={styles['value']} style={{ color }}>{value}</div>
        <div className={styles['sub']}>{sub ?? '\u00a0'}</div>
        <Spark values={values} max={max} color={color} />
    </div>
);

const download = (url: string) => {
    const a = document.createElement('a');
    a.href = url;
    a.download = '';
    document.body.appendChild(a);
    a.click();
    a.remove();
};

const upload = (url: string, file: Blob, onProgress: (p: number) => void) => new Promise<any>((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    xhr.open('POST', url);
    xhr.upload.onprogress = (e) => e.lengthComputable && onProgress(e.loaded / e.total);
    xhr.onload = () => xhr.status >= 200 && xhr.status < 300 ? resolve(JSON.parse(xhr.responseText || '{}')) : reject(xhr.responseText || xhr.statusText);
    xhr.onerror = () => reject('network error');
    xhr.send(file);
});

const ServerConfig = ({ mode, profile, streamingServer }: Props) => {
    const base = serverBase(profile);
    const [dash, setDash] = useState<any>(null);
    const [list, setList] = useState<any>(null);
    const [error, setError] = useState<string | null>(null);
    const [filter, setFilter] = useState(0);
    const [confirm, setConfirm] = useState<{ hash: string, title: string } | null>(null);
    const { cacheSizeSelect, settingsDisabled } = useStreamingOptions(streamingServer);
    const [sys, setSys] = useState<any>(null);
    const [hist, setHist] = useState<Sample[]>([]);
    const [open, setOpen] = useState<string | null>(null);
    const [files, setFiles] = useState<any>(null);
    const [busy, setBusy] = useState<string | null>(null);
    const [central, setCentral] = useState<any>(null);
    const [subConfirm, setSubConfirm] = useState<{ hash: string, path: string, name: string } | null>(null);
    const filmInput = useRef<HTMLInputElement>(null);
    const subsInput = useRef<HTMLInputElement>(null);
    const filmSubsInput = useRef<HTMLInputElement>(null);
    const [film, setFilm] = useState<File | null>(null);
    const [filmSubs, setFilmSubs] = useState<File[]>([]);

    useEffect(() => {
        if (mode !== 'dashboard') return;
        let alive = true;
        const tick = async () => {
            try {
                const s = await fetch(`${base}/system.json`).then((r) => r.ok ? r.json() : Promise.reject(r.statusText));
                if (!alive) return;
                setSys(s);
                setHist((h) => [...h, {
                    cpu: s.cpu ?? 0,
                    mem: s.memTotal ? (s.memUsed / s.memTotal) * 100 : 0,
                    gpu: s.gpu ? s.gpu.load : null,
                    disk: s.disk ? (s.disk.used / s.disk.total) * 100 : null,
                    io: s.disk ? (s.disk.readRate + s.disk.writeRate) : null,
                    temp: s.temp ?? null,
                }].slice(-SAMPLES));
            } catch (e) { /* shown by the dashboard poll */ }
        };
        tick();
        const timer = setInterval(tick, 2000);
        return () => { alive = false; clearInterval(timer); };
    }, [base, mode]);

    const loadFiles = useCallback(async (hash: string) => {
        const [r, c] = await Promise.all([
            fetch(`${base}/cache/${hash}/files`).catch(() => null),
            fetch(`${base}/cache/${hash}/central`).catch(() => null),
        ]);
        setFiles(r && r.ok ? await r.json() : null);
        setCentral(c && c.ok ? await c.json() : null);
    }, [base]);

    // While Portuguese subtitles are being made, follow their progress.
    useEffect(() => {
        if (!open || !central || (central.state !== 'running' && central.state !== 'queued')) return;
        const timer = setInterval(() => loadFiles(open), 3000);
        return () => clearInterval(timer);
    }, [open, central?.state, loadFiles]);

    const centralAction = async (hash: string, action: 'generate' | 'delete', idx?: number) => {
        const r = await fetch(`${base}/cache/${hash}/central/${action}${idx === undefined ? '' : `?idx=${idx}`}`).catch(() => null);
        if (!r || !r.ok) setError(`Central Subtitle: ${r ? await r.text() : 'no answer'}`);
        loadFiles(hash);
        refresh();
    };

    // Makes the Portuguese subtitles of a complete film or episode, only when asked.
    const subtitleButton = (c: any, hash: string, idx?: number) => {
        if (!c?.complete || c.available === false) return null;
        switch (c.state) {
            case 'running': return <RowButton label={`Making ${c.progress ?? 0}%`} disabled={true} />;
            case 'queued': return <RowButton label={'Cancel subtitle'} onClick={() => centralAction(hash, 'delete', idx)} />;
            case 'done': return idx === undefined ? <RowButton label={'Subtitle ready'} disabled={true} /> : <RowButton label={'Make again'} onClick={() => centralAction(hash, 'generate', idx)} />;
            default: return <RowButton label={c.state === 'failed' ? 'Try again' : 'Make subtitle'} variant={'primary'} onClick={() => centralAction(hash, 'generate', idx)} />;
        }
    };

    const centralText = (c: any) => {
        if (!c) return '';
        if (!c.available) return 'Whisper is not installed on this server.';
        const stage: Record<string, string> = { audio: 'extracting the audio', transcribe: 'transcribing the audio', translate: 'translating to Portuguese', starting: 'starting' };
        switch (c.state) {
            case 'queued': return 'Waiting in line (one film at a time).';
            case 'running': return `Making it: ${stage[c.stage] ?? c.stage ?? ''} ${c.progress ?? 0}%${c.language ? ` · film in ${String(c.language).toUpperCase()}` : ''}`;
            case 'failed': return `Failed: ${c.error ?? 'unknown error'}`;
            // Each film or episode has its own button: nothing to tell here.
            default: return '';
        }
    };

    useEffect(() => {
        setFiles(null);
        setCentral(null);
        if (open) loadFiles(open);
    }, [open, loadFiles]);

    const deleteSubtitle = useCallback(async (hash: string, path: string) => {
        const r = await fetch(`${base}/cache/${hash}/subtitle/delete?path=${encodeURIComponent(path)}`).catch(() => null);
        if (!r || !r.ok) setError('Could not delete the subtitle.');
        loadFiles(hash);
        refresh();
    }, [base, loadFiles]);

    const uploadSubtitles = useCallback(async (hash: string, list: File[]) => {
        for (const f of list) {
            setBusy(`Sending ${f.name}`);
            try {
                await upload(`${base}/cache/${hash}/subtitle/upload?name=${encodeURIComponent(f.name)}`, f, () => {});
            } catch (e) {
                setError(`Could not send ${f.name}: ${String(e)}`);
            }
        }
        setBusy(null);
    }, [base]);

    const uploadFilm = useCallback(async () => {
        if (!film) return;
        try {
            const res = await upload(`${base}/cache/upload?name=${encodeURIComponent(film.name)}`, film, (p) => setBusy(`Sending ${film.name}: ${Math.round(p * 100)}% (${bytes(film.size * p)} of ${bytes(film.size)})`));
            setBusy('Creating the torrent on the server...');
            if (filmSubs.length > 0 && res.infoHash) await uploadSubtitles(res.infoHash, filmSubs);
            setFilm(null);
            setFilmSubs([]);
            setError(null);
        } catch (e) {
            setError(`Upload failed: ${String(e)}`);
        }
        setBusy(null);
        refresh();
    }, [base, film, filmSubs, uploadSubtitles]);

    const refresh = useCallback(async () => {
        try {
            const [d, l] = await Promise.all([
                fetch(`${base}/dashboard.json`).then((r) => r.ok ? r.json() : Promise.reject(r.statusText)),
                fetch(`${base}/cache/list`).then((r) => r.ok ? r.json() : Promise.reject(r.statusText)),
            ]);
            setDash(d);
            setList(l);
            setError(null);
        } catch (e) {
            setError(`The server did not answer (${String(e)}).`);
        }
    }, [base]);

    useEffect(() => {
        refresh();
        const timer = setInterval(refresh, 2000);
        return () => clearInterval(timer);
    }, [refresh]);

    const act = useCallback(async (action: string, hash: string) => {
        const path = action === 'pin' ? `pin?on=1` : action === 'unpin' ? `pin?on=0` : action;
        const r = await fetch(`${base}/cache/${hash}/${path}`).catch((e) => ({ ok: false, text: async () => String(e) } as any));
        if (!r.ok) setError(`Could not ${action}: ${await r.text()}`);
        refresh();
    }, [base, refresh]);

    const c = dash?.cache ?? {};
    const limit = c.limit ?? 0;
    const header = (
        <React.Fragment>
            <Group>
                <Row label={`${dash ? 'Online' : 'Offline'} · ${base}`} description={dash ? `v${dash.server.version} · ${uptime(dash.server.uptimeSecs)}` : undefined}>
                    <div className={dash ? styles['online'] : styles['offline']} />
                </Row>
            </Group>
            <PackageUpdate base={base} />
        </React.Fragment>
    );

    if (mode === 'settings') {
        return (
            <React.Fragment>
                {header}
                <ServerSettings base={base} />
            </React.Fragment>
        );
    }

    if (mode === 'iptv') {
        return (
            <React.Fragment>
                {header}
                <IptvConfig base={base} />
            </React.Fragment>
        );
    }

    if (mode === 'dashboard') {
        const n = dash?.network ?? {};
        const tc = dash?.transcoding ?? {};
        const gpu = tc.profile && tc.profile !== 'none' && tc.profile !== 'disabled' ? `GPU ${String(tc.profile).toUpperCase()}` : 'CPU';
        const playing: string[] = dash?.playing ?? [];
        const last = hist[hist.length - 1];
        const temps: any[] = sys?.temps ?? [];
        return (
            <React.Fragment>
                {header}
                <div className={styles['tiles']}>
                    <ChartTile label={'CPU'} color={'#7b9cff'} max={100} values={hist.map((x) => x.cpu)} value={last ? `${last.cpu.toFixed(0)}%` : '...'} sub={sys ? `${sys.cpuCount} threads` : undefined} />
                    <ChartTile label={'MEMORY'} color={'#3cc47c'} max={100} values={hist.map((x) => x.mem)} value={last ? `${last.mem.toFixed(0)}%` : '...'} sub={sys ? `${bytes(sys.memUsed)} of ${bytes(sys.memTotal)}` : undefined} />
                    <ChartTile label={'GPU'} color={'#c77dff'} max={100} values={hist.map((x) => x.gpu)} value={last && last.gpu !== null ? `${last.gpu.toFixed(0)}%` : 'n/a'} sub={sys?.gpu ? `${sys.gpu.freqMhz} of ${sys.gpu.maxMhz} MHz` : 'no GPU reading on this server'} />
                    <ChartTile label={'DISK'} color={'#e8c66a'} values={hist.map((x) => x.io)} value={sys?.disk ? `${bytes(sys.disk.used)} of ${bytes(sys.disk.total)}` : 'n/a'} sub={sys?.disk ? `read ${speed(sys.disk.readRate)} · write ${speed(sys.disk.writeRate)}` : undefined} />
                    <ChartTile label={'TEMPERATURE'} color={'#ff8a5c'} max={100} values={hist.map((x) => x.temp)} value={last && last.temp !== null ? `${last.temp.toFixed(0)} °C` : 'n/a'} sub={temps.length > 0 ? temps.slice(0, 3).map((t) => `${t.label.replace(/ (Composite|Package id 0)/, '')} ${Math.round(t.temp)}°`).join(' · ') : undefined} />
                </div>
                <div className={styles['tiles']}>
                    <div className={styles['tile']}><div className={styles['label']}>CACHE</div><div className={styles['value']}>{bytes(c.used ?? 0)} used</div><div className={styles['sub']}>{limit > 0 ? `limit ${bytes(limit)}` : 'no limit'}</div><Bar value={limit > 0 ? (c.used ?? 0) / limit : 0} /></div>
                    <div className={styles['tile']}><div className={styles['label']}>NETWORK</div><div className={styles['value']}>↓ {speed(n.downloadSpeed ?? 0)}</div><div className={styles['sub']}>↑ {speed(n.uploadSpeed ?? 0)} · {n.peers ?? 0} peers</div></div>
                    <div className={styles['tile']}><div className={styles['label']}>TORRENTS</div><div className={styles['value']}>{c.count ?? 0} in cache</div><div className={styles['sub']}>{c.downloading ?? 0} downloading · {c.pinned ?? 0} pinned</div></div>
                    <div className={styles['tile']}><div className={styles['label']}>TRANSCODING</div><div className={styles['value']}>{gpu}</div><div className={styles['sub']}>{tc.hlsSessions ?? 0} HLS sessions</div></div>
                </div>
                <Group title={'Active torrents'}>
                    {
                        (dash?.torrents ?? []).length === 0 ?
                            <Row label={'Nothing is downloading or playing now.'} />
                            :
                            (dash.torrents as any[]).map((t) => (
                                <Row key={t.infoHash} label={`${playing.includes(String(t.infoHash).toLowerCase()) ? 'Playing · ' : ''}${t.title ?? t.name ?? t.infoHash}`} description={`${Math.round((t.progress ?? 0) * 100)}% · ${speed(t.downloadSpeed ?? 0)} · ${t.peers ?? 0} peers`}>
                                    <Bar value={t.progress ?? 0} />
                                </Row>
                            ))
                    }
                </Group>
                <Group title={'Hardware & network'}>
                    <Row label={'Hardware encoders'}><div className={styles['text']}>{(tc.encoders ?? []).join(', ') || 'none'}</div></Row>
                    <Row label={'Torrent profile'}><div className={styles['text']}>{profileName(dash?.server?.maxConnections)}</div></Row>
                    <Row label={'Server memory'}><div className={styles['text']}>{dash?.server?.rssBytes ? bytes(dash.server.rssBytes) : ''}</div></Row>
                    <Row label={'Network interfaces'}><div className={styles['text']}>{(dash?.server?.interfaces ?? []).join(', ')}</div></Row>
                </Group>
                <Group title={'Services'}>
                    <Row label={'MyPlaylist'}><div className={styles['text']}>{`${c.count ?? 0} films from the cache, shared by every account`}</div></Row>
                    <Row label={'Subtitles kept on the server'}><div className={styles['text']}>{c.subtitles ?? 0}</div></Row>
                    <Row label={'Web player proxy'}><div className={styles['text']}>{dash?.server?.proxyStreams ? 'On' : 'Off'}</div></Row>
                </Group>
                {error && <div className={styles['error']}>{error}</div>}
            </React.Fragment>
        );
    }

    const items: any[] = (list?.items ?? []).filter((it: any) => filter === 1 ? it.pinned : filter === 2 ? it.state === 'downloading' : filter === 3 ? it.state === 'complete' : true);
    const pinnedBytes = list?.pinnedBytes ?? 0;
    return (
        <React.Fragment>
            {header}
            <Group>
                <div className={styles['space']}>
                    <div className={styles['space-text']}><span>{`${bytes(list?.used ?? 0)} used · ${limit > 0 ? `limit ${bytes(limit)}` : 'no limit'}`}</span><span className={styles['gold']}>{`${bytes(pinnedBytes)} pinned`}</span></div>
                    <Bar value={limit > 0 ? (list?.used ?? 0) / limit : 0} second={limit > 0 ? pinnedBytes / limit : 0} />
                </div>
                {
                    cacheSizeSelect !== null &&
                        <Row label={'Cache size'} description={'Saved on the server itself, for every app and the web player.'} control={'wide'}>
                            <MultiselectMenu className={'multiselect'} portal={true} {...cacheSizeSelect} disabled={settingsDisabled} />
                        </Row>
                }
                <Row label={'Automatic cleanup'} description={'Files unused for 30 days, then the oldest over the limit. Pinned and playing are kept.'}>
                    <div className={styles['text']}>On</div>
                </Row>
            </Group>
            <Group title={'Send a film to the server'}>
                <Row label={film ? film.name : 'Film'} description={film ? bytes(film.size) : 'Video file (mkv, mp4, avi...). It goes into the cache and MyPlaylist for every account.'} stackOnPhone={true}>
                    <input ref={filmInput} type={'file'} accept={'video/*,.mkv,.avi,.ts,.m4v'} style={{ display: 'none' }} onChange={(e) => setFilm(e.target.files?.[0] ?? null)} />
                    <RowButton label={'Choose film'} disabled={busy !== null} onClick={() => filmInput.current?.click()} />
                </Row>
                <Row label={'Subtitles (optional)'} description={filmSubs.length > 0 ? filmSubs.map((f) => f.name).join(', ') : 'Without subtitles, or choose .srt / .vtt / .ass files to send with the film.'} stackOnPhone={true}>
                    <input ref={filmSubsInput} type={'file'} multiple={true} accept={'.srt,.vtt,.ass,.ssa,.sub'} style={{ display: 'none' }} onChange={(e) => setFilmSubs(Array.from(e.target.files ?? []))} />
                    <div className={styles['actions']}>
                        {filmSubs.length > 0 && <RowButton label={'Without subtitles'} disabled={busy !== null} onClick={() => setFilmSubs([])} />}
                        <RowButton label={'Choose subtitles'} disabled={busy !== null} onClick={() => filmSubsInput.current?.click()} />
                    </div>
                </Row>
                <Row label={busy ?? (film ? `Ready to send${filmSubs.length > 0 ? ` with ${filmSubs.length} subtitle(s)` : ' without subtitles'}` : 'Choose a film first')}>
                    <RowButton label={'Send'} variant={'primary'} disabled={!film || busy !== null} onClick={uploadFilm} />
                </Row>
            </Group>
            <div className={styles['chips']}>
                {['All', 'Pinned', 'Downloading', 'Complete'].map((label, i) => (
                    <div key={label} className={filter === i ? styles['chip-on'] : styles['chip']} tabIndex={0} onClick={() => setFilter(i)}>{label}</div>
                ))}
            </div>
            <Group>
                {items.length === 0 && <Row label={'No torrents here.'} />}
                {
                    items.map((it) => {
                        const pct = Math.round((it.progress ?? 0) * 100);
                        const state = it.playing ? `Playing · ${pct}%` : it.state === 'complete' ? 'Complete' : it.state === 'downloading' ? `Downloading ${pct}% · ${speed(it.downloadSpeed ?? 0)}` : `Stopped at ${pct}%`;
                        const title = it.title ?? it.name;
                        return (
                            <React.Fragment key={it.infoHash}>
                            <Row label={title} description={`${it.name} · ${bytes(it.size ?? 0)} · ${state} · ${it.subtitles ?? 0} subtitles · ${ago(it.lastActivity)}`} stackOnPhone={true}>
                                <div className={styles['actions']}>
                                    <RowButton label={open === it.infoHash ? 'Close' : 'Files'} variant={open === it.infoHash ? 'primary' : undefined} onClick={() => setOpen(open === it.infoHash ? null : it.infoHash)} />
                                    <RowButton label={it.pinned ? 'Pinned' : 'Pin'} variant={it.pinned ? 'primary' : undefined} onClick={() => act(it.pinned ? 'unpin' : 'pin', it.infoHash)} />
                                    {it.state !== 'complete' && <RowButton label={it.state === 'downloading' ? 'Stop' : 'Resume'} disabled={it.playing} onClick={() => act(it.state === 'downloading' ? 'stop' : 'resume', it.infoHash)} />}
                                    {it.state === 'complete' && subtitleButton(it.central, it.infoHash)}
                                    <RowButton label={it.playing ? 'Playing' : 'Delete'} variant={'danger'} disabled={it.playing} onClick={() => setConfirm({ hash: it.infoHash, title })} />
                                </div>
                            </Row>
                            {
                                open === it.infoHash &&
                                    <div className={styles['files']}>
                                        {files === null && <div className={styles['file-row']}>Loading...</div>}
                                        {files !== null && (files.files as any[]).map((f) => (
                                            <div key={f.idx} className={styles['file-row']}>
                                                <span className={styles['file-kind']}>FILM</span>
                                                <span className={styles['file-name']}>{f.path}</span>
                                                <span className={styles['file-size']}>{bytes(f.size)}</span>
                                                <RowButton label={f.present ? 'Download' : 'Not on disk'} disabled={!f.present} onClick={() => download(`${base}/cache/${it.infoHash}/file/${f.idx}`)} />
                                                {subtitleButton(f.central, it.infoHash, f.idx)}
                                            </div>
                                        ))}
                                        {files !== null && (files.subtitles as any[]).map((s) => (
                                            <div key={s.path} className={styles['file-row']}>
                                                <span className={styles['file-kind']}>SUB</span>
                                                <span className={styles['file-name']} title={s.path}>{s.name}</span>
                                                <span className={styles['file-size']}>{`${Math.max(1, Math.round(s.size / 1024))} KB`}</span>
                                                <RowButton label={'Download'} onClick={() => download(`${base}/cache/${it.infoHash}/subtitle?path=${encodeURIComponent(s.path)}`)} />
                                                <RowButton label={'Delete'} variant={'danger'} onClick={() => setSubConfirm({ hash: it.infoHash, path: s.path, name: s.name })} />
                                            </div>
                                        ))}
                                        {files !== null && files.subtitles.length === 0 && <div className={styles['file-row']}>No subtitles kept for this film.</div>}
                                        {
                                            centralText(central) !== '' &&
                                                <div className={styles['file-row']}>
                                                    <span className={styles['file-kind']}>PT</span>
                                                    <span className={styles['file-name']}>{centralText(central)}</span>
                                                </div>
                                        }
                                        <div className={styles['file-row']}>
                                            <input ref={subsInput} type={'file'} multiple={true} accept={'.srt,.vtt,.ass,.ssa,.sub'} style={{ display: 'none' }} onChange={async (e) => { const l = Array.from(e.target.files ?? []); e.target.value = ''; await uploadSubtitles(it.infoHash, l); loadFiles(it.infoHash); refresh(); }} />
                                            <span className={styles['file-name']}>{busy ?? 'Add subtitles to this film (offered by MyPlaylist to every account)'}</span>
                                            <RowButton label={'Send subtitles'} disabled={busy !== null} onClick={() => subsInput.current?.click()} />
                                        </div>
                                    </div>
                            }
                            </React.Fragment>
                        );
                    })
                }
            </Group>
            {error && <div className={styles['error']}>{error}</div>}
            {
                confirm &&
                    <div className={styles['overlay']} onClick={() => setConfirm(null)}>
                        <div className={styles['dialog']} onClick={(e) => e.stopPropagation()}>
                            <div className={styles['dialog-title']}>Delete from the cache?</div>
                            <div className={styles['dialog-name']}>{confirm.title}</div>
                            <p className={styles['dialog-text']}>The torrent, its files and the subtitles saved with it are removed from the server. The film leaves MyPlaylist for every account. The watch position stays in each account. This cannot be undone.</p>
                            <div className={styles['dialog-actions']}>
                                <RowButton label={'Cancel'} onClick={() => setConfirm(null)} />
                                <RowButton label={'Delete'} variant={'danger'} onClick={() => { act('delete', confirm.hash); setConfirm(null); }} />
                            </div>
                        </div>
                    </div>
            }
            {
                subConfirm &&
                    <div className={styles['overlay']} onClick={() => setSubConfirm(null)}>
                        <div className={styles['dialog']} onClick={(e) => e.stopPropagation()}>
                            <div className={styles['dialog-title']}>Delete this subtitle?</div>
                            <div className={styles['dialog-name']}>{subConfirm.name}</div>
                            <p className={styles['dialog-text']}>It is removed from the server for every account. The film stays in the cache.</p>
                            <div className={styles['dialog-actions']}>
                                <RowButton label={'Cancel'} onClick={() => setSubConfirm(null)} />
                                <RowButton label={'Delete'} variant={'danger'} onClick={() => { deleteSubtitle(subConfirm.hash, subConfirm.path); setSubConfirm(null); }} />
                            </div>
                        </div>
                    </div>
            }
        </React.Fragment>
    );
};

export default ServerConfig;
