//! Resolución de los enlaces externos que devuelve `get_episode_links`.
//!
//! Magma no reproduce el `id` del episodio contra `/stream/gen`: para series
//! pide la lista de servidores del panel y resuelve el primero que entienda.
//! Acá se replica el caso más común (DoodStream y sus mirrors) y se dejan los
//! enlaces directos (`mp4`/`m3u8`) tal como vienen.

use curl::easy::{Easy, List};
use rusty_core::model::{Playlist, Stream};
use rusty_core::xtream;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use url::Url;

const BROWSER_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
     (KHTML, like Gecko) Chrome/129.0.0.0 Safari/537.36";

/// Hosts de DoodStream y sus mirrors. Todos usan el mismo `pass_md5`.
const DOOD_HOSTS: &[&str] = &[
    "doodstream.com",
    "dooood.com",
    "dood.ws",
    "doods.pro",
    "ds2play.com",
    "d000d.com",
    "dood.li",
    "dooodster.com",
    "do7go.com",
    "playmogo.com",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedMedia {
    pub url: String,
    pub headers: Vec<(String, String)>,
}

/// Pide `get_episode_links` y resuelve el primer enlace reproducible.
///
/// Prefiere audio latino y después cualquier otro idioma. Los enlaces que no
/// se pueden resolver (dominios caídos, players desconocidos) se saltean.
pub fn resolve_series_episode(
    playlist: &Playlist,
    stream: &Stream,
) -> Result<ResolvedMedia, String> {
    let series_id = stream
        .series_id
        .ok_or_else(|| "El episodio no tiene id de serie".to_string())?;
    let season = stream
        .season
        .ok_or_else(|| "El episodio no tiene temporada".to_string())?;
    let episode = stream
        .episode
        .ok_or_else(|| "El episodio no tiene número".to_string())?;

    let url = xtream::episode_links_url(playlist, series_id, season, episode);
    let value = fetch_json(&url)?;
    let links = xtream::parse_episode_links(&value);
    if links.is_empty() {
        return Err("El panel no devolvió servidores para este episodio".into());
    }
    resolve_first(links, "Ningún servidor del episodio respondió")
}

/// Pide `get_vod_links` y resuelve el primer enlace reproducible.
///
/// Las películas usan el mismo formato de servidores externos que los
/// episodios. Se prefiere latino y calidad HD, pero si solo hay CAM se usa.
pub fn resolve_movie(playlist: &Playlist, stream: &Stream) -> Result<ResolvedMedia, String> {
    let url = xtream::vod_links_url(playlist, stream.id);
    let value = fetch_json(&url)?;
    let links = xtream::parse_episode_links(&value);
    if links.is_empty() {
        return Err("El panel no devolvió servidores para esta película".into());
    }
    resolve_first(links, "Ningún servidor de la película respondió")
}

fn resolve_first(
    mut links: Vec<xtream::EpisodeLink>,
    empty_message: &str,
) -> Result<ResolvedMedia, String> {
    links.sort_by_key(|link| {
        (
            language_rank(&link.language),
            quality_rank(&link.quality),
        )
    });
    let mut errors = Vec::new();
    for link in links {
        match resolve_link(&link.url) {
            Ok(media) => return Ok(media),
            Err(error) => errors.push(format!("{}: {error}", host_of(&link.url))),
        }
    }
    if errors.is_empty() {
        return Err(empty_message.to_string());
    }
    // El estado de la UI no es infinito: mostramos los primeros intentos.
    errors.truncate(4);
    Err(format!("{empty_message} ({})", errors.join("; ")))
}

fn fetch_json(url: &str) -> Result<serde_json::Value, String> {
    let delays = [1u64, 2, 3, 5];
    let mut last = String::from("sin respuesta del panel");
    for attempt in 0..=delays.len() {
        match crate::get_json_once(url) {
            Ok(value) => return Ok(value),
            Err(error) => last = error,
        }
        if let Some(delay) = delays.get(attempt) {
            std::thread::sleep(Duration::from_secs(*delay));
        }
    }
    Err(last)
}

/// Resuelve un enlace de `get_episode_links` / `get_vod_links`.
fn resolve_link(raw: &str) -> Result<ResolvedMedia, String> {
    let url = Url::parse(raw).map_err(|error| format!("URL inválida: {error}"))?;
    let host = url
        .host_str()
        .ok_or_else(|| "El enlace no tiene host".to_string())?
        .to_ascii_lowercase();
    let bare_host = host.strip_prefix("www.").unwrap_or(&host);
    let referer = format!("https://{host}/");

    if is_direct_media(&url) {
        return Ok(ResolvedMedia {
            url: raw.to_string(),
            headers: browser_headers(&referer),
        });
    }
    if DOOD_HOSTS.iter().any(|known| *known == bare_host) {
        return resolve_dood(raw, &host);
    }
    Err(format!("Servidor no soportado: {bare_host}"))
}

fn is_direct_media(url: &Url) -> bool {
    let path = url.path().to_ascii_lowercase();
    [".mp4", ".m3u8", ".mkv", ".webm", ".ts"]
        .iter()
        .any(|extension| path.ends_with(extension))
}

fn browser_headers(referer: &str) -> Vec<(String, String)> {
    vec![
        ("User-Agent".to_string(), BROWSER_UA.to_string()),
        ("Referer".to_string(), referer.to_string()),
        ("Accept".to_string(), "*/*".to_string()),
    ]
}

/// DoodStream: la página `/e/<id>` tiene la ruta `pass_md5` y un token.
/// Esa ruta devuelve la base del MP4; se le agrega un sufijo aleatorio y el
/// token con vencimiento, igual que hace el player web.
fn resolve_dood(embed: &str, host: &str) -> Result<ResolvedMedia, String> {
    let referer = format!("https://{host}/");
    let page = http_get(embed, &[("Referer", &referer)])
        .map_err(|error| format!("página del player: {error}"))?;
    let pass_path = extract_pass_path(&page)
        .ok_or_else(|| "el video no está disponible en este servidor".to_string())?;
    let token = extract_token(&page)
        .ok_or_else(|| "el video no está disponible en este servidor".to_string())?;

    let pass_url = if pass_path.starts_with("http://") || pass_path.starts_with("https://") {
        pass_path
    } else {
        format!("https://{host}{pass_path}")
    };
    // El player usa la variante /d/ como Referer del pass_md5.
    let pass_referer = embed.replace("/e/", "/d/");
    let base = http_get(
        &pass_url,
        &[
            ("Referer", &pass_referer),
            ("X-Requested-With", "XMLHttpRequest"),
        ],
    )
    .map_err(|error| format!("pass_md5: {error}"))?;
    let base = base.trim();
    if !(base.starts_with("http://") || base.starts_with("https://")) {
        return Err("DoodStream: pass_md5 no devolvió una URL".into());
    }

    let expiry = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let final_url = format!(
        "{}{}?token={}&expiry={}",
        base,
        random_token(10),
        token,
        expiry
    );
    validate_media(&final_url, &referer)?;

    Ok(ResolvedMedia {
        url: final_url,
        headers: browser_headers(&referer),
    })
}

/// Los hosts de video están detrás de Cloudflare y rechazan el fingerprint
/// TLS de rustls. libcurl (el mismo motor que el comando `curl`) sí pasa el
/// challenge, así que los enlaces externos se piden con libcurl.
fn curl_get(url: &str, headers: &[(&str, &str)]) -> Result<(u32, Vec<u8>), String> {
    let mut easy = Easy::new();
    easy.url(url).map_err(|error| format!("URL inválida: {error}"))?;
    easy.follow_location(true)
        .map_err(|error| format!("curl: {error}"))?;
    easy.useragent(BROWSER_UA)
        .map_err(|error| format!("curl: {error}"))?;
    easy.timeout(Duration::from_secs(20))
        .map_err(|error| format!("curl: {error}"))?;
    let mut list = List::new();
    list.append("Accept-Language: es-419,es;q=0.9")
        .map_err(|error| format!("curl: {error}"))?;
    for (key, value) in headers {
        list.append(&format!("{key}: {value}"))
            .map_err(|error| format!("curl: {error}"))?;
    }
    easy.http_headers(list)
        .map_err(|error| format!("curl: {error}"))?;

    let mut body = Vec::new();
    {
        let mut transfer = easy.transfer();
        transfer
            .write_function(|data| {
                body.extend_from_slice(data);
                Ok(data.len())
            })
            .map_err(|error| format!("curl: {error}"))?;
        transfer
            .perform()
            .map_err(|error| format!("No se pudo conectar con {}: {error}", host_of(url)))?;
    }
    let code = easy.response_code().unwrap_or(0);
    Ok((code, body))
}

fn http_get(url: &str, headers: &[(&str, &str)]) -> Result<String, String> {
    let (code, body) = curl_get(url, headers)?;
    if !(200..300).contains(&code) {
        let snippet: String = String::from_utf8_lossy(&body).chars().take(160).collect();
        return Err(format!(
            "El servidor respondió HTTP {code} ({}) {snippet}",
            host_of(url)
        ));
    }
    String::from_utf8(body).map_err(|error| format!("Respuesta inválida: {error}"))
}

fn host_of(url: &str) -> String {
    Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or_else(|| url.to_string())
}

/// Comprueba que la URL final sea video antes de entregársela a mpv.
fn validate_media(url: &str, referer: &str) -> Result<(), String> {
    let mut easy = Easy::new();
    easy.url(url).map_err(|error| format!("URL inválida: {error}"))?;
    easy.follow_location(true)
        .map_err(|error| format!("curl: {error}"))?;
    easy.useragent(BROWSER_UA)
        .map_err(|error| format!("curl: {error}"))?;
    easy.referer(referer)
        .map_err(|error| format!("curl: {error}"))?;
    easy.nobody(true).map_err(|error| format!("curl: {error}"))?;
    easy.timeout(Duration::from_secs(20))
        .map_err(|error| format!("curl: {error}"))?;
    let mut list = List::new();
    list.append("Accept: */*")
        .map_err(|error| format!("curl: {error}"))?;
    easy.http_headers(list)
        .map_err(|error| format!("curl: {error}"))?;
    {
        let transfer = easy.transfer();
        transfer
            .perform()
            .map_err(|error| format!("No se pudo abrir el video resuelto ({error})"))?;
    }
    let code = easy.response_code().unwrap_or(0);
    // Algunos CDN no permiten HEAD; si el pass_md5 ya devolvió una URL,
    // aceptamos el 405 y dejamos que mpv lo intente.
    if (200..300).contains(&code) || code == 405 {
        Ok(())
    } else {
        Err(format!("El video respondió HTTP {code} ({})", host_of(url)))
    }
}

/// Ruta `pass_md5` dentro de la página de DoodStream.
fn extract_pass_path(page: &str) -> Option<String> {
    let start = page.find("/pass_md5/")?;
    let rest = &page[start..];
    let end = rest
        .find(|c: char| c == '\'' || c == '"' || c == ' ' || c == '?' || c == '<')
        .unwrap_or(rest.len());
    let path = &rest[..end];
    (!path.is_empty()).then(|| path.to_string())
}

/// Token de sesión del player (`token=...`).
fn extract_token(page: &str) -> Option<String> {
    let start = page.find("token=")? + "token=".len();
    let token: String = page[start..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    (!token.is_empty()).then_some(token)
}

/// Sufijo aleatorio de 10 caracteres que espera el CDN de DoodStream.
fn random_token(len: usize) -> String {
    const ALPHABET: &[u8] =
        b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut state = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0x9e37_79b9_7f4a_7c15)
        ^ (u64::from(std::process::id()) << 32);
    if state == 0 {
        state = 0x9e37_79b9_7f4a_7c15;
    }
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            ALPHABET[(state as usize) % ALPHABET.len()] as char
        })
        .collect()
}

