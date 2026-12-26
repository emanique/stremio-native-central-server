//! The provider's list of channels: an M3U file, or an account of an Xtream Codes server.

use super::{Channel, Source};
use anyhow::{Context, anyhow, bail};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;
use url::Url;

const DEFAULT_USER_AGENT: &str = "VLC/3.0.21 LibVLC/3.0.21";
/// A provider with many channels takes long to write the list.
pub const SLOWEST_LIST: Duration = Duration::from_secs(90);
pub const LARGEST_LIST: usize = 256 * 1024 * 1024;
/// Films and episodes that some lists mix with the channels.
const FILES: &[&str] = &["mp4", "mkv", "avi", "mov", "wmv", "m4v", "mpg", "mpeg", "flv", "webm", "mp3"];

/// What a source answered.
#[derive(Default)]
pub struct Loaded {
    pub channels: Vec<Channel>,
    pub epg_urls: Vec<String>,
    /// Connections the provider allows at the same time; 0 when it does not say.
    pub max_connections: usize,
    /// "Active", "Expired"...
    pub account: Option<String>,
    /// Unix time.
    pub expires: Option<i64>,
    /// Entries left out because they are films or episodes.
    pub files: usize,
}

/// `silence` is how long the provider may go without sending anything.
pub fn client(source: &Source, silence: Duration) -> reqwest::Result<reqwest::Client> {
    let agent = Some(source.user_agent.trim()).filter(|a| !a.is_empty()).unwrap_or(DEFAULT_USER_AGENT);
    reqwest::Client::builder()
        .user_agent(agent)
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(silence)
        .danger_accept_invalid_certs(source.insecure_tls)
        .build()
}

/// The reason without the address, which holds the account of the provider.
pub fn plain_error(error: reqwest::Error) -> anyhow::Error {
    if let Some(status) = error.status() {
        return anyhow!("o fornecedor respondeu {}", status.as_u16());
    }
    if error.is_timeout() {
        return anyhow!("o fornecedor não respondeu a tempo");
    }
    let mut reason = String::new();
    let mut cause = std::error::Error::source(&error);
    while let Some(inner) = cause {
        reason = inner.to_string();
        cause = inner.source();
    }
    if reason.contains("certificate") {
        return anyhow!("o certificado HTTPS do fornecedor não é válido");
    }
    if error.is_connect() {
        return anyhow!("não foi possível ligar ao fornecedor");
    }
    anyhow!("a ligação ao fornecedor falhou")
}

pub fn web_url(text: &str) -> anyhow::Result<Url> {
    let url = Url::parse(text.trim()).map_err(|_| anyhow!("o endereço não é válido"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        bail!("o endereço tem de começar por http:// ou https://");
    }
    Ok(url)
}

/// The same channel keeps its id when the list is read again, also if the address changed. The
/// address is never part of it, because the id is seen by everyone.
fn channel_id(source: &str, key: &str, seen: &mut HashMap<String, usize>) -> String {
    let count = seen.entry(key.to_string()).or_default();
    *count += 1;
    let hash = Sha256::digest(format!("{source}\n{key}\n{count}"));
    hex::encode(&hash[..10])
}

struct Account {
    base: Url,
    username: String,
    password: String,
}

impl Account {
    /// The address of an Xtream server, or any of the links it gives with the account in them.
    fn new(url: &str, username: &str, password: &str) -> anyhow::Result<Self> {
        let mut base = web_url(url)?;
        let query: HashMap<String, String> = base.query_pairs().into_owned().collect();
        let pick = |typed: &str, name: &str| match typed.trim() {
            "" => query.get(name).cloned().unwrap_or_default(),
            typed => typed.to_string(),
        };
        let (username, password) = (pick(username, "username"), pick(password, "password"));
        if username.is_empty() || password.is_empty() {
            bail!("faltam o utilizador e a palavra-passe");
        }
        base.set_query(None);
        base.set_fragment(None);
        let path = base.path().to_string();
        let folder = match path.rsplit_once('/') {
            Some((folder, file)) if file.ends_with(".php") || file.is_empty() => folder,
            _ => path.as_str(),
        };
        base.set_path(&format!("{}/", folder.trim_end_matches('/')));
        Ok(Self { base, username, password })
    }

    fn file(&self, name: &str, action: Option<&str>) -> Url {
        let mut url = self.base.join(name).expect("a plain file name");
        url.query_pairs_mut().append_pair("username", &self.username).append_pair("password", &self.password);
        if let Some(action) = action {
            url.query_pairs_mut().append_pair("action", action);
        }
        url
    }

    fn channel(&self, id: &str, extension: &str) -> String {
        let mut url = self.base.clone();
        if let Ok(mut path) = url.path_segments_mut() {
            path.pop_if_empty().extend(["live", &self.username, &self.password, &format!("{id}.{extension}")]);
        }
        url.to_string()
    }
}

/// Providers send numbers as text and text as numbers.
fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Whether what the person wrote is enough to ask the provider.
pub fn check(source: &Source) -> anyhow::Result<()> {
    if source.file.is_empty() {
        web_url(&source.url)?;
    }
    if !source.epg_url.is_empty() {
        web_url(&source.epg_url).context("guia")?;
    }
    if source.kind == "xtream" {
        Account::new(&source.url, &source.username, &source.password)?;
    }
    Ok(())
}

async fn get_bytes(client: &reqwest::Client, url: Url) -> anyhow::Result<Vec<u8>> {
    let mut response = client.get(url).send().await.and_then(|r| r.error_for_status()).map_err(plain_error)?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(plain_error)? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > LARGEST_LIST {
            bail!("a lista é demasiado grande");
        }
    }
    Ok(bytes)
}

