//! Channels being watched. There is one connection to the provider for each channel, whatever the
//! number of people watching it: FFmpeg copies it, without recoding, into short pieces that every
//! player reads from here. A player that cannot show the channel as it comes (the browser) gets a
//! second version, recoded from those same pieces and never from the provider.
//!
//! FFmpeg does not see the provider either. It reads from the address `/iptv/up/...` of this server,
//! that only answers to this computer, so the account is not in the list of processes, the headers
//! are the ones the provider expects, and a playlist cannot send FFmpeg anywhere else.

use super::{Channel, Iptv, lists};
use crate::state::AppState;
use axum::{
    body::{Body, Bytes},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use enginefs::hls::{HlsEngine, ProbeResult};
use enginefs::hwaccel::HwAccelConfig;
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncBufReadExt;
use url::Url;

const PLAYLIST: &str = "application/vnd.apple.mpegurl";
/// A player asks for the playlist about once for each piece, however much it has stored. After this
/// long, or three pieces if they are long, it is no longer there. When nobody is, the channel closes.
const GONE: Duration = Duration::from_secs(8);
const FIRST_PIECES: Duration = Duration::from_secs(25);
/// Seconds of the channel to have before a player begins, unless the provider only sends them as they
/// happen: then it begins after `PATIENCE`.
const HEAD_START: f64 = 9.0;
const PATIENCE: Duration = Duration::from_secs(6);
/// Seconds a player stays behind the last piece, when they are there. It is what it has to play
/// while the provider is late.
const CUSHION: f64 = 20.0;
/// Failures in a row after which the channel is given up.
const MOST_FAILURES: u32 = 4;

struct Viewer {
    ip: Option<IpAddr>,
    seen: Instant,
    /// Already got a playlist.
    has_begun: bool,
}

pub struct Session {
    channel: Channel,
    client: reqwest::Client,
    dir: PathBuf,
    started: Instant,
    seen: Mutex<Instant>,
    viewers: Mutex<HashMap<String, Viewer>>,
    /// Seconds of the longest piece.
    longest: Mutex<f64>,
    /// Addresses found in the playlists of the provider, by the name FFmpeg knows them by.
    addresses: Mutex<HashMap<String, (Url, Instant)>>,
    /// Where the provider sent us after its redirections.
    landed: Mutex<Option<Url>>,
    is_over: AtomicBool,
    problem: Mutex<Option<String>>,
    tasks: Mutex<Vec<tokio::task::AbortHandle>>,
    /// Whether the browser needs its own version.
    recoded: tokio::sync::OnceCell<bool>,
}

impl Session {
    fn touch(&self, viewer: Option<(&str, Option<IpAddr>)>) {
        let now = Instant::now();
        *self.seen.lock().unwrap() = now;
        if let Some((id, ip)) = viewer {
            let mut viewers = self.viewers.lock().unwrap();
            let viewer = viewers.entry(id.to_string()).or_insert(Viewer { ip, seen: now, has_begun: false });
            (viewer.ip, viewer.seen) = (ip, now);
        }
    }

    /// Whether this is the first playlist of a viewer.
    fn begins(&self, viewer: &str) -> bool {
        self.viewers.lock().unwrap().get_mut(viewer).is_some_and(|v| !std::mem::replace(&mut v.has_begun, true))
    }

    /// How long without a request means that a player is gone.
    fn gone(&self) -> Duration {
        GONE.max(Duration::from_secs_f64(*self.longest.lock().unwrap() * 3.0))
    }

    fn idle(&self) -> Duration {
        self.seen.lock().unwrap().elapsed()
    }

    fn watching(&self) -> Vec<(String, Option<IpAddr>)> {
        let gone = self.gone();
        let mut viewers = self.viewers.lock().unwrap();
        viewers.retain(|_, v| v.seen.elapsed() < gone);
        viewers.iter().map(|(id, v)| (id.clone(), v.ip)).collect()
    }

    fn stop(&self) {
        self.is_over.store(true, Ordering::SeqCst);
        for task in self.tasks.lock().unwrap().drain(..) {
            task.abort();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }

    fn is_over(&self) -> bool {
        self.is_over.load(Ordering::SeqCst)
    }

    fn says(&self, problem: impl Into<String>) {
        *self.problem.lock().unwrap() = Some(problem.into());
    }

    fn problem(&self) -> String {
        self.problem.lock().unwrap().clone().unwrap_or_else(|| "o canal não está a transmitir".into())
    }

    fn request(&self, url: Url, range: Option<&str>) -> reqwest::RequestBuilder {
        let mut request = self.client.get(url);
        if let Some(agent) = &self.channel.user_agent {
            request = request.header(header::USER_AGENT, agent);
        }
        if let Some(referrer) = &self.channel.referrer {
            request = request.header(header::REFERER, referrer);
        }
        if let Some(range) = range {
            request = request.header(header::RANGE, range);
        }
        request
    }

    async fn get(&self, url: Url, range: Option<&str>) -> anyhow::Result<reqwest::Response> {
        let answer = self.request(url, range).send().await.and_then(|r| r.error_for_status()).map_err(lists::plain_error);
        if let Err(error) = &answer {
            self.says(error.to_string());
        }
        answer
    }

    /// The name FFmpeg uses for an address of the provider. The extension stays, because FFmpeg
    /// refuses pieces with one it does not expect.
    fn name_for(&self, url: Url, extension: Option<&str>) -> String {
        let own = url.path().rsplit('/').next().and_then(|f| f.rsplit_once('.')).map(|(_, e)| e.to_lowercase());
        let known = own.filter(|e| matches!(e.as_str(), "ts" | "m2ts" | "aac" | "mp4" | "m4s" | "m4a" | "m4v" | "cmfv" | "cmfa" | "ac3" | "ec3" | "mp3" | "vtt"));
        let extension = match (extension, known) {
            (Some("m3u8"), _) => "m3u8".to_string(),
            (_, Some(known)) => known,
            (fallback, None) => fallback.unwrap_or("ts").to_string(),
        };
        let name = format!("{}.{extension}", hex::encode(&Sha256::digest(url.as_str())[..12]));
        self.addresses.lock().unwrap().insert(name.clone(), (url, Instant::now()));
        name
    }

    /// The playlist with this server's names in the place of the provider's addresses.
    fn rewrite(&self, playlist: &str, base: &Url) -> String {
        self.addresses.lock().unwrap().retain(|_, (_, at)| at.elapsed() < Duration::from_secs(300));
        let name = |address: &str, extension: Option<&str>| {
            let url = base.join(address.trim()).ok().filter(|u| matches!(u.scheme(), "http" | "https"))?;
            Some(self.name_for(url, extension))
        };
        let with_uri = |line: &str, extension: Option<&str>| -> Option<String> {
            let Some((before, rest)) = line.split_once("URI=\"") else { return Some(line.to_string()) };
            let (address, after) = rest.split_once('"')?;
            Some(format!("{before}URI=\"{}\"{after}", name(address, extension)?))
        };
        let mut out = String::from("#EXTM3U\n");
        let mut push = |line: Option<String>| {
            if let Some(line) = line {
                out.push_str(&line);
                out.push('\n');
            }
        };
        let lines: Vec<&str> = playlist.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        if let Some((info, address)) = best_quality(&lines) {
            // FFmpeg would open every quality at once: it only gets the best one.
            let sound = attribute(info, "AUDIO");
            for line in lines.iter().filter(|l| l.starts_with("#EXT-X-MEDIA:") && l.contains("TYPE=AUDIO")) {
                if sound.is_some() && attribute(line, "GROUP-ID") == sound {
                    push(with_uri(line, Some("m3u8")));
                }
            }
            if let Some(address) = name(address, Some("m3u8")) {
                push(Some(info.to_string()));
                push(Some(address));
            }
            return out;
        }
        let pieces = if lines.iter().any(|l| l.starts_with("#EXT-X-MAP:")) { "m4s" } else { "ts" };
        for line in lines {
            if line.starts_with("#EXTM3U") {
                continue;
            } else if line.starts_with("#EXT-X-KEY:") {
                push(with_uri(line, Some("key")));
            } else if line.starts_with("#EXT-X-MAP:") {
                push(with_uri(line, Some("mp4")));
            } else if line.starts_with('#') {
                // The rest of the tags with an address are not used by FFmpeg.
                if !line.contains("URI=\"") {
                    push(Some(line.to_string()));
                }
            } else {
                push(name(line, Some(pieces)));
            }
        }
        out
    }
}

/// The value of `NAME=value` or `NAME="value"` in a line of a playlist.
fn attribute<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let at = line.match_indices(name).find(|(at, _)| {
        matches!(line[..*at].chars().next_back(), Some(':' | ',')) && line[at + name.len()..].starts_with('=')
    })?;
    let value = &line[at.0 + name.len() + 1..];
    match value.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next(),
        None => value.split(',').next(),
    }
}