fn language_rank(language: &str) -> u8 {
    let language = language.to_ascii_lowercase();
    if language.contains("latino")
        || language.contains("español")
        || language.contains("spanish")
        || language == "es"
    {
        0
    } else if language.contains("english") || language == "en" {
        2
    } else {
        1
    }
}

fn quality_rank(quality: &str) -> u8 {
    let quality = quality.to_ascii_lowercase();
    if quality.contains("4k") || quality.contains("fhd") || quality == "hd" {
        0
    } else if quality.contains("sd") {
        1
    } else if quality.contains("cam") {
        3
    } else {
        2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extrae_pass_y_token() {
        let page = r#"<script>$.get('/pass_md5/abc/def', function(data) {
            var token = "token=80y9xf3dox4ga0u09xc9wbnl";
        });</script>"#;
        assert_eq!(extract_pass_path(page).as_deref(), Some("/pass_md5/abc/def"));
        assert_eq!(extract_token(page).as_deref(), Some("80y9xf3dox4ga0u09xc9wbnl"));
    }

    #[test]
    fn prefiere_latino() {
        assert!(language_rank("latino") < language_rank("english"));
        assert!(language_rank("es") < language_rank(""));
        assert!(language_rank("") < language_rank("english"));
    }

    #[test]
    fn prefiere_hd_sobre_cam() {
        assert!(quality_rank("HD") < quality_rank("CAM"));
        assert!(quality_rank("FHD") < quality_rank("SD"));
        assert!(quality_rank("SD") < quality_rank("CAM"));
    }

    #[test]
    fn token_aleatorio_tiene_largo_y_es_alfanumerico() {
        let token = random_token(10);
        assert_eq!(token.len(), 10);
        assert!(token.chars().all(|c| c.is_ascii_alphanumeric()));
    }

    #[test]
    fn reconoce_enlaces_directos() {
        let url = Url::parse("https://cdn.example/peli.mp4?x=1").unwrap();
        assert!(is_direct_media(&url));
        let url = Url::parse("https://cdn.example/vivo.m3u8").unwrap();
        assert!(is_direct_media(&url));
        let url = Url::parse("https://playmogo.com/e/abc").unwrap();
        assert!(!is_direct_media(&url));
    }

    /// Prueba real, opcional: `RUSTY_TEST_DOOD_URL=https://playmogo.com/e/...`
    /// `cargo test -p rusty-app resuelve_dood_real -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn resuelve_dood_real() {
        let embed = std::env::var("RUSTY_TEST_DOOD_URL")
            .expect("definí RUSTY_TEST_DOOD_URL con un enlace /e/ de DoodStream");
        let url = Url::parse(&embed).unwrap();
        let host = url.host_str().unwrap().to_string();
        let media = resolve_dood(&embed, &host).expect("debería resolver el video");
        println!("{}", media.url);
        assert!(media.url.starts_with("http"));
    }

    /// Prueba real del camino completo: panel → get_episode_links → DoodStream.
    /// `RUSTY_TEST_HOST=... RUSTY_TEST_USER=... RUSTY_TEST_PASS=... \
    ///  RUSTY_TEST_SERIES=4616 RUSTY_TEST_SEASON=1 RUSTY_TEST_EPISODE=1 \
    ///  cargo test -p rusty-app resuelve_episodio_real -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn resuelve_episodio_real() {
        use rusty_core::model::MediaType;
        let host = std::env::var("RUSTY_TEST_HOST").expect("RUSTY_TEST_HOST");
        let user = std::env::var("RUSTY_TEST_USER").expect("RUSTY_TEST_USER");
        let pass = std::env::var("RUSTY_TEST_PASS").expect("RUSTY_TEST_PASS");
        let series = std::env::var("RUSTY_TEST_SERIES")
            .expect("RUSTY_TEST_SERIES")
            .parse()
            .unwrap();
        let season = std::env::var("RUSTY_TEST_SEASON")
            .expect("RUSTY_TEST_SEASON")
            .parse()
            .unwrap();
        let episode = std::env::var("RUSTY_TEST_EPISODE")
            .expect("RUSTY_TEST_EPISODE")
            .parse()
            .unwrap();
        let playlist = Playlist::xtream(host, "test", user, pass);
        let stream = Stream {
            kind: MediaType::Series,
            series_id: Some(series),
            season: Some(season),
            episode: Some(episode),
            ..Default::default()
        };
        let media = resolve_series_episode(&playlist, &stream).expect("debería resolver el episodio");
        println!("{}", media.url);
        assert!(media.url.starts_with("http"));
    }

    /// Prueba real de película: `RUSTY_TEST_HOST/USER/PASS` + `RUSTY_TEST_MOVIE`.
    #[test]
    #[ignore]
    fn resuelve_pelicula_real() {
        use rusty_core::model::MediaType;
        let host = std::env::var("RUSTY_TEST_HOST").expect("RUSTY_TEST_HOST");
        let user = std::env::var("RUSTY_TEST_USER").expect("RUSTY_TEST_USER");
        let pass = std::env::var("RUSTY_TEST_PASS").expect("RUSTY_TEST_PASS");
        let movie = std::env::var("RUSTY_TEST_MOVIE")
            .expect("RUSTY_TEST_MOVIE")
            .parse()
            .unwrap();
        let playlist = Playlist::xtream(host, "test", user, pass);
        let stream = Stream {
            id: movie,
            kind: MediaType::Movie,
            ..Default::default()
        };
        let media = resolve_movie(&playlist, &stream).expect("debería resolver la película");
        println!("{}", media.url);
        assert!(media.url.starts_with("http"));
    }
}