async fn get_json(client: &reqwest::Client, url: Url) -> anyhow::Result<Value> {
    serde_json::from_slice(&get_bytes(client, url).await?).map_err(|_| anyhow!("o fornecedor não respondeu como um servidor Xtream"))
}

async fn load_xtream(client: &reqwest::Client, source: &Source, account: &Account) -> anyhow::Result<Loaded> {
    let info = get_json(client, account.file("player_api.php", None)).await?;
    let user = &info["user_info"];
    if !user.is_object() {
        bail!("o fornecedor não respondeu como um servidor Xtream");
    }
    if text(&user["auth"]).as_deref() == Some("0") {
        bail!("o utilizador ou a palavra-passe não foram aceites");
    }
    let categories = get_json(client, account.file("player_api.php", Some("get_live_categories"))).await?;
    let streams = get_json(client, account.file("player_api.php", Some("get_live_streams"))).await?;
    let formats: Vec<&str> = user["allowed_output_formats"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let extension = if formats.contains(&"m3u8") && !formats.contains(&"ts") { "m3u8" } else { "ts" };
    let mut loaded = xtream_channels(source, account, &categories, &streams, extension)?;
    loaded.epg_urls = vec![account.file("xmltv.php", None).to_string()];
    loaded.max_connections = text(&user["max_connections"]).and_then(|n| n.parse().ok()).unwrap_or(0);
    loaded.account = text(&user["status"]);
    loaded.expires = text(&user["exp_date"]).and_then(|n| n.parse().ok());
    Ok(loaded)
}

fn xtream_channels(source: &Source, account: &Account, categories: &Value, streams: &Value, extension: &str) -> anyhow::Result<Loaded> {
    let groups: HashMap<String, String> = categories
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| Some((text(&c["category_id"])?, text(&c["category_name"])?)))
        .collect();
    let mut seen = HashMap::new();
    let channels = streams
        .as_array()
        .context("o fornecedor não enviou a lista de canais")?
        .iter()
        .filter_map(|s| {
            let id = text(&s["stream_id"])?;
            Some(Channel {
                id: channel_id(&source.id, &id, &mut seen),
                source: source.id.clone(),
                name: text(&s["name"]).unwrap_or_else(|| id.clone()),
                group: text(&s["category_id"]).and_then(|c| groups.get(&c).cloned()).unwrap_or_default(),
                logo: text(&s["stream_icon"]),
                epg_id: text(&s["epg_channel_id"]),
                url: account.channel(&id, extension),
                user_agent: None,
                referrer: None,
            })
        })
        .collect();
    Ok(Loaded { channels, ..Loaded::default() })
}

