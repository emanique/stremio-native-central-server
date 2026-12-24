// Copyright (C) 2017-2023 Smart code 203358507

if (typeof process.env.SENTRY_DSN === 'string') {
    const Sentry = require('@sentry/browser');
    Sentry.init({ dsn: process.env.SENTRY_DSN });
}

const Bowser = require('bowser');
const browser = Bowser.parse(window.navigator?.userAgent || '');
if (browser?.platform?.type === 'desktop') {
    document.querySelector('meta[name="viewport"]')?.setAttribute('content', '');
}

const React = require('react');
const ReactDOM = require('react-dom/client');
const { HashRouter } = require('react-router-dom');
const i18n = require('i18next');
const { initReactI18next } = require('react-i18next');
const stremioTranslations = require('stremio-translations');
const App = require('./App');
const { default: WebUpdateScreen } = require('./App/WebUpdateScreen');
const { CoreProvider } = require('./core');
const { FileDropProvider, PlatformProvider } = require('./common');
const { WindowFocusedProvider } = require('./common/useRouteFocused');
const { name: os } = require('./common/Platform/device');

// Texts where "Stremio" is this app itself show "Stremio Native" (same list as app/build.rs in
// the Windows app). The others (account, terms, stremio.com) are about the official service.
const APP_NAME_KEYS = [
    'STORAGE_FULL_TEXT', 'UPGRADE', 'MANUAL_UPDATE_TITLE', 'MANUAL_UPDATE_LINE1', 'UPDATER_TITLE',
    'ABOUT_STREMIO', 'EXTERNAL_OPENING_YOUTUBE', 'EXTERNAL_OPENING_APP', 'CALENDAR_ADDED',
    'RESTART_REQUIRED_MESSAGE', 'TIP_LOCALFILES', 'WELCOME_DOWNLOADS_BODY'
];

const withAppName = (texts) => ({
    ...texts,
    ...Object.fromEntries(APP_NAME_KEYS
        .filter((key) => typeof texts[key] === 'string')
        .map((key) => [key, texts[key].replace(/Stremio(?! Native)/g, 'Stremio Native')]))
});

const translations = Object.fromEntries(Object.entries(stremioTranslations()).map(([key, value]) => [key, {
    translation: withAppName(value)
}]));

i18n
    .use(initReactI18next)
    .init({
        resources: translations,
        lng: 'en-US',
        fallbackLng: 'en-US',
        interpolation: {
            escapeValue: false
        }
    });

const appInfo = {
    appVersion: process.env.VERSION,
    shellVersion: null,
    platform: globalThis.chrome?.webview ? 'desktop' : 'web',
    os,
    notificationTemplates: ['prompt', 'spotlight-intro']
};

const root = ReactDOM.createRoot(document.getElementById('app'));
root.render(
    <React.StrictMode>
        <PlatformProvider>
            <CoreProvider appInfo={appInfo}>
                <FileDropProvider>
                    <HashRouter>
                        <WindowFocusedProvider>
                            <WebUpdateScreen />
                            <App />
                        </WindowFocusedProvider>
                    </HashRouter>
                </FileDropProvider>
            </CoreProvider>
        </PlatformProvider>
    </React.StrictMode>
);