fn best_quality<'a>(lines: &[&'a str]) -> Option<(&'a str, &'a str)> {
    let bandwidth = |line: &str| attribute(line, "BANDWIDTH").and_then(|b| b.parse::<u64>().ok()).unwrap_or(0);
    lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.starts_with("#EXT-X-STREAM-INF:"))
        .filter_map(|(i, info)| Some((*info, *lines[i + 1..].iter().find(|l| !l.starts_with('#'))?)))
        .max_by_key(|(info, _)| bandwidth(info))
}

pub struct Live {
    secret: String,
    dir: PathBuf,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    /// Players whose channel was closed to give the connection to another one. They must not open it again.
    sent_away: Mutex<HashMap<String, Instant>>,
    starting: tokio::sync::Mutex<()>,
}

impl Live {
    pub fn new() -> Self {
        let secret = uuid::Uuid::new_v4().simple().to_string();
        let dir = std::env::temp_dir().join(format!("stremio-iptv-{}", &secret[..12]));
        Self {
            secret,
            dir,
            sessions: Mutex::default(),
            sent_away: Mutex::default(),
            starting: tokio::sync::Mutex::default(),
        }
    }

    fn running(&self) -> Vec<Arc<Session>> {
        self.sessions.lock().unwrap().values().filter(|s| !s.is_over()).cloned().collect()
    }

    fn session(&self, channel: &str) -> Option<Arc<Session>> {
        self.sessions.lock().unwrap().get(channel).filter(|s| !s.is_over()).cloned()
    }

    fn close(&self, session: &Arc<Session>) {
        session.stop();
        let mut sessions = self.sessions.lock().unwrap();
        if sessions.get(&session.channel.id).is_some_and(|s| Arc::ptr_eq(s, session)) {
            sessions.remove(&session.channel.id);
        }
    }

