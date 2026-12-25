// Server Config · Server settings: every variable of this server that can be changed.
// Each change is saved on the server itself (POST /settings) and applies to all clients.

import React, { useCallback, useEffect, useState } from 'react';
import { useServices } from 'stremio/services';
import { Group, Row, RowButton } from '../components';
import styles from './ServerConfig.less';

type Field = {
    key: string,
    label: string,
    description?: string,
    kind: 'bool' | 'number' | 'text' | 'password' | 'select' | 'readonly',
    unit?: 'GB' | 'MB/s' | 'ms' | 'h',
    options?: { label: string, value: string | number | null }[],
};

const GB = 1024 * 1024 * 1024;
const MB = 1024 * 1024;

const SECTIONS: { title: string, fields: Field[] }[] = [
    {
        title: 'Cache e reprodução',
        fields: [
            { key: 'cacheSize', label: 'Tamanho da cache', description: 'Espaço máximo em disco para os filmes descarregados. Acima disto, apaga os mais antigos (nunca os fixados). 0 = sem cache.', kind: 'number', unit: 'GB' },
            { key: 'proxyStreamsEnabled', label: 'Proxy de streams', description: 'Os links HTTP dos addons passam pelo servidor. Necessário para o web player tocar tudo.', kind: 'bool' },
            { key: 'transcodeProfile', label: 'Perfil de transcodificação', description: 'Hardware que converte o vídeo para HLS quando o cliente não suporta o formato. VAAPI = GPU Intel do servidor.', kind: 'select' },
            { key: 'seedingEnabled', label: 'Partilhar (seeding)', description: 'Envia aos outros peers as partes já descarregadas. Desligado poupa upload.', kind: 'bool' },
            { key: 'centralSubsAuto', label: 'Central Subtitle automático', description: 'Quando um filme acaba de descarregar, o servidor faz a legenda em português a partir do áudio (Whisper + tradução local). Leva cerca de 25 min por filme. Desligado: só quando pede no Cache Config.', kind: 'bool' },
        ],
    },
    {
        title: 'Rede torrent',
        fields: [
            { key: 'btMaxConnections', label: 'Máximo de ligações', description: 'Quantos peers BitTorrent ao mesmo tempo. 35 = Normal, 200 = Rápido, 400 = Ultra rápido. Não limita os clientes da rede interna.', kind: 'number' },
            { key: 'btMinPeersForStable', label: 'Peers para stream estável', description: 'Número de peers a partir do qual o servidor considera o stream estável e deixa de procurar mais.', kind: 'number' },
            { key: 'btDownloadSpeedSoftLimit', label: 'Velocidade em segundo plano', description: 'Ao sair a meio de um filme ou episódio, o download continua a esta velocidade até ficar completo (só se foi visto mais de um minuto). Abranda enquanto se vê outro que ainda esteja a descarregar. 0 = pára ao sair.', kind: 'number', unit: 'MB/s' },
            { key: 'btDownloadSpeedHardLimit', label: 'Limite máximo de download', description: 'Velocidade máxima de download de todos os torrents juntos. 0 = sem limite.', kind: 'number', unit: 'MB/s' },
            { key: 'btHandshakeTimeout', label: 'Tempo de ligação a um peer', description: 'Quanto espera pela resposta de um peer novo antes de desistir dele.', kind: 'number', unit: 'ms' },
            { key: 'btRequestTimeout', label: 'Tempo de pedido de uma parte', description: 'Quanto espera por uma parte do ficheiro antes de a pedir a outro peer.', kind: 'number', unit: 'ms' },
            { key: 'btEnableDht', label: 'DHT', description: 'Encontra peers sem depender dos trackers. Recomendado ligado.', kind: 'bool' },
            { key: 'btEnablePex', label: 'Troca de peers (PEX)', description: 'Os peers ligados indicam outros peers. Recomendado ligado.', kind: 'bool' },
            { key: 'btEnableLsd', label: 'Descoberta local (LSD)', description: 'Procura peers na rede local (outros clientes torrent em casa).', kind: 'bool' },
            { key: 'btEncryptionMode', label: 'Encriptação', description: 'Permitir aceita peers com e sem encriptação. Exigir pode esconder o tráfego do operador mas reduz peers.', kind: 'select', options: [{ label: 'Permitir', value: 0 }, { label: 'Exigir', value: 1 }, { label: 'Desligar', value: 2 }] },
            { key: 'btAnonymousMode', label: 'Modo anónimo', description: 'Não envia a identificação do cliente aos peers e trackers. Pode reduzir peers.', kind: 'bool' },
            { key: 'btAllowMultipleConnectionsPerIp', label: 'Várias ligações por IP', description: 'Aceita mais de um peer com o mesmo IP (útil atrás de NAT).', kind: 'bool' },
            { key: 'btValidateHttpsTrackers', label: 'Validar trackers HTTPS', description: 'Verifica os certificados dos trackers HTTPS.', kind: 'bool' },
            { key: 'btSsrfMitigation', label: 'Protecção SSRF', description: 'Impede que trackers ou peers façam o servidor contactar endereços da rede interna.', kind: 'bool' },
        ],
    },
    {
        title: 'Trackers e descoberta de peers',
        fields: [
            { key: 'trackersSourceUrl', label: 'URL da lista de trackers', description: 'Lista pública de trackers (um por linha) que o servidor descarrega, testa e ordena pelos mais rápidos. Vazio = lista por defeito (ngosang trackers_all).', kind: 'text' },
            { key: 'trackersMax', label: 'Trackers a usar da lista', description: 'Quantos dos trackers mais rápidos da lista são juntados a cada torrent. Mais trackers = mais peers, mas mais tráfego.', kind: 'number' },
            { key: 'trackersRefreshHours', label: 'Actualização da lista', description: 'De quantas em quantas horas a lista é descarregada e testada outra vez.', kind: 'number', unit: 'h' },
            { key: 'extraTrackers', label: 'Trackers adicionais', description: 'Trackers seus, separados por vírgula, juntados a todos os torrents além da lista.', kind: 'text' },
            { key: 'cachedTrackers', label: 'Trackers em uso', description: 'Os trackers da lista que estão a ser usados agora.', kind: 'readonly' },
            { key: 'trackersLastUpdated', label: 'Lista actualizada em', description: 'Última vez que a lista foi descarregada e testada.', kind: 'readonly' },
        ],
    },
    {
        title: 'Interfaces e portas',
        fields: [
            { key: 'btListenInterfaces', label: 'Interfaces de escuta', description: 'Endereços e portas onde o servidor recebe peers. Ex.: 0.0.0.0:42000-42010,[::]:42000-42010. Abra estas portas no router para mais peers.', kind: 'text' },
            { key: 'btOutgoingInterfaces', label: 'Interfaces de saída', description: 'Placa de rede usada para ligar aos peers (por ex. uma VPN). Vazio = automática.', kind: 'text' },
            { key: 'btOutgoingPort', label: 'Porta de saída', description: 'Primeira porta local usada para ligar aos peers. 0 = qualquer.', kind: 'number' },
            { key: 'btNumOutgoingPorts', label: 'Número de portas de saída', description: 'Quantas portas a partir da porta de saída. 0 = qualquer.', kind: 'number' },
        ],
    },
    {
        title: 'Proxy do torrent',
        fields: [
            { key: 'btProxyType', label: 'Tipo de proxy', description: 'Envia o tráfego torrent por um proxy. Nenhum = ligação directa.', kind: 'select', options: [{ label: 'Nenhum', value: 0 }, { label: 'SOCKS4', value: 1 }, { label: 'SOCKS5', value: 2 }, { label: 'SOCKS5 com palavra-passe', value: 3 }, { label: 'HTTP', value: 4 }, { label: 'HTTP com palavra-passe', value: 5 }] },
            { key: 'btProxyHost', label: 'Endereço do proxy', description: 'Nome ou IP do proxy.', kind: 'text' },
            { key: 'btProxyPort', label: 'Porta do proxy', description: 'Porta do proxy.', kind: 'number' },
            { key: 'btProxyUsername', label: 'Utilizador do proxy', description: 'Só para os tipos com palavra-passe.', kind: 'text' },
            { key: 'btProxyPassword', label: 'Palavra-passe do proxy', description: 'Só para os tipos com palavra-passe. Fica guardada no servidor.', kind: 'password' },
            { key: 'btProxyHostnames', label: 'Resolver nomes no proxy', description: 'Os nomes (trackers) são resolvidos pelo proxy e não pelo DNS local.', kind: 'bool' },
            { key: 'btProxyPeerConnections', label: 'Peers pelo proxy', description: 'As ligações aos peers também passam pelo proxy.', kind: 'bool' },
            { key: 'btProxyTrackerConnections', label: 'Trackers pelo proxy', description: 'Os pedidos aos trackers passam pelo proxy.', kind: 'bool' },
            { key: 'btProxySendHostInConnect', label: 'Enviar nome no CONNECT', description: 'Para proxies HTTP: envia o nome em vez do IP no pedido CONNECT.', kind: 'bool' },
        ],
    },
    {
        title: 'Acesso remoto e actualizações',
        fields: [
            { key: 'remoteHttps', label: 'Endpoint HTTPS (IP)', description: 'IP usado no certificado *.stremio.rocks (o acesso https:12470 das TVs). Mudar só se o IP do servidor mudar.', kind: 'text' },
            { key: 'autoUpdateEnabled', label: 'Actualizações automáticas', description: 'Instala sozinho cada versão nova publicada em github.com/emanique/stremio-native-central-server, depois de 10 minutos sem ninguém a ver. A cache e as definições ficam.', kind: 'bool' },
            { key: 'updateCheckIntervalHours', label: 'Intervalo de verificação', description: 'De quantas em quantas horas procura uma versão nova, com as actualizações automáticas ligadas.', kind: 'number', unit: 'h' },
        ],
    },
    {
        title: 'Informação (só leitura)',
        fields: [
            { key: 'serverVersion', label: 'Versão do servidor', description: 'Versão do programa do servidor.', kind: 'readonly' },
            { key: 'appPath', label: 'Programa', description: 'Onde está o executável do servidor.', kind: 'readonly' },
            { key: 'cacheRoot', label: 'Pasta da cache', description: 'Onde ficam os filmes, os .torrent e as legendas guardadas.', kind: 'readonly' },
        ],
    },
];
// A server that was not installed from a package cannot update itself.
const BLOCKED_UPDATES = 'Bloqueado neste servidor: não foi instalado pelo pacote, e uma versão publicada apagaria o que aqui foi alterado.';

