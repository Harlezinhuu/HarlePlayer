//! Busca direto no SoundCloud e no YouTube Music.
//!
//! Nenhum dos dois tem API pública aberta pra apps novos, então usamos as
//! APIs internas que os próprios sites usam (o mesmo caminho de projetos como
//! `ytmusicapi` e `yt-dlp`). Se o site mudar algo, a busca pode falhar — aí
//! o front cai pro Deezer automaticamente.

use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Duration;

const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
(KHTML, like Gecko) Chrome/129.0.0.0 Safari/537.36";

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub source: String,
    pub tracks: Vec<Track>,
    pub artists: Vec<Artist>,
    pub albums: Vec<Album>,
}

/// Álbum (ou EP/single) da busca. `url` é o que o app importa pra tocar inteiro.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Album {
    pub name: String,
    pub artist: String,
    pub year: Option<String>,
    pub cover: Option<String>,
    pub url: String,
    pub count: Option<i64>,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub cover: Option<String>,
    /// link direto pra faixa
    pub url: String,
    pub duration_ms: Option<i64>,
    /// ordem: 0 = melhor resultado, 1 = música, 2 = vídeo
    #[serde(skip)]
    pub(crate) rank: u8,
    /// "Unreleased" | "Leak" | "Snippet" (vídeos de fã no YouTube)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Artist {
    pub name: String,
    pub picture: Option<String>,
    pub url: String,
}

/// Uma página da busca completa (aba "Músicas" ou "Artistas"), com cursor pra "carregar mais".
#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SearchPage {
    pub source: String,
    pub tracks: Vec<Track>,
    pub artists: Vec<Artist>,
    pub albums: Vec<Album>,
    /// passa de volta pra pegar a próxima página; None = acabou
    pub next: Option<String>,
}

/// kind: "tracks" | "artists" | "albums". cursor: o `next` da página anterior.
pub fn search_page(service: &str, query: &str, kind: &str, cursor: Option<&str>) -> Result<SearchPage, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(SearchPage::default());
    }
    match service {
        "soundcloud" => soundcloud::page(q, kind, cursor),
        // 1ª página de músicas: também com os vídeos do YouTube (leaks/unreleased)
        "ytmusic" if cursor.is_none() && kind == "tracks" => {
            let (music, videos) = std::thread::scope(|sc| {
                let v = sc.spawn(|| youtube::search(q));
                (ytmusic::page(q, kind, cursor), v.join().unwrap_or_else(|_| Err(String::new())))
            });
            match (music, videos) {
                (Ok(mut m), Ok(v)) => {
                    m.tracks = merge_tracks(q, std::mem::take(&mut m.tracks), v, 40);
                    Ok(m)
                }
                (Ok(m), Err(_)) => Ok(m),
                (Err(_), Ok(v)) => Ok(SearchPage { source: "ytmusic".into(), tracks: merge_tracks(q, vec![], v, 40), ..Default::default() }),
                (Err(e), Err(_)) => Err(e),
            }
        }
        "ytmusic" => ytmusic::page(q, kind, cursor),
        other => Err(format!("Busca não disponível para {other}")),
    }
}

// =====================================================================
// Importar playlist por link (Spotify, SoundCloud, YouTube / YouTube Music)
// =====================================================================
#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ImportedPlaylist {
    /// "spotify" | "soundcloud" | "youtube"
    pub source: String,
    pub name: String,
    pub cover: Option<String>,
    /// link pra abrir no serviço (no Spotify: spotify:playlist:… abre o app)
    pub open_url: String,
    pub tracks: Vec<Track>,
}

/// Qual serviço e qual id/tipo um link aponta. Exposto pros testes.
pub fn classify_link(url: &str) -> Option<(&'static str, String, String)> {
    let u = url.trim();
    let lower = u.to_lowercase();
    if lower.starts_with("spotify:") {
        let mut parts = u.split(':').skip(1);
        let kind = parts.next()?.to_lowercase();
        let id = parts.next()?.to_string();
        return matches!(kind.as_str(), "playlist" | "album").then(|| ("spotify", kind, id));
    }
    if lower.contains("open.spotify.com/") {
        let path = u.split("open.spotify.com/").nth(1)?.split(['?', '#']).next()?;
        let segs: Vec<&str> = path.split('/').filter(|x| !x.is_empty() && !x.starts_with("intl-") && *x != "embed").collect();
        let (kind, id) = (segs.first()?.to_lowercase(), segs.get(1)?.to_string());
        return matches!(kind.as_str(), "playlist" | "album").then(|| ("spotify", kind, id));
    }
    if lower.contains("soundcloud.com/") && !lower.contains("api-v2.") {
        return Some(("soundcloud", "set".into(), u.split(['?', '#']).next()?.to_string()));
    }
    if lower.contains("music.youtube.com/browse/mpreb") {
        let id = u.split("/browse/").nth(1)?.split(['?', '#', '/']).next()?.to_string();
        return Some(("youtube", "album".into(), id));
    }
    if lower.contains("youtube.com/") || lower.contains("youtu.be/") {
        let q = u.split('?').nth(1)?;
        let list = q.split('&').find_map(|kv| kv.strip_prefix("list="))?;
        let list = list.split('#').next()?.to_string();
        return (!list.is_empty()).then(|| ("youtube", "playlist".into(), list));
    }
    None
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfilePlaylist {
    pub name: String,
    pub url: String,
    pub cover: Option<String>,
    pub count: i64,
    /// playlist de outra pessoa que você curtiu
    pub liked: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub name: String,
    pub avatar: Option<String>,
    pub url: String,
    pub likes_url: String,
    pub likes_count: i64,
    pub playlists: Vec<ProfilePlaylist>,
}

// =====================================================================
// Link de UMA música (colar na busca e tocar)
// =====================================================================
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedTrack {
    /// "soundcloud" | "youtube"
    pub source: String,
    pub track: Track,
}

/// Id do vídeo em watch?v=, youtu.be/, shorts/, embed/, live/ (music.youtube.com também).
pub fn youtube_video_id(url: &str) -> Option<String> {
    let u = url.trim();
    let lower = u.to_lowercase();
    if !(lower.contains("youtube.com/") || lower.contains("youtu.be/")) {
        return None;
    }
    let ok = |id: &str| id.len() == 11 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if let Some(q) = u.split_once('?').map(|x| x.1) {
        if let Some(v) = q.split(['&', '#']).find_map(|kv| kv.strip_prefix("v=")) {
            if ok(v) {
                return Some(v.to_string());
            }
        }
    }
    for mark in ["youtu.be/", "/shorts/", "/embed/", "/live/"] {
        if let Some(rest) = u.split(mark).nth(1) {
            let id = rest.split(['?', '&', '#', '/']).next().unwrap_or("");
            if ok(id) {
                return Some(id.to_string());
            }
        }
    }
    None
}

/// Música pelo link (SoundCloud ou YouTube). Playlist/perfil → erro (o app importa).
pub fn track_from_link(url: &str) -> Result<LinkedTrack, String> {
    if let Some(id) = youtube_video_id(url) {
        let watch = format!("https://www.youtube.com/watch?v={id}");
        let meta: Value = http_get(&format!("https://www.youtube.com/oembed?url={}&format=json", enc(&watch)))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        if meta.is_null() {
            return Err("Esse vídeo não existe, é privado ou não deixa tocar fora do YouTube".into());
        }
        return Ok(LinkedTrack {
            source: "youtube".into(),
            track: Track {
                title: meta["title"].as_str().unwrap_or("Vídeo do YouTube").to_string(),
                artist: meta["author_name"].as_str().unwrap_or("").trim_end_matches(" - Topic").to_string(),
                cover: Some(format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")),
                url: watch,
                duration_ms: None,
                rank: 1,
                tag: None,
            },
        });
    }
    if url.to_lowercase().contains("soundcloud.com/") || url.to_lowercase().contains("on.soundcloud.com") {
        return soundcloud::track_link(url).map(|track| LinkedTrack { source: "soundcloud".into(), track });
    }
    Err("Link não reconhecido (cole um link do YouTube, YouTube Music, SoundCloud ou Spotify)".into())
}

/// "Rádio": músicas parecidas com esta (pra continuar tocando quando a fila acaba).
pub fn radio(url: &str) -> Result<Vec<Track>, String> {
    if let Some(id) = youtube_video_id(url) {
        return ytmusic::radio(&id);
    }
    if url.to_lowercase().contains("soundcloud.com/") {
        return soundcloud::related(url);
    }
    Err("Sem rádio pra esse serviço".into())
}

/// Perfil público do SoundCloud: curtidas e playlists, sem login.
pub fn soundcloud_profile(profile: &str) -> Result<Profile, String> {
    soundcloud::profile(profile)
}

pub fn import_playlist(url: &str) -> Result<ImportedPlaylist, String> {
    let (svc, kind, id) = classify_link(url)
        .ok_or("Esse link não parece de playlist do Spotify, SoundCloud ou YouTube")?;
    match svc {
        "spotify" => spotify::import(&kind, &id),
        "soundcloud" => soundcloud::import(&id),
        _ => ytmusic::import(&id),
    }
}

// ---------- Spotify (página pública de "embed", sem login) ----------
mod spotify {
    use super::*;

    pub fn import(kind: &str, id: &str) -> Result<ImportedPlaylist, String> {
        let html = http_get(&format!("https://open.spotify.com/embed/{kind}/{id}"))
            .map_err(|e| format!("Spotify: {}", err_text(e)))?;
        let v = next_data(&html).ok_or("Spotify: não consegui ler a playlist (ela é pública?)")?;
        parse(&v, kind, id).ok_or_else(|| "Spotify: a playlist veio vazia ou é privada".into())
    }

    /// O embed traz os dados num <script id="__NEXT_DATA__" type="application/json">.
    pub(crate) fn next_data(html: &str) -> Option<Value> {
        let i = html.find("id=\"__NEXT_DATA__\"")?;
        let start = i + html[i..].find('>')? + 1;
        let end = start + html[start..].find("</script>")?;
        serde_json::from_str(&html[start..end]).ok()
    }

    fn find_entity(v: &Value) -> Option<&Value> {
        match v {
            Value::Object(m) => {
                if m.get("trackList").map(|t| t.is_array()).unwrap_or(false) {
                    return Some(v);
                }
                m.values().find_map(find_entity)
            }
            Value::Array(a) => a.iter().find_map(find_entity),
            _ => None,
        }
    }

    fn best_image(v: &Value) -> Option<String> {
        let list = v["coverArt"]["sources"].as_array().or_else(|| v["images"].as_array())?;
        list.iter()
            .max_by_key(|x| x["width"].as_i64().or_else(|| x["maxWidth"].as_i64()).unwrap_or(0))
            .and_then(|x| x["url"].as_str())
            .map(String::from)
    }

    pub(crate) fn parse(v: &Value, kind: &str, id: &str) -> Option<ImportedPlaylist> {
        let e = find_entity(v)?;
        let cover = best_image(e);
        let tracks: Vec<Track> = e["trackList"]
            .as_array()?
            .iter()
            .filter_map(|t| {
                let title = t["title"].as_str()?.trim().to_string();
                let uri = t["uri"].as_str().unwrap_or("");
                let tid = uri.strip_prefix("spotify:track:")?;
                Some(Track {
                    title,
                    artist: t["subtitle"].as_str().unwrap_or("").replace('\u{a0}', " ").trim().to_string(),
                    cover: None,
                    url: format!("https://open.spotify.com/track/{tid}"),
                    duration_ms: t["duration"].as_i64(),
                    rank: 1,
                    tag: None,
                })
            })
            .collect();
        if tracks.is_empty() {
            return None;
        }
        let name = e["name"].as_str().or_else(|| e["title"].as_str()).unwrap_or("Playlist do Spotify").to_string();
        Some(ImportedPlaylist {
            source: "spotify".into(),
            name,
            cover,
            open_url: format!("spotify:{kind}:{id}"),
            tracks,
        })
    }
}

pub fn search(service: &str, query: &str) -> Result<SearchResult, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(SearchResult::default());
    }
    match service {
        "soundcloud" => soundcloud::search(q),
        "ytmusic" => search_youtube_both(q),
        other => Err(format!("Busca não disponível para {other}")),
    }
}