    /// Channel, people watching, and whether it is being recoded for a browser.
    pub fn watched(&self) -> Vec<(String, usize, bool)> {
        self.running().iter().map(|s| (s.channel.id.clone(), s.watching().len(), s.recoded.get() == Some(&true))).collect()
    }

    /// Closes what nobody watches any more.
    pub async fn reap(state: AppState) {
        // What a server that was killed left behind.
        if let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) {
            let old = |e: &std::fs::DirEntry| {
                let age = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
                e.file_name().to_string_lossy().starts_with("stremio-iptv-") && age.is_some_and(|a| a > Duration::from_secs(600))
            };
            for entry in entries.flatten().filter(old) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let live = &state.iptv.live;
            for session in live.running().iter().filter(|s| s.idle() > s.gone()) {
                live.close(session);
            }
            live.sessions.lock().unwrap().retain(|_, s| !s.is_over());
            live.sent_away.lock().unwrap().retain(|_, at| at.elapsed() < Duration::from_secs(3600));
        }
    }

    /// Closes the channels that may no longer be seen.
    pub fn close_unless(&self, may_stay: impl Fn(&Channel) -> bool) {
        for session in self.running().iter().filter(|s| !may_stay(&s.channel)) {
            self.close(session);
        }
    }
}

type Refusal = (StatusCode, String);

/// The channel, running. When the provider allows no more connections, one that nobody watches is
/// closed, or the one this same person was watching: that is how changing channel looks from here.
async fn open(state: &AppState, channel: &str, viewer: &str, ip: Option<IpAddr>) -> Result<Arc<Session>, Refusal> {
    let iptv = &state.iptv;
    let live = &iptv.live;
    let deadline = Instant::now() + GONE + Duration::from_secs(3);
    loop {
        if live.sent_away.lock().unwrap().contains_key(viewer) {
            return Err((StatusCode::GONE, "este leitor abriu outro canal".into()));
        }
        {
            let _one = live.starting.lock().await;
            if let Some(session) = live.session(channel) {
                session.touch(Some((viewer, ip)));
                return Ok(session);
            }
            let Some((channel, source, limit)) = iptv.playable(channel).await else {
                return Err((StatusCode::NOT_FOUND, "este canal já não está na lista".into()));
            };
            let open: Vec<_> = live.running().into_iter().filter(|s| s.channel.source == source.id).collect();
            let same_person = |s: &&Arc<Session>| ip.is_some() && s.watching().iter().all(|(_, other)| *other == ip);
            // Without a limit from the provider or the person, it may be one: changing channel closes the last.
            if (limit > 0 && open.len() >= limit) || (limit == 0 && open.iter().any(|s| same_person(&s))) {
                let empty = open.iter().filter(|s| s.watching().is_empty()).max_by_key(|s| s.idle());
                if let Some(session) = empty.or_else(|| open.iter().filter(same_person).max_by_key(|s| s.started.elapsed())) {
                    let players = session.watching().into_iter().map(|(id, _)| (id, Instant::now()));
                    live.sent_away.lock().unwrap().extend(players);
                    live.close(session);
                    // The provider takes a moment to notice.
                    tokio::time::sleep(Duration::from_millis(700)).await;
                } else if Instant::now() > deadline {
                    let text = format!("a lista só permite {limit} canais ao mesmo tempo e estão todos a ser vistos");
                    return Err((StatusCode::SERVICE_UNAVAILABLE, text));
                } else {
                    drop(_one);
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    continue;
                }
            }
            let dir = live.dir.join(&channel.id);
            let _ = std::fs::remove_dir_all(&dir);
            let failed = |_| (StatusCode::INTERNAL_SERVER_ERROR, "o servidor não conseguiu abrir o canal".to_string());
            std::fs::create_dir_all(&dir).map_err(|e| failed(e.to_string()))?;
            let session = Arc::new(Session {
                client: lists::client(&source, Duration::from_secs(12)).map_err(|e| failed(e.to_string()))?,
                dir,
                started: Instant::now(),
                seen: Mutex::new(Instant::now()),
                viewers: Mutex::default(),
                longest: Mutex::default(),
                addresses: Mutex::default(),
                landed: Mutex::default(),
                is_over: AtomicBool::new(false),
                problem: Mutex::default(),
                tasks: Mutex::default(),
                recoded: tokio::sync::OnceCell::new(),
                channel,
            });
            session.touch(Some((viewer, ip)));
            tracing::info!(channel = %session.channel.id, "iptv: channel opened");
            let input = format!("http://{}/iptv/up/{}/{}/in", state.http_addr, live.secret, session.channel.id);
            let args = move |_: u32| {
                let mut args = strings(&["-fflags", "+genpts+discardcorrupt", "-analyzeduration", "3000000", "-probesize", "5000000", "-i"]);
                args.push(input.clone());
                args.extend(strings(&["-map", "0:v:0?", "-map", "0:a?", "-c", "copy", "-max_muxing_queue_size", "2048"]));
                args
            };
            keep_running(&session, "", args);
            live.sessions.lock().unwrap().insert(session.channel.id.clone(), session.clone());
            return Ok(session);
        }
    }
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

/// Runs FFmpeg for as long as the channel is open, and again if it ends. `args` gets the number of
/// failures in a row. The files of the version for the browser begin with "w".
fn keep_running(session: &Arc<Session>, prefix: &'static str, args: impl Fn(u32) -> Vec<String> + Send + 'static) {
    let (weak, dir) = (Arc::downgrade(session), session.dir.clone());
    let task = tokio::spawn(async move {
        let mut failures = 0;
        loop {
            let started = Instant::now();
            let said = run_ffmpeg(&dir, prefix, args(failures)).await;
            let Some(session) = weak.upgrade() else { return };
            failures = if started.elapsed() > Duration::from_secs(30) { 1 } else { failures + 1 };
            tracing::warn!(channel = %session.channel.id, version = prefix, failures, said, "iptv: ffmpeg ended");
            if failures >= MOST_FAILURES {
                session.is_over.store(true, Ordering::SeqCst);
                let _ = std::fs::remove_dir_all(&session.dir);
                return;
            }
            drop(session);
            tokio::time::sleep(Duration::from_secs(failures as u64)).await;
            forget_old_pieces(&dir);
        }
    });
    session.tasks.lock().unwrap().push(task.abort_handle());
}

/// FFmpeg only deletes the pieces it made itself.
fn forget_old_pieces(dir: &Path) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let age = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if age.is_some_and(|a| a > Duration::from_secs(150)) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// The last thing FFmpeg said.
async fn run_ffmpeg(dir: &Path, prefix: &str, args: Vec<String>) -> String {
    let mut command = tokio::process::Command::new("ffmpeg");
    command.args(["-nostdin", "-hide_banner", "-loglevel", "error"]).args(args);
    // The number of the first piece comes from the clock, so that it still grows after a restart.
    command.args(["-f", "hls", "-hls_time", "2", "-hls_list_size", "30", "-hls_delete_threshold", "5"]);
    command.args(["-hls_flags", "delete_segments+omit_endlist+temp_file+discont_start", "-hls_start_number_source", "epoch"]);
    command.arg("-hls_segment_filename").arg(format!("{prefix}%d.ts")).arg(playlist_file(prefix));
    command.current_dir(dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // no console window
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return format!("ffmpeg did not start: {error}"),
    };
    let mut last = String::new();
    if let Some(stderr) = child.stderr.take() {
        let mut lines = tokio::io::BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            last = line;
        }
    }
    let _ = child.wait().await;
    last
}

