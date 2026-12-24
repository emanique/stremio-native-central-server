// Copyright (C) 2017-2026 Smart code 203358507
// Stremio Native: the theme list is the same as the app's (Settings -> Interface -> Theme),
// every theme is offered (seasonal ones too) and the choice is kept in the account
// settings (interfaceTheme), so the app and the web player follow each other.

import { createThemeManager, Platform } from '@stremio/themes';
import EXTRA_THEMES, { ORDER } from './themesExtra';

const themes = createThemeManager(Platform.DESKTOP);
type ThemeOption = ReturnType<typeof themes.list>[number] & { seasonal?: boolean };
const baseList: (selectedId?: string, date?: Date) => ThemeOption[] = themes.list;
const SEASONAL_IDS = ['christmas', 'newyear', 'valentine', 'easter', 'solstice', 'halloween'];

const extraOptions: ThemeOption[] = EXTRA_THEMES.map(({ manifest, variables }) => ({
    manifest,
    seasonal: false,
    colors: {
        backgroundPrimary: variables['background-color-primary'],
        backgroundSecondary: variables['background-color-secondary'],
        foreground: variables['foreground-color-primary'],
        surface: variables['surface-background-color'],
        accent: variables['accent-background-color'],
    },
} as any));

export const listThemes = (selectedId?: string, date?: Date): ThemeOption[] => {
    const all = new Map<string, ThemeOption>();
    baseList(selectedId, date).forEach((t) => all.set(t.manifest.id, t));
    SEASONAL_IDS.forEach((id) => {
        if (!all.has(id)) {
            const t = baseList(id, date).find(({ manifest }) => manifest.id === id);
            if (t) all.set(id, t);
        }
    });
    extraOptions.forEach((t) => all.set(t.manifest.id, t));
    return ORDER.map((id) => all.get(id)).filter((t): t is ThemeOption => !!t);
};

const favicon = document.querySelector<HTMLLinkElement>('link[rel="icon"]');
const defaultIcon = favicon?.href;

// Seasonal theme of today (used when no theme was chosen).
export const getActiveSeasonalTheme = (date: Date) =>
    baseList(themes.default, date).find(({ seasonal }) => seasonal);

export const resolveThemeId = (selectedId: string | null, _hasPremium: boolean, date: Date) => {
    if (selectedId && ORDER.includes(selectedId)) return selectedId;
    return getActiveSeasonalTheme(date)?.manifest.id ?? themes.default;
};

export const applyTheme = (id?: string, date?: Date) => {
    const root = document.documentElement;
    const extra = EXTRA_THEMES.find(({ manifest }) => manifest.id === id);
    if (extra) {
        themes.set(themes.default);
        const style = document.getElementById('theme');
        if (style) {
            style.textContent = `:root { ${Object.entries(extra.variables).map(([k, v]) => `--${k}: ${v};`).join(' ')} }`;
        }
        root.dataset.colorScheme = extra.manifest.scheme;
        root.toggleAttribute('data-seasonal', false);
        ['--stremio-symbol', '--theme-lights', '--theme-texture', '--theme-scene'].forEach((p) => root.style.removeProperty(p));
        if (favicon && defaultIcon) {
            favicon.type = 'image/x-icon';
            favicon.href = defaultIcon;
        }
        return;
    }
    const theme = listThemes(id, date).find(({ manifest }) => manifest.id === id);
    const activeId = theme?.manifest.id ?? themes.default;

    themes.set(activeId);
    root.dataset.colorScheme = theme?.manifest.scheme ?? 'dark';
    root.toggleAttribute('data-seasonal', !!theme?.seasonal);

    const artwork = (name: string): string => require(`theme-assets/${activeId}/${name}.svg`);
    // Seasonal themes keep the Stremio Native icon instead of the official seasonal logo.
    if (theme?.seasonal) {
        root.style.setProperty('--stremio-symbol', `url("${require('/assets/images/stremio_symbol.png')}")`);
        root.style.setProperty('--theme-lights', `url("${artwork('lights')}")`);
        root.style.setProperty('--theme-texture', `url("${artwork('texture')}")`);
        root.style.setProperty('--theme-scene', `url("${artwork('scene')}")`);
    } else {
        root.style.removeProperty('--stremio-symbol');
        root.style.removeProperty('--theme-lights');
        root.style.removeProperty('--theme-texture');
        root.style.removeProperty('--theme-scene');
    }

    if (favicon && defaultIcon) {
        favicon.type = 'image/x-icon';
        favicon.href = defaultIcon;
    }
};

export default themes;