/// YouTube Music + YouTube normal ao mesmo tempo. Unreleased, leaks e snippets
/// quase nunca estão no YouTube Music (são vídeos de fã): sem o YouTube normal
/// a busca não achava. Se um dos dois falhar, fica com o outro.
fn search_youtube_both(q: &str) -> Result<SearchResult, String> {
    let (music, videos) = std::thread::scope(|sc| {
        let v = sc.spawn(|| youtube::search(q));
        let m = ytmusic::search(q);
        (m, v.join().unwrap_or_else(|_| Err("busca do YouTube travou".into())))
    });
    match (music, videos) {
        (Ok(mut m), Ok(v)) => {
            m.tracks = merge_tracks(q, std::mem::take(&mut m.tracks), v, 24);
            Ok(m)
        }
        (Ok(m), Err(_)) => Ok(m),
        (Err(_), Ok(v)) => Ok(SearchResult { source: "ytmusic".into(), tracks: merge_tracks(q, vec![], v, 24), ..Default::default() }),
        (Err(e), Err(_)) => Err(e),
    }
}

/// A busca pede coisa de fã? (aí os vídeos do YouTube vêm primeiro)
pub fn wants_leaks(q: &str) -> bool {
    let q = q.to_lowercase();
    ["unreleased", "unrel", "leak", "snippet", "cdq", " og", "og ", "demo", "rare", "v1", "v2", "prod", "inédit", "vazad", "early version", "alt version"]
        .iter()
        .any(|k| q.contains(k))
}

fn norm_words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .filter(|w| !matches!(*w, "the" | "a" | "o" | "de" | "feat" | "ft" | "prod" | "by" | "unreleased" | "leak" | "leaked" | "snippet" | "official" | "audio" | "video" | "lyrics"))
        .map(String::from)
        .collect()
}

/// Quanto da busca aparece no título + artista (0..1).
pub fn relevance(q: &str, t: &Track) -> f32 {
    let want = norm_words(q);
    if want.is_empty() {
        return 0.0;
    }
    let have: HashSet<String> = norm_words(&format!("{} {}", t.title, t.artist)).into_iter().collect();
    want.iter().filter(|w| have.contains(*w)).count() as f32 / want.len() as f32
}

/// Chave pra achar a mesma música vinda das duas buscas.
fn same_key(t: &Track) -> String {
    let mut w = norm_words(&t.title);
    w.truncate(6);
    format!("{}|{}", norm_words(&t.artist).join(" "), w.join(" "))
}

fn video_id_of(url: &str) -> Option<&str> {
    let i = url.find("v=")?;
    url.get(i + 2..i + 13)
}

/// Junta as duas listas: tira repetidas e ordena por relevância (em faixas de
/// 25%, pra não bagunçar a ordem boa que cada site já manda). Busca de leak:
/// YouTube primeiro; busca normal: YouTube Music primeiro.
pub fn merge_tracks(q: &str, music: Vec<Track>, videos: Vec<Track>, max: usize) -> Vec<Track> {
    let leaks = wants_leaks(q);
    // vídeos do YouTube Music também vêm com título de vídeo de fã: mesma limpeza
    let music: Vec<Track> = music
        .into_iter()
        .map(|mut t| {
            if t.rank == 2 && (t.title.contains(" - ") || t.title.contains('(') || t.title.contains('[')) {
                let (title, artist, tag) = youtube::clean_title(&t.title, &t.artist);
                if !title.is_empty() {
                    t.title = title;
                    t.artist = artist;
                    t.tag = t.tag.or(tag);
                }
            }
            t
        })
        .collect();
    let (first, second) = if leaks { (videos, music) } else { (music, videos) };
    let mut seen_id = HashSet::new();
    let mut seen_key = HashSet::new();
    let mut all: Vec<(usize, u8, Track)> = Vec::new();
    for (i, t) in first.into_iter().chain(second).enumerate() {
        let id = video_id_of(&t.url).map(String::from);
        if id.as_ref().is_some_and(|id| !seen_id.insert(id.clone())) {
            continue;
        }
        let key = same_key(&t);
        if !seen_key.insert(key) {
            continue;
        }
        let mut bucket = (relevance(q, &t) * 4.0).round() as u8; // 0..4
        let ql = q.to_lowercase();
        if t.rank == 3 && !["slowed", "reverb", "bass", "sped", "8d", "nightcore"].iter().any(|k| ql.contains(k)) {
            bucket = bucket.saturating_sub(2); // variação que a pessoa não pediu
        }
        all.push((i, bucket, t));
    }
    // "melhor resultado" do YouTube Music (rank 0) fica no topo se for relevante
    all.sort_by(|a, b| {
        let top_a = a.2.rank == 0 && a.1 >= 3;
        let top_b = b.2.rank == 0 && b.1 >= 3;
        top_b.cmp(&top_a).then(b.1.cmp(&a.1)).then(a.0.cmp(&b.0))
    });
    all.into_iter().take(max).map(|(_, _, t)| t).collect()
}

// ---------- HTTP ----------

enum HttpErr {
    Status(u16),
    Other(String),
}

fn err_text(e: HttpErr) -> String {
    match e {
        HttpErr::Status(c) => format!("o servidor respondeu {c}"),
        HttpErr::Other(m) => m,
    }
}

fn http_get(url: &str) -> Result<String, HttpErr> {
    match ureq::get(url)
        .set("User-Agent", BROWSER_UA)
        .set("Accept-Language", "pt-BR,pt;q=0.9,en;q=0.8")
        .timeout(Duration::from_secs(12))
        .call()
    {
        Ok(r) => r.into_string().map_err(|e| HttpErr::Other(e.to_string())),
        Err(ureq::Error::Status(c, _)) => Err(HttpErr::Status(c)),
        Err(e) => Err(HttpErr::Other(e.to_string())),
    }
}

/// Limite de tamanho de um áudio baixado (mixes longas de DJ cabem).
const MAX_AUDIO: usize = 250 * 1024 * 1024;

pub(crate) fn http_bytes(url: &str) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let resp = ureq::get(url)
        .set("User-Agent", BROWSER_UA)
        .timeout(Duration::from_secs(180))
        .call()
        .map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    resp.into_reader()
        .take(MAX_AUDIO as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    if buf.len() > MAX_AUDIO {
        return Err("Arquivo de áudio grande demais".into());
    }
    Ok(buf)
}

/// Prepara a busca do SoundCloud em segundo plano (chamado quando o app abre).
pub fn warm_up() {
    std::thread::spawn(soundcloud::warm_up);
}

/// Baixa o áudio de uma música do SoundCloud (link da faixa) pra tocar dentro do app.
pub fn soundcloud_audio(permalink: &str) -> Result<Vec<u8>, String> {
    soundcloud::audio(permalink)
}

/// Baixa vários pedaços com `workers` conexões ao mesmo tempo e junta na ordem
/// original. Para no primeiro erro ou se passar de `max_total` bytes.
pub(crate) fn fetch_ordered<F>(parts: &[String], workers: usize, max_total: usize, get: F) -> Result<Vec<u8>, String>
where
    F: Fn(&str) -> Result<Vec<u8>, String> + Sync,
{
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let next = AtomicUsize::new(0);
    let total = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let slots: Vec<Mutex<Option<Result<Vec<u8>, String>>>> = parts.iter().map(|_| Mutex::new(None)).collect();
    std::thread::scope(|sc| {
        for _ in 0..workers.max(1).min(parts.len().max(1)) {
            sc.spawn(|| loop {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(url) = parts.get(i) else { break };
                let r = get(url);
                match &r {
                    Ok(b) => {
                        if total.fetch_add(b.len(), Ordering::Relaxed) + b.len() > max_total {
                            stop.store(true, Ordering::Relaxed);
                        }
                    }
                    Err(_) => stop.store(true, Ordering::Relaxed),
                }
                *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            });
        }
    });
    if total.load(Ordering::Relaxed) > max_total {
        return Err("Música grande demais".into());
    }
    let mut out = Vec::with_capacity(total.load(Ordering::Relaxed));
    for slot in slots {
        match slot.into_inner().unwrap_or_else(|e| e.into_inner()) {
            Some(Ok(b)) => out.extend(b),
            Some(Err(e)) => return Err(e),
            None => return Err("download interrompido".into()),
        }
    }
    Ok(out)
}

fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

// =====================================================================
// SoundCloud — api-v2.soundcloud.com com o client_id público do site
// =====================================================================
mod soundcloud {
    use super::*;

    static CLIENT_ID: Mutex<Option<String>> = Mutex::new(None);

    fn find_client_id(text: &str) -> Option<String> {
        for pat in ["client_id:\"", "\"client_id\":\"", "client_id=\"", "client_id="] {
            let mut start = 0;
            while let Some(i) = text[start..].find(pat) {
                let from = start + i + pat.len();
                let id: String = text[from..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric())
                    .collect();
                if id.len() == 32 {
                    return Some(id);
                }
                start = from;
            }
        }
        None
    }