fn playlist_file(prefix: &str) -> &'static str {
    if prefix.is_empty() { "index.m3u8" } else { "web.m3u8" }
}

/// How long each piece is, in seconds.
fn lengths(playlist: &str) -> Vec<f64> {
    let lines = playlist.lines().filter_map(|l| l.strip_prefix("#EXTINF:"));
    lines.map(|l| l.trim_end_matches(',').parse().unwrap_or(0.0)).collect()
}

/// The playlist once `is_enough` says so, from the pieces it has and the time since the first one.
async fn ready(session: &Session, prefix: &str, is_enough: impl Fn(&[f64], Duration) -> bool) -> Result<String, Refusal> {
    let (deadline, mut first) = (Instant::now() + FIRST_PIECES, None);
    loop {
        if session.is_over() {
            return Err((StatusCode::BAD_GATEWAY, session.problem()));
        }
        if let Ok(playlist) = tokio::fs::read_to_string(session.dir.join(playlist_file(prefix))).await {
            let since = *first.get_or_insert_with(Instant::now);
            let lengths = lengths(&playlist);
            *session.longest.lock().unwrap() = lengths.iter().copied().fold(0.0, f64::max);
            if is_enough(&lengths, since.elapsed()) {
                return Ok(playlist);
            }
        }
        if Instant::now() > deadline {
            return Err((StatusCode::GATEWAY_TIMEOUT, session.problem()));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn can_begin(pieces: &[f64], waited: Duration) -> bool {
    (pieces.len() >= 3 && pieces.iter().sum::<f64>() >= HEAD_START) || (!pieces.is_empty() && waited > PATIENCE)
}

/// The first playlist of a player: without the last pieces, so that it begins `CUSHION` seconds
/// late. The next playlist has them all, and the player keeps that time in hand from then on.
fn first_playlist(playlist: &str) -> String {
    let lengths = lengths(playlist);
    let mut held = 0.0;
    let begin = lengths.iter().rposition(|l| { held += l; held >= CUSHION }).unwrap_or(0);
    // Players begin at the third piece from the end.
    let end = begin + 3;
    if end >= lengths.len() {
        return playlist.to_string();
    }
    let (mut out, mut piece) = (String::new(), 0);
    for line in playlist.lines() {
        if piece == end {
            break;
        }
        // A player that wants to be later than this may not go so far back that the pieces are gone.
        let is_old = piece < begin && !playlist.contains("#EXT-X-DISCONTINUITY\n");
        if let Some(number) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:").filter(|_| !playlist.contains("#EXT-X-DISCONTINUITY\n")) {
            let number = number.trim().parse::<u64>().unwrap_or(0) + begin as u64;
            out.push_str(&format!("#EXT-X-MEDIA-SEQUENCE:{number}\n"));
        } else if !(is_old && (line.starts_with("#EXTINF") || !line.starts_with('#'))) {
            out.push_str(line);
            out.push('\n');
        }
        piece += !line.starts_with('#') as usize;
    }
    out
}

/// Whether a piece has interlaced pictures. Chrome stops with an error in most channels like that.
async fn is_interlaced(piece: &Path) -> bool {
    let mut command = tokio::process::Command::new("ffmpeg");
    command.args(["-nostdin", "-hide_banner", "-i"]).arg(piece).stdin(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // no console window
    let Ok(output) = command.output().await else { return false };
    says_interlaced(&String::from_utf8_lossy(&output.stderr))
}

/// "Video: h264 (High), yuv420p(tv, bt709, top first), 1920x1080".
fn says_interlaced(text: &str) -> bool {
    let video = text.lines().find(|l| l.contains("Video: ")).unwrap_or_default();
    ["top first", "bottom first", "top coded first", "bottom coded first"].iter().any(|order| video.contains(order))
}

/// What a browser can show without recoding: the picture and the sound.
fn browser_shows(probe: &ProbeResult) -> (bool, bool) {
    if probe.streams.is_empty() {
        return (false, false);
    }
    let stream = |kind: &str| probe.streams.iter().find(|s| s.codec_type == kind);
    let picture = stream("video").is_none_or(|v| {
        v.codec_name == "h264" && !v.is_high_bit_depth_video() && v.pix_fmt.as_deref().is_none_or(|p| p.contains("420"))
    });
    let sound = stream("audio").is_none_or(|a| a.codec_name == "aac" && a.channels.is_none_or(|c| c <= 2));
    (picture, sound)
}

/// Everything on the graphics card, only the encoding there, or nothing.
#[derive(Clone, Copy, PartialEq)]
enum Card {
    All,
    Encoder,
    Nothing,
}

fn recode_args(input: String, picture: bool, sound: bool, encoder: &HwAccelConfig, card: Card) -> Vec<String> {
    let mut args = strings(&["-fflags", "+genpts+discardcorrupt", "-live_start_index", "0"]);
    let is_vaapi = encoder.encoder.ends_with("_vaapi");
    if !picture && card == Card::All {
        match &encoder.device {
            Some(device) if is_vaapi => args.extend(strings(&["-hwaccel", "vaapi", "-hwaccel_device", device, "-hwaccel_output_format", "vaapi"])),
            _ => args.extend(strings(&["-hwaccel", "auto"])),
        }
    }
    args.extend(["-i".to_string(), input]);
    args.extend(strings(&["-map", "0:v:0?", "-map", "0:a:0?"]));
    if picture {
        args.extend(strings(&["-c:v", "copy"]));
    } else {
        args.extend(["-c:v".to_string(), encoder.encoder.clone()]);
        args.extend(encoder.extra_args.iter().cloned());
        // Television is often interlaced; a browser does not put the two halves together.
        let filter = if is_vaapi && card == Card::All {
            // Pictures the card could not decode come from memory, and go to it here.
            "format=nv12|vaapi,hwupload,deinterlace_vaapi=rate=field:auto=1,scale_vaapi=w='min(1920,iw)':h=-2:format=nv12".to_string()
        } else {
            let format = if is_vaapi { "format=nv12,hwupload" } else { "format=yuv420p" };
            format!("yadif=deint=interlaced,scale=w='min(1920,iw)':h=-2:flags=fast_bilinear,{format}")
        };
        args.extend(["-vf".to_string(), filter]);
        if ["_nvenc", "_qsv"].iter().any(|e| encoder.encoder.ends_with(e)) {
            args.extend(strings(&["-forced-idr", "1"]));
        }
        args.extend(strings(&["-g", "100", "-force_key_frames", "expr:gte(t,n_forced*2)"]));
        args.extend(strings(&["-b:v", "6M", "-maxrate", "8M", "-bufsize", "12M"]));
    }
    args.extend(strings(if sound { &["-c:a", "copy"] } else { &["-c:a", "aac", "-b:a", "192k", "-ac", "2", "-af", "aresample=async=1"] }));
    args
}

/// Decides, once for each channel, if the browser needs its own version, and starts it.
async fn browser_version(state: &AppState, session: &Arc<Session>) -> Result<&'static str, Refusal> {
    let recoded = session
        .recoded
        .get_or_try_init(|| async {
            let playlist = ready(session, "", |pieces, waited| pieces.len() >= 2 || (pieces.len() == 1 && waited > Duration::from_secs(3))).await?;
            let piece = playlist.lines().rfind(|l| l.ends_with(".ts")).unwrap_or_default();
            let piece = session.dir.join(piece);
            let probe = HlsEngine::probe_video(&piece.to_string_lossy())
                .await
                .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "o servidor não conseguiu ler o canal".to_string()))?;
            let (mut picture, sound) = browser_shows(&probe);
            picture = picture && !is_interlaced(&piece).await;
            if picture && sound {
                return Ok::<bool, Refusal>(false);
            }
            let encoder = if picture { HwAccelConfig::software() } else { encoder(state).await };
            tracing::info!(channel = %session.channel.id, copies_picture = picture, copies_sound = sound, encoder = encoder.name(), "iptv: version for the browser");
            let input = format!("http://{}/iptv/up/{}/{}/index.m3u8", state.http_addr, state.iptv.live.secret, session.channel.id);
            // The processor only does what the graphics card failed to do.
            keep_running(session, "w", move |failures| match failures {
                0 => recode_args(input.clone(), picture, sound, &encoder, Card::All),
                1 => recode_args(input.clone(), picture, sound, &encoder, Card::Encoder),
                _ => recode_args(input.clone(), picture, sound, &HwAccelConfig::software(), Card::Nothing),
            });
            Ok(true)
        })
        .await?;
    Ok(if *recoded { "w" } else { "" })
}

