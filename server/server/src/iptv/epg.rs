//! The programme guide, in the XMLTV format, plain or compressed with gzip.

use super::Channel;
use chrono::{DateTime, Duration, FixedOffset, NaiveDateTime, TimeZone, Utc};
use quick_xml::{Reader, events::Event};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::sync::Arc;

const DAYS_BACK: i64 = 1;
const DAYS_AHEAD: i64 = 4;
const LONGEST_TEXT: usize = 400;
/// Keeps the memory in check with a list of thousands of channels.
const MOST_PROGRAMMES: usize = 400_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Programme {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub title: String,
    pub about: Option<String>,
}

impl Programme {
    pub fn is_on(&self, now: DateTime<Utc>) -> bool {
        self.start <= now && now < self.end
    }

    /// In the form of the videos of a Stremio channel. No `released`: these are not episodes to announce.
    pub fn video(&self, channel: &str) -> Value {
        json!({
            "id": format!("{channel}:{}", self.start.timestamp()),
            "title": self.title,
            "overview": self.about,
            "startTime": self.start.to_rfc3339(),
            "endTime": self.end.to_rfc3339(),
        })
    }
}

/// Programmes of each channel, by the id of the channel, in order.
pub type Guide = HashMap<String, Arc<Vec<Programme>>>;

/// "SIC Notícias HD" and "sic noticias" are the same channel.
fn plain(name: &str) -> String {
    let words = name.to_lowercase();
    let words = words.split(|c: char| !c.is_alphanumeric()).filter(|w| !matches!(*w, "" | "hd" | "fhd" | "sd" | "uhd" | "4k" | "hevc" | "h265"));
    words
        .flat_map(str::chars)
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            c => c,
        })
        .collect()
}

/// "20261226193000 +0100"; without a zone it is UTC.
fn time(text: &str) -> Option<DateTime<Utc>> {
    let text = text.trim();
    let digits = text.chars().take_while(char::is_ascii_digit).count();
    let (stamp, zone) = text.split_at(digits);
    let stamp = format!("{stamp:0<14}");
    let naive = NaiveDateTime::parse_from_str(stamp.get(..14)?, "%Y%m%d%H%M%S").ok()?;
    let zone = zone.trim();
    let offset = match zone.get(..1) {
        Some(sign @ ("+" | "-")) => {
            let n: i32 = zone[1..].replace(':', "").parse().ok()?;
            (n / 100 * 3600 + n % 100 * 60) * if sign == "-" { -1 } else { 1 }
        }
        _ => 0,
    };
    Some(FixedOffset::east_opt(offset)?.from_local_datetime(&naive).single()?.with_timezone(&Utc))
}

fn cut(text: String) -> String {
    match text.char_indices().nth(LONGEST_TEXT) {
        Some((at, _)) => format!("{}…", text[..at].trim_end()),
        None => text,
    }
}

/// Reads the guide in `file` for `channels` only. What was read before a mistake in the file counts.
pub fn read(file: &Path, channels: &[Channel], now: DateTime<Utc>) -> anyhow::Result<Guide> {
    let mut head = [0u8; 2];
    let compressed = std::fs::File::open(file)?.read_exact(&mut head).is_ok() && head == [0x1f, 0x8b];
    let raw = BufReader::with_capacity(1 << 16, std::fs::File::open(file)?);
    if compressed {
        Ok(parse(BufReader::with_capacity(1 << 16, flate2::bufread::MultiGzDecoder::new(raw)), channels, now))
    } else {
        Ok(parse(raw, channels, now))
    }
}