    /// O site carrega o client_id dentro de um dos arquivos .js da página inicial.
    /// Baixa todos os .js ao mesmo tempo e fica com o primeiro que tiver o id.
    fn fetch_client_id() -> Result<String, String> {
        let html = http_get("https://soundcloud.com/")
            .map_err(|e| format!("não abriu soundcloud.com ({})", err_text(e)))?;
        if let Some(id) = find_client_id(&html) {
            return Ok(id);
        }
        let mut scripts = Vec::new();
        let mut rest = html.as_str();
        while let Some(i) = rest.find("src=\"https://a-v2.sndcdn.com/assets/") {
            let s = &rest[i + 5..];
            match s.find('"') {
                Some(end) => {
                    scripts.push(s[..end].to_string());
                    rest = &s[end..];
                }
                None => break,
            }
        }
        if scripts.is_empty() {
            return Err("a página do SoundCloud veio sem os scripts (bloqueio ou captcha?)".into());
        }
        // geralmente está num dos últimos; baixa tudo em paralelo
        let (tx, rx) = std::sync::mpsc::channel::<Option<String>>();
        let total = scripts.len();
        for src in scripts.into_iter().rev() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let found = http_get(&src).ok().and_then(|js| find_client_id(&js));
                let _ = tx.send(found);
            });
        }
        drop(tx);
        for _ in 0..total {
            match rx.recv_timeout(Duration::from_secs(20)) {
                Ok(Some(id)) => return Ok(id),
                Ok(None) => continue,
                Err(_) => break,
            }
        }
        Err("não achei o client_id nos scripts do SoundCloud".into())
    }

    /// Arquivo onde o client_id fica guardado entre uma abertura e outra.
    fn cache_file() -> std::path::PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join("com.harlezinhuu.harleplayer").join("soundcloud_client_id.txt")
    }

    fn client_id(refresh: bool) -> Result<String, String> {
        let mut guard = CLIENT_ID.lock().unwrap();
        if guard.is_none() && !refresh {
            if let Ok(saved) = std::fs::read_to_string(cache_file()) {
                let saved = saved.trim().to_string();
                if saved.len() == 32 && saved.chars().all(|c| c.is_ascii_alphanumeric()) {
                    *guard = Some(saved);
                }
            }
        }
        if refresh || guard.is_none() {
            let id = fetch_client_id().map_err(|e| format!("SoundCloud: {e}"))?;
            let file = cache_file();
            if let Some(dir) = file.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&file, &id);
            *guard = Some(id);
        }
        Ok(guard.clone().unwrap_or_default())
    }

    /// Deixa o client_id pronto antes da primeira busca.
    pub fn warm_up() {
        let _ = client_id(false);
    }

    fn api(path: &str, q: &str, limit: u32) -> Result<Value, String> {
        api_at(path, q, limit, 0)
    }

    fn api_at(path: &str, q: &str, limit: u32, offset: u32) -> Result<Value, String> {
        for attempt in 0..2 {
            let id = client_id(attempt == 1)?;
            let url = format!(
                "https://api-v2.soundcloud.com/{path}?q={}&client_id={id}&limit={limit}&offset={offset}&app_locale=pt_BR",
                enc(q)
            );
            match http_get(&url) {
                Ok(t) => return serde_json::from_str(&t).map_err(|e| e.to_string()),
                // client_id expirou → pega outro e tenta de novo
                Err(HttpErr::Status(401 | 403)) if attempt == 0 => continue,
                Err(e) => return Err(format!("SoundCloud: {}", err_text(e))),
            }
        }
        Err("SoundCloud recusou a busca".into())
    }

    fn big(url: Option<&str>) -> Option<String> {
        url.filter(|u| !u.is_empty())
            .map(|u| u.replace("-large.", "-t500x500."))
    }

    fn track(v: &Value) -> Option<Track> {
        Some(Track {
            title: v["title"].as_str()?.to_string(),
            artist: v["user"]["username"].as_str().unwrap_or("").to_string(),
            cover: big(v["artwork_url"].as_str()).or_else(|| big(v["user"]["avatar_url"].as_str())),
            url: v["permalink_url"].as_str()?.to_string(),
            duration_ms: v["duration"].as_i64(),
            rank: 1,
            tag: None,
        })
    }

    fn user(v: &Value) -> Option<Artist> {
        Some(Artist {
            name: v["username"].as_str()?.to_string(),
            picture: big(v["avatar_url"].as_str()),
            url: v["permalink_url"].as_str()?.to_string(),
        })
    }

    /// GET numa URL da api-v2 acrescentando o client_id (renova se expirou).
    fn api_get(url: &str) -> Result<Value, String> {
        for attempt in 0..2 {
            let id = client_id(attempt == 1)?;
            let sep = if url.contains('?') { '&' } else { '?' };
            match http_get(&format!("{url}{sep}client_id={id}")) {
                Ok(t) => return serde_json::from_str(&t).map_err(|e| e.to_string()),
                Err(HttpErr::Status(401 | 403)) if attempt == 0 => continue,
                Err(HttpErr::Status(404)) => {
                    let path = url.split('?').next().unwrap_or(url).replace("https://api-v2.soundcloud.com", "");
                    return Err(format!("SoundCloud não achou ({path})"));
                }
                Err(e) => return Err(format!("SoundCloud: {}", err_text(e))),
            }
        }
        Err("SoundCloud recusou o pedido".into())
    }

    /// Playlist/álbum do SoundCloud pelo link (até 500 faixas).
    pub fn import(url: &str) -> Result<ImportedPlaylist, String> {
        // soundcloud.com/fulano/likes → curtidas do fulano
        let clean = url.trim().trim_end_matches('/');
        if let Some(profile) = clean.strip_suffix("/likes") {
            return likes(profile);
        }
        let v = api_get(&format!("https://api-v2.soundcloud.com/resolve?url={}", enc(url)))?;
        if v["kind"].as_str() == Some("user") {
            return likes(clean);
        }
        if v["kind"].as_str() != Some("playlist") {
            return Err("Esse link do SoundCloud não é de uma playlist ou álbum".into());
        }
        let list = v["tracks"].as_array().cloned().unwrap_or_default();
        // as primeiras vêm completas; o resto vem só com o id
        let missing: Vec<String> = list
            .iter()
            .filter(|t| t["title"].as_str().is_none())
            .filter_map(|t| t["id"].as_i64().map(|i| i.to_string()))
            .take(500)
            .collect();
        let mut full: std::collections::HashMap<i64, Value> = std::collections::HashMap::new();
        for chunk in missing.chunks(50) {
            if let Ok(Value::Array(a)) = api_get(&format!("https://api-v2.soundcloud.com/tracks?ids={}", chunk.join("%2C"))) {
                for t in a {
                    if let Some(id) = t["id"].as_i64() {
                        full.insert(id, t);
                    }
                }
            }
        }
        let tracks: Vec<Track> = list
            .iter()
            .take(500)
            .filter_map(|t| {
                if t["title"].is_string() {
                    track(t)
                } else {
                    t["id"].as_i64().and_then(|id| full.get(&id)).and_then(track)
                }
            })
            .collect();
        if tracks.is_empty() {
            return Err("A playlist do SoundCloud veio vazia".into());
        }
        Ok(ImportedPlaylist {
            source: "soundcloud".into(),
            name: v["title"].as_str().unwrap_or("Playlist do SoundCloud").to_string(),
            cover: big(v["artwork_url"].as_str()).or_else(|| tracks[0].cover.clone()),
            open_url: v["permalink_url"].as_str().unwrap_or(url).to_string(),
            tracks,
        })
    }

    /// Músicas relacionadas (a "rádio" do SoundCloud).
    pub fn related(url: &str) -> Result<Vec<Track>, String> {
        let clean = url.trim().split(['?', '#']).next().unwrap_or(url);
        let t = api_get(&format!("https://api-v2.soundcloud.com/resolve?url={}", enc(clean)))?;
        let id = t["id"].as_i64().ok_or("música sem id")?;
        let v = api_get(&format!("https://api-v2.soundcloud.com/tracks/{id}/related?limit=25"))?;
        let list: Vec<Track> = v["collection"].as_array().map(|a| a.iter().filter_map(track).collect()).unwrap_or_default();
        if list.is_empty() {
            return Err("O SoundCloud não sugeriu nada parecido".into());
        }
        Ok(list)
    }

    /// Uma música pelo link (resolve também os encurtados on.soundcloud.com).
    pub fn track_link(url: &str) -> Result<Track, String> {
        let clean = url.trim().split(['?', '#']).next().unwrap_or(url);
        let v = api_get(&format!("https://api-v2.soundcloud.com/resolve?url={}", enc(clean)))
            .map_err(|e| if e.contains("não achou") { "Não achei essa música no SoundCloud (link quebrado ou privada)".to_string() } else { e })?;
        match v["kind"].as_str() {
            Some("track") => track(&v).ok_or_else(|| "O SoundCloud mandou a música incompleta".into()),
            Some("playlist") => Err("Esse link é de uma playlist (aperte Enter de novo pra importar)".into()),
            Some("user") => Err("Esse link é de um perfil: use \"Suas contas\" na aba Playlists".into()),
            _ => Err("Esse link do SoundCloud não é de uma música".into()),
        }
    }

    /// Perfil pelo link (ou só o nome: "fulano" → soundcloud.com/fulano).
    fn resolve_user(profile: &str) -> Result<Value, String> {
        let p = profile.trim().trim_end_matches('/');
        let url = if p.contains("soundcloud.com/") {
            let after = p.split("soundcloud.com/").nth(1).unwrap_or("");
            let name = after.split(['/', '?', '#']).next().unwrap_or("");
            format!("https://soundcloud.com/{name}")
        } else {
            format!("https://soundcloud.com/{}", p.trim_start_matches('@'))
        };
        let v = api_get(&format!("https://api-v2.soundcloud.com/resolve?url={}", enc(&url)))
            .map_err(|e| if e.contains("não achou") { "Não achei esse perfil no SoundCloud".to_string() } else { e })?;
        if v["kind"].as_str() != Some("user") {
            return Err("Esse link não é de um perfil do SoundCloud".into());
        }
        Ok(v)
    }

    /// Segue o "next_href" das listas paginadas da api-v2 até `max` itens.
    fn paged(first: &str, max: usize) -> Result<Vec<Value>, String> {
        let mut out = Vec::new();
        let mut url = first.to_string();
        for _ in 0..20 {
            let v = api_get(&url)?;
            if let Some(a) = v["collection"].as_array() {
                out.extend(a.iter().cloned());
            }
            if out.len() >= max {
                break;
            }
            match v["next_href"].as_str() {
                // o next_href às vezes já vem com um client_id velho: tira pra pôr o atual
                Some(n) if !n.is_empty() => {
                    url = n
                        .split('&')
                        .filter(|kv| !kv.starts_with("client_id="))
                        .collect::<Vec<_>>()
                        .join("&");
                }
                _ => break,
            }
        }
        out.truncate(max);
        Ok(out)
    }

    /// Músicas curtidas de um perfil (são públicas no SoundCloud), até 1000.
    pub fn likes(profile: &str) -> Result<ImportedPlaylist, String> {
        let u = resolve_user(profile)?;
        let id = u["id"].as_i64().ok_or("perfil sem id")?;
        let items = paged(&format!("https://api-v2.soundcloud.com/users/{id}/track_likes?limit=200&linked_partitioning=1"), 1000)?;
        let tracks: Vec<Track> = items.iter().filter_map(|it| track(&it["track"])).collect();
        let name = u["username"].as_str().unwrap_or("você");
        if tracks.is_empty() {
            return Err(format!("{name} ainda não curtiu nenhuma música (ou as curtidas estão escondidas)"));
        }
        Ok(ImportedPlaylist {
            source: "soundcloud".into(),
            name: "Curtidas no SoundCloud".into(),
            cover: big(u["avatar_url"].as_str()),
            open_url: format!("{}/likes", u["permalink_url"].as_str().unwrap_or("https://soundcloud.com")),
            tracks,
        })
    }

    /// Perfil: nome, foto e as playlists (as suas e as que você curtiu).
    pub fn profile(profile: &str) -> Result<Profile, String> {
        let u = resolve_user(profile)?;
        let id = u["id"].as_i64().ok_or("perfil sem id")?;
        let link = u["permalink_url"].as_str().unwrap_or("").to_string();
        let to_pl = |p: &Value, liked: bool| -> Option<ProfilePlaylist> {
            Some(ProfilePlaylist {
                name: p["title"].as_str()?.to_string(),
                url: p["permalink_url"].as_str()?.to_string(),
                cover: big(p["artwork_url"].as_str()),
                count: p["track_count"].as_i64().unwrap_or(0),
                liked,
            })
        };
        let mut playlists: Vec<ProfilePlaylist> = paged(&format!("https://api-v2.soundcloud.com/users/{id}/playlists_without_albums?limit=50&linked_partitioning=1"), 100)
            .or_else(|_| paged(&format!("https://api-v2.soundcloud.com/users/{id}/playlists?limit=50&linked_partitioning=1"), 100))
            .unwrap_or_default()
            .iter()
            .filter_map(|p| to_pl(p, false))
            .collect();
        if let Ok(liked) = paged(&format!("https://api-v2.soundcloud.com/users/{id}/playlist_likes?limit=50&linked_partitioning=1"), 100) {
            playlists.extend(liked.iter().filter_map(|it| to_pl(&it["playlist"], true)));
        }
        Ok(Profile {
            name: u["username"].as_str().unwrap_or("").to_string(),
            avatar: big(u["avatar_url"].as_str()),
            likes_url: format!("{link}/likes"),
            likes_count: u["likes_count"].as_i64().unwrap_or(0),
            url: link,
            playlists,
        })
    }

    /// Formatos tocáveis sem DRM, do melhor pro pior (os "encrypted-hls" ficam de fora).
    pub(super) fn playable_transcodings(track: &Value) -> Vec<&Value> {
        let Some(list) = track["media"]["transcodings"].as_array() else { return Vec::new() };
        let score = |t: &Value| -> Option<u8> {
            let proto = t["format"]["protocol"].as_str()?;
            let mime = t["format"]["mime_type"].as_str().unwrap_or("");
            match proto {
                "progressive" if mime.starts_with("audio/mpeg") => Some(0),
                "hls" if mime.starts_with("audio/mpeg") => Some(1),
                "hls" if mime.starts_with("audio/mp4") => Some(2),
                "hls" if mime.starts_with("audio/ogg") => Some(3),
                _ => None,
            }
        };
        let mut v: Vec<(u8, &Value)> = list
            .iter()
            .filter(|t| t["url"].is_string())
            .filter_map(|t| score(t).map(|s| (s, t)))
            .collect();
        v.sort_by_key(|(s, _)| *s);
        v.into_iter().map(|(_, t)| t).collect()
    }

    #[allow(dead_code)]
    pub(super) fn pick_transcoding(track: &Value) -> Option<&Value> {
        let list = track["media"]["transcodings"].as_array()?;
        let score = |t: &Value| -> Option<u8> {
            let proto = t["format"]["protocol"].as_str()?;
            let mime = t["format"]["mime_type"].as_str().unwrap_or("");
            match proto {
                "progressive" if mime.starts_with("audio/mpeg") => Some(0),
                "hls" if mime.starts_with("audio/mpeg") => Some(1),
                "hls" if mime.starts_with("audio/mp4") => Some(2),
                "hls" if mime.starts_with("audio/ogg") => Some(3),
                _ => None,
            }
        };
        list.iter()
            .filter(|t| t["url"].is_string())
            .filter_map(|t| score(t).map(|s| (s, t)))
            .min_by_key(|(s, _)| *s)
            .map(|(_, t)| t)
    }

    pub fn audio(permalink: &str) -> Result<Vec<u8>, String> {
        if !permalink.starts_with("https://soundcloud.com/") {
            return Err("Link do SoundCloud inválido".into());
        }
        let track = api_get(&format!("https://api-v2.soundcloud.com/resolve?url={}", enc(permalink)))?;
        if track["kind"] != "track" {
            return Err("Esse link não é uma música".into());
        }
        if track["policy"] == "BLOCK" {
            return Err("O SoundCloud bloqueou essa música na sua região".into());
        }
        let options = playable_transcodings(&track);
        if options.is_empty() {
            return Err("Essa música é protegida e só toca no app oficial do SoundCloud".into());
        }
        // tenta cada formato até um funcionar (música de gravadora às vezes
        // lista formatos que respondem 404)
        let mut last_err = String::new();
        for tc in options {
            match download_transcoding(&track, tc) {
                Ok(bytes) => return Ok(bytes),
                Err(e) => last_err = e,
            }
        }
        Err(format!("Essa música não liberou o áudio fora do app oficial do SoundCloud ({last_err})"))
    }

    fn download_transcoding(track: &Value, tc: &Value) -> Result<Vec<u8>, String> {
        let mut stream_api = tc["url"].as_str().unwrap_or_default().to_string();
        if let Some(auth) = track["track_authorization"].as_str() {
            stream_api = format!("{stream_api}?track_authorization={auth}");
        }
        let info = api_get(&stream_api)?;
        let media_url = info["url"].as_str().ok_or("O SoundCloud não mandou o link do áudio")?;

        if tc["format"]["protocol"] == "progressive" {
            return http_bytes(media_url);
        }
        // HLS: baixa a playlist e junta os pedaços num arquivo só. Os pedaços
        // vêm em paralelo (antes era um por um: ~20 pedidos em fila antes de tocar)
        let playlist = http_get(media_url).map_err(err_text)?;
        let parts = hls_parts(media_url, &playlist);
        let out = super::fetch_ordered(&parts, 6, MAX_AUDIO, |u| http_bytes(u))?;
        if out.is_empty() {
            return Err("O SoundCloud mandou uma playlist de áudio vazia".into());
        }
        Ok(out)
    }

    /// Pedaços de uma playlist HLS em ordem (o "init" do EXT-X-MAP vem primeiro).
    pub(super) fn hls_parts(base: &str, playlist: &str) -> Vec<String> {
        let mut parts = Vec::new();
        for line in playlist.lines().map(str::trim) {
            if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
                if let Some(i) = rest.find("URI=\"") {
                    let uri = &rest[i + 5..];
                    if let Some(end) = uri.find('"') {
                        parts.push(join_url(base, &uri[..end]));
                    }
                }
            } else if !line.is_empty() && !line.starts_with('#') {
                parts.push(join_url(base, line));
            }
        }
        parts
    }

    fn join_url(base: &str, rel: &str) -> String {
        if rel.starts_with("http://") || rel.starts_with("https://") {
            return rel.to_string();
        }
        let base = base.split('?').next().unwrap_or(base);
        if rel.starts_with('/') {
            let after = base.find("://").map(|i| i + 3).unwrap_or(0);
            let host_end = base[after..].find('/').map(|i| after + i).unwrap_or(base.len());
            return format!("{}{}", &base[..host_end], rel);
        }
        match base.rfind('/') {
            Some(i) => format!("{}/{}", &base[..i], rel),
            None => rel.to_string(),
        }
    }

    /// Página da busca completa: 30 por vez, até ~300 resultados.
    pub fn page(q: &str, kind: &str, cursor: Option<&str>) -> Result<SearchPage, String> {
        const LIMIT: u32 = 30;
        let offset: u32 = cursor.and_then(|c| c.parse().ok()).unwrap_or(0);
        let path = match kind { "artists" => "search/users", "albums" => "search/albums", _ => "search/tracks" };
        let v = api_at(path, q, LIMIT, offset)?;
        let empty = Value::Null;
        let got = v["collection"].as_array().map(|a| a.len()).unwrap_or(0) as u32;
        let more = got > 0 && v["next_href"].as_str().is_some() && offset + LIMIT < 300;
        let next = more.then(|| (offset + LIMIT).to_string());
        if kind == "albums" {
            let albums = v["collection"].as_array().map(|a| a.iter().filter_map(album).collect()).unwrap_or_default();
            return Ok(SearchPage { source: "soundcloud".into(), albums, next, ..Default::default() });
        }
        let r = if kind == "artists" { parse(&empty, &v) } else { parse(&v, &empty) };
        Ok(SearchPage {
            source: "soundcloud".into(),
            tracks: r.tracks,
            artists: r.artists,
            albums: Vec::new(),
            next,
        })
    }

    fn album(p: &Value) -> Option<Album> {
        let year = p["release_date"].as_str().or(p["created_at"].as_str()).and_then(|d| d.get(..4)).map(String::from);
        Some(Album {
            name: p["title"].as_str()?.to_string(),
            artist: p["user"]["username"].as_str().unwrap_or("").to_string(),
            year,
            cover: big(p["artwork_url"].as_str()).or_else(|| big(p["user"]["avatar_url"].as_str())),
            url: p["permalink_url"].as_str()?.to_string(),
            count: p["track_count"].as_i64(),
        })
    }

    pub fn search(q: &str) -> Result<SearchResult, String> {
        client_id(false)?; // garante o id antes das duas buscas paralelas
        let q2 = q.to_string();
        let users = std::thread::spawn(move || api("search/users", &q2, 10).unwrap_or(Value::Null));
        let tracks_json = api("search/tracks", q, 20)?;
        let users_json = users.join().unwrap_or(Value::Null);
        Ok(parse(&tracks_json, &users_json))
    }

    #[cfg(test)]
    pub(super) fn client_id_for_test() -> Option<String> {
        client_id(false).ok()
    }

    #[cfg(test)]
    pub(super) fn hls_parts_for_test(base: &str, pl: &str) -> Vec<String> {
        hls_parts(base, pl)
    }

    #[cfg(test)]
    pub(super) fn playable_for_test(t: &Value) -> Vec<&str> {
        playable_transcodings(t).into_iter().filter_map(|x| x["url"].as_str()).collect()
    }

    #[cfg(test)]
    pub(super) fn pick_for_test(t: &Value) -> Option<&str> {
        pick_transcoding(t).and_then(|x| x["url"].as_str())
    }

    #[cfg(test)]
    pub(super) fn find_client_id_for_test(t: &str) -> Option<String> {
        find_client_id(t)
    }

    #[cfg(test)]
    pub(super) fn parse_for_test(tracks_json: &Value, users_json: &Value) -> SearchResult {
        parse(tracks_json, users_json)
    }

    fn parse(tracks_json: &Value, users_json: &Value) -> SearchResult {
        let tracks = tracks_json["collection"]
            .as_array()
            .map(|a| a.iter().filter_map(track).collect())
            .unwrap_or_default();
        let artists = users_json["collection"]
            .as_array()
            .map(|a| a.iter().filter_map(user).collect())
            .unwrap_or_default();
        SearchResult {
            source: "soundcloud".into(),
            tracks,
            artists,
            albums: Vec::new(),
        }
    }
}