async fn encoder(state: &AppState) -> HwAccelConfig {
    let profile = state.settings.read().await.transcode_profile.clone();
    let available = crate::routes::system::probe_hwaccel().await;
    let available: Vec<String> = available.into_iter().map(|name| format!("{name}:verified")).collect();
    HwAccelConfig::from_transcode_profile(&available, profile.as_deref())
}

fn new_viewer() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// The address a player opens. It gives each player its own address, to know who is still there.
pub fn entry(folder: &str, file: &str) -> Response {
    let playlist = format!("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=8000000\n{folder}{}/{file}\n", new_viewer());
    ([(header::CONTENT_TYPE, PLAYLIST), (header::CACHE_CONTROL, "no-store")], playlist).into_response()
}

/// Seconds of silence with a text, for a channel that does not open: every player shows it, while an
/// error looks different in each one.
fn notice(status: StatusCode) -> String {
    let name = if status == StatusCode::SERVICE_UNAVAILABLE { "busy" } else { "offline" };
    format!("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:12\n#EXT-X-MEDIA-SEQUENCE:0\n#EXTINF:12.0,\n{name}.ts\n#EXT-X-ENDLIST\n")
}

fn notice_piece(file: &str) -> Option<Response> {
    let bytes: &'static [u8] = match file {
        "busy.ts" => include_bytes!("notices/busy.ts"),
        "offline.ts" => include_bytes!("notices/offline.ts"),
        _ => return None,
    };
    Some(([(header::CONTENT_TYPE, "video/mp2t")], bytes).into_response())
}

