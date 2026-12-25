import { useCallback, useRef } from 'react';
import { useNavigate } from 'react-router';
import { toPath } from 'stremio-router';
import { useCore } from 'stremio/core';
import useProfile from 'stremio/common/useProfile';
import { preferCached } from './cachedSource';

/** Opens the link of a remembered source, or the source of the same video that the server has in its cache. */
const useResume = () => {
    const core = useCore();
    const navigate = useNavigate();
    const { settings } = useProfile();
    const opening = useRef(false);

    return useCallback(async (href: string) => {
        if (opening.current) {
            return;
        }

        opening.current = true;
        const page = window.location.hash;
        const found = await preferCached(href, settings.streamingServerUrl, core.transport);
        opening.current = false;
        // The person may have gone somewhere else in the meantime.
        if (window.location.hash === page) {
            navigate(toPath(found));
        }
    }, [core, navigate, settings.streamingServerUrl]);
};

export default useResume;