// =====================================================================
// YouTube Music — youtubei/v1/search (a API interna do site)
// =====================================================================
mod ytmusic {
    use super::*;

    static NULL: Value = Value::Null;

    /// Filtros da busca (os mesmos que o site usa nas abas "Músicas" e "Artistas").
    const FILTER_SONGS: &str = "EgWKAQIIAWoMEA4QChADEAQQCRAF";
    const FILTER_ARTISTS: &str = "EgWKAQIgAWoMEA4QChADEAQQCRAF";
    const FILTER_VIDEOS: &str = "EgWKAQIQAWoMEA4QChADEAQQCRAF";
    const FILTER_ALBUMS: &str = "EgWKAQIYAWoMEA4QChADEAQQCRAF";

    fn post(url: &str, body: &Value) -> Result<Value, String> {
        let resp = ureq::post(url)
            .set("User-Agent", BROWSER_UA)
            .set("Content-Type", "application/json")
            .set("Origin", "https://music.youtube.com")
            .set("Referer", "https://music.youtube.com/")
            .timeout(Duration::from_secs(12))
            .send_string(&body.to_string());
        let text = match resp {
            Ok(r) => r.into_string().map_err(|e| e.to_string())?,
            Err(ureq::Error::Status(c, _)) => return Err(format!("YouTube Music respondeu {c}")),
            Err(e) => return Err(e.to_string()),
        };
        serde_json::from_str(&text).map_err(|e| e.to_string())
    }

    fn context() -> Value {
        json!({ "client": {
            "clientName": "WEB_REMIX",
            "clientVersion": "1.20250310.01.00",
            "hl": "pt",
            "gl": "BR"
        }})
    }

    /// Página da busca completa (filtrada em músicas ou artistas), com continuação.
    /// kind: "tracks" | "artists" | "albums" | "videos" (clipes)
    pub fn page(q: &str, kind: &str, cursor: Option<&str>) -> Result<SearchPage, String> {
        let base = "https://music.youtube.com/youtubei/v1/search?prettyPrint=false";
        let v = match cursor {
            Some(c) => post(&format!("{base}&ctoken={0}&continuation={0}&type=next", enc(c)), &json!({ "context": context() }))?,
            None => post(base, &json!({
                "context": context(),
                "query": q,
                "params": match kind { "artists" => FILTER_ARTISTS, "videos" => FILTER_VIDEOS, "albums" => FILTER_ALBUMS, _ => FILTER_SONGS },
            }))?,
        };
        Ok(page_from(&v, kind))
    }

    pub(super) fn page_from(v: &Value, kind: &str) -> SearchPage {
        let mut out = SearchResult::default();
        let mut seen = HashSet::new();
        walk(v, &mut out, &mut seen);
        let next = find_continuation(v);
        let mut page = SearchPage { source: "ytmusic".into(), ..Default::default() };
        match kind {
            "artists" => page.artists = out.artists,
            "albums" => page.albums = out.albums,
            _ => page.tracks = out.tracks,
        }
        let got = page.tracks.len() + page.artists.len() + page.albums.len();
        page.next = if got > 0 { next } else { None };
        page
    }

    /// Token de "mais resultados" (o nome do campo muda de versão pra versão do site).
    fn find_continuation(v: &Value) -> Option<String> {
        match v {
            Value::Object(m) => {
                for key in ["nextContinuationData", "continuationCommand"] {
                    if let Some(c) = m.get(key) {
                        if let Some(t) = c["continuation"].as_str().or_else(|| c["token"].as_str()) {
                            return Some(t.to_string());
                        }
                    }
                }
                m.values().find_map(find_continuation)
            }
            Value::Array(a) => a.iter().find_map(find_continuation),
            _ => None,
        }
    }

    /// Rádio do YouTube Music a partir de uma música ("RDAMVM…", o mesmo do botão
    /// "Iniciar rádio" do site): devolve as próximas, sem a própria.
    pub fn radio(video_id: &str) -> Result<Vec<Track>, String> {
        let v = post(
            "https://music.youtube.com/youtubei/v1/next?prettyPrint=false",
            &json!({ "context": context(), "videoId": video_id, "playlistId": format!("RDAMVM{video_id}"), "isAudioOnly": true }),
        )?;
        let mut out = Vec::new();
        let mut seen = HashSet::from([video_id.to_string()]);
        collect_panel(&v, &mut out, &mut seen);
        if out.is_empty() {
            return Err("O YouTube Music não sugeriu nada parecido".into());
        }
        out.truncate(25);
        Ok(out)
    }

