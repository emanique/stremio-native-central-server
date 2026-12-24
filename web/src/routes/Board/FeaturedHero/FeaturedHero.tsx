// Copyright (C) 2017-2026 Smart code 203358507

import React, { useCallback, useEffect, useRef, useState } from 'react';
import classNames from 'classnames';
import Button from 'stremio/components/Button';
import Image from 'stremio/components/Image';
import CONSTANTS from 'stremio/common/CONSTANTS';
import getMetaDetailsHref from 'stremio/common/getMetaDetailsHref';
import getReleaseYear from 'stremio/common/getReleaseYear';
import useRouteFocused, { useRouteActive } from 'stremio/common/useRouteFocused';
import useSpotlightSwipe from '../Spotlight/useSpotlightSwipe';
import styles from './FeaturedHero.less';

type Props = {
    className?: string,
    items: MetaItemPreviewCatalogsWithExtra[],
};

const SLIDE_DURATION_MS = 5000;

const renderNothing = () => null;

const getFacts = (item: MetaItemPreviewCatalogsWithExtra) => {
    const imdb = item.links.find(({ category }) => category === CONSTANTS.IMDB_LINK_CATEGORY);
    return [
        item.releaseInfo || getReleaseYear(item.released),
        imdb ? `IMDb ${imdb.name}` : null,
    ].filter(Boolean).join('  ');
};

// The same card as FeaturedHero.kt in the Android app.
const FeaturedHero = ({ className, items }: Props) => {
    const sectionRef = useRef<HTMLElement>(null);
    const routeActive = useRouteActive();
    const routeFocused = useRouteFocused();
    const [selected, setSelected] = useState(0);
    const [hovered, setHovered] = useState(false);
    const index = selected % items.length;
    const step = useCallback((offset: number) => {
        setSelected((selected) => (selected % items.length + offset + items.length) % items.length);
    }, [items.length]);
    const onPrevious = useCallback(() => step(-1), [step]);
    const onNext = useCallback(() => step(1), [step]);

    useSpotlightSwipe({ sectionRef, enabled: items.length > 1 && routeFocused, onPrevious, onNext });

    useEffect(() => {
        if (items.length < 2 || hovered || !routeActive) return;
        const timeout = setTimeout(onNext, SLIDE_DURATION_MS);
        return () => clearTimeout(timeout);
    }, [items.length, index, hovered, routeActive, onNext]);

    return (
        <section
            ref={sectionRef}
            className={classNames(className, styles['featured-hero'])}
            onMouseEnter={() => setHovered(true)}
            onMouseLeave={() => setHovered(false)}
        >
            <div className={styles['track']} style={{ transform: `translateX(-${index * 100}%)` }}>
                {
                    items.map((item, slide) => (
                        <Button
                            key={item.id}
                            className={styles['slide']}
                            href={getMetaDetailsHref(item.deepLinks) ?? undefined}
                            title={item.name}
                            tabIndex={slide === index ? 0 : -1}
                            aria-hidden={slide !== index}
                        >
                            <Image className={styles['image']} src={item.background ?? item.poster ?? undefined} alt={''} renderFallback={renderNothing} />
                            <div className={styles['scrim']} />
                            <div className={styles['content']}>
                                <div className={styles['pill']}>Featured now</div>
                                <div className={styles['title']}>{item.name}</div>
                                <div className={styles['facts']}>{getFacts(item)}</div>
                            </div>
                        </Button>
                    ))
                }
            </div>
            {
                items.length > 1 ?
                    <div className={styles['dots']}>
                        {
                            items.map((item, slide) => (
                                <Button
                                    key={item.id}
                                    className={classNames(styles['dot'], { [styles['on']]: slide === index })}
                                    aria-label={item.name}
                                    onClick={() => setSelected(slide)}
                                />
                            ))
                        }
                    </div>
                    :
                    null
            }
        </section>
    );
};

export const Placeholder = ({ className }: { className?: string }) => (
    <div className={classNames(className, styles['featured-hero'], styles['placeholder'])} />
);

export default FeaturedHero;