/// `file` is the list the person uploaded, for a source without an address.
pub async fn load(source: &Source, file: Option<&Path>) -> anyhow::Result<Loaded> {
    if let Some(file) = file {
        let bytes = tokio::fs::read(file).await.context("o ficheiro da lista já não está no servidor: carregue-o outra vez")?;
        return read_file(source, &String::from_utf8_lossy(&bytes));
    }
    let client = client(source, SLOWEST_LIST).map_err(plain_error)?;
    if source.kind == "xtream" {
        let account = Account::new(&source.url, &source.username, &source.password)?;
        return load_xtream(&client, source, &account).await;
    }
    let url = web_url(&source.url)?;
    // The M3U link of an Xtream server: the server itself also tells the limit of connections.
    if url.path().ends_with("/get.php")
        && let Ok(account) = Account::new(&source.url, "", "")
        && let Ok(loaded) = load_xtream(&client, source, &account).await
    {
        return Ok(loaded);
    }
    let mut response = client.get(url.clone()).send().await.and_then(|r| r.error_for_status()).map_err(plain_error)?;
    let base = response.url().clone();
    let kind = response.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(plain_error)? {
        bytes.extend_from_slice(&chunk);
        // The link may be one channel, that never ends.
        if (kind.starts_with("video/") && !kind.contains("mpegurl")) || (bytes.len() > 188 && bytes[0] == 0x47 && bytes[188] == 0x47) {
            return Ok(single(source, &url));
        }
        if bytes.len() > LARGEST_LIST {
            bail!("a lista é demasiado grande");
        }
    }
    let list = String::from_utf8_lossy(&bytes);
    if is_one_channel(&list) {
        return Ok(single(source, &url));
    }
    if !list.contains("#EXTINF") {
        bail!("o endereço não devolveu uma lista M3U");
    }
    Ok(parse_m3u(source, Some(&base), &list))
}

/// An HLS playlist is one channel. Lists of channels may have other `#EXT-X-` tags of their own.
fn is_one_channel(list: &str) -> bool {
    ["#EXT-X-TARGETDURATION", "#EXT-X-STREAM-INF", "#EXT-X-MEDIA-SEQUENCE"].iter().any(|tag| list.contains(tag))
}

/// The channels of an uploaded list. Without the address it came from, only full addresses count.
pub fn read_file(source: &Source, list: &str) -> anyhow::Result<Loaded> {
    if is_one_channel(list) {
        bail!("o ficheiro é de um só canal, não uma lista de canais");
    }
    let loaded = parse_m3u(source, None, list);
    if loaded.channels.is_empty() {
        bail!(if loaded.files > 0 { "o ficheiro só tem filmes e episódios" } else { "o ficheiro não é uma lista M3U com canais" });
    }
    Ok(loaded)
}

fn single(source: &Source, url: &Url) -> Loaded {
    let channel = Channel {
        id: channel_id(&source.id, "single", &mut HashMap::new()),
        source: source.id.clone(),
        name: source.name.clone(),
        group: String::new(),
        logo: None,
        epg_id: None,
        url: url.to_string(),
        user_agent: None,
        referrer: None,
    };
    Loaded { channels: vec![channel], ..Loaded::default() }
}

/// `name="value"` pairs, and what comes after the comma that follows them.
fn attributes(line: &str) -> (HashMap<String, String>, String) {
    let mut found = HashMap::new();
    let mut rest = line;
    loop {
        let (equals, comma) = (rest.find("=\""), rest.find(','));
        match (equals, comma) {
            (Some(e), c) if c.is_none_or(|c| e < c) => {
                let name = rest[..e].rsplit(char::is_whitespace).next().unwrap_or_default().to_lowercase();
                let value = &rest[e + 2..];
                let Some(end) = value.find('"') else { return (found, String::new()) };
                found.insert(name, value[..end].trim().to_string());
                rest = &value[end + 1..];
            }
            (_, Some(c)) => return (found, rest[c + 1..].trim().to_string()),
            _ => return (found, String::new()),
        }
    }
}