    fn collect_panel(v: &Value, out: &mut Vec<Track>, seen: &mut HashSet<String>) {
        match v {
            Value::Object(m) => {
                if let Some(it) = m.get("playlistPanelVideoRenderer") {
                    if let Some(t) = panel_track(it) {
                        if seen.insert(t.url.clone()) {
                            out.push(t);
                        }
                    }
                    return;
                }
                for c in m.values() {
                    collect_panel(c, out, seen);
                }
            }
            Value::Array(a) => a.iter().for_each(|c| collect_panel(c, out, seen)),
            _ => {}
        }
    }

    pub(super) fn panel_track(it: &Value) -> Option<Track> {
        let id = it["videoId"].as_str()?;
        let title = text_of(&it["title"]);
        if title.is_empty() {
            return None;
        }
        let by = runs(&it["longBylineText"]);
        let artist = by.first().and_then(|r| r["text"].as_str()).unwrap_or("").to_string();
        let cover = it["thumbnail"]["thumbnails"].as_array().and_then(|l| l.last()).and_then(|x| x["url"].as_str()).map(upscale);
        let duration_ms = runs(&it["lengthText"]).first().and_then(|r| r["text"].as_str()).and_then(parse_duration);
        Some(Track { title, artist, cover, url: format!("https://music.youtube.com/watch?v={id}"), duration_ms, rank: 1, tag: None })
    }

    /// Playlist do YouTube / YouTube Music pelo id (list=…), até 500 faixas.
    pub fn import(list: &str) -> Result<ImportedPlaylist, String> {
        let base = "https://music.youtube.com/youtubei/v1/browse?prettyPrint=false";
        // álbum sem playlist pública (MPREb…) abre direto pela página do álbum
        let browse_id = if list.starts_with("VL") || list.starts_with("MPREb") { list.to_string() } else { format!("VL{list}") };
        let first = post(base, &json!({ "context": context(), "browseId": browse_id }))?;
        let mut out = SearchResult::default();
        let mut seen = HashSet::new();
        walk(&first, &mut out, &mut seen);
        let (name, cover) = header_info(&first);
        let mut next = find_continuation(&first);
        let mut pages = 0;
        while let Some(c) = next.take() {
            pages += 1;
            if pages > 10 || out.tracks.len() >= 500 {
                break;
            }
            let before = out.tracks.len();
            let Ok(v) = post(
                &format!("{base}&ctoken={0}&continuation={0}&type=next", enc(&c)),
                &json!({ "context": context(), "continuation": c }),
            ) else { break };
            walk(&v, &mut out, &mut seen);
            if out.tracks.len() == before {
                break;
            }
            next = find_continuation(&v);
        }
        if out.tracks.is_empty() {
            return Err("A playlist do YouTube veio vazia (ela é pública?)".into());
        }
        out.tracks.truncate(500);
        Ok(ImportedPlaylist {
            source: "youtube".into(),
            name: name.unwrap_or_else(|| "Playlist do YouTube".into()),
            cover: cover.or_else(|| out.tracks[0].cover.clone()),
            open_url: if list.starts_with("MPREb") {
                format!("https://music.youtube.com/browse/{list}")
            } else {
                format!("https://music.youtube.com/playlist?list={}", list.trim_start_matches("VL"))
            },
            tracks: out.tracks,
        })
    }

    /// Nome e capa no cabeçalho da playlist (o nome do bloco muda entre versões do site).
    fn header_info(v: &Value) -> (Option<String>, Option<String>) {
        fn find<'a>(v: &'a Value) -> Option<&'a Value> {
            match v {
                Value::Object(m) => {
                    for k in ["musicResponsiveHeaderRenderer", "musicDetailHeaderRenderer", "musicEditablePlaylistDetailHeaderRenderer", "musicImmersiveHeaderRenderer"] {
                        if let Some(h) = m.get(k) {
                            return Some(h);
                        }
                    }
                    m.values().find_map(find)
                }
                Value::Array(a) => a.iter().find_map(find),
                _ => None,
            }
        }
        fn thumbs(v: &Value) -> Option<String> {
            match v {
                Value::Object(m) => {
                    if let Some(list) = m.get("thumbnails").and_then(|t| t.as_array()) {
                        if let Some(u) = list.last().and_then(|x| x["url"].as_str()) {
                            return Some(upscale(u));
                        }
                    }
                    m.values().find_map(thumbs)
                }
                Value::Array(a) => a.iter().find_map(thumbs),
                _ => None,
            }
        }
        let Some(h) = find(v) else { return (None, None) };
        let name = Some(text_of(&h["title"])).filter(|t| !t.is_empty());
        (name, thumbs(&h["thumbnail"]).or_else(|| thumbs(h)))
    }

    pub fn search(q: &str) -> Result<SearchResult, String> {
        let body = json!({
            "context": { "client": {
                "clientName": "WEB_REMIX",
                "clientVersion": "1.20250310.01.00",
                "hl": "pt",
                "gl": "BR"
            }},
            "query": q
        });
        let resp = ureq::post("https://music.youtube.com/youtubei/v1/search?prettyPrint=false")
            .set("User-Agent", BROWSER_UA)
            .set("Content-Type", "application/json")
            .set("Origin", "https://music.youtube.com")
            .set("Referer", "https://music.youtube.com/")
            .timeout(Duration::from_secs(12))
            .send_string(&body.to_string());
        let text = match resp {
            Ok(r) => r.into_string().map_err(|e| e.to_string())?,
            Err(ureq::Error::Status(c, _)) => return Err(format!("YouTube Music respondeu {c}")),
            Err(e) => return Err(e.to_string()),
        };
        let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        Ok(parse(&v))
    }

    /// Transforma a resposta do YouTube Music em músicas + artistas.
    pub(super) fn parse(v: &Value) -> SearchResult {
        let mut out = SearchResult {
            source: "ytmusic".into(),
            ..Default::default()
        };
        let mut seen = HashSet::new();
        walk(v, &mut out, &mut seen);
        // melhor resultado → músicas → vídeos (sort estável mantém a ordem do site)
        out.tracks.sort_by_key(|t| t.rank);
        out.tracks.truncate(20);
        out.artists.truncate(10);
        out
    }

    /// Percorre o JSON inteiro atrás dos "cards" de resultado. É mais
    /// resistente a mudanças de layout do que seguir um caminho fixo.
    fn walk(v: &Value, out: &mut SearchResult, seen: &mut HashSet<String>) {
        match v {
            Value::Object(map) => {
                for (k, child) in map {
                    match k.as_str() {
                        "musicResponsiveListItemRenderer" => parse_item(child, out, seen),
                        "musicCardShelfRenderer" => {
                            parse_card(child, out, seen);
                            walk(&child["contents"], out, seen);
                        }
                        _ => walk(child, out, seen),
                    }
                }
            }
            Value::Array(a) => {
                for c in a {
                    walk(c, out, seen);
                }
            }
            _ => {}
        }
    }

    fn runs(v: &Value) -> Vec<&Value> {
        v["runs"].as_array().map(|a| a.iter().collect()).unwrap_or_default()
    }

    fn text_of(v: &Value) -> String {
        runs(v).iter().filter_map(|r| r["text"].as_str()).collect()
    }

    fn page_type(nav: &Value) -> &str {
        nav["browseEndpoint"]["browseEndpointContextSupportedConfigs"]["browseEndpointContextMusicConfig"]
            ["pageType"]
            .as_str()
            .unwrap_or("")
    }

    fn upscale(u: &str) -> String {
        if u.contains("googleusercontent.com") {
            if let Some(i) = u.rfind("=w") {
                return format!("{}=w400-h400-l90-rj", &u[..i]);
            }
        }
        u.to_string()
    }

    fn thumb(v: &Value) -> Option<String> {
        let list = v["thumbnail"]["musicThumbnailRenderer"]["thumbnail"]["thumbnails"].as_array()?;
        Some(upscale(list.last()?["url"].as_str()?))
    }

    fn find_video_id(v: &Value) -> Option<String> {
        match v {
            Value::Object(m) => {
                if let Some(id) = m.get("videoId").and_then(|x| x.as_str()) {
                    return Some(id.to_string());
                }
                m.values().find_map(find_video_id)
            }
            Value::Array(a) => a.iter().find_map(find_video_id),
            _ => None,
        }
    }

    fn is_label(t: &str) -> bool {
        matches!(
            t.trim(),
            "" | "•" | "Música" | "Song" | "Vídeo" | "Video" | "Episódio" | "Episode" | "Single" | "EP" | "Álbum" | "Album"
        )
    }

    fn parse_duration(t: &str) -> Option<i64> {
        let parts: Vec<&str> = t.trim().split(':').collect();
        if !(2..=3).contains(&parts.len()) {
            return None;
        }
        let mut total = 0i64;
        for p in parts {
            total = total * 60 + p.parse::<i64>().ok()?;
        }
        Some(total * 1000)
    }

    fn artist_from(subtitle: &[&Value]) -> String {
        subtitle
            .iter()
            .find(|r| page_type(&r["navigationEndpoint"]) == "MUSIC_PAGE_TYPE_ARTIST")
            .and_then(|r| r["text"].as_str())
            .or_else(|| {
                subtitle
                    .iter()
                    .filter_map(|r| r["text"].as_str())
                    .find(|t| !is_label(t) && parse_duration(t).is_none())
            })
            .unwrap_or("")
            .to_string()
    }

    fn push_artist(out: &mut SearchResult, seen: &mut HashSet<String>, name: String, nav: &Value, src: &Value) {
        if let Some(id) = nav["browseEndpoint"]["browseId"].as_str() {
            if seen.insert(id.to_string()) {
                out.artists.push(Artist {
                    name,
                    picture: thumb(src),
                    url: format!("https://music.youtube.com/channel/{id}"),
                });
            }
        }
    }

    /// O play do álbum aponta pra playlist dele (OLAK5uy_…), que o app sabe importar.
    fn album_playlist(v: &Value) -> Option<String> {
        match v {
            Value::Object(m) => {
                if let Some(id) = m.get("watchPlaylistEndpoint").and_then(|w| w["playlistId"].as_str()) {
                    return Some(id.to_string());
                }
                m.values().find_map(album_playlist)
            }
            Value::Array(a) => a.iter().find_map(album_playlist),
            _ => None,
        }
    }

    fn push_album(out: &mut SearchResult, seen: &mut HashSet<String>, name: String, nav: &Value, item: &Value, sub: &[&Value]) {
        let Some(browse) = nav["browseEndpoint"]["browseId"].as_str() else { return };
        if !seen.insert(browse.to_string()) {
            return;
        }
        let url = match album_playlist(&item["overlay"]).or_else(|| album_playlist(&item["menu"])) {
            Some(pl) => format!("https://music.youtube.com/playlist?list={pl}"),
            None => format!("https://music.youtube.com/browse/{browse}"),
        };
        let year = sub
            .iter()
            .filter_map(|r| r["text"].as_str())
            .find(|t| t.len() == 4 && t.chars().all(|c| c.is_ascii_digit()))
            .map(String::from);
        out.albums.push(Album { name, artist: artist_from(sub), year, cover: thumb(item), url, count: None });
    }

    fn column(cols: &[Value], i: usize) -> &Value {
        cols.get(i)
            .map(|c| &c["musicResponsiveListItemFlexColumnRenderer"]["text"])
            .unwrap_or(&NULL)
    }

    fn parse_item(item: &Value, out: &mut SearchResult, seen: &mut HashSet<String>) {
        let Some(cols) = item["flexColumns"].as_array() else { return };
        let col = |i: usize| column(cols, i);
        let title = text_of(col(0));
        if title.is_empty() {
            return;
        }
        let nav = &item["navigationEndpoint"];
        if page_type(nav) == "MUSIC_PAGE_TYPE_ARTIST" {
            push_artist(out, seen, title, nav, item);
            return;
        }
        if page_type(nav) == "MUSIC_PAGE_TYPE_ALBUM" {
            push_album(out, seen, title, nav, item, &runs(col(1)));
            return;
        }
        if nav.get("browseEndpoint").is_some() {
            return; // playlist, podcast…
        }
        let vid = item["playlistItemData"]["videoId"]
            .as_str()
            .map(String::from)
            .or_else(|| find_video_id(&item["overlay"]))
            .or_else(|| find_video_id(col(0)));
        let Some(vid) = vid else { return };
        if !seen.insert(vid.clone()) {
            return;
        }
        let sub = runs(col(1));
        let kind = sub.first().and_then(|r| r["text"].as_str()).unwrap_or("").trim();
        if matches!(kind, "Episódio" | "Episode") {
            return; // podcast
        }
        let rank = if matches!(kind, "Vídeo" | "Video") { 2 } else { 1 };
        let duration_ms = sub.iter().rev().filter_map(|r| r["text"].as_str()).find_map(parse_duration);
        out.tracks.push(Track {
            title,
            artist: artist_from(&sub),
            cover: thumb(item),
            url: format!("https://music.youtube.com/watch?v={vid}"),
            duration_ms,
            rank,
            tag: None,
        });
    }

    /// "Melhor resultado" grandão no topo da busca.
    fn parse_card(card: &Value, out: &mut SearchResult, seen: &mut HashSet<String>) {
        let first = &card["title"]["runs"][0];
        let Some(title) = first["text"].as_str() else { return };
        let nav = &first["navigationEndpoint"];
        if page_type(nav) == "MUSIC_PAGE_TYPE_ARTIST" {
            push_artist(out, seen, title.to_string(), nav, card);
        } else if let Some(vid) = nav["watchEndpoint"]["videoId"].as_str() {
            if seen.insert(vid.to_string()) {
                let sub = runs(&card["subtitle"]);
                out.tracks.push(Track {
                    title: title.to_string(),
                    artist: artist_from(&sub),
                    cover: thumb(card),
                    url: format!("https://music.youtube.com/watch?v={vid}"),
                    duration_ms: sub.iter().rev().filter_map(|r| r["text"].as_str()).find_map(parse_duration),
                    rank: 0,
                    tag: None,
                });
            }
        }
    }
}