/// `index.m3u8`, `web.m3u8` or a piece of one of them.
pub async fn file(state: AppState, channel: String, viewer: String, file: String, ip: Option<IpAddr>) -> Response {
    if file.ends_with(".m3u8") {
        if !matches!(file.as_str(), "index.m3u8" | "web.m3u8") {
            return StatusCode::NOT_FOUND.into_response();
        }
        return playlist(state, channel, viewer, file == "web.m3u8", ip).await;
    }
    if let Some(notice) = notice_piece(&file) {
        return notice;
    }
    let Some(session) = state.iptv.live.session(&channel).filter(|_| is_piece(&file)) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    session.touch(Some((&viewer, ip)));
    piece(&session, &file).await
}

fn is_piece(file: &str) -> bool {
    let number = file.strip_suffix(".ts").map(|n| n.strip_prefix('w').unwrap_or(n));
    number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

async fn piece(session: &Session, file: &str) -> Response {
    match tokio::fs::read(session.dir.join(file)).await {
        Ok(bytes) => ([(header::CONTENT_TYPE, "video/mp2t"), (header::CACHE_CONTROL, "max-age=60")], bytes).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn playlist(state: AppState, channel: String, viewer: String, for_browser: bool, ip: Option<IpAddr>) -> Response {
    let headers = [(header::CONTENT_TYPE, PLAYLIST), (header::CACHE_CONTROL, "no-store")];
    let mut work = Box::pin(async move {
        let opened = async {
            let session = open(&state, &channel, &viewer, ip).await?;
            let mut playlist = pin!(async {
                let version = if for_browser { browser_version(&state, &session).await? } else { "" };
                ready(&session, version, can_begin).await
            });
            // Who waits for the channel to open is there too.
            let playlist = loop {
                match tokio::time::timeout(Duration::from_secs(2), &mut playlist).await {
                    Ok(done) => break done?,
                    Err(_) => session.touch(Some((&viewer, ip))),
                }
            };
            Ok::<_, Refusal>(if session.begins(&viewer) { first_playlist(&playlist) } else { playlist })
        };
        match opened.await {
            Err((status, reason)) if status.is_server_error() => {
                tracing::warn!(channel, reason, "iptv: the channel did not open");
                Ok(notice(status))
            }
            other => other,
        }
    });
    // A channel already running answers at once, and so does most of what can go wrong.
    if let Ok(done) = tokio::time::timeout(Duration::from_millis(1500), &mut work).await {
        return match done {
            Ok(playlist) => (headers, playlist).into_response(),
            Err(refusal) => refusal.into_response(),
        };
    }
    // Opening takes some seconds, more than some players wait in silence: the answer begins now, with
    // comments until the rest is known.
    let body = futures_util::stream::unfold((Some(work), true), |(work, is_first)| async move {
        let mut work = work?;
        if is_first {
            return Some((Ok::<_, std::io::Error>(Bytes::from_static(b"#EXTM3U\n")), (Some(work), false)));
        }
        match tokio::time::timeout(Duration::from_secs(1), &mut work).await {
            Err(_) => Some((Ok(Bytes::from_static(b"# opening\n")), (Some(work), false))),
            Ok(Ok(playlist)) => Some((Ok(Bytes::from(playlist.replacen("#EXTM3U\n", "", 1))), (None, false))),
            Ok(Err((_, reason))) => Some((Err(std::io::Error::other(reason)), (None, false))),
        }
    });
    (headers, Body::from_stream(body)).into_response()
}

/// What FFmpeg reads. Only for this computer, and with the secret of this run of the server.
pub async fn upstream(state: AppState, secret: String, channel: String, file: String, headers: HeaderMap) -> Response {
    let live = &state.iptv.live;
    let Some(session) = live.session(&channel).filter(|_| secret == live.secret) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if file == "index.m3u8" {
        return match tokio::fs::read_to_string(session.dir.join("index.m3u8")).await {
            Ok(playlist) => ([(header::CONTENT_TYPE, PLAYLIST)], playlist).into_response(),
            Err(_) => StatusCode::NOT_FOUND.into_response(),
        };
    }
    if is_piece(&file) {
        return piece(&session, &file).await;
    }
    let is_main = file == "in";
    let url = if is_main {
        lists::web_url(&session.channel.url).ok()
    } else {
        session.addresses.lock().unwrap().get(&file).map(|(url, _)| url.clone())
    };
    let Some(url) = url else { return StatusCode::NOT_FOUND.into_response() };
    // FFmpeg always asks for "from the beginning", which some providers refuse.
    let range = headers.get(header::RANGE).and_then(|r| r.to_str().ok()).filter(|r| *r != "bytes=0-");
    let landed = session.landed.lock().unwrap().clone().filter(|_| is_main);
    let mut answer = None;
    if let Some(landed) = landed {
        answer = session.get(landed, range).await.ok();
    }
    let answer = match answer {
        Some(answer) => Ok(answer),
        None => session.get(url.clone(), range).await,
    };
    let Ok(mut answer) = answer else { return StatusCode::BAD_GATEWAY.into_response() };
    let kind = answer.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
    let base = answer.url().clone();
    let Ok(first) = answer.chunk().await else { return StatusCode::BAD_GATEWAY.into_response() };
    let first = first.unwrap_or_default();
    let is_playlist = file.ends_with(".m3u8")
        || first.starts_with(b"#EXTM3U")
        || first.starts_with(b"\xef\xbb\xbf#EXTM3U")
        || (is_main && kind.contains("mpegurl"));
    if is_playlist {
        let mut bytes = first.to_vec();
        while let Ok(Some(chunk)) = answer.chunk().await {
            bytes.extend_from_slice(&chunk);
            if bytes.len() > 8 * 1024 * 1024 {
                return StatusCode::BAD_GATEWAY.into_response();
            }
        }
        if is_main {
            *session.landed.lock().unwrap() = Some(base.clone());
        }
        let playlist = session.rewrite(&String::from_utf8_lossy(&bytes), &base);
        return ([(header::CONTENT_TYPE, PLAYLIST)], playlist).into_response();
    }
    if is_main {
        return ([(header::CONTENT_TYPE, "video/mp2t")], Body::from_stream(endless(session, url, first, answer))).into_response();
    }
    let mut response = Response::builder().status(answer.status());
    for name in [header::CONTENT_TYPE, header::CONTENT_LENGTH, header::CONTENT_RANGE] {
        if let Some(value) = answer.headers().get(&name) {
            response = response.header(name, value);
        }
    }
    let body = futures_util::stream::once(async { Ok(first) }).chain(answer.bytes_stream());
    response.body(Body::from_stream(body)).unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}

/// The channel as one stream that goes on when the provider cuts the connection.
fn endless(session: Arc<Session>, url: Url, first: Bytes, answer: reqwest::Response) -> impl futures_util::Stream<Item = std::io::Result<Bytes>> {
    // FFmpeg must be able to end for the session to end, so the stream does not hold it.
    let weak = Arc::downgrade(&session);
    drop(session);
    futures_util::stream::unfold((Some(answer), Some(first), 0u32), move |(mut answer, mut first, mut failures)| {
        let (weak, url) = (weak.clone(), url.clone());
        async move {
            if let Some(first) = first.take().filter(|f| !f.is_empty()) {
                return Some((Ok(first), (answer, None, failures)));
            }
            loop {
                if let Some(open) = &mut answer
                    && let Ok(Some(chunk)) = open.chunk().await
                {
                    return Some((Ok(chunk), (answer, None, 0)));
                }
                // Closed before asking again: the provider may allow only one.
                drop(answer.take());
                failures += 1;
                let session = weak.upgrade().filter(|s| !s.is_over())?;
                if failures > MOST_FAILURES {
                    return None;
                }
                tracing::info!(channel = %session.channel.id, failures, "iptv: the provider cut the connection; asking again");
                tokio::time::sleep(Duration::from_millis(500 * failures as u64)).await;
                answer = session.get(url.clone(), None).await.ok();
            }
        }
    })
}

/// What the browser of the web player asks before playing: the address it got from the add-on, in
/// the form of the conversion the server does for films.
pub fn channel_in(iptv: &Iptv, media_url: &str) -> Option<String> {
    let id = media_url.split_once("/iptv/live/")?.1.split('/').next()?;
    (iptv.enabled && id.bytes().all(|b| b.is_ascii_hexdigit())).then(|| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use enginefs::hls::VideoStream;

    fn session() -> Session {
        Session {
            channel: Channel::default(),
            client: reqwest::Client::new(),
            dir: PathBuf::from("/nonexistent"),
            started: Instant::now(),
            seen: Mutex::new(Instant::now()),
            viewers: Mutex::default(),
            longest: Mutex::default(),
            addresses: Mutex::default(),
            landed: Mutex::default(),
            is_over: AtomicBool::new(false),
            problem: Mutex::default(),
            tasks: Mutex::default(),
            recoded: tokio::sync::OnceCell::new(),
        }
    }

    #[test]
    fn a_playlist_never_keeps_an_address_of_the_provider() {
        let session = session();
        let base = Url::parse("https://tv.example/live/me/pw/7.m3u8?token=abc").unwrap();
        let playlist = "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-KEY:METHOD=AES-128,URI=\"https://keys.example/k?u=me\",IV=0x1\n\
            #EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:4,\n/hls/me/pw/1.m4s\n#EXTINF:4,\nhttp://cdn.example/2?x=1\n#EXTINF:4,\nfile:///etc/passwd\n";
        let out = session.rewrite(playlist, &base);
        assert!(!out.contains("example") && !out.contains("pw") && !out.contains("passwd"), "{out}");
        assert!(out.contains("METHOD=AES-128,URI=\"") && out.contains(".key\",IV=0x1"));
        let addresses = session.addresses.lock().unwrap();
        let mut found: Vec<_> = addresses.iter().map(|(name, (url, _))| (url.as_str(), name.rsplit_once('.').unwrap().1)).collect();
        found.sort();
        assert_eq!(
            found,
            [
                ("http://cdn.example/2?x=1", "m4s"),
                ("https://keys.example/k?u=me", "key"),
                ("https://tv.example/hls/me/pw/1.m4s", "m4s"),
                ("https://tv.example/live/me/pw/init.mp4", "mp4"),
            ]
        );
    }

    #[test]
    fn only_the_best_quality_is_asked_for() {
        let session = session();
        let playlist = "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"lo\",NAME=\"a\",URI=\"lo.m3u8\"\n\
            #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"hi\",NAME=\"a\",URI=\"hi.m3u8\"\n\
            #EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=9,BANDWIDTH=100,AUDIO=\"lo\"\nlow.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=900,AUDIO=\"hi\"\nhigh.m3u8\n";
        session.rewrite(playlist, &Url::parse("http://tv.example/x/").unwrap());
        let addresses = session.addresses.lock().unwrap();
        let mut found: Vec<_> = addresses.values().map(|(url, _)| url.path().to_string()).collect();
        found.sort();
        assert_eq!(found, ["/x/hi.m3u8", "/x/high.m3u8"]);
    }

    #[test]
    fn copies_what_the_browser_shows() {
        let stream = |kind: &str, codec: &str, channels| VideoStream {
            index: 0,
            codec_type: kind.into(),
            codec_name: codec.into(),
            width: None,
            height: None,
            channels,
            bitrate: None,
            fps: None,
            lang: None,
            is_default: false,
            profile: None,
            pix_fmt: (kind == "video").then(|| "yuv420p".into()),
        };
        let probe = |video: &str, audio: &str, channels| {
            let streams = vec![stream("video", video, None), stream("audio", audio, Some(channels))];
            browser_shows(&ProbeResult { duration: 0.0, container: "mpegts".into(), streams })
        };
        assert_eq!(probe("h264", "aac", 2), (true, true));
        assert_eq!(probe("h264", "aac", 6), (true, false));
        assert_eq!(probe("h264", "mp2", 2), (true, false));
        assert_eq!(probe("hevc", "ac3", 2), (false, false));
        assert_eq!(probe("mpeg2video", "aac", 2), (false, true));
    }

    #[test]
    fn a_player_begins_with_time_in_hand() {
        let playlist = |pieces: usize, first: &str| {
            let pieces: String = (0..pieces).map(|n| format!("#EXTINF:2.000000,\n{}.ts\n", 100 + n)).collect();
            format!("#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:100\n{first}{pieces}")
        };
        let names = |p: &str| p.lines().filter(|l| !l.starts_with('#')).map(str::to_string).collect::<Vec<_>>();
        // Twenty seconds behind the last of thirty pieces, at the third from the end of what it sees.
        let long = first_playlist(&playlist(30, ""));
        assert_eq!(names(&long), ["120.ts", "121.ts", "122.ts"]);
        assert!(long.contains("#EXT-X-MEDIA-SEQUENCE:120\n") && long.matches("#EXTINF").count() == 3);
        let new = first_playlist(&playlist(6, "#EXT-X-DISCONTINUITY\n"));
        assert_eq!(names(&new), ["100.ts", "101.ts", "102.ts"]);
        assert!(new.contains("#EXT-X-MEDIA-SEQUENCE:100\n#EXT-X-DISCONTINUITY\n"));
        assert_eq!(first_playlist(&playlist(2, "")), playlist(2, ""));
        assert!(can_begin(&[4.0, 4.0, 4.0], Duration::ZERO) && !can_begin(&[2.0, 2.0, 2.0], Duration::ZERO));
        assert!(can_begin(&[2.0], Duration::from_secs(7)) && !can_begin(&[], Duration::from_secs(7)));
    }

    #[test]
    fn knows_an_interlaced_picture() {
        let said = |v: &str| format!("Input #0, mpegts\n  Stream #0:0[0x100]: Video: h264 (High) ([27][0][0][0] / 0x001B), yuv420p({v}), 1920x1080, 25 fps\n");
        assert!(says_interlaced(&said("tv, bt709, top first")) && says_interlaced(&said("bottom coded first (swapped)")));
        assert!(!says_interlaced(&said("tv, bt709, progressive")) && !says_interlaced(""));
    }

    #[test]
    fn only_its_own_pieces_are_served() {
        assert!(is_piece("1766757600.ts") && is_piece("w12.ts"));
        assert!(!is_piece("../iptv.json") && !is_piece(".ts") && !is_piece("w.ts") && !is_piece("index.m3u8"));
    }
}
