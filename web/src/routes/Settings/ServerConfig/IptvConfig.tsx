// Server Config > IPTV: the lists of the server and the choice of their channels. Everything is
// saved on the server. It never sends back the address or the account of a list, so those fields
// are empty when a list is edited and stay as they were if nothing is written.

import React, { useCallback, useEffect, useRef, useState } from 'react';
import { useCore } from 'stremio/core';
import { Toggle } from 'stremio/components';
import { Group, Row, RowButton } from '../components';
import styles from './ServerConfig.less';

type Props = { base: string };

type Form = {
    id: string, name: string, kind: 'm3u' | 'xtream', isFile: boolean, url: string, list: string, fileName: string, username: string, password: string,
    epgUrl: string, userAgent: string, maxConnections: string, insecureTls: boolean, clearGuideAddress: boolean,
    hasGuideAddress: boolean,
};

const EMPTY: Form = {
    id: '', name: '', kind: 'm3u', isFile: false, url: '', list: '', fileName: '', username: '', password: '', epgUrl: '', userAgent: '',
    maxConnections: '', insecureTls: false, clearGuideAddress: false, hasGuideAddress: false,
};

const count = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

// Older lists are often not in UTF-8.
const readText = async (file: File) => {
    const bytes = await file.arrayBuffer();
    try {
        return new TextDecoder('utf-8', { fatal: true }).decode(bytes);
    } catch (_e) {
        return new TextDecoder('windows-1252').decode(bytes);
    }
};

const date = (seconds: number) => new Date(seconds * 1000).toLocaleString('pt', { dateStyle: 'short', timeStyle: 'short' });