const toDisplay = (f: Field, v: any): string => {
    if (v === null || v === undefined) return '';
    if (Array.isArray(v)) return v.join(', ');
    if (f.unit === 'GB') return String(Math.round((Number(v) / GB) * 10) / 10);
    if (f.unit === 'MB/s') return String(Math.round((Number(v) / MB) * 10) / 10);
    return String(v);
};

const fromDisplay = (f: Field, s: string): any => {
    if (f.kind === 'number') {
        const n = Number(s.replace(',', '.'));
        if (!isFinite(n) || n < 0) return undefined;
        if (f.unit === 'GB') return n * GB;
        if (f.unit === 'MB/s') return n * MB;
        return Math.round(n);
    }
    return s;
};

const norm = (v: any) => String(v ?? '').toLowerCase().replace(/[^a-z0-9]/g, '');

const selectedOption = (f: Field, v: any, options: { label: string, value: any }[]) => {
    if (f.key === 'btEncryptionMode') {
        const n = norm(v);
        return n.startsWith('req') || n.startsWith('forc') ? 1 : n.startsWith('dis') ? 2 : 0;
    }
    if (f.key === 'btProxyType') {
        const n = norm(v);
        const pw = n.includes('pw') || n.includes('password');
        return n.startsWith('socks4') ? 1 : n.startsWith('socks5') ? (pw ? 3 : 2) : n.startsWith('http') ? (pw ? 5 : 4) : 0;
    }
    return options.find((o) => o.value === v)?.value ?? v;
};