fn parse(input: impl BufRead, channels: &[Channel], now: DateTime<Utc>) -> Guide {
    // Channels by the id in the guide. Those whose id is not there are looked up by name.
    let mut by_id: HashMap<String, Vec<&str>> = HashMap::new();
    let mut by_name: HashMap<String, Vec<&str>> = HashMap::new();
    for c in channels {
        if let Some(id) = &c.epg_id {
            by_id.entry(id.to_lowercase()).or_default().push(&c.id);
        }
        by_name.entry(plain(&c.name)).or_default().push(&c.id);
    }
    by_name.remove("");
    let mut named: HashMap<String, Vec<&str>> = HashMap::new();
    let mut found: HashMap<String, Vec<(Programme, bool)>> = HashMap::new();
    let (first, last) = (now - Duration::days(DAYS_BACK), now + Duration::days(DAYS_AHEAD));

    let mut reader = Reader::from_reader(input);
    reader.config_mut().check_end_names = false;
    let mut buffer = Vec::new();
    let mut latin = false;
    let mut current: Option<(String, Option<(DateTime<Utc>, Option<DateTime<Utc>>)>)> = None;
    let (mut title, mut about, mut inside) = (None::<String>, None::<String>, String::new());
    let mut count = 0;
    loop {
        buffer.clear();
        let decode = |bytes: &[u8]| {
            if latin { bytes.iter().map(|b| *b as char).collect::<String>() } else { String::from_utf8_lossy(bytes).into_owned() }
        };
        match reader.read_event_into(&mut buffer) {
            Err(error) => {
                tracing::warn!(%error, "iptv: the guide has a mistake; what comes after it is left out");
                break;
            }
            Ok(Event::Eof) => break,
            Ok(Event::Decl(decl)) => {
                latin = decl.encoding().and_then(|e| e.ok()).is_some_and(|e| {
                    let name = String::from_utf8_lossy(&e).to_lowercase();
                    name.starts_with("iso-8859") || name.starts_with("windows-125") || name.starts_with("latin")
                });
            }
            Ok(Event::Start(tag)) => {
                inside.clear();
                let attribute = |name: &str| {
                    tag.attributes().with_checks(false).flatten().find(|a| a.key.as_ref() == name.as_bytes()).map(|a| {
                        let value = decode(&a.value);
                        quick_xml::escape::unescape(&value).map(|v| v.into_owned()).unwrap_or(value)
                    })
                };
                match tag.name().as_ref() {
                    b"channel" => current = attribute("id").map(|id| (id.to_lowercase(), None)),
                    b"programme" => {
                        (title, about) = (None, None);
                        current = attribute("channel").map(|id| {
                            let start = attribute("start").as_deref().and_then(time);
                            (id.to_lowercase(), start.map(|s| (s, attribute("stop").as_deref().and_then(time))))
                        });
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(text)) => inside.push_str(&decode(&text)),
            Ok(Event::CData(text)) => inside.push_str(&decode(&text)),
            Ok(Event::GeneralRef(reference)) => {
                let name = decode(&reference);
                match reference.resolve_char_ref() {
                    Ok(Some(c)) => inside.push(c),
                    _ => inside.push_str(quick_xml::escape::resolve_predefined_entity(&name).unwrap_or(" ")),
                }
            }
            Ok(Event::End(tag)) => match tag.name().as_ref() {
                b"display-name" => {
                    if let Some((id, _)) = &current
                        && !by_id.contains_key(id)
                        && let Some(channels) = by_name.get(&plain(&inside))
                    {
                        named.entry(id.clone()).or_insert_with(|| channels.clone());
                    }
                }
                b"title" if title.is_none() => title = Some(inside.trim().to_string()),
                b"desc" if about.is_none() => about = Some(cut(inside.trim().to_string())).filter(|a| !a.is_empty()),
                b"programme" => {
                    let Some((id, Some((start, stop)))) = current.take() else { continue };
                    let known = by_id.contains_key(&id) || named.contains_key(&id);
                    if !known || start >= last || stop.is_some_and(|s| s <= first || s <= start) || count >= MOST_PROGRAMMES {
                        continue;
                    }
                    let title = title.take().filter(|t| !t.is_empty()).unwrap_or_else(|| "Sem título".into());
                    let programme = Programme { start, end: stop.unwrap_or(start), title, about: about.take() };
                    found.entry(id).or_default().push((programme, stop.is_some()));
                    count += 1;
                }
                _ => {}
            },
            _ => {}
        }
    }

    let mut guide = Guide::new();
    let mut have: HashSet<&str> = HashSet::new();
    let mut sorted: HashMap<String, Arc<Vec<Programme>>> = HashMap::new();
    for (id, mut programmes) in found {
        programmes.sort_by_key(|(p, _)| p.start);
        programmes.dedup_by_key(|(p, _)| p.start);
        // Without an end, a programme lasts until the next one.
        for i in 0..programmes.len() {
            if !programmes[i].1 {
                let next = programmes.get(i + 1).map(|(p, _)| p.start);
                programmes[i].0.end = next.unwrap_or(programmes[i].0.start + Duration::hours(1));
            }
        }
        let programmes = programmes.into_iter().map(|(p, _)| p).filter(|p| p.end > first).collect::<Vec<_>>();
        if !programmes.is_empty() {
            sorted.insert(id, Arc::new(programmes));
        }
    }
    // The id wins over the name.
    for ids in [&by_id, &named] {
        for (id, programmes) in &sorted {
            for channel in ids.get(id).into_iter().flatten() {
                if have.insert(channel) {
                    guide.insert(channel.to_string(), programmes.clone());
                }
            }
        }
    }
    guide
}

/// The programme on air and the next one.
pub fn now_and_next(programmes: &[Programme], now: DateTime<Utc>) -> (Option<&Programme>, Option<&Programme>) {
    let after = programmes.partition_point(|p| p.start <= now);
    (programmes[..after].last().filter(|p| p.is_on(now)), programmes.get(after))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(id: &str, name: &str, epg_id: Option<&str>) -> Channel {
        Channel { id: id.into(), name: name.into(), epg_id: epg_id.map(Into::into), ..Channel::default() }
    }

    fn at(text: &str) -> DateTime<Utc> {
        time(text).unwrap()
    }

    #[test]
    fn reads_times_with_and_without_a_zone() {
        assert_eq!(at("20261226193000 +0100").to_rfc3339(), "2026-12-26T18:30:00+00:00");
        assert_eq!(at("20261226193000 -0330").to_rfc3339(), "2026-12-26T23:00:00+00:00");
        assert_eq!(at("202612261930").to_rfc3339(), "2026-12-26T19:30:00+00:00");
        assert_eq!(time("amanhã"), None);
    }

    #[test]
    fn reads_a_guide_by_id_and_by_name() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE tv SYSTEM "xmltv.dtd"><tv>
          <channel id="Um.PT"><display-name>Um</display-name></channel>
          <channel id="x2"><display-name lang="pt">Notícias &amp; Tempo</display-name><icon src="a"/></channel>
          <programme start="20261226120000 +0000" stop="20261226130000 +0000" channel="Um.PT">
            <title lang="pt">Jornal &amp; Tempo &#233; agora</title><title lang="en">News</title><desc><![CDATA[Tudo <hoje>]]></desc></programme>
          <programme start="20261226130000 +0000" channel="Um.PT"><title>Filme</title></programme>
          <programme start="20261226150000 +0000" stop="20261226160000 +0000" channel="Um.PT"><title>Série</title></programme>
          <programme start="20261226120000 +0000" stop="20261226140000 +0000" channel="x2"><title>Outro</title></programme>
          <programme start="20261226120000 +0000" stop="20261226140000 +0000" channel="other"><title>Nada</title></programme>
          <programme start="20261201120000 +0000" stop="20261201140000 +0000" channel="x2"><title>Velho</title></programme>
        </tv>"#;
        let channels = [channel("a", "Canal", Some("um.pt")), channel("b", "NOTICIAS TEMPO HD", None), channel("c", "Três", Some("c"))];
        let now = at("20261226123000");
        let guide = parse(xml.as_bytes(), &channels, now);
        assert_eq!(guide.len(), 2);
        let a = &guide["a"];
        assert_eq!((a[0].title.as_str(), a[0].about.as_deref()), ("Jornal & Tempo é agora", Some("Tudo <hoje>")));
        assert_eq!((a[1].title.as_str(), a[1].end), ("Filme", at("20261226150000")));
        assert_eq!(guide["b"].len(), 1);
        let (on, next) = now_and_next(a, now);
        assert_eq!((on.unwrap().title.as_str(), next.unwrap().title.as_str()), ("Jornal & Tempo é agora", "Filme"));
    }

    #[test]
    fn keeps_what_came_before_a_mistake() {
        let xml = r#"<tv><programme start="20261226120000" stop="20261226130000" channel="c"><title>Bom</title></programme><programme start="2026"#;
        let guide = parse(xml.as_bytes(), &[channel("c", "C", Some("c"))], at("20261226123000"));
        assert_eq!(guide["c"][0].title, "Bom");
    }
}