const IptvConfig = ({ base }: Props) => {
    const core = useCore();
    const [state, setState] = useState<any>(null);
    const [error, setError] = useState<string | null>(null);
    const [form, setForm] = useState<Form | null>(null);
    const [busy, setBusy] = useState(false);
    const [removing, setRemoving] = useState<any>(null);
    const [group, setGroup] = useState<string | null>(null);
    const [search, setSearch] = useState('');
    const [page, setPage] = useState<{ total: number, channels: any[] }>({ total: 0, channels: [] });
    const [first, setFirst] = useState<any[]>([]);
    const [renaming, setRenaming] = useState<{ id: string, name: string, original: string } | null>(null);
    const wasReading = useRef(false);
    const asked = useRef(0);
    const fileInput = useRef<HTMLInputElement>(null);

    const get = useCallback((path: string) => fetch(`${base}/iptv/manage/${path}`).then((r) => r.ok ? r.json() : Promise.reject(r.status === 404 ? 'este servidor não tem IPTV' : r.statusText)), [base]);

    const post = useCallback(async (path: string, body: object) => {
        const r = await fetch(`${base}/iptv/manage/${path}`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
        if (!r.ok) throw await r.text();
        return r.json();
    }, [base]);

    // The add-on of the server is installed, or gets its new groups, when the server is loaded again.
    const reloadAddon = useCallback(() => {
        core.transport.dispatch({ action: 'StreamingServer', args: { action: 'Reload' } });
    }, [core]);

    const loadState = useCallback(async () => {
        try {
            const next = await get('state');
            const isReading = next.sources.some((s: any) => s.isReading);
            if (wasReading.current && !isReading) reloadAddon();
            wasReading.current = isReading;
            setState(next);
            setError(null);
        } catch (e) {
            setError(`O servidor não respondeu (${String(e)}).`);
        }
    }, [get, reloadAddon]);

    const loadChannels = useCallback(async (skip = 0) => {
        const turn = ++asked.current;
        try {
            const query = new URLSearchParams({ search, skip: String(skip) });
            if (group !== null) query.set('group', group);
            const [list, top] = await Promise.all([get(`channels?${query}`), get('channels?first=true')]);
            if (turn !== asked.current) return;
            setPage((old) => ({ total: list.total, channels: skip > 0 ? [...old.channels, ...list.channels] : list.channels }));
            setFirst(top.channels);
        } catch (_e) { /* shown by the state */ }
    }, [get, group, search]);

    useEffect(() => {
        loadState();
        const timer = setInterval(loadState, 3000);
        return () => clearInterval(timer);
    }, [loadState]);

    const read = state?.sources.map((s: any) => `${s.id}${s.updated}${s.withGuide}`).join();
    useEffect(() => {
        const timer = setTimeout(() => loadChannels(), 250);
        return () => clearTimeout(timer);
    }, [loadChannels, read]);

    const change = useCallback(async (path: string, body: object, changesGroups = false) => {
        try {
            await post(path, body);
            setError(null);
        } catch (e) {
            setError(String(e));
        }
        await Promise.all([loadState(), loadChannels()]);
        if (changesGroups) reloadAddon();
    }, [post, loadState, loadChannels, reloadAddon]);

    const saved = form !== null && form.id !== '' ? state?.sources.find((s: any) => s.id === form.id) : undefined;
    const kept = saved && saved.kind === form?.kind && saved.isFile === form?.isFile ? 'Fica como está' : null;

    const pickFile = async (file?: File) => {
        if (!file) return;
        try {
            const list = await readText(file);
            setForm((old) => old && { ...old, list, fileName: file.name });
            setError(null);
        } catch (_e) {
            setError('Não foi possível ler o ficheiro.');
        }
    };

    const save = async () => {
        if (form === null) return;
        setBusy(true);
        try {
            const { maxConnections, hasGuideAddress: _known, isFile, fileName: _name, ...rest } = form;
            const isUpload = rest.kind === 'm3u' && isFile;
            if (isUpload && rest.list === '' && !kept) throw 'Escolha o ficheiro M3U.';
            await post('source', { ...rest, isFile: isUpload, url: isUpload ? '' : rest.url, list: isUpload ? rest.list : '', maxConnections: Math.max(0, parseInt(maxConnections, 10) || 0), utcOffset: -new Date().getTimezoneOffset() });
            wasReading.current = true;
            setForm(null);
            setError(null);
        } catch (e) {
            setError(String(e));
        }
        setBusy(false);
        loadState();
    };

    const edit = (s: any) => setForm({
        ...EMPTY, id: s.id, name: s.name, kind: s.kind, isFile: s.isFile === true, userAgent: s.userAgent, insecureTls: s.insecureTls,
        maxConnections: s.maxConnections > 0 ? String(s.maxConnections) : '', hasGuideAddress: s.hasGuideAddress,
    });

    const moveFirst = (at: number, by: number) => {
        const ids = first.map((c) => c.id);
        ids.splice(at + by, 0, ...ids.splice(at, 1));
        change('first', { ids });
    };

    const describe = (s: any) => {
        const parts = [s.kind === 'xtream' ? 'Xtream' : s.isFile ? 'Ficheiro M3U' : 'M3U'];
        if (s.isReading) parts.push('a ler a lista e o guia...');
        if (s.updated) {
            parts.push(count(s.channels, 'canal', 'canais'), `${s.withGuide} com guia`, `lida em ${date(s.updated)}`);
            if (s.files > 0) parts.push(`${s.files} filmes e episódios deixados de fora`);
        }
        const limit = s.maxConnections || s.providerConnections;
        if (limit > 0) parts.push(`até ${count(limit, 'canal', 'canais')} ao mesmo tempo`);
        if (s.account && s.account !== 'Active') parts.push(`conta: ${s.account}`);
        if (s.expires) parts.push(`válida até ${date(s.expires)}`);
        return parts.join(' · ');
    };

    const input = (key: keyof Form, placeholder: string, type = 'text') => (
        <input
            className={styles['input']}
            type={type}
            autoComplete={type === 'password' ? 'new-password' : 'off'}
            spellCheck={false}
            placeholder={placeholder}
            value={String(form?.[key] ?? '')}
            onChange={(e) => { const { value } = e.target; setForm((old) => old && { ...old, [key]: value }); }}
        />
    );
    const sources: any[] = state?.sources ?? [];
    const groups: any[] = state?.groups ?? [];
    const watching: any[] = state?.watching ?? [];

    return (
        <React.Fragment>
            <Group title={'Listas'}>
                {sources.length === 0 && form === null && <Row label={'Ainda não há nenhuma lista'} description={'Junte um link ou ficheiro M3U, ou uma conta Xtream. O addon IPTV aparece depois em todas as contas ligadas a este servidor.'} />}
                {sources.map((s) => (
                    <Row key={s.id} label={s.name} description={describe(s)} stackOnPhone={true}>
                        <div className={styles['actions']}>
                            <RowButton label={'Mudar'} onClick={() => edit(s)} />
                            <RowButton label={'Apagar'} variant={'danger'} onClick={() => setRemoving(s)} />
                        </div>
                    </Row>
                ))}
                {form === null &&
                    <Row label={''}>
                        <div className={styles['actions']}>
                            {sources.length > 0 && <RowButton label={'Ler outra vez'} disabled={sources.some((s) => s.isReading)} onClick={() => change('refresh', {})} />}
                            <RowButton label={'Juntar lista'} variant={'primary'} disabled={state === null} onClick={() => setForm(EMPTY)} />
                        </div>
                    </Row>
                }
            </Group>
            {sources.filter((s) => s.error).map((s) => <div key={s.id} className={styles['error']}>{`${s.name}: ${s.error}`}</div>)}
            {sources.filter((s) => s.guideError).map((s) => <div key={s.id} className={styles['error']}>{`${s.name}, guia: ${s.guideError}`}</div>)}
            {
                form !== null &&
                    <Group title={form.id ? 'Mudar lista' : 'Nova lista'}>
                        <Row label={'Tipo'}>
                            <div className={styles['actions']}>
                                <RowButton label={'Link M3U'} variant={form.kind === 'm3u' && !form.isFile ? 'primary' : undefined} onClick={() => setForm({ ...form, kind: 'm3u', isFile: false })} />
                                <RowButton label={'Ficheiro M3U'} variant={form.isFile ? 'primary' : undefined} onClick={() => setForm({ ...form, kind: 'm3u', isFile: true })} />
                                <RowButton label={'Conta Xtream'} variant={form.kind === 'xtream' ? 'primary' : undefined} onClick={() => setForm({ ...form, kind: 'xtream', isFile: false })} />
                            </div>
                        </Row>
                        <Row label={'Nome'} control={'wide'}>{input('name', 'Lista 1')}</Row>
                        {form.isFile ?
                            <Row label={'Ficheiro da lista'} description={form.fileName || (kept ? 'Fica o que já está no servidor. Escolha outro para o trocar.' : 'Um ficheiro .m3u ou .m3u8. Fica só neste servidor: nenhum leitor o recebe. Quando o fornecedor mudar os canais, carregue-o outra vez.')} stackOnPhone={true}>
                                <RowButton label={form.fileName ? 'Escolher outro' : 'Escolher ficheiro'} onClick={() => fileInput.current?.click()} />
                                <input ref={fileInput} type={'file'} accept={'.m3u,.m3u8,.txt,audio/x-mpegurl,application/vnd.apple.mpegurl'} hidden={true} onChange={(e) => { pickFile(e.target.files?.[0]); e.target.value = ''; }} />
                            </Row>
                            :
                            <Row label={form.kind === 'xtream' ? 'Endereço do servidor' : 'Link da lista'} description={'http ou https. Fica só neste servidor: nenhum leitor o recebe.'} control={'wide'}>{input('url', kept ?? (form.kind === 'xtream' ? 'http://servidor:porta' : 'http://.../lista.m3u'))}</Row>
                        }
                        {form.kind === 'xtream' && <Row label={'Utilizador'} control={'wide'}>{input('username', kept ?? '')}</Row>}
                        {form.kind === 'xtream' && <Row label={'Palavra-passe'} control={'wide'}>{input('password', kept ?? '', 'password')}</Row>}
                        <Row label={'Guia de programas (EPG)'} description={'Só é preciso se a lista não trouxer o seu. Endereço XMLTV, também em .gz.'} control={'wide'}>{input('epgUrl', form.hasGuideAddress ? 'Fica como está' : 'O da lista')}</Row>
                        {form.hasGuideAddress && <Row label={'Voltar ao guia da lista'}><Toggle checked={form.clearGuideAddress} onClick={() => setForm({ ...form, clearGuideAddress: !form.clearGuideAddress })} /></Row>}
                        <Row label={'Canais ao mesmo tempo'} description={'Quantos canais diferentes o fornecedor deixa abrir. Várias pessoas no mesmo canal contam como um.'} control={'wide'}>{input('maxConnections', 'O que o fornecedor disser', 'number')}</Row>
                        <Row label={'User-Agent'} description={'Só para fornecedores que o exigem.'} control={'wide'}>{input('userAgent', 'VLC')}</Row>
                        <Row label={'Aceitar certificado HTTPS inválido'}><Toggle checked={form.insecureTls} onClick={() => setForm({ ...form, insecureTls: !form.insecureTls })} /></Row>
                        <Row label={''}>
                            <div className={styles['actions']}>
                                <RowButton label={'Cancelar'} disabled={busy} onClick={() => { setForm(null); setError(null); }} />
                                <RowButton label={'Gravar'} variant={'primary'} disabled={busy} onClick={save} />
                            </div>
                        </Row>
                    </Group>
            }
            {error && <div className={styles['error']}>{error}</div>}
            {
                watching.length > 0 &&
                    <Group title={'A ser visto agora'}>
                        {watching.map((w) => <Row key={w.name} label={w.name ?? 'Canal'} description={`${count(w.people, 'leitor', 'leitores')} · uma ligação ao fornecedor${w.recoded ? ' · convertido para o browser' : ''}`} />)}
                    </Group>
            }
            {
                first.length > 0 &&
                    <Group title={'No topo da lista'}>
                        {first.map((c, i) => (
                            <Row key={c.id} label={c.name} description={c.shown ? c.group : `${c.group} · escondido`}>
                                <div className={styles['actions']}>
                                    <RowButton label={'↑'} disabled={i === 0} onClick={() => moveFirst(i, -1)} />
                                    <RowButton label={'↓'} disabled={i === first.length - 1} onClick={() => moveFirst(i, 1)} />
                                    <RowButton label={'Tirar'} onClick={() => change('first', { ids: first.filter((f) => f.id !== c.id).map((f) => f.id) })} />
                                </div>
                            </Row>
                        ))}
                    </Group>
            }
            {
                groups.length > 0 &&
                    <Group title={'Grupos'}>
                        <Row label={'Todos os grupos'}>
                            <div className={styles['actions']}>
                                <RowButton label={'Mostrar todos'} onClick={() => change('group', { shown: true }, true)} />
                                <RowButton label={'Esconder todos'} onClick={() => change('group', { shown: false }, true)} />
                            </div>
                        </Row>
                        <div className={styles['scroll']}>
                            {groups.map((g) => (
                                <Row key={g.name} label={g.name} description={g.shown === g.channels ? count(g.channels, 'canal', 'canais') : `${g.shown} de ${count(g.channels, 'canal', 'canais')}`}>
                                    <div className={styles['actions']}>
                                        <RowButton label={'Canais'} variant={group === g.name ? 'primary' : undefined} onClick={() => setGroup(group === g.name ? null : g.name)} />
                                        <Toggle checked={g.shown > 0} onClick={() => change('group', { name: g.name, shown: g.shown === 0 }, true)} />
                                    </div>
                                </Row>
                            ))}
                        </div>
                    </Group>
            }
            {
                groups.length > 0 &&
                    <Group title={group === null ? 'Canais' : `Canais · ${group}`}>
                        <Row label={count(page.total, 'canal', 'canais')} control={'wide'}>
                            <input className={styles['input']} type={'search'} placeholder={'Procurar canal'} value={search} onChange={(e) => setSearch(e.target.value)} />
                        </Row>
                        {page.channels.map((c) => (
                            <Row key={c.id} label={c.name} description={[c.group, c.now ? `Agora: ${c.now}` : c.hasGuide ? 'Com guia' : 'Sem guia'].join(' · ')} stackOnPhone={true}>
                                <div className={styles['actions']}>
                                    <RowButton label={'Nome'} onClick={() => setRenaming({ id: c.id, name: c.name, original: c.original })} />
                                    <RowButton label={c.first ? 'No topo' : 'Pôr no topo'} variant={c.first ? 'primary' : undefined} onClick={() => change('first', { ids: c.first ? first.filter((f) => f.id !== c.id).map((f) => f.id) : [...first.map((f) => f.id), c.id] })} />
                                    <Toggle checked={c.shown} onClick={() => change('channels', { ids: [c.id], shown: !c.shown }, true)} />
                                </div>
                            </Row>
                        ))}
                        {page.channels.length < page.total && <Row label={''}><RowButton label={'Mostrar mais'} onClick={() => loadChannels(page.channels.length)} /></Row>}
                    </Group>
            }
            {
                renaming &&
                    <div className={styles['overlay']} onClick={() => setRenaming(null)}>
                        <div className={styles['dialog']} onClick={(e) => e.stopPropagation()}>
                            <div className={styles['dialog-title']}>Nome do canal</div>
                            <input className={styles['input']} autoFocus={true} maxLength={100} value={renaming.name} placeholder={renaming.original} onChange={(e) => setRenaming({ ...renaming, name: e.target.value })} />
                            <p className={styles['dialog-text']}>{`Na lista chama-se "${renaming.original}". Vazio volta a esse nome.`}</p>
                            <div className={styles['dialog-actions']}>
                                <RowButton label={'Cancelar'} onClick={() => setRenaming(null)} />
                                <RowButton label={'Gravar'} variant={'primary'} onClick={() => { change('rename', { id: renaming.id, name: renaming.name === renaming.original ? '' : renaming.name }); setRenaming(null); }} />
                            </div>
                        </div>
                    </div>
            }
            {
                removing &&
                    <div className={styles['overlay']} onClick={() => setRemoving(null)}>
                        <div className={styles['dialog']} onClick={(e) => e.stopPropagation()}>
                            <div className={styles['dialog-title']}>Apagar esta lista?</div>
                            <div className={styles['dialog-name']}>{removing.name}</div>
                            <p className={styles['dialog-text']}>Os canais e o guia desta lista saem do addon IPTV em todas as contas. Para voltar a tê-los é preciso escrever a lista outra vez.</p>
                            <div className={styles['dialog-actions']}>
                                <RowButton label={'Cancelar'} onClick={() => setRemoving(null)} />
                                <RowButton label={'Apagar'} variant={'danger'} onClick={() => { change('source/delete', { id: removing.id }, true); setRemoving(null); }} />
                            </div>
                        </div>
                    </div>
            }
        </React.Fragment>
    );
};

export default IptvConfig;