pub fn parse_m3u(source: &Source, base: Option<&Url>, list: &str) -> Loaded {
    let full = |address: &str| Url::options().base_url(base).parse(address.trim());
    let mut loaded = Loaded::default();
    let mut seen = HashMap::new();
    let (mut info, mut name) = (HashMap::new(), String::new());
    let (mut group, mut agent, mut referrer) = (None::<String>, None::<String>, None::<String>);
    for line in list.lines().map(|l| l.trim().trim_start_matches('\u{feff}')).filter(|l| !l.is_empty()) {
        if let Some(rest) = line.strip_prefix("#EXTM3U") {
            let (header, _) = attributes(rest);
            for key in ["url-tvg", "x-tvg-url", "tvg-url"] {
                for url in header.get(key).into_iter().flat_map(|v| v.split(',')) {
                    if let Ok(url) = full(url)
                        && !loaded.epg_urls.contains(&url.to_string())
                    {
                        loaded.epg_urls.push(url.to_string());
                    }
                }
            }
        } else if let Some(rest) = line.strip_prefix("#EXTINF:") {
            (info, name) = attributes(rest);
        } else if let Some(rest) = line.strip_prefix("#EXTGRP:") {
            group = Some(rest.trim().to_string());
        } else if let Some(rest) = line.strip_prefix("#EXTVLCOPT:") {
            match rest.split_once('=') {
                Some(("http-user-agent", value)) => agent = Some(value.trim().to_string()),
                Some(("http-referrer" | "http-referer", value)) => referrer = Some(value.trim().to_string()),
                _ => {}
            }
        } else if !line.starts_with('#') {
            // Some lists give the headers after the address: "http://...|User-Agent=x&Referer=y".
            let (address, headers) = line.split_once('|').unwrap_or((line, ""));
            for (key, value) in url::form_urlencoded::parse(headers.as_bytes()) {
                match key.to_lowercase().as_str() {
                    "user-agent" => agent = Some(value.into_owned()),
                    "referer" | "referrer" => referrer = Some(value.into_owned()),
                    _ => {}
                }
            }
            let info = std::mem::take(&mut info);
            let get = |key: &str| info.get(key).cloned().filter(|v| !v.is_empty());
            let title = Some(std::mem::take(&mut name)).filter(|n| !n.is_empty()).or_else(|| get("tvg-name"));
            let (group, agent, referrer) = (group.take(), agent.take(), referrer.take());
            let Some(url) = full(address).ok().filter(|u| matches!(u.scheme(), "http" | "https")) else { continue };
            let extension = url.path().rsplit('/').next().and_then(|f| f.rsplit_once('.')).map(|(_, e)| e.to_lowercase());
            let is_file = extension.is_some_and(|e| FILES.contains(&e.as_str()));
            if is_file || ["/movie/", "/series/"].iter().any(|p| url.path().contains(p)) {
                loaded.files += 1;
                continue;
            }
            let title = title.unwrap_or_else(|| "Canal".to_string());
            let group = get("group-title").or(group).unwrap_or_default();
            let epg_id = get("tvg-id");
            let key = format!("{title}\n{group}\n{}", epg_id.as_deref().unwrap_or_default());
            loaded.channels.push(Channel {
                id: channel_id(&source.id, &key, &mut seen),
                source: source.id.clone(),
                name: title,
                group,
                logo: get("tvg-logo"),
                epg_id,
                url: url.to_string(),
                user_agent: agent,
                referrer,
            });
        }
    }
    loaded
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> Source {
        Source { id: "s1".into(), name: "Casa".into(), kind: "m3u".into(), ..Source::default() }
    }

    #[test]
    fn reads_an_m3u_list() {
        let list = "\u{feff}#EXTM3U url-tvg=\"http://epg.example/guide.xml.gz\"\r\n\
            #EXTINF:-1 tvg-id=\"um.pt\" tvg-logo=\"http://img.example/1.png\" group-title=\"Notícias, 24h\",Canal Um, HD\r\n\
            #EXTVLCOPT:http-user-agent=Special\r\n\
            http://tv.example/live/a/b/1.ts\r\n\
            #EXTINF:-1,Canal Dois\n#EXTGRP:Desporto\n/dois/index.m3u8|Referer=http%3A%2F%2Fx.example\n\
            #EXTINF:-1,Um filme\nhttp://tv.example/movie/a/b/9.mkv\n\
            #EXTINF:-1,Local\nfile:///etc/passwd\n";
        let loaded = parse_m3u(&source(), Some(&Url::parse("http://tv.example/list.m3u").unwrap()), list);
        assert_eq!(loaded.epg_urls, ["http://epg.example/guide.xml.gz"]);
        assert_eq!((loaded.channels.len(), loaded.files), (2, 1));
        let [one, two] = &loaded.channels[..] else { panic!() };
        assert_eq!((one.name.as_str(), one.group.as_str()), ("Canal Um, HD", "Notícias, 24h"));
        assert_eq!((one.epg_id.as_deref(), one.user_agent.as_deref()), (Some("um.pt"), Some("Special")));
        assert_eq!((two.name.as_str(), two.group.as_str()), ("Canal Dois", "Desporto"));
        assert_eq!((two.url.as_str(), two.referrer.as_deref()), ("http://tv.example/dois/index.m3u8", Some("http://x.example")));
        assert_eq!(two.user_agent, None);
    }

    #[test]
    fn tells_a_list_from_the_playlist_of_one_channel() {
        let list = "#EXTM3U x-tvg-url=\"http://epg.example/g.xml\"\n#EXT-X-SESSION-DATA:DATA-ID=\"a\",VALUE=\"b\"\n\
            #EXTINF:-1,Um\nhttps://tv.example/a/1\n#EXTINF:-1,Filme\nhttps://tv.example/a/2.mp4\n#EXTINF:-1,Dois\n/a/3\n";
        assert!(!is_one_channel(list));
        assert!(is_one_channel("#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXTINF:6,\n1.ts\n"));
        assert!(is_one_channel("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nlow.m3u8\n"));
        let loaded = read_file(&source(), list).unwrap();
        assert_eq!((loaded.channels.len(), loaded.files, loaded.epg_urls.len()), (1, 1, 1));
        assert!(read_file(&source(), "#EXTM3U\n#EXTINF:-1,Filme\nhttps://tv.example/2.mp4\n").is_err());
        assert!(read_file(&source(), "<html></html>").is_err());
    }

    #[test]
    fn ids_stay_when_the_address_changes() {
        let ids = |address: &str| -> Vec<String> {
            let list = format!("#EXTM3U\n#EXTINF:-1,Um\n{address}\n#EXTINF:-1,Um\n{address}\n");
            let base = Url::parse("http://tv.example/").unwrap();
            parse_m3u(&source(), Some(&base), &list).channels.into_iter().map(|c| c.id).collect()
        };
        assert_eq!(ids("http://a.example/1.ts"), ids("http://b.example/2.ts"));
        assert_ne!(ids("http://a.example/1.ts")[0], ids("http://a.example/1.ts")[1]);
    }

    #[test]
    fn finds_the_account_in_the_links_of_the_provider() {
        let a = Account::new("http://tv.example:8080/get.php?username=me&password=p%2Fw&type=m3u_plus", "", "").unwrap();
        assert_eq!(a.channel("7", "ts"), "http://tv.example:8080/live/me/p%2Fw/7.ts");
        assert_eq!(a.file("xmltv.php", None).as_str(), "http://tv.example:8080/xmltv.php?username=me&password=p%2Fw");
        let b = Account::new("https://tv.example/panel", "me", "pw").unwrap();
        assert_eq!(b.channel("7", "m3u8"), "https://tv.example/panel/live/me/pw/7.m3u8");
        assert!(Account::new("https://tv.example/", "", "").is_err());
        assert!(Account::new("ftp://tv.example/", "a", "b").is_err());
    }

    #[test]
    fn reads_xtream_answers_with_mixed_types() {
        let account = Account::new("http://tv.example", "me", "pw").unwrap();
        let categories = serde_json::json!([{ "category_id": "3", "category_name": "Desporto" }]);
        let streams = serde_json::json!([
            { "stream_id": 10, "name": "Bola", "category_id": 3, "epg_channel_id": null, "stream_icon": "" },
            { "stream_id": "11", "name": "Golo", "category_id": "9", "epg_channel_id": "golo.pt" }
        ]);
        let loaded = xtream_channels(&source(), &account, &categories, &streams, "ts").unwrap();
        assert_eq!(loaded.channels[0].group, "Desporto");
        assert_eq!((loaded.channels[0].logo.as_ref(), loaded.channels[0].epg_id.as_ref()), (None, None));
        assert_eq!(loaded.channels[1].url, "http://tv.example/live/me/pw/11.ts");
    }
}