// =====================================================================
// Testes:  cargo test            (rápidos, sem internet)
//          cargo test -- --ignored   (busca de verdade nos sites)
// =====================================================================
/// Busca do YouTube normal (não o Music): é onde ficam unreleased, leaks e
/// snippets, postados por fãs como vídeo.
pub(crate) mod youtube {
    use super::{Track, BROWSER_UA};
    use serde_json::{json, Value};
    use std::collections::HashSet;
    use std::time::Duration;

    pub fn search(q: &str) -> Result<Vec<Track>, String> {
        let body = json!({
            "context": { "client": { "clientName": "WEB", "clientVersion": "2.20251120.01.00", "hl": "pt", "gl": "BR" } },
            "query": q,
            // filtro "Vídeos" (sem shorts, canais e playlists)
            "params": "EgIQAQ%3D%3D",
        });
        let resp = ureq::post("https://www.youtube.com/youtubei/v1/search?prettyPrint=false")
            .set("User-Agent", BROWSER_UA)
            .set("Content-Type", "application/json")
            .set("Origin", "https://www.youtube.com")
            .set("Referer", "https://www.youtube.com/")
            .timeout(Duration::from_secs(12))
            .send_string(&body.to_string());
        let text = match resp {
            Ok(r) => r.into_string().map_err(|e| e.to_string())?,
            Err(ureq::Error::Status(c, _)) => return Err(format!("YouTube respondeu {c}")),
            Err(e) => return Err(e.to_string()),
        };
        let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        Ok(parse(&v))
    }

