// Continue Watching opens the source that the server in use has in its cache, and between equals the
// one opened last on that server by any device. A device remembers only its own last source: it is
// opened when the server has nothing of the title.

export type Kept = 'nothing' | 'part' | 'all';

type Source = { infoHash?: string, fileIdx?: number };
type CacheList = { items?: { infoHash: string, progress?: number }[] } | null;
type CacheFiles = { files?: { idx: number, present?: boolean, central?: { complete?: boolean } | null }[] } | null;

const ORDER: Kept[] = ['nothing', 'part', 'all'];
const TIMEOUT = 4000;

const same = (a: string | undefined, b: string | undefined) => typeof a === 'string' && a.toLowerCase() === b?.toLowerCase();

/** `list` is the answer of /cache/list and `files` the one of /cache/{hash}/files. */
export const kept = (list: CacheList, files: CacheFiles, hash: string, index: number): Kept => {
    const file = files?.files?.find(({ idx }) => idx === index);
    if (file?.present !== true) {
        return 'nothing';
    }

    const complete = file.central?.complete === true ||
        list?.items?.some((item) => same(item.infoHash, hash) && (item.progress ?? 0) >= 0.995) === true;
    return complete ? 'all' : 'part';
};

/** The source to open instead of `remembered`, when the server has more of it. */
export const better = <T extends Source>(sources: { source: T, kept: Kept }[], remembered: string): T | null => {
    const rank = (all: { kept: Kept }[]) => Math.max(0, ...all.map(({ kept }) => ORDER.indexOf(kept)));
    const most = rank(sources);
    if (most <= rank(sources.filter(({ source }) => same(source.infoHash, remembered)))) {
        return null;
    }

    return sources.find(({ kept }) => ORDER.indexOf(kept) === most)?.source ?? null;
};

type Get = (path: string) => Promise<Response>;

const json = async (response: Response) => {
    if (!response.ok) {
        throw new Error(`HTTP ${response.status}`);
    }

    return response.json();
};

/** For servers before /myplaylist/resume. */
const search = async (get: Get, type: string, videoId: string, remembered: string): Promise<Source | null> => {
    const { streams } = await json(await get(`/myplaylist/stream/${encodeURIComponent(type)}/${encodeURIComponent(videoId)}.json`)) as { streams?: Source[] };
    if (!Array.isArray(streams) || streams.length === 0) {
        return null;
    }

    const list = await json(await get('/cache/list')) as CacheList;
    const sources = await Promise.all(streams.map(async (source) => {
        const files = await get(`/cache/${source.infoHash}/files`).then(json).catch(() => null) as CacheFiles;
        return { source, kept: kept(list, files, source.infoHash ?? '', source.fileIdx ?? -1) };
    }));
    return better(sources, remembered);
};

/** The source to open, or null to open the one that this device remembers. */
export const cachedSource = async (serverUrl: string, type: string, videoId: string, remembered = ''): Promise<Source | null> => {
    const abort = new AbortController();
    const timeout = setTimeout(() => abort.abort(), TIMEOUT);
    try {
        const server = serverUrl.replace(/\/+$/, '');
        const get: Get = (path) => fetch(`${server}${path}`, { signal: abort.signal });
        const query = remembered.length > 0 ? `?remembered=${encodeURIComponent(remembered)}` : '';
        const response = await get(`/myplaylist/resume/${encodeURIComponent(type)}/${encodeURIComponent(videoId)}.json${query}`);
        const source = response.status === 404 ?
            await search(get, type, videoId, remembered)
            :
            (await json(response) as { source: Source | null }).source;
        return typeof source?.infoHash === 'string' && !same(source.infoHash, remembered) ?
            { infoHash: source.infoHash, fileIdx: source.fileIdx }
            :
            null;
    } catch (_) {
        return null;
    } finally {
        clearTimeout(timeout);
    }
};

type Transport = {
    decodeStream: (stream: string) => Promise<unknown>,
    encodeStream: (stream: Stream) => Promise<string>,
};

const CINEMETA = 'https://v3-cinemeta.strem.io/manifest.json';

const addonUrl = (serverUrl: string) => `${serverUrl.replace(/\/+$/, '')}/myplaylist/manifest.json`;

/** Link of a source of the server, for a title that this device has never opened. */
export const cachedHref = async (serverUrl: string, type: string, id: string, videoId: string, transport: Transport): Promise<string | null> => {
    const source = await cachedSource(serverUrl, type, videoId);
    const encoded = source !== null ? await transport.encodeStream(source as Stream).catch(() => null) : null;
    return typeof encoded === 'string' ?
        `#/player/${[encoded, addonUrl(serverUrl), CINEMETA, type, id, videoId].map(encodeURIComponent).join('/')}`
        :
        null;
};

/**
 * `href` is the link of a remembered source: #/player/{stream}/{its add-on}/{meta add-on}/{type}/{id}/{video}.
 * Returns the same link when there is nothing better, or when the server does not answer in time.
 */
export const preferCached = async (href: string, serverUrl: string, transport: Transport): Promise<string> => {
    try {
        const [path, query] = href.split('?');
        const start = path.indexOf('/player/') + '/player/'.length;
        const segments = path.slice(start).split('/');
        if (!path.includes('/player/') || segments.length !== 6) {
            return href;
        }

        const [stream, , , type, , videoId] = segments.map(decodeURIComponent);
        const remembered = await transport.decodeStream(stream) as Source | null;
        // Only a torrent is downloaded by the server.
        if (typeof remembered?.infoHash !== 'string') {
            return href;
        }

        const source = await cachedSource(serverUrl, type, videoId, remembered.infoHash);
        const encoded = source !== null ? await transport.encodeStream(source as Stream) : null;
        if (typeof encoded !== 'string') {
            return href;
        }

        segments[0] = encodeURIComponent(encoded);
        segments[1] = encodeURIComponent(addonUrl(serverUrl));
        return `${path.slice(0, start)}${segments.join('/')}${query !== undefined ? `?${query}` : ''}`;
    } catch (_) {
        return href;
    }
};
