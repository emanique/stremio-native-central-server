//! IPTV: an add-on with the channels of an M3U list or of an Xtream account, and their guide.
//!
//! The list, the choice of channels and the account of the provider stay on this server. Everything
//! a player gets, video, images and guide, comes from here, and never names the provider.

mod epg;
mod lists;
mod live;

use crate::state::AppState;
use axum::{
    Json, Router,
    extract::{ConnectInfo, DefaultBodyLimit, Path, Query, Request, State},
    http::{HeaderMap, StatusCode, Uri, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::sync::RwLock;

/// No other add-on uses it, so players only ask here for these channels.
const ID_PREFIX: &str = "sniptv:";
const CATALOG: &str = "iptv";
const GUIDE: &str = "iptv-guide";
const PAGE: usize = 100;
const NO_GROUP: &str = "Sem grupo";
const MOST_GROUPS: usize = 200;
const READ_AGAIN: Duration = Duration::from_secs(8 * 3600);
const TRY_AGAIN: Duration = Duration::from_secs(15 * 60);
const LARGEST_GUIDE: u64 = 2 * 1024 * 1024 * 1024;
const LARGEST_LOGO: usize = 3 * 1024 * 1024;

/// A list, as the person wrote it. It has the account of the provider: it never leaves this server.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Source {
    id: String,
    name: String,
    /// "m3u" or "xtream".
    kind: String,
    url: String,
    /// Name, on this server, of the list the person uploaded instead of giving its address.
    file: String,
    username: String,
    password: String,
    /// Takes the place of the guide the list names.
    epg_url: String,
    user_agent: String,
    /// Channels open at the same time; 0 is what the provider says.
    max_connections: usize,
    insecure_tls: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Channel {
    id: String,
    source: String,
    name: String,
    group: String,
    logo: Option<String>,
    epg_id: Option<String>,
    url: String,
    user_agent: Option<String>,
    referrer: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Config {
    sources: Vec<Source>,
    hidden_groups: BTreeSet<String>,
    /// Channels that do not follow their group.
    shown: HashMap<String, bool>,
    names: HashMap<String, String>,
    /// First in the list, in this order.
    first: Vec<String>,
    /// Minutes east of UTC of the person who manages the list, for the times written in the
    /// descriptions. The clock of a server is often in UTC.
    utc_offset: Option<i32>,
}

impl Config {
    fn shows(&self, channel: &Channel) -> bool {
        self.shown.get(&channel.id).copied().unwrap_or_else(|| !self.hidden_groups.contains(group_of(channel)))
    }

    fn name<'a>(&'a self, channel: &'a Channel) -> &'a str {
        self.names.get(&channel.id).unwrap_or(&channel.name)
    }
}

fn group_of(channel: &Channel) -> &str {
    if channel.group.is_empty() { NO_GROUP } else { &channel.group }
}

/// What was read from a list, kept in a file for when the provider does not answer.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Read {
    channels: Vec<Channel>,
    max_connections: usize,
    account: Option<String>,
    expires: Option<i64>,
    files: usize,
    /// Unix time.
    at: Option<i64>,
    #[serde(skip)]
    guide: epg::Guide,
    #[serde(skip)]
    error: Option<String>,
    #[serde(skip)]
    guide_error: Option<String>,
    #[serde(skip)]
    is_reading: bool,
    #[serde(skip)]
    tried: Option<Instant>,
}

pub struct Iptv {
    /// Only the central server has it: on a server inside an app, the app itself would be the one
    /// connecting to the provider.
    pub enabled: bool,
    dir: PathBuf,
    config: RwLock<Config>,
    read: RwLock<HashMap<String, Read>>,
    live: live::Live,
    logos: tokio::sync::Semaphore,
    missing_logos: std::sync::Mutex<HashMap<String, Instant>>,
}

impl Iptv {
    pub fn new(config_dir: &std::path::Path, enabled: bool) -> Self {
        let dir = config_dir.join("iptv");
        let config: Config = enabled.then(|| load_json(&dir.join("config.json"))).flatten().unwrap_or_default();
        let read = config.sources.iter().filter_map(|s| Some((s.id.clone(), load_json(&dir.join(format!("list-{}.json", s.id)))?)));
        Self {
            enabled,
            read: RwLock::new(read.collect()),
            config: RwLock::new(config),
            dir,
            live: live::Live::new(),
            logos: tokio::sync::Semaphore::new(8),
            missing_logos: std::sync::Mutex::default(),
        }
    }

    /// Keeps the lists and the guide up to date, and closes the channels nobody watches.
    pub async fn run(state: AppState) {
        tokio::spawn(live::Live::reap(state.clone()));
        let sources = state.iptv.config.read().await.sources.clone();
        for source in &sources {
            state.iptv.read_guide(source).await;
        }
        loop {
            for source in state.iptv.config.read().await.sources.clone() {
                let is_due = state.iptv.read.read().await.get(&source.id).is_none_or(|r| {
                    let is_old = r.at.is_none_or(|at| Utc::now().timestamp() - at > READ_AGAIN.as_secs() as i64);
                    is_old && !r.is_reading && r.tried.is_none_or(|t| t.elapsed() > TRY_AGAIN)
                });
                if is_due {
                    tokio::spawn(refresh(state.clone(), source));
                }
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    }

    async fn save(&self, config: &Config) -> std::io::Result<()> {
        write_private(&self.dir.join("config.json"), serde_json::to_vec_pretty(config)?).await
    }

    /// The channels to show, in order.
    async fn shown(&self) -> Vec<Channel> {
        let (config, read) = (self.config.read().await, self.read.read().await);
        let order: HashMap<&str, usize> = config.first.iter().enumerate().map(|(i, id)| (id.as_str(), i)).collect();
        let all = config.sources.iter().filter_map(|s| read.get(&s.id)).flat_map(|r| &r.channels);
        let mut channels: Vec<Channel> = all
            .filter(|c| config.shows(c))
            .map(|c| Channel { name: config.name(c).to_string(), ..c.clone() })
            .collect();
        channels.sort_by_key(|c| order.get(c.id.as_str()).copied().unwrap_or(usize::MAX));
        channels
    }

    async fn find(&self, id: &str) -> Option<Channel> {
        let (config, read) = (self.config.read().await, self.read.read().await);
        let channel = config.sources.iter().filter_map(|s| read.get(&s.id)).flat_map(|r| &r.channels).find(|c| c.id == id)?;
        Some(Channel { name: config.name(channel).to_string(), ..channel.clone() })
    }

    /// The channel, its list, and how many channels of that list may be open at the same time.
    async fn playable(&self, id: &str) -> Option<(Channel, Source, usize)> {
        let channel = self.find(id).await?;
        let config = self.config.read().await;
        if !config.shows(&channel) {
            return None;
        }
        let source = config.sources.iter().find(|s| s.id == channel.source)?.clone();
        let said = self.read.read().await.get(&source.id).map_or(0, |r| r.max_connections);
        let limit = if source.max_connections > 0 { source.max_connections } else { said };
        Some((channel, source, limit))
    }

    async fn programmes(&self, channel: &Channel) -> Option<Arc<Vec<epg::Programme>>> {
        self.read.read().await.get(&channel.source)?.guide.get(&channel.id).cloned()
    }

    fn guide_file(&self, source: &str, number: usize) -> PathBuf {
        self.dir.join(format!("guide-{source}-{number}.xml"))
    }

    /// The guide, from the files already downloaded.
    async fn read_guide(&self, source: &Source) {
        let channels = self.read.read().await.get(&source.id).map(|r| r.channels.clone()).unwrap_or_default();
        let files: Vec<_> = (0..).map(|n| self.guide_file(&source.id, n)).take_while(|f| f.is_file()).collect();
        if channels.is_empty() || files.is_empty() {
            return;
        }
        let guide = tokio::task::spawn_blocking(move || {
            let mut guide = epg::Guide::new();
            for file in files {
                match epg::read(&file, &channels, Utc::now()) {
                    Ok(found) => {
                        for (id, programmes) in found {
                            guide.entry(id).or_insert(programmes);
                        }
                    }
                    Err(error) => tracing::warn!(%error, "iptv: a guide could not be read"),
                }
            }
            guide
        })
        .await
        .unwrap_or_default();
        if let Some(read) = self.read.write().await.get_mut(&source.id) {
            read.guide = guide;
        }
    }

    async fn download_guide(&self, source: &Source, urls: &[String]) -> anyhow::Result<()> {
        let client = lists::client(source, lists::SLOWEST_LIST).map_err(lists::plain_error)?;
        for (number, url) in urls.iter().enumerate() {
            let part = self.dir.join(format!("guide-{}-{number}.part", source.id));
            let url = lists::web_url(url)?;
            let mut response = client.get(url).send().await.and_then(|r| r.error_for_status()).map_err(lists::plain_error)?;
            let mut file = tokio::fs::File::create(&part).await?;
            let mut size = 0;
            while let Some(chunk) = response.chunk().await.map_err(lists::plain_error)? {
                size += chunk.len() as u64;
                anyhow::ensure!(size < LARGEST_GUIDE, "o guia é demasiado grande");
                file.write_all(&chunk).await?;
            }
            file.flush().await?;
            tokio::fs::rename(&part, self.guide_file(&source.id, number)).await?;
        }
        for number in urls.len().. {
            if tokio::fs::remove_file(self.guide_file(&source.id, number)).await.is_err() {
                break;
            }
        }
        Ok(())
    }

    fn uploaded(&self, source: &Source) -> Option<PathBuf> {
        (!source.file.is_empty()).then(|| self.dir.join(&source.file))
    }

    /// Removes the uploaded lists of a source, except `keep`.
    fn forget_uploads(&self, source: &str, keep: &str) {
        for entry in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(&format!("file-{source}-")) && name != keep {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    fn forget_files(&self, source: &str) {
        self.forget_uploads(source, "");
        for entry in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(&format!("guide-{source}-")) || name == format!("list-{source}.json") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

fn load_json<T: serde::de::DeserializeOwned>(path: &std::path::Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// For files with the account of the provider: only the user of the server may read them.
async fn write_private(path: &std::path::Path, bytes: Vec<u8>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let part = path.with_extension("part");
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(&part).await?;
    file.write_all(&bytes).await?;
    file.flush().await?;
    drop(file);
    tokio::fs::rename(part, path).await
}

/// Reads the list and the guide again. What was there stays when the provider does not answer.
async fn refresh(state: AppState, source: Source) {
    let iptv = &state.iptv;
    {
        let mut read = iptv.read.write().await;
        let entry = read.entry(source.id.clone()).or_default();
        if entry.is_reading {
            return;
        }
        entry.is_reading = true;
        entry.tried = Some(Instant::now());
    }
    let result = lists::load(&source, iptv.uploaded(&source).as_deref()).await;
    // The person may have changed or removed the list meanwhile.
    let current = iptv.config.read().await.sources.iter().find(|s| s.id == source.id).cloned();
    if current.as_ref() != Some(&source) {
        iptv.read.write().await.remove(&source.id);
        if let Some(current) = current {
            Box::pin(refresh(state.clone(), current)).await;
        }
        return;
    }
    let loaded = match result {
        Ok(loaded) => loaded,
        Err(error) => {
            tracing::warn!(list = %source.id, %error, "iptv: the list could not be read");
            if let Some(read) = iptv.read.write().await.get_mut(&source.id) {
                read.error = Some(error.to_string());
                read.is_reading = false;
            }
            return;
        }
    };
    tracing::info!(list = %source.id, channels = loaded.channels.len(), files = loaded.files, "iptv: list read");
    let bytes = {
        let mut read = iptv.read.write().await;
        let entry = read.entry(source.id.clone()).or_default();
        entry.channels = loaded.channels;
        entry.max_connections = loaded.max_connections;
        entry.account = loaded.account;
        entry.expires = loaded.expires;
        entry.files = loaded.files;
        entry.at = Some(Utc::now().timestamp());
        entry.error = None;
        serde_json::to_vec(entry).unwrap_or_default()
    };
    if let Err(error) = write_private(&iptv.dir.join(format!("list-{}.json", source.id)), bytes).await {
        tracing::warn!(%error, "iptv: the list could not be saved");
    }
    let urls = if source.epg_url.trim().is_empty() { loaded.epg_urls } else { vec![source.epg_url.clone()] };
    let guide_error = iptv.download_guide(&source, &urls).await.err().map(|e| e.to_string());
    if let Some(error) = &guide_error {
        tracing::warn!(list = %source.id, error, "iptv: the guide could not be downloaded");
    }
    iptv.read_guide(&source).await;
    if let Some(read) = iptv.read.write().await.get_mut(&source.id) {
        read.guide_error = guide_error;
        read.is_reading = false;
    }
}

pub fn router(state: &AppState) -> Router<AppState> {
    let manage = Router::new()
        .route("/state", get(manage_state))
        .route("/channels", get(manage_channels).post(change_channels))
        .route("/source", post(save_source).layer(DefaultBodyLimit::max(lists::LARGEST_LIST)))
        .route("/source/delete", post(delete_source))
        .route("/refresh", post(refresh_all))
        .route("/group", post(change_group))
        .route("/rename", post(rename))
        .route("/first", post(set_first));
    Router::new()
        .route("/manifest.json", get(manifest))
        .route("/catalog/{type}/{id}", get(catalog))
        .route("/catalog/{type}/{id}/{extra}", get(catalog))
        .route("/meta/{type}/{id}", get(meta))
        .route("/stream/{type}/{id}", get(stream))
        .route("/logo/{id}", get(logo))
        .route("/live/{channel}/index.m3u8", get(async || live::entry("", "index.m3u8")))
        .route("/live/{channel}/{viewer}/{file}", get(live_file))
        .route("/up/{secret}/{channel}/{file}", get(upstream))
        .nest("/manage", manage)
        .layer(middleware::from_fn_with_state(state.clone(), guard))
}

/// Without IPTV on this server there is nothing here. Another site open in the browser of someone
/// in this network must not change the list.
async fn guard(State(state): State<AppState>, request: Request, next: Next) -> Response {
    if !state.iptv.enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    let (uri, headers) = (request.uri(), request.headers());
    if request.method() != axum::http::Method::GET && !crate::package_update::is_from_this_server(uri, headers) {
        return (StatusCode::FORBIDDEN, "abra o web player deste servidor para mudar a lista").into_response();
    }
    next.run(request).await
}

/// The add-on exists once there is a list, so a server without one shows nothing in the players.
async fn manifest(State(state): State<AppState>) -> Response {
    let lists: Vec<(String, String)> = state.iptv.config.read().await.sources.iter().map(|s| (s.id.clone(), s.name.clone())).collect();
    if lists.is_empty() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let channels = state.iptv.shown().await;
    let mut catalogs: Vec<Value> = lists
        .iter()
        .map(|(id, name)| {
            let mut extra = vec![json!({ "name": "search", "isRequired": false }), json!({ "name": "skip", "isRequired": false })];
            extra.extend(genre(channels.iter().filter(|c| c.source == *id)));
            json!({ "type": "tv", "id": format!("{CATALOG}-{id}"), "name": name, "extra": extra })
        })
        .collect();
    let mut extra = vec![json!({ "name": "date", "isRequired": true }), json!({ "name": "skip", "isRequired": false })];
    extra.extend(genre(channels.iter()));
    catalogs.push(json!({ "type": "tv", "id": GUIDE, "name": "Guia IPTV", "extra": extra }));
    Json(json!({
        "id": "org.stremio.nativo.iptv",
        "version": "1.1.0",
        "name": "IPTV",
        "description": "Canais de televisão das listas deste servidor, com guia de programas.",
        "resources": ["catalog", "meta", "stream"],
        "types": ["tv"],
        "idPrefixes": [ID_PREFIX],
        "catalogs": catalogs,
        "behaviorHints": { "configurable": false, "epgProvider": true }
    }))
    .into_response()
}

/// The choice of group, for channels that have them.
fn genre<'a>(channels: impl Iterator<Item = &'a Channel>) -> Option<Value> {
    let mut groups: Vec<&str> = Vec::new();
    for group in channels.map(group_of) {
        if !groups.contains(&group) && groups.len() < MOST_GROUPS {
            groups.push(group);
        }
    }
    (!groups.is_empty() && groups != [NO_GROUP]).then(|| json!({ "name": "genre", "isRequired": false, "options": groups }))
}

/// The last part of the address of a catalog: "genre=...&skip=100.json".
fn extras(uri: &Uri) -> HashMap<String, String> {
    let last = uri.path().rsplit('/').next().unwrap_or_default();
    let last = last.strip_suffix(".json").unwrap_or(last);
    let decode = |text: &str| urlencoding::decode(text).map(|t| t.into_owned()).unwrap_or_default();
    last.split('&').filter_map(|pair| pair.split_once('=')).map(|(name, value)| (decode(name), decode(value))).collect()
}

/// "20:00 Jornal" in the time of the person.
fn describe(programmes: &[epg::Programme], now: DateTime<Utc>, utc_offset: i32) -> Option<String> {
    let hour = |t: DateTime<Utc>| (t + chrono::Duration::minutes(utc_offset as i64)).format("%H:%M").to_string();
    let (on, next) = epg::now_and_next(programmes, now);
    let on = on.map(|p| {
        let about = p.about.as_deref().map(|a| format!("\n{a}")).unwrap_or_default();
        format!("Agora: {} ({} às {}){about}", p.title, hour(p.start), hour(p.end))
    });
    let next = next.map(|p| format!("A seguir: {} às {}", p.title, hour(p.start)));
    let lines: Vec<String> = on.into_iter().chain(next).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

async fn utc_offset(state: &AppState) -> i32 {
    let saved = state.iptv.config.read().await.utc_offset;
    saved.unwrap_or_else(|| chrono::Local::now().offset().local_minus_utc() / 60)
}

fn preview(channel: &Channel, base: &str, description: Option<String>) -> Value {
    let id = format!("{ID_PREFIX}{}", channel.id);
    let logo = channel.logo.as_ref().map(|_| format!("{base}/iptv/logo/{}", channel.id));
    json!({
        "id": id,
        "type": "tv",
        "name": channel.name,
        "poster": logo,
        "posterShape": "square",
        "logo": logo,
        "description": description,
        "genres": [group_of(channel)],
        "behaviorHints": { "isLive": true, "defaultVideoId": id },
    })
}

async fn catalog(State(state): State<AppState>, Path(path): Path<Vec<(String, String)>>, headers: HeaderMap, uri: Uri) -> Json<Value> {
    let id = path.iter().find(|(k, _)| k == "id").map(|(_, v)| v.trim_end_matches(".json")).unwrap_or_default();
    let extras = extras(&uri);
    let (is_guide, now) = (id == GUIDE, Utc::now());
    let day = extras.get("date").and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
    // Players that do not know guides ask for it as a list of channels, which they already have.
    // Without the list, it is all of them: that is how it was in a manifest a player may still have.
    let list = id.strip_prefix(CATALOG).and_then(|l| l.strip_prefix('-')).filter(|_| !is_guide);
    if !(id == CATALOG || list.is_some() || is_guide && day.is_some()) {
        return Json(json!({ "metas": [] }));
    }
    let skip = extras.get("skip").and_then(|s| s.parse().ok()).unwrap_or(0);
    let wanted = extras.get("search").map(|s| s.to_lowercase());
    let base = crate::myplaylist::request_base(&headers, &uri);
    let offset = utc_offset(&state).await;
    let channels = state.iptv.shown().await.into_iter().filter(|c| {
        list.is_none_or(|l| l == c.source) && extras.get("genre").is_none_or(|g| g == group_of(c)) && wanted.as_ref().is_none_or(|w| w.split_whitespace().all(|w| c.name.to_lowercase().contains(w)))
    });
    let mut metas = Vec::new();
    for channel in channels.skip(skip).take(PAGE) {
        let programmes = state.iptv.programmes(&channel).await.unwrap_or_default();
        let mut meta = preview(&channel, &base, describe(&programmes, now, offset));
        if let Some(day) = day.filter(|_| is_guide) {
            let start = day.and_time(chrono::NaiveTime::MIN).and_utc();
            let end = start + chrono::Duration::days(1);
            let id = meta["id"].as_str().unwrap_or_default().to_string();
            meta["videos"] = programmes.iter().filter(|p| p.start < end && p.end > start).map(|p| p.video(&id)).collect();
        }
        metas.push(meta);
    }
    Json(if is_guide { json!({ "metasDetailed": metas }) } else { json!({ "metas": metas }) })
}

async fn channel_of(state: &AppState, id: &str) -> Option<Channel> {
    let id = id.strip_suffix(".json").unwrap_or(id).strip_prefix(ID_PREFIX)?;
    // The id of a programme is the one of its channel and the hour it begins.
    let channel = state.iptv.find(id.split(':').next()?).await?;
    state.iptv.config.read().await.shows(&channel).then_some(channel)
}

async fn meta(State(state): State<AppState>, Path((_, id)): Path<(String, String)>, headers: HeaderMap, uri: Uri) -> Json<Value> {
    let Some(channel) = channel_of(&state, &id).await else { return Json(json!({ "meta": null })) };
    let programmes = state.iptv.programmes(&channel).await.unwrap_or_default();
    let base = crate::myplaylist::request_base(&headers, &uri);
    let mut meta = preview(&channel, &base, describe(&programmes, Utc::now(), utc_offset(&state).await));
    let id = meta["id"].as_str().unwrap_or_default().to_string();
    meta["videos"] = programmes.iter().map(|p| p.video(&id)).collect();
    Json(json!({ "meta": meta }))
}

async fn stream(State(state): State<AppState>, Path((_, id)): Path<(String, String)>, headers: HeaderMap, uri: Uri) -> Json<Value> {
    let Some(channel) = channel_of(&state, &id).await else { return Json(json!({ "streams": [] })) };
    let base = crate::myplaylist::request_base(&headers, &uri);
    Json(json!({ "streams": [{
        // No "title": the players read it as another "description" and refuse the source.
        "name": "IPTV",
        "description": channel.name,
        "url": format!("{base}/iptv/live/{}/index.m3u8", channel.id),
        "behaviorHints": { "notWebReady": true, "bingeGroup": "iptv" }
    }] }))
}

async fn live_file(State(state): State<AppState>, Path((channel, viewer, file)): Path<(String, String, String)>, ConnectInfo(peer): ConnectInfo<SocketAddr>) -> Response {
    if viewer.len() != 32 || !viewer.bytes().all(|b| b.is_ascii_hexdigit()) {
        return StatusCode::NOT_FOUND.into_response();
    }
    live::file(state, channel, viewer, file, Some(peer.ip().to_canonical())).await
}

async fn upstream(State(state): State<AppState>, Path((secret, channel, file)): Path<(String, String, String)>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap) -> Response {
    if !peer.ip().to_canonical().is_loopback() {
        return StatusCode::NOT_FOUND.into_response();
    }
    live::upstream(state, secret, channel, file, headers).await
}

/// The web player always asks for the conversion of what it plays, by its address. A channel is
/// answered here instead: None when the address is not one.
pub fn for_web_player(state: &AppState, media_url: &str) -> Option<Response> {
    let channel = live::channel_in(&state.iptv, media_url)?;
    Some(live::entry(&format!("/iptv/live/{channel}/"), "web.m3u8"))
}

/// The same, for what the web player wants to know about it. A channel has no length or subtitles.
pub fn probe_for_web_player(state: &AppState, media_url: &str) -> Option<Response> {
    live::channel_in(&state.iptv, media_url)?;
    Some(Json(json!({ "format": { "name": "hls" }, "duration": 0, "streams": [] })).into_response())
}

fn image_kind(bytes: &[u8], said: &str) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xff, 0xd8, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ if said.starts_with("image/svg") => Some("image/svg+xml"),
        _ => None,
    }
}

async fn logo(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let iptv = &state.iptv;
    let Some(channel) = iptv.find(&id).await else { return StatusCode::NOT_FOUND.into_response() };
    let Some(url) = channel.logo.as_deref().and_then(|l| lists::web_url(l).ok()) else { return StatusCode::NOT_FOUND.into_response() };
    // The name changes with the address, so a new image is not hidden by the old one.
    let name = hex::encode(&<sha2::Sha256 as sha2::Digest>::digest(url.as_str())[..16]);
    let file = iptv.dir.join("logos").join(&name);
    let answer = |bytes: Vec<u8>| match image_kind(&bytes, if bytes.starts_with(b"<") { "image/svg" } else { "" }) {
        Some(kind) => {
            let headers = [(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "max-age=86400"), (header::CONTENT_SECURITY_POLICY, "default-src 'none'; style-src 'unsafe-inline'; sandbox")];
            (headers, bytes).into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    };
    if let Ok(bytes) = tokio::fs::read(&file).await {
        return answer(bytes);
    }
    if iptv.missing_logos.lock().unwrap().get(&name).is_some_and(|at| at.elapsed() < Duration::from_secs(3600)) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let source = iptv.config.read().await.sources.iter().find(|s| s.id == channel.source).cloned().unwrap_or_default();
    let _place = iptv.logos.acquire().await;
    match download_logo(&source, url).await {
        Some(bytes) => {
            let _ = tokio::fs::create_dir_all(iptv.dir.join("logos")).await;
            let _ = tokio::fs::write(&file, &bytes).await;
            answer(bytes)
        }
        None => {
            iptv.missing_logos.lock().unwrap().insert(name, Instant::now());
            StatusCode::NOT_FOUND.into_response()
        }
    }
}

async fn download_logo(source: &Source, url: url::Url) -> Option<Vec<u8>> {
    let client = lists::client(source, Duration::from_secs(8)).ok()?;
    let mut response = client.get(url).send().await.ok()?.error_for_status().ok()?;
    let said = response.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > LARGEST_LOGO {
            return None;
        }
    }
    image_kind(&bytes, &said).map(|_| bytes)
}

type Answer = Result<Json<Value>, (StatusCode, String)>;

fn bad(text: impl Into<String>) -> (StatusCode, String) {
    (StatusCode::BAD_REQUEST, text.into())
}

fn not_saved(_: std::io::Error) -> (StatusCode, String) {
    (StatusCode::INTERNAL_SERVER_ERROR, "não foi possível gravar no servidor".into())
}

/// Everything the management page shows, except the address and the account of the provider.
async fn manage_state(State(state): State<AppState>) -> Json<Value> {
    let iptv = &state.iptv;
    let (config, read) = (iptv.config.read().await, iptv.read.read().await);
    let sources: Vec<Value> = config
        .sources
        .iter()
        .map(|s| {
            let r = read.get(&s.id).cloned().unwrap_or_default();
            json!({
                "id": s.id,
                "name": s.name,
                "kind": s.kind,
                "isFile": !s.file.is_empty(),
                "hasGuideAddress": !s.epg_url.is_empty(),
                "userAgent": s.user_agent,
                "insecureTls": s.insecure_tls,
                "maxConnections": s.max_connections,
                "providerConnections": r.max_connections,
                "channels": r.channels.len(),
                "withGuide": r.guide.len(),
                "files": r.files,
                "account": r.account,
                "expires": r.expires,
                "updated": r.at,
                "isReading": r.is_reading,
                "error": r.error,
                "guideError": r.guide_error,
            })
        })
        .collect();
    let all = || config.sources.iter().filter_map(|s| read.get(&s.id)).flat_map(|r| &r.channels);
    let mut groups: Vec<(&str, usize, usize)> = Vec::new();
    let mut places: HashMap<&str, usize> = HashMap::new();
    for channel in all() {
        let place = *places.entry(group_of(channel)).or_insert_with(|| {
            groups.push((group_of(channel), 0, 0));
            groups.len() - 1
        });
        groups[place].1 += 1;
        groups[place].2 += config.shows(channel) as usize;
    }
    let groups: Vec<Value> = groups.iter().map(|(name, channels, shown)| json!({ "name": name, "channels": channels, "shown": shown })).collect();
    let names: HashMap<&str, &str> = all().map(|c| (c.id.as_str(), config.name(c))).collect();
    let watching: Vec<Value> = iptv
        .live
        .watched()
        .iter()
        .map(|(id, people, recoded)| json!({ "name": names.get(id.as_str()), "people": people, "recoded": recoded }))
        .collect();
    Json(json!({ "sources": sources, "groups": groups, "watching": watching, "utcOffset": config.utc_offset }))
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ChannelQuery {
    group: Option<String>,
    search: String,
    /// Only the ones at the top of the list.
    first: bool,
    skip: usize,
}

async fn manage_channels(State(state): State<AppState>, Query(query): Query<ChannelQuery>) -> Json<Value> {
    let iptv = &state.iptv;
    let (config, read) = (iptv.config.read().await, iptv.read.read().await);
    let wanted = query.search.to_lowercase();
    let order: HashMap<&str, usize> = config.first.iter().enumerate().map(|(i, id)| (id.as_str(), i)).collect();
    let mut channels: Vec<&Channel> = config
        .sources
        .iter()
        .filter_map(|s| read.get(&s.id))
        .flat_map(|r| &r.channels)
        .filter(|c| query.group.as_ref().is_none_or(|g| g == group_of(c)))
        .filter(|c| !query.first || order.contains_key(c.id.as_str()))
        .filter(|c| wanted.split_whitespace().all(|w| config.name(c).to_lowercase().contains(w) || c.name.to_lowercase().contains(w)))
        .collect();
    if query.first {
        channels.sort_by_key(|c| order.get(c.id.as_str()).copied());
    }
    let now = Utc::now();
    let page: Vec<Value> = channels
        .iter()
        .skip(query.skip)
        .take(PAGE)
        .map(|c| {
            let programmes = read.get(&c.source).and_then(|r| r.guide.get(&c.id));
            json!({
                "id": c.id,
                "name": config.name(c),
                "original": c.name,
                "group": group_of(c),
                "hasLogo": c.logo.is_some(),
                "shown": config.shows(c),
                "first": order.contains_key(c.id.as_str()),
                "hasGuide": programmes.is_some(),
                "now": programmes.and_then(|p| epg::now_and_next(p, now).0).map(|p| &p.title),
            })
        })
        .collect();
    Json(json!({ "total": channels.len(), "channels": page }))
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SourceForm {
    #[serde(flatten)]
    source: Source,
    utc_offset: Option<i32>,
    /// Goes back to the guide the list names.
    clear_guide_address: bool,
    is_file: bool,
    /// The text of an M3U file; empty keeps the one already here.
    list: String,
}

async fn save_source(State(state): State<AppState>, Json(form): Json<SourceForm>) -> Answer {
    let iptv = &state.iptv;
    let mut source = form.source;
    source.file.clear();
    for text in [&mut source.name, &mut source.url, &mut source.username, &mut source.epg_url, &mut source.user_agent] {
        *text = text.trim().to_string();
    }
    if source.user_agent.parse::<axum::http::HeaderValue>().is_err() {
        return Err(bad("o User-Agent não é válido"));
    }
    let mut config = iptv.config.write().await;
    let old = config.sources.iter().position(|s| s.id == source.id && !source.id.is_empty());
    match old {
        // The page never gets the address or the account back: left empty, they stay as they are.
        Some(at) => {
            let old = &config.sources[at];
            let is_same_kind = old.kind == source.kind;
            if is_same_kind && form.is_file && form.list.is_empty() {
                source.file.clone_from(&old.file);
            }
            for (new, old) in [(&mut source.url, &old.url), (&mut source.username, &old.username), (&mut source.password, &old.password)] {
                if new.is_empty() && is_same_kind {
                    new.clone_from(old);
                }
            }
            if source.epg_url.is_empty() && !form.clear_guide_address {
                source.epg_url.clone_from(&old.epg_url);
            }
        }
        None => source.id = uuid::Uuid::new_v4().simple().to_string()[..8].to_string(),
    }
    if !matches!(source.kind.as_str(), "m3u" | "xtream") {
        return Err(bad("escolha M3U ou Xtream"));
    }
    if source.name.is_empty() {
        source.name = format!("Lista {}", old.unwrap_or(config.sources.len()) + 1);
    }
    if source.kind == "m3u" && form.is_file && !form.list.is_empty() {
        lists::read_file(&source, &form.list).map_err(|e| bad(e.to_string()))?;
        source.url.clear();
        source.file = format!("file-{}-{}.m3u", source.id, &uuid::Uuid::new_v4().simple().to_string()[..8]);
    }
    lists::check(&source).map_err(|e| bad(e.to_string()))?;
    if let Some(file) = iptv.uploaded(&source).filter(|_| form.is_file && !form.list.is_empty()) {
        write_private(&file, form.list.into_bytes()).await.map_err(not_saved)?;
    }
    let mut next = config.clone();
    match old {
        Some(at) => next.sources[at] = source.clone(),
        None => next.sources.push(source.clone()),
    }
    next.utc_offset = form.utc_offset.or(next.utc_offset);
    iptv.save(&next).await.map_err(not_saved)?;
    *config = next;
    drop(config);
    iptv.forget_uploads(&source.id, &source.file);
    iptv.live.close_unless(|c| c.source != source.id);
    let id = source.id.clone();
    iptv.read.write().await.entry(id.clone()).or_default().error = None;
    tokio::spawn(refresh(state.clone(), source));
    Ok(Json(json!({ "id": id })))
}

#[derive(Deserialize)]
struct Id {
    id: String,
}

async fn delete_source(State(state): State<AppState>, Json(Id { id }): Json<Id>) -> Answer {
    let iptv = &state.iptv;
    change(&state, |config| config.sources.retain(|s| s.id != id)).await?;
    iptv.read.write().await.remove(&id);
    iptv.live.close_unless(|c| c.source != id);
    if id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        iptv.forget_files(&id);
    }
    Ok(Json(json!({})))
}

async fn refresh_all(State(state): State<AppState>) -> Answer {
    for source in state.iptv.config.read().await.sources.clone() {
        tokio::spawn(refresh(state.clone(), source));
    }
    Ok(Json(json!({})))
}

async fn change(state: &AppState, edit: impl FnOnce(&mut Config)) -> Result<(), (StatusCode, String)> {
    let mut config = state.iptv.config.write().await;
    let mut next = config.clone();
    edit(&mut next);
    state.iptv.save(&next).await.map_err(not_saved)?;
    *config = next;
    state.iptv.live.close_unless(|channel| config.shows(channel));
    Ok(())
}

#[derive(Deserialize)]
struct ShowChannels {
    ids: Vec<String>,
    shown: bool,
}

async fn change_channels(State(state): State<AppState>, Json(form): Json<ShowChannels>) -> Answer {
    change(&state, |config| config.shown.extend(form.ids.into_iter().map(|id| (id, form.shown)))).await?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct ShowGroup {
    /// Every group when it is missing.
    name: Option<String>,
    shown: bool,
}

/// Channels that come to the group later follow the same choice.
async fn change_group(State(state): State<AppState>, Json(form): Json<ShowGroup>) -> Answer {
    let channels: Vec<(String, String)> = {
        let read = state.iptv.read.read().await;
        let all = read.values().flat_map(|r| &r.channels);
        all.filter(|c| form.name.as_ref().is_none_or(|n| n == group_of(c))).map(|c| (c.id.clone(), group_of(c).to_string())).collect()
    };
    change(&state, |config| {
        for (id, group) in channels {
            config.shown.remove(&id);
            if form.shown {
                config.hidden_groups.remove(&group);
            } else {
                config.hidden_groups.insert(group);
            }
        }
    })
    .await?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct Rename {
    id: String,
    /// Empty goes back to the name in the list.
    name: String,
}

async fn rename(State(state): State<AppState>, Json(form): Json<Rename>) -> Answer {
    change(&state, |config| {
        match form.name.trim() {
            "" => config.names.remove(&form.id),
            name => config.names.insert(form.id, name.chars().take(100).collect()),
        };
    })
    .await?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct First {
    ids: Vec<String>,
}

async fn set_first(State(state): State<AppState>, Json(form): Json<First>) -> Answer {
    change(&state, |config| config.first = form.ids).await?;
    Ok(Json(json!({})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_channel_follows_its_group_unless_it_was_chosen() {
        let channel = |id: &str, group: &str| Channel { id: id.into(), group: group.into(), ..Channel::default() };
        let config = Config {
            hidden_groups: ["Adultos".to_string(), NO_GROUP.to_string()].into(),
            shown: [("b".to_string(), true), ("c".to_string(), false)].into(),
            ..Config::default()
        };
        assert!(!config.shows(&channel("a", "Adultos")));
        assert!(config.shows(&channel("b", "Adultos")));
        assert!(!config.shows(&channel("c", "Desporto")));
        assert!(config.shows(&channel("d", "Desporto")));
        assert!(!config.shows(&channel("e", "")));
    }

    #[test]
    fn reads_the_extras_of_a_catalog() {
        let uri: Uri = "/iptv/catalog/tv/iptv/genre=Filmes%20%26%20S%C3%A9ries&skip=100.json".parse().unwrap();
        let extras = extras(&uri);
        assert_eq!(extras["genre"], "Filmes & Séries");
        assert_eq!(extras["skip"], "100");
    }

    #[test]
    fn describes_what_is_on_in_the_time_of_the_person() {
        let at = |h: u32| chrono::NaiveDate::from_ymd_opt(2026, 12, 26).unwrap().and_hms_opt(h, 0, 0).unwrap().and_utc();
        let programme = |h: u32, title: &str| epg::Programme { start: at(h), end: at(h + 1), title: title.into(), about: None };
        let guide = [programme(19, "Jornal"), programme(20, "Filme")];
        let text = describe(&guide, at(19) + chrono::Duration::minutes(5), 60).unwrap();
        assert_eq!(text, "Agora: Jornal (20:00 às 21:00)\nA seguir: Filme às 21:00");
        assert_eq!(describe(&guide, at(22), 60), None);
    }
}
