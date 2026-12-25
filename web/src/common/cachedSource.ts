// Continue Watching opens the source that was used last, whatever server it was used with. After
// a change of server the film may be in the cache of the new one from another source: that one is
// opened then, instead of downloading the old source again.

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

const search = async (server: string, type: string, videoId: string, remembered: string, signal: AbortSignal): Promise<Source | null> => {
    const get = async (path: string) => {
        const response = await fetch(`${server}${path}`, { signal });
        if (!response.ok) {
            throw new Error(`HTTP ${response.status}`);
        }

        return response.json();
    };

    const { streams } = await get(`/myplaylist/stream/${encodeURIComponent(type)}/${encodeURIComponent(videoId)}.json`) as { streams?: Source[] };
    if (!Array.isArray(streams) || streams.length === 0) {
        return null;
    }

    const list = await get('/cache/list') as CacheList;
    const sources = await Promise.all(streams.map(async (source) => {
        const files = await get(`/cache/${source.infoHash}/files`).catch(() => null) as CacheFiles;
        return { source, kept: kept(list, files, source.infoHash ?? '', source.fileIdx ?? -1) };
    }));
    return better(sources, remembered);
};

type Transport = {
    decodeStream: (stream: string) => Promise<unknown>,
    encodeStream: (stream: Stream) => Promise<string>,
};

/**
 * `href` is the link of a remembered source: stremio:///player/{stream}/{its add-on}/{meta add-on}/{type}/{id}/{video}.
 * Returns the same link when there is nothing better, or when the server does not answer in time.
 */
export const preferCached = async (href: string, serverUrl: string, transport: Transport): Promise<string> => {
    const abort = new AbortController();
    const timeout = setTimeout(() => abort.abort(), TIMEOUT);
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

        const server = serverUrl.replace(/\/+$/, '');
        const source = await search(server, type, videoId, remembered.infoHash, abort.signal);
        const encoded = source !== null ? await transport.encodeStream(source as Stream) : null;
        if (typeof encoded !== 'string') {
            return href;
        }

        segments[0] = encodeURIComponent(encoded);
        segments[1] = encodeURIComponent(`${server}/myplaylist/manifest.json`);
        return `${path.slice(0, start)}${segments.join('/')}${query !== undefined ? `?${query}` : ''}`;
    } catch (_) {
        return href;
    } finally {
        clearTimeout(timeout);
    }
};