    pub(crate) fn parse(v: &Value) -> Vec<Track> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        walk(v, &mut out, &mut seen);
        out
    }

    fn walk(v: &Value, out: &mut Vec<Track>, seen: &mut HashSet<String>) {
        match v {
            Value::Object(m) => {
                for (k, c) in m {
                    if k == "videoRenderer" {
                        if let Some(t) = item(c) {
                            if seen.insert(t.url.clone()) {
                                out.push(t);
                            }
                        }
                    } else if k != "shortsLockupViewModel" && k != "reelShelfRenderer" {
                        walk(c, out, seen);
                    }
                }
            }
            Value::Array(a) => a.iter().for_each(|c| walk(c, out, seen)),
            _ => {}
        }
    }

    fn text(v: &Value) -> String {
        if let Some(s) = v["simpleText"].as_str() {
            return s.to_string();
        }
        v["runs"].as_array().map(|r| r.iter().filter_map(|x| x["text"].as_str()).collect()).unwrap_or_default()
    }

    /// "3:41" / "1:02:03" → ms
    pub fn duration(s: &str) -> Option<i64> {
        let mut total = 0i64;
        for part in s.trim().split(':') {
            total = total * 60 + part.trim().parse::<i64>().ok()?;
        }
        Some(total * 1000)
    }

    fn item(v: &Value) -> Option<Track> {
        let id = v["videoId"].as_str()?;
        if id.len() != 11 {
            return None;
        }
        let dur = duration(&text(&v["lengthText"]))?; // sem duração = live
        if !(30_000..=20 * 60_000).contains(&dur) {
            return None; // corte de 10 s ou mix de 1 hora não é música
        }
        let raw = text(&v["title"]);
        let owner = text(&v["ownerText"]);
        // slowed/reverb/bass boosted/8D… são variações: vão pro fim da lista
        let low = raw.to_lowercase();
        let variant = ["slowed", "reverb", "bass boost", "sped up", "speed up", "8d", "nightcore", "1 hour", "1 hora", "loop"].iter().any(|k| low.contains(k));
        let (title, artist, tag) = clean_title(&raw, &owner);
        if title.is_empty() {
            return None;
        }
        Some(Track {
            title,
            artist,
            cover: Some(format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")),
            url: format!("https://www.youtube.com/watch?v={id}"),
            duration_ms: Some(dur),
            rank: if variant { 3 } else { 2 },
            tag,
        })
    }

    /// Partes entre () ou [] que são "lixo" de título de vídeo.
    fn is_noise(inner: &str) -> bool {
        let l = inner.to_lowercase();
        [
            "unreleased", "unrel", "leak", "snippet", "prod", "official", "oficial", "audio", "áudio", "video", "vídeo", "lyric", "letra", "legend",
            "hq", "hd", "cdq", "og", "visualizer", "music video", "remaster", "full", "new", "rare", "extended", "slowed", "reverb", "sped", "bass", "8d", "4k",
            "explicit", "clean", "dirty", "free", "type beat", "ai ", "v1", "v2", "v3", "version", "demo", "sub ", "español", "tradu", "inédit",
        ]
        .iter()
        .any(|k| l.contains(k))
    }

    fn tag_of(raw: &str) -> Option<String> {
        let l = raw.to_lowercase();
        if l.contains("snippet") {
            Some("Snippet".into())
        } else if l.contains("leak") || l.contains("vazad") || l.contains("vazament") {
            Some("Leak".into())
        } else if l.contains("unreleased") || l.contains("unrel") || l.contains("cdq") || l.contains("inédit") {
            Some("Unreleased".into())
        } else {
            None
        }
    }

    /// "Juice WRLD - Truth No Dare (Unreleased) [Prod. Max Chris]"
    ///   → ("Truth No Dare", "Juice WRLD", Some("Unreleased"))
    pub fn clean_title(raw: &str, owner: &str) -> (String, String, Option<String>) {
        let tag = tag_of(raw);
        // tira os blocos () [] {} 【】 que são lixo; mantém (feat. X), (Remix) etc.
        let mut s = String::new();
        let mut depth = 0usize;
        let mut cur = String::new();
        for ch in raw.chars() {
            match ch {
                '(' | '[' | '{' | '【' => {
                    if depth == 0 {
                        cur.clear();
                    }
                    depth += 1;
                    cur.push(ch);
                }
                ')' | ']' | '}' | '】' if depth > 0 => {
                    cur.push(ch);
                    depth -= 1;
                    if depth == 0 && !cur.starts_with('【') && !is_noise(&cur) {
                        s.push_str(&cur);
                    }
                }
                _ if depth > 0 => cur.push(ch),
                _ => s.push(ch),
            }
        }
        // "prod. X" solto no fim, emojis e espaços sobrando
        let mut s = s.replace(['"', '“', '”'], "");
        if let Some(i) = s.to_lowercase().find(" prod.") {
            s.truncate(i);
        }
        let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
        let owner_clean = owner.trim_end_matches(" - Topic").trim_end_matches("VEVO").trim().to_string();
        for sep in [" - ", " – ", " — ", " | "] {
            if let Some((a, t)) = s.split_once(sep) {
                let (a, t) = (a.trim(), strip_noise_words(t));
                if !a.is_empty() && !t.is_empty() {
                    return (t, a.to_string(), tag);
                }
            }
        }
        (strip_noise_words(&s), owner_clean, tag)
    }

    /// Tira o que sobra solto no título: #hashtags, "Lyric Video", "New Leak",
    /// "Prod Max Chris", "Slowed & Reverb"...
    fn strip_noise_words(t: &str) -> String {
        let mut words: Vec<&str> = t.split_whitespace().filter(|w| !w.starts_with('#')).collect();
        const TAIL: &[&[&str]] = &[
            &["lyric", "video"], &["lyrics", "video"], &["music", "video"], &["official", "video"], &["official", "audio"], &["visualizer"],
            &["lyrics"], &["lyric"], &["letra"], &["legendado"], &["new", "leak"], &["leaked"], &["leak"], &["novo", "vazamento"], &["vazamento"],
            &["unreleased"], &["snippet"], &["cdq"], &["hq"], &["slowed", "&", "reverb"], &["slowed", "+", "reverb"], &["slowed", "and", "reverb"], &["slowed"], &["reverb"],
        ];
        loop {
            let low: Vec<String> = words.iter().map(|w| w.to_lowercase().trim_matches(|c: char| !c.is_alphanumeric() && c != '&' && c != '+').to_string()).collect();
            // "prod X" / "prod. X" / "prod by X" até o fim
            if let Some(i) = low.iter().position(|w| w == "prod") {
                if i > 0 {
                    words.truncate(i);
                    continue;
                }
            }
            let hit = TAIL.iter().find(|p| low.len() > p.len() && low[low.len() - p.len()..].iter().zip(p.iter()).all(|(a, b)| a == b));
            match hit {
                Some(p) => words.truncate(words.len() - p.len()),
                None => break,
            }
        }
        words.join(" ").trim().trim_end_matches(['-', '|', '!', ':']).trim().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pedacos_em_paralelo_na_ordem() {
        let parts: Vec<String> = (0..20).map(|i| i.to_string()).collect();
        let out = fetch_ordered(&parts, 6, 1 << 20, |u| {
            let n: u64 = u.parse().unwrap();
            std::thread::sleep(std::time::Duration::from_millis((n * 7) % 15));
            Ok(vec![n as u8; 2])
        })
        .unwrap();
        let expect: Vec<u8> = (0..20u8).flat_map(|n| vec![n; 2]).collect();
        assert_eq!(out, expect);
        let e = fetch_ordered(&parts, 6, 1 << 20, |u| if u == "7" { Err("x".into()) } else { Ok(vec![1]) });
        assert!(e.is_err());
        assert!(fetch_ordered(&parts, 6, 10, |_| Ok(vec![0; 4])).is_err());
    }

    #[test]
    fn youtube_leaks_da_busca_real() {
        let v: Value = serde_json::from_str(include_str!("../tests/fixtures/youtube_search_leak.json")).unwrap();
        let t = youtube::parse(&v);
        assert!(t.len() >= 5, "achou {}", t.len());
        assert_eq!(t[0].title, "Truth No Dare");
        assert_eq!(t[0].artist, "Juice WRLD");
        assert_eq!(t[0].tag.as_deref(), Some("Unreleased"));
        assert_eq!(t[0].duration_ms, Some(163_000));
        assert_eq!(t[0].url, "https://www.youtube.com/watch?v=STIWuK_WioM");
        assert!(t.iter().all(|x| !x.url.contains("shorts")));
    }

    #[test]
    fn limpa_titulo_de_video() {
        use youtube::clean_title;
        assert_eq!(clean_title("Juice WRLD - Truth No Dare (Unreleased) [Prod. Max Chris]", "HeyMax"), ("Truth No Dare".into(), "Juice WRLD".into(), Some("Unreleased".into())));
        assert_eq!(clean_title("Lil Peep - Star Shopping (Official Audio)", "Lil Peep").0, "Star Shopping");
        assert_eq!(clean_title("Juice WRLD - Hate Me (feat. Ellie Goulding) [LEAKED]", "x"), ("Hate Me (feat. Ellie Goulding)".into(), "Juice WRLD".into(), Some("Leak".into())));
        assert_eq!(clean_title("Rich Amiri - snippet 2", "Rich Amiri").2.as_deref(), Some("Snippet"));
        // sem "Artista - Título": o canal vira o artista
        assert_eq!(clean_title("Lucid Dreams (Official Video)", "Juice WRLD - Topic"), ("Lucid Dreams".into(), "Juice WRLD".into(), None));
        assert_eq!(clean_title("Juice WRLD - Truth No Dare #juicewrld #lyrics #fyp", "x").0, "Truth No Dare");
        assert_eq!(clean_title("Juice WRLD - Truth No Dare LYRIC VIDEO", "x").0, "Truth No Dare");
        assert_eq!(clean_title("Juice WRLD - Truth No Dare Prod Max Chris", "x").0, "Truth No Dare");
        assert_eq!(clean_title("Juice Wrld - stuck through NEW LEAK!", "x"), ("stuck through".into(), "Juice Wrld".into(), Some("Leak".into())));
        assert_eq!(clean_title("【和訳/意訳】Juice WRLD - Truth No Dare", "x").1, "Juice WRLD");
        assert_eq!(clean_title("Juice WRLD - Terrorist NOVO VAZAMENTO", "x"), ("Terrorist".into(), "Juice WRLD".into(), Some("Leak".into())));
        assert_eq!(youtube::duration("1:02:03"), Some(3_723_000));
        assert_eq!(youtube::duration("ao vivo"), None);
    }

    fn tr(title: &str, artist: &str, url: &str, rank: u8) -> Track {
        Track { title: title.into(), artist: artist.into(), url: url.into(), rank, ..Default::default() }
    }

    #[test]
    fn junta_youtube_music_e_youtube() {
        let music = vec![
            tr("【Sub Español】Juice WRLD - Truth No Dare (Unreleased) [Prod. Max Chris]", "Yito", "https://music.youtube.com/watch?v=aaaaaaaaaaa", 2),
            tr("Podcast 43", "CCMouse", "https://music.youtube.com/watch?v=bbbbbbbbbbb", 1),
        ];
        let videos = vec![
            tr("Truth No Dare", "Juice WRLD", "https://www.youtube.com/watch?v=STIWuK_WioM", 2),
            tr("Truth No Dare", "Juice WRLD", "https://www.youtube.com/watch?v=ccccccccccc", 3), // slowed
            tr("Truth No Dare", "Juice WRLD", "https://www.youtube.com/watch?v=STIWuK_WioM", 2),
        ];
        let m = merge_tracks("juice wrld truth no dare unreleased", music, videos, 10);
        assert_eq!(m[0].url, "https://www.youtube.com/watch?v=STIWuK_WioM", "o original vem primeiro");
        assert_eq!(m.iter().filter(|t| t.title == "Truth No Dare").count(), 1, "sem repetida");
        assert_eq!(m.last().unwrap().artist, "CCMouse", "o que não tem a ver vai pro fim");
        // busca normal: YouTube Music na frente quando empata
        let m = merge_tracks("lucid dreams", vec![tr("Lucid Dreams", "Juice WRLD", "https://music.youtube.com/watch?v=ddddddddddd", 1)], vec![tr("Lucid Dreams", "Juice WRLD", "https://www.youtube.com/watch?v=eeeeeeeeeee", 2)], 10);
        assert_eq!(m.len(), 1);
        assert!(m[0].url.contains("music.youtube.com"));
        assert!(wants_leaks("juice wrld unreleased") && !wants_leaks("lucid dreams"));
        // vídeo do YouTube Music com título sujo: limpa e vira repetida do original
        let m = merge_tracks(
            "juice wrld truth no dare unreleased",
            vec![tr("Juice WRLD - Truth No Dare (Unreleased) [Prod. Max Chris] LYRIC VIDEO", "korzamusic", "https://music.youtube.com/watch?v=fffffffffff", 2)],
            vec![tr("Truth No Dare", "Juice WRLD", "https://www.youtube.com/watch?v=STIWuK_WioM", 2)],
            10,
        );
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].url, "https://www.youtube.com/watch?v=STIWuK_WioM");
    }

    #[test]
    #[ignore]
    fn ao_vivo_youtube_leaks() {
        let r = search("ytmusic", "juice wrld truth no dare unreleased").expect("busca falhou");
        let top: Vec<String> = r.tracks.iter().take(5).map(|t| format!("{} — {} [{}]", t.title, t.artist, t.tag.clone().unwrap_or_default())).collect();
        println!("YouTube leaks: {top:#?}");
        assert!(r.tracks.iter().take(3).any(|t| t.title.to_lowercase().contains("truth no dare") && t.artist.to_lowercase().contains("juice")), "{top:?}");
    }

    #[test]
    fn enc_codifica_url() {
        assert_eq!(enc("juice wrld"), "juice%20wrld");
        assert_eq!(enc("ação & co"), "a%C3%A7%C3%A3o%20%26%20co");
        assert_eq!(enc("a-b_c.d~e"), "a-b_c.d~e");
    }

    #[test]
    fn soundcloud_acha_client_id() {
        let js = r#"x={client_id:"AbCdEfGhIjKlMnOpQrStUvWxYz012345",env:"prod"}"#;
        assert_eq!(soundcloud_find(js).as_deref(), Some("AbCdEfGhIjKlMnOpQrStUvWxYz012345"));
        let url = "https://api-v2.soundcloud.com/x?client_id=ZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZ&y=1";
        assert_eq!(soundcloud_find(url).as_deref(), Some("ZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZ"));
        assert_eq!(soundcloud_find("client_id:\"curto\""), None);
    }

    fn soundcloud_find(t: &str) -> Option<String> {
        soundcloud::find_client_id_for_test(t)
    }

    #[test]
    fn soundcloud_le_resposta() {
        let v: Value = serde_json::from_str(include_str!("../tests/fixtures/soundcloud_tracks.json")).unwrap();
        let r = soundcloud::parse_for_test(&v, &Value::Null);
        assert!(!r.tracks.is_empty(), "nenhuma faixa lida");
        for t in &r.tracks {
            assert!(!t.title.is_empty());
            assert!(t.url.starts_with("https://soundcloud.com/"), "url estranha: {}", t.url);
        }
        // capa grande em vez da miniatura
        assert!(r.tracks.iter().filter_map(|t| t.cover.as_deref()).all(|c| !c.contains("-large.")));
    }

    #[test]
    fn ytmusic_le_resposta() {
        let v: Value = serde_json::from_str(include_str!("../tests/fixtures/ytmusic_search.json")).unwrap();
        let r = ytmusic::parse(&v);
        assert!(r.tracks.len() >= 3, "poucas músicas: {}", r.tracks.len());
        let first = &r.tracks[0];
        assert!(first.url.starts_with("https://music.youtube.com/watch?v="));
        assert!(!first.artist.is_empty(), "primeira música sem artista");
        assert!(r.tracks.iter().all(|t| !t.title.is_empty()));
        // sem podcast e com músicas antes dos vídeos
        assert!(r.tracks.iter().all(|t| t.rank <= 2));
        assert!(r.tracks.windows(2).all(|w| w[0].rank <= w[1].rank));
        assert!(r.tracks.iter().filter(|t| t.cover.is_some()).count() >= r.tracks.len() / 2);
        // sem repetidas
        let mut urls: Vec<_> = r.tracks.iter().map(|t| &t.url).collect();
        urls.sort();
        urls.dedup();
        assert_eq!(urls.len(), r.tracks.len());
    }

    #[test]
    fn hls_monta_lista_de_pedacos() {
        let pl = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:10,\nseg1.m4s\n#EXTINF:10,\n/abs/seg2.m4s\n#EXTINF:5,\nhttps://cdn.x/seg3.m4s\n#EXT-X-ENDLIST\n";
        let parts = soundcloud::hls_parts_for_test("https://media.sc/a/b/playlist.m3u8?sig=1", pl);
        assert_eq!(parts, vec![
            "https://media.sc/a/b/init.mp4",
            "https://media.sc/a/b/seg1.m4s",
            "https://media.sc/abs/seg2.m4s",
            "https://cdn.x/seg3.m4s",
        ]);
    }

    #[test]
    fn escolhe_formato_sem_drm() {
        let t: Value = serde_json::json!({ "media": { "transcodings": [
            { "url": "a", "format": { "protocol": "ctr-encrypted-hls", "mime_type": "audio/mp4" } },
            { "url": "b", "format": { "protocol": "hls", "mime_type": "audio/mp4; codecs=\"mp4a.40.2\"" } },
            { "url": "c", "format": { "protocol": "hls", "mime_type": "audio/mpeg" } }
        ]}});
        assert_eq!(soundcloud::pick_for_test(&t), Some("c"));
        assert_eq!(soundcloud::playable_for_test(&t), vec!["c", "b"]);
        let so_drm: Value = serde_json::json!({ "media": { "transcodings": [
            { "url": "a", "format": { "protocol": "cbc-encrypted-hls", "mime_type": "audio/mp4" } }
        ]}});
        assert_eq!(soundcloud::pick_for_test(&so_drm), None);
    }

    #[test]
    #[ignore = "usa a internet"]
    fn ao_vivo_soundcloud_audio() {
        let mut tracks = search("soundcloud", "juice wrld").expect("busca no SoundCloud falhou").tracks;
        tracks.truncate(4);
        tracks.extend(search("soundcloud", "lofi beat").expect("busca no SoundCloud falhou").tracks.into_iter().take(3));
        let mut tocou = false;
        for t in tracks.iter() {
            match soundcloud_audio(&t.url) {
                Ok(bytes) => {
                    println!("áudio de '{}': {} KB, começa com {:02X?}", t.title, bytes.len() / 1024, &bytes[..8.min(bytes.len())]);
                    assert!(bytes.len() > 100 * 1024, "áudio pequeno demais");
                    tocou = true;
                    break;
                }
                Err(e) => println!("'{}' não tocou: {e}", t.title),
            }
        }
        assert!(tocou, "nenhuma das músicas pôde ser baixada");
    }

    #[test]
    #[ignore = "usa a internet"]
    fn ao_vivo_soundcloud() {
        let r = search("soundcloud", "juice wrld").expect("busca no SoundCloud falhou");
        println!("SoundCloud: {} faixas, {} artistas", r.tracks.len(), r.artists.len());
        for t in r.tracks.iter().take(3) {
            println!("  {} — {} ({})", t.title, t.artist, t.url);
        }
        assert!(!r.tracks.is_empty());
        assert!(r.tracks[0].url.starts_with("https://soundcloud.com/"));
        assert!(!r.artists.is_empty());
    }

    #[test]
    #[ignore = "usa a internet"]
    fn ao_vivo_clipe() {
        let p = search_page("ytmusic", "Juice WRLD Lucid Dreams", "videos", None).expect("busca de clipes falhou");
        println!("Clipe: {} vídeos, 1º: {} — {}", p.tracks.len(), p.tracks.first().map(|t| t.title.as_str()).unwrap_or("-"),
            p.tracks.first().map(|t| t.url.as_str()).unwrap_or("-"));
        assert!(!p.tracks.is_empty(), "nenhum clipe");
        assert!(p.tracks[0].url.contains("watch?v="));
    }

    #[test]
    #[ignore = "usa a internet"]
    fn ao_vivo_importar_playlists() {
        // Spotify: "Today's Top Hits" (pública, do próprio Spotify)
        match import_playlist("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M") {
            Ok(p) => println!("Importar spotify: '{}' com {} faixas, capa={}, 1ª: {} — {}", p.name, p.tracks.len(), p.cover.is_some(),
                p.tracks[0].title, p.tracks[0].artist),
            Err(e) => panic!("Importar spotify falhou: {e}"),
        }
        // YouTube Music: playlist pública
        match import_playlist("https://music.youtube.com/playlist?list=PL4fGSI1pDJn6puJdseH2Rt9sMvt9E2M4i") {
            Ok(p) => println!("Importar youtube: '{}' com {} faixas, capa={}, 1ª: {} — {}", p.name, p.tracks.len(), p.cover.is_some(),
                p.tracks[0].title, p.tracks[0].artist),
            Err(e) => panic!("Importar youtube falhou: {e}"),
        }
        // SoundCloud: pega uma playlist qualquer da busca e importa
        let found = soundcloud_any_playlist().expect("não achei playlist no SoundCloud pra testar");
        match import_playlist(&found) {
            Ok(p) => println!("Importar soundcloud: '{}' com {} faixas ({found})", p.name, p.tracks.len()),
            Err(e) => panic!("Importar soundcloud falhou: {e} ({found})"),
        }
    }

    #[test]
    #[ignore = "usa a internet"]
    fn ao_vivo_soundcloud_perfil() {
        // acha um perfil com curtidas públicas pela busca de usuários
        let id = soundcloud::client_id_for_test().expect("sem client_id");
        let t = http_get(&format!("https://api-v2.soundcloud.com/search/users?q=dj&limit=30&client_id={id}")).ok().expect("busca de perfis");
        let v: Value = serde_json::from_str(&t).unwrap();
        let link = v["collection"].as_array().unwrap().iter()
            .find(|u| u["likes_count"].as_i64().unwrap_or(0) > 30 && u["playlist_count"].as_i64().unwrap_or(0) > 0)
            .or_else(|| v["collection"].as_array().unwrap().iter().find(|u| u["likes_count"].as_i64().unwrap_or(0) > 30))
            .and_then(|u| u["permalink_url"].as_str()).map(String::from)
            .expect("nenhum perfil com curtidas na busca");
        let p = soundcloud_profile(&link).unwrap_or_else(|e| panic!("perfil falhou: {e} ({link})"));
        println!("Perfil SoundCloud: '{}' · {} curtidas · {} playlists ({link})", p.name, p.likes_count, p.playlists.len());
        for pl in p.playlists.iter().take(3) { println!("  playlist: {} ({} faixas, curtida={})", pl.name, pl.count, pl.liked); }
        // pelo link do perfil, pelo /likes e só pelo nome
        let name = link.trim_end_matches('/').rsplit('/').next().unwrap().to_string();
        for entrada in [link.clone(), format!("{link}/likes"), name] {
            let l = import_playlist(&entrada).or_else(|_| soundcloud::likes(&entrada)).unwrap_or_else(|e| panic!("curtidas falharam: {e} ({entrada})"));
            assert!(!l.tracks.is_empty());
            println!("Curtidas via '{entrada}': {} faixas, 1ª: {} — {}", l.tracks.len(), l.tracks[0].title, l.tracks[0].artist);
        }
    }

    fn soundcloud_any_playlist() -> Option<String> {
        let id = soundcloud::client_id_for_test()?;
        let t = http_get(&format!("https://api-v2.soundcloud.com/search/playlists?q=juice%20wrld&limit=5&client_id={id}")).ok()?;
        let v: Value = serde_json::from_str(&t).ok()?;
        v["collection"].as_array()?.iter().find(|p| p["track_count"].as_i64().unwrap_or(0) > 10)
            .and_then(|p| p["permalink_url"].as_str()).map(String::from)
    }

    #[test]
    fn radio_le_item_da_lista_do_youtube_music() {
        let it = serde_json::json!({
            "videoId": "abcdefghijk",
            "title": { "runs": [{ "text": "Lucid Dreams" }] },
            "longBylineText": { "runs": [{ "text": "Juice WRLD" }, { "text": " • " }, { "text": "Goodbye & Good Riddance" }] },
            "lengthText": { "runs": [{ "text": "3:59" }] },
            "thumbnail": { "thumbnails": [{ "url": "https://lh3.googleusercontent.com/x=w60-h60" }] }
        });
        let t = ytmusic::panel_track(&it).unwrap();
        assert_eq!((t.title.as_str(), t.artist.as_str(), t.duration_ms), ("Lucid Dreams", "Juice WRLD", Some(239_000)));
        assert!(t.url.ends_with("abcdefghijk"));
    }

    #[test]
    #[ignore = "usa a internet"]
    fn ao_vivo_radio() {
        let yt = radio("https://music.youtube.com/watch?v=mzB1VGEGcSU").unwrap_or_else(|e| panic!("rádio youtube: {e}"));
        println!("Rádio YouTube Music: {} músicas, 1ª: {} — {}", yt.len(), yt[0].title, yt[0].artist);
        assert!(yt.len() >= 5);
        let pl = soundcloud_any_playlist().expect("sem playlist pra achar uma música");
        let first = import_playlist(&pl).expect("playlist").tracks.remove(0);
        let sc = radio(&first.url).unwrap_or_else(|e| panic!("rádio soundcloud: {e} ({})", first.url));
        println!("Rádio SoundCloud: {} músicas, 1ª: {} — {}", sc.len(), sc[0].title, sc[0].artist);
        assert!(!sc.is_empty());
    }

    #[test]
    fn id_do_video_em_todo_tipo_de_link() {
        for u in [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=RDAMVMdQw4w9WgXcQ",
            "https://youtu.be/dQw4w9WgXcQ?si=abc",
            "https://www.youtube.com/shorts/dQw4w9WgXcQ",
            "https://m.youtube.com/watch?feature=share&v=dQw4w9WgXcQ",
        ] {
            assert_eq!(youtube_video_id(u).as_deref(), Some("dQw4w9WgXcQ"), "{u}");
        }
        assert_eq!(youtube_video_id("https://www.youtube.com/playlist?list=PL123"), None);
        assert_eq!(youtube_video_id("https://soundcloud.com/x/y"), None);
    }

    #[test]
    #[ignore = "usa a internet"]
    fn ao_vivo_tocar_pelo_link() {
        let yt = track_from_link("https://youtu.be/dQw4w9WgXcQ").unwrap_or_else(|e| panic!("youtube: {e}"));
        println!("Link YouTube: {} — {} ({})", yt.track.title, yt.track.artist, yt.track.url);
        assert!(yt.track.title.to_lowercase().contains("never"));
        let pl = soundcloud_any_playlist().expect("sem playlist pra achar uma música");
        let first = import_playlist(&pl).expect("playlist").tracks.remove(0);
        let sc = track_from_link(&first.url).unwrap_or_else(|e| panic!("soundcloud: {e} ({})", first.url));
        println!("Link SoundCloud: {} — {} ({})", sc.track.title, sc.track.artist, sc.track.url);
        assert!(track_from_link(&pl).is_err(), "playlist não é música");
    }

    #[test]
    fn reconhece_links_de_playlist() {
        assert_eq!(classify_link("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=abc"),
            Some(("spotify", "playlist".into(), "37i9dQZF1DXcBWIGoYBM5M".into())));
        assert_eq!(classify_link("https://open.spotify.com/intl-pt/album/4yP0hdKOZPNshxUOjY0cZj").map(|x| x.1), Some("album".into()));
        assert_eq!(classify_link("spotify:playlist:abc").map(|x| x.2), Some("abc".into()));
        assert_eq!(classify_link("https://open.spotify.com/track/xyz"), None);
        assert_eq!(classify_link("https://music.youtube.com/playlist?list=PLabc&si=1").map(|x| x.2), Some("PLabc".into()));
        assert_eq!(classify_link("https://www.youtube.com/watch?v=x&list=PLz").map(|x| x.2), Some("PLz".into()));
        assert_eq!(classify_link("https://soundcloud.com/user/sets/minha?si=1").map(|x| x.2), Some("https://soundcloud.com/user/sets/minha".into()));
        assert_eq!(classify_link("bom dia"), None);
    }

    #[test]
    fn le_embed_do_spotify() {
        let html = r#"<html><script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"state":{"data":{"entity":{
            "name":"Minha playlist","coverArt":{"sources":[{"url":"https://i.scdn.co/a","width":300},{"url":"https://i.scdn.co/b","width":640}]},
            "trackList":[{"uri":"spotify:track:111","title":"Lucid Dreams","subtitle":"Juice WRLD","duration":239836},
                         {"uri":"spotify:episode:9","title":"podcast","subtitle":"x"}]}}}}}}</script></html>"#;
        let v = spotify::next_data(html).unwrap();
        let p = spotify::parse(&v, "playlist", "abc").unwrap();
        assert_eq!(p.name, "Minha playlist");
        assert_eq!(p.cover.as_deref(), Some("https://i.scdn.co/b"));
        assert_eq!(p.tracks.len(), 1);
        assert_eq!(p.tracks[0].url, "https://open.spotify.com/track/111");
        assert_eq!(p.tracks[0].duration_ms, Some(239836));
        assert_eq!(p.open_url, "spotify:playlist:abc");
    }

    #[test]
    #[ignore = "usa a internet"]
    fn ao_vivo_busca_completa() {
        for svc in ["soundcloud", "ytmusic"] {
            let p1 = search_page(svc, "juice wrld", "tracks", None).expect("busca completa falhou");
            let mut total = p1.tracks.len();
            let mut next = p1.next.clone();
            if let Some(c) = &next {
                let p2 = search_page(svc, "juice wrld", "tracks", Some(c)).expect("página 2 falhou");
                total += p2.tracks.len();
                next = p2.next;
            }
            let a = search_page(svc, "juice wrld", "artists", None).expect("artistas falhou");
            println!(
                "Busca completa {svc}: {} faixas na 1ª página, {total} em 2 páginas, {} artistas, mais={}",
                p1.tracks.len(),
                a.artists.len(),
                next.is_some()
            );
            assert!(p1.tracks.len() >= 10, "{svc}: poucas faixas");
            assert!(p1.next.is_some(), "{svc}: sem 'carregar mais'");
            assert!(total > p1.tracks.len(), "{svc}: página 2 vazia");
            assert!(!a.artists.is_empty(), "{svc}: sem artistas");
        }
    }

    #[test]
    #[ignore = "usa a internet"]
    fn ao_vivo_albuns() {
        for svc in ["ytmusic", "soundcloud"] {
            let p = search_page(svc, "juice wrld", "albums", None).unwrap_or_else(|e| panic!("{svc}: álbuns falhou: {e}"));
            println!("Álbuns {svc}: {} (mais={})", p.albums.len(), p.next.is_some());
            for a in p.albums.iter().take(3) {
                println!("  {} — {} ({:?}) {}", a.name, a.artist, a.year, a.url);
            }
            assert!(!p.albums.is_empty(), "{svc}: nenhum álbum");
            let first = &p.albums[0];
            let pl = import_playlist(&first.url).unwrap_or_else(|e| panic!("{svc}: abrir o álbum falhou: {e} ({})", first.url));
            println!("  abriu '{}' com {} faixas", pl.name, pl.tracks.len());
            assert!(!pl.tracks.is_empty());
        }
    }

    #[test]
    #[ignore = "usa a internet"]
    fn ao_vivo_ytmusic() {
        let r = search("ytmusic", "juice wrld lucid dreams").expect("busca no YouTube Music falhou");
        println!("YouTube Music: {} faixas, {} artistas", r.tracks.len(), r.artists.len());
        for t in r.tracks.iter().take(3) {
            println!("  {} — {} ({})", t.title, t.artist, t.url);
        }
        assert!(r.tracks.len() >= 3);
        assert!(r.tracks.iter().any(|t| t.artist.to_lowercase().contains("juice")));
        assert!(r.tracks.iter().any(|t| t.cover.is_some()));
    }
}