const ServerSettings = ({ base }: { base: string }) => {
    const [values, setValues] = useState<any>(null);
    const [drafts, setDrafts] = useState<Record<string, string>>({});
    const [encoders, setEncoders] = useState<string[]>([]);
    const [status, setStatus] = useState<string | null>(null);
    const [packaged, setPackaged] = useState(false);
    const { core } = useServices();

    const load = useCallback(async () => {
        try {
            const s = await fetch(`${base}/settings`).then((r) => r.json());
            setValues(s.values ?? {});
            setDrafts({});
        } catch (e) {
            setStatus(`The server did not answer (${String(e)}).`);
        }
    }, [base]);

    useEffect(() => {
        load();
        fetch(`${base}/package-update`).then((r) => r.json()).then((u) => setPackaged(u.supported === true)).catch(() => {});
        fetch(`${base}/device-info`).then((r) => r.json()).then((d) => setEncoders(d.availableHardwareAccelerations ?? [])).catch(() => {});
    }, [load, base]);

    const save = useCallback(async (key: string, value: any, label: string) => {
        if (value === undefined) {
            setStatus(`${label}: invalid value.`);
            return;
        }
        try {
            const r = await fetch(`${base}/settings`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ [key]: value }) }).then((x) => x.json());
            setStatus(r.success === false ? `${label}: ${r.error ?? 'not saved'}` : `${label}: gravado no servidor.`);
        } catch (e) {
            setStatus(`${label}: ${String(e)}`);
        }
        // The core keeps a copy of the server settings and sends all of it back on its next
        // change (Streaming page, cache size); reload it so it never restores old values.
        core.transport.dispatch({ action: 'StreamingServer', args: { action: 'Reload' } });
        load();
    }, [base, load, core]);

    if (values === null) return <Group><Row label={status ?? 'Loading…'} /></Group>;

    return (
        <React.Fragment>
            {status && <div className={styles['notice']}>{status}</div>}
            {
                SECTIONS.map((section) => (
                    <Group key={section.title} title={section.title}>
                        {
                            section.fields.map((f) => {
                                if (!packaged && f.key === 'updateCheckIntervalHours') return null;
                                if (!packaged && f.key === 'autoUpdateEnabled') {
                                    return <Row key={f.key} label={f.label} description={BLOCKED_UPDATES} control={'wide'} stackOnPhone={true}><div className={styles['text']}>{'Desligado'}</div></Row>;
                                }
                                const v = values[f.key];
                                const label = f.unit ? `${f.label} (${f.unit})` : f.label;
                                let control: React.ReactNode = null;
                                if (f.kind === 'bool') {
                                    control = <RowButton label={v ? 'Ligado' : 'Desligado'} variant={v ? 'primary' : undefined} onClick={() => save(f.key, !v, f.label)} />;
                                } else if (f.kind === 'select') {
                                    const options = f.key === 'transcodeProfile' ?
                                        [{ label: 'Automático', value: null }, ...encoders.map((e) => ({ label: e.toUpperCase(), value: e })), { label: 'Software (CPU)', value: 'none' }]
                                        : (f.options ?? []);
                                    const current = selectedOption(f, v, options);
                                    control = (
                                        <select className={styles['input']} value={String(current)} onChange={(e) => { const o = options.find((x) => String(x.value) === e.target.value); save(f.key, o ? o.value : e.target.value, f.label); }}>
                                            {options.map((o) => <option key={String(o.value)} value={String(o.value)}>{o.label}</option>)}
                                        </select>
                                    );
                                } else if (f.kind === 'readonly') {
                                    const shown = Array.isArray(v) ? `${v.length} trackers` : f.key === 'trackersLastUpdated' && v ? new Date(Number(v) * 1000).toLocaleString() : String(v ?? '');
                                    control = <div className={styles['text']}>{shown}</div>;
                                } else {
                                    const draft = drafts[f.key] ?? toDisplay(f, v);
                                    const changed = draft !== toDisplay(f, v);
                                    control = (
                                        <div className={styles['edit']}>
                                            <input
                                                className={styles['input']}
                                                type={f.kind === 'password' ? 'password' : f.kind === 'number' ? 'number' : 'text'}
                                                value={draft}
                                                onChange={(e) => setDrafts({ ...drafts, [f.key]: e.target.value })}
                                                onKeyDown={(e) => { if (e.key === 'Enter' && changed) save(f.key, fromDisplay(f, draft), f.label); }}
                                            />
                                            {changed && <RowButton label={'Gravar'} variant={'primary'} onClick={() => save(f.key, fromDisplay(f, draft), f.label)} />}
                                        </div>
                                    );
                                }
                                return <Row key={f.key} label={label} description={f.description} control={'wide'} stackOnPhone={true}>{control}</Row>;
                            })
                        }
                    </Group>
                ))
            }
        </React.Fragment>
    );
};

export default ServerSettings;
