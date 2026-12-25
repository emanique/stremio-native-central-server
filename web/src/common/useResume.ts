import { useCallback, useRef } from 'react';
import { useNavigate } from 'react-router';
import { toPath } from 'stremio-router';
import { useCore } from 'stremio/core';
import useProfile from 'stremio/common/useProfile';
import { cachedHref, preferCached } from './cachedSource';

type Title = {
    type: string,
    id: string,
    videoId: string,
    /** Page to open when the server has nothing of the title. */
    otherwise: string,
};

/**
 * Opens the link of a remembered source, or the source of the same video that the server has in its cache.
 * A title started on another device has no remembered source here: it is given as a Title.
 */
const useResume = () => {
    const core = useCore();
    const navigate = useNavigate();
    const { settings } = useProfile();
    const opening = useRef(false);

    return useCallback(async (from: string | Title) => {
        if (opening.current) {
            return;
        }

        opening.current = true;
        const page = window.location.hash;
        const server = settings.streamingServerUrl;
        const found = typeof from === 'string' ?
            await preferCached(from, server, core.transport)
            :
            await cachedHref(server, from.type, from.id, from.videoId, core.transport) ?? from.otherwise;
        opening.current = false;
        // The person may have gone somewhere else in the meantime.
        if (window.location.hash === page) {
            navigate(toPath(found));
        }
    }, [core, navigate, settings.streamingServerUrl]);
};

export default useResume;
