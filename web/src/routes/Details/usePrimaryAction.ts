// Copyright (C) 2017-2026 Smart code 203358507

import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useModelState, useProfile } from 'stremio/common';
import { useCore } from 'stremio/core';
import { cachedHref } from 'stremio/common/cachedSource';
import useResume from 'stremio/common/useResume';
import type { PrimaryAction } from './Actions';
import useStreamPlay from './Streams/useStreamPlay';
import useEpisodeNavigation from './useEpisodeNavigation';
import { getEpisodeLabel, getMinutesLeft } from 'stremio/common/format';
import { getEpisodeCode } from 'stremio/routes/Downloads/format';

type ContinueWatchingPreview = {
    items: { _id: string, state: { videoId: string | null }, deepLinks: LibraryItemDeepLinks }[],
};

const usePrimaryAction = (metaItem: MetaItemMetaDetails | null, video: Video | null, libraryItem: LibraryItem | null, streams: MetaDetails['streams'], canMarkWatched: boolean, selectedSeason: number | null, local: DownloadsItem | null): PrimaryAction | null => {
    const { t } = useTranslation();
    const profile = useProfile();
    const continueWatching = useModelState({ model: 'continue_watching_preview', action: null }) as ContinueWatchingPreview;
    const resumeHref = useMemo(() => {
        return profile.settings.playerType === null ?
            continueWatching.items.find((item) => item._id === metaItem?.id && item.state.videoId === libraryItem?.state.video_id)?.deepLinks.player ?? null
            :
            null;
    }, [profile.settings.playerType, continueWatching.items, metaItem?.id, libraryItem?.state.video_id]);
    const lastUsed = useMemo(() => {
        return video !== null ?
            streams
                .flatMap((resource) => resource.content.type === 'Ready' ? resource.content.content : [])
                .find((stream) => stream.lastUsed === true) ?? null
            :
            null;
    }, [video, streams]);
    const { href, target, download, play } = useStreamPlay(lastUsed, profile.settings.playerType, { videoId: video?.id, videoReleased: video?.released, canMarkWatched });
    const { openEpisode } = useEpisodeNavigation();
    const resume = useResume();
    const core = useCore();

    // A film has no list of videos: it is its own.
    const film = video === null && metaItem !== null && metaItem.videos.length === 0 ? metaItem.id : null;
    const videoId = video?.id ?? film;
    // Started on another device: this one has no source to resume, but the server may have it.
    const startedElsewhere = videoId !== null && (film !== null ? resumeHref : lastUsed) === null && metaItem?.id.startsWith('tt') === true &&
        profile.settings.playerType === null && getMinutesLeft(libraryItem, videoId) !== null ? videoId : null;
    const [found, setFound] = useState<{ videoId: string, href: string } | null>(null);
    useEffect(() => {
        if (startedElsewhere === null || metaItem === null) {
            return;
        }

        let wanted = true;
        cachedHref(profile.settings.streamingServerUrl, metaItem.type, metaItem.id, startedElsewhere, core.transport)
            .then((href) => wanted && setFound(href !== null ? { videoId: startedElsewhere, href } : null));
        return () => {
            wanted = false;
        };
    }, [startedElsewhere, metaItem?.type, metaItem?.id, profile.settings.streamingServerUrl, core]);

    return useMemo(() => {
        const current = metaItem?.videos.find((video) => video.id === libraryItem?.state.video_id) ?? null;
        const minutes = current !== null ? getMinutesLeft(libraryItem, current.id) : null;
        const resumeAnotherEpisode = video === null && minutes !== null && current?.id !== local?.videoId;
        if (local?.status === 'Finished' && local.deepLinks !== null && !resumeAnotherEpisode) {
            const label = t(local.playbackProgress > 0 ? 'LIBRARY_RESUME' : 'LIBRARY_PLAY');
            return {
                label: typeof local.video?.episode === 'number' ? `${label} ${getEpisodeCode(local.video)}` : label,
                sublabel: local.playbackTimeLeft > 0 ? t('CONTINUE_WATCHING_TIME_LEFT', { minutes: Math.ceil(local.playbackTimeLeft / 60000) }) : null,
                href: local.deepLinks.player,
            };
        }

        if (metaItem === null) {
            return null;
        }

        const elsewhere = startedElsewhere !== null && found?.videoId === startedElsewhere ? found.href : null;
        const cached = elsewhere ?? (film !== null ? resumeHref : null);
        const left = getMinutesLeft(libraryItem, videoId);
        if (cached !== null && left !== null) {
            return {
                label: t('LIBRARY_RESUME'),
                sublabel: t('CONTINUE_WATCHING_TIME_LEFT', { minutes: left }),
                onClick: () => resume(cached),
            };
        }

        if (video !== null) {
            const minutes = getMinutesLeft(libraryItem, video.id);
            if (minutes === null || lastUsed === null) {
                return null;
            }

            const inPlayer = href !== null && href.startsWith('#/player/');
            return {
                label: t('LIBRARY_RESUME'),
                sublabel: t('CONTINUE_WATCHING_TIME_LEFT', { minutes }),
                href: inPlayer ? null : href,
                target,
                download,
                onClick: inPlayer ? () => {
                    play();
                    resume(href);
                } : play,
            };
        }

        if (current === null || minutes === null || typeof current.deepLinks.metaDetailsStreams !== 'string') {
            return null;
        }

        const episode = getEpisodeLabel(current);
        const fromSeason = selectedSeason ?? (current.season || null);
        return {
            label: episode !== null ? `${t('LIBRARY_RESUME')} ${episode}` : t('LIBRARY_RESUME'),
            sublabel: t('CONTINUE_WATCHING_TIME_LEFT', { minutes }),
            onClick: () => resumeHref === null ? openEpisode(current.deepLinks.metaDetailsStreams, fromSeason) : resume(resumeHref),
        };
    }, [local, metaItem, video, libraryItem, lastUsed, href, target, download, play, resumeHref, videoId, film, startedElsewhere, found, resume, openEpisode, selectedSeason, t]);
};

export default usePrimaryAction;
