//! Cliente del protocolo Xtream Codes (`player_api.php`).
//!
//! El APK es tolerante a las inconsistencias típicas de los paneles: números
//! que llegan como string, campos vacíos, nombres alternativos. Acá se replica
//! esa tolerancia.

use crate::headers;
use crate::model::{Category, Episode, MediaType, MovieInfo, Playlist, Season, Series, SeriesInfo, Stream};
use serde_json::Value;
use url::form_urlencoded::Serializer;

/// URL de respaldo en formato M3U+ para paneles que no exponen bien el API.
///
/// Es el mismo formato que usan Magma Player y Smarters:
/// `{host}/get.php?username=…&password=…&type=m3u_plus&output=ts`.
pub fn m3u_plus_url(playlist: &Playlist) -> String {
    let mut query = Serializer::new(String::new());
    query.append_pair("username", &playlist.username);
    query.append_pair("password", &playlist.password);
    query.append_pair("type", "m3u_plus");
    query.append_pair("output", "ts");
    format!("{}/get.php?{}", playlist.host(), query.finish())
}

/// URL base del API para una lista Xtream.
pub fn api_url(playlist: &Playlist, action: &str, extra: &[(&str, &str)]) -> String {
    let mut query = Serializer::new(String::new());
    query.append_pair("username", &playlist.username);
    query.append_pair("password", &playlist.password);
    query.append_pair("action", action);
    for (key, value) in extra {
        query.append_pair(key, value);
    }
    format!("{}/player_api.php?{}", playlist.host(), query.finish())
}

/// Endpoint que genera la URL/token de una sesión de vivo:
/// `POST {host}/stream/gen/{id}`.
pub fn stream_gen_url(playlist: &Playlist, id: i64) -> String {
    format!("{}/stream/gen/{}", playlist.host(), id)
}

/// Ruta de streaming que usa este tipo de panel para el vivo:
/// `{host}/stream/secure/{token}/{id}.m3u8`.
///
/// El `token` suele ser el `license` que devuelve `get_live_streams`; si no
/// viene, se usa el propio `id`.
pub fn secure_live_url(playlist: &Playlist, token: i64, id: i64) -> String {
    let token = if token > 0 { token } else { id };
    format!(
        "{}/stream/secure/{}/{}.m3u8",
        playlist.stream_host(),
        token,
        id
    )
}

/// URL de un canal en vivo: `{host}/live/{user}/{pass}/{id}.{ext}`.
pub fn live_url(playlist: &Playlist, id: i64, extension: &str) -> String {
    format!(
        "{}/live/{}/{}/{}.{}",
        playlist.stream_host(),
        playlist.username,
        playlist.password,
        id,
        extension
    )
}

/// URL de una película.
///
/// Magma usa la misma ruta `/live/` que para los canales; se mantiene como
/// fallback porque muchos paneles la aceptan. Si el panel informa
/// `direct_source` o `url`, esos tienen prioridad.
pub fn vod_url(playlist: &Playlist, id: i64, extension: &str) -> String {
    format!(
        "{}/live/{}/{}/{}.{}",
        playlist.stream_host(),
        playlist.username,
        playlist.password,
        id,
        extension
    )
}

/// URL de un episodio.
pub fn series_url(playlist: &Playlist, episode_id: i64, extension: &str) -> String {
    format!(
        "{}/series/{}/{}/{}.{}",
        playlist.stream_host(),
        playlist.username,
        playlist.password,
        episode_id,
        extension
    )
}

/// Enlace externo que devuelve `get_episode_links` para un episodio.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EpisodeLink {
    pub id: i64,
    pub url: String,
    pub language: String,
    pub quality: String,
    pub resolution: String,
}

/// URL del endpoint que lista los servidores de un episodio.
///
/// Ojo: `episode` es el número de episodio, no el `id` del episodio.
pub fn episode_links_url(
    playlist: &Playlist,
    series_id: i64,
    season: i32,
    episode: i32,
) -> String {
    let series_id = series_id.to_string();
    let season = season.to_string();
    let episode = episode.to_string();
    api_url(
        playlist,
        "get_episode_links",
        &[
            ("serie", &series_id),
            ("season", &season),
            ("episode", &episode),
        ],
    )
}

/// URL del endpoint que lista los servidores de una película.
pub fn vod_links_url(playlist: &Playlist, vod_id: i64) -> String {
    let vod_id = vod_id.to_string();
    api_url(playlist, "get_vod_links", &[("vod_id", &vod_id)])
}

/// Parsea la respuesta de `get_episode_links` / `get_vod_links` (un array
/// de servidores con la misma forma).
pub fn parse_episode_links(value: &Value) -> Vec<EpisodeLink> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let url = get_string(item, &["url"])?;
                    let url = url.trim();
                    if url.is_empty() {
                        return None;
                    }
                    Some(EpisodeLink {
                        id: get_i64_multi(item, &["id"]),
                        url: url.to_string(),
                        language: get_string(item, &["language"]).unwrap_or_default(),
                        quality: get_string(item, &["quality"]).unwrap_or_default(),
                        resolution: get_string(item, &["resolution"]).unwrap_or_default(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_categories(value: &Value, kind: MediaType) -> Vec<Category> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let id = get_i64_multi(item, &["category_id", "id"]);
                    let name = get_string(item, &["category_name", "name"])?;
                    Some(Category { id, name, kind })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_live_streams(value: &Value, playlist: &Playlist) -> Vec<Stream> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let id = get_i64_multi(item, &["stream_id", "id", "a"]);
                    let name = get_string(item, &["name", "b"])?;
                    let extension =
                        get_string(item, &["container_extension"]).unwrap_or_else(|| "mp4".into());
                    let direct = get_string(item, &["direct_source", "url", "d"])
                        .filter(|url| !url.trim().is_empty());
                    let has_direct_url = direct.is_some();
                    let url = direct.unwrap_or_else(|| {
                        let license = get_i64_multi(item, &["license"]);
                        secure_live_url(playlist, license, id)
                    });
                    let headers = get_string(item, &["header"])
                        .map(|raw| headers::parse_header_block(&raw))
                        .unwrap_or_default();
                    Some(Stream {
                        id,
                        name,
                        url,
                        logo: normalize_image(get_string(item, &["stream_icon", "img", "c"])),
                        group: None,
                        kind: MediaType::Live,
                        category_id: get_i64_multi(item, &["category_id", "category"]),
                        headers,
                        container: Some(extension.clone()),
                        extension: Some(extension),
                        has_direct_url,
                        year: None,
                        rating: None,
                        series_id: None,
                        season: None,
                        episode: None,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_vod_streams(value: &Value, playlist: &Playlist) -> Vec<Stream> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let id = get_i64_multi(item, &["stream_id", "id", "a"]);
                    let name = get_string(item, &["name", "b"])?;
                    let extension =
                        get_string(item, &["container_extension"]).unwrap_or_else(|| "mp4".into());
                    let direct = get_string(item, &["direct_source", "url", "d"])
                        .filter(|url| !url.trim().is_empty());
                    let has_direct_url = direct.is_some();
                    let url = direct.unwrap_or_else(|| vod_url(playlist, id, &extension));
                    let headers = get_string(item, &["header"])
                        .map(|raw| headers::parse_header_block(&raw))
                        .unwrap_or_default();
                    Some(Stream {
                        id,
                        name,
                        url,
                        logo: normalize_image(get_string(item, &["stream_icon", "poster", "img", "c"])),
                        group: None,
                        kind: MediaType::Movie,
                        category_id: vod_category(item),
                        headers,
                        container: Some(extension.clone()),
                        extension: Some(extension),
                        has_direct_url,
                        year: get_string(item, &["release", "year"]).and_then(|value| {
                            value
                                .split(|c: char| !c.is_ascii_digit())
                                .find(|part| part.len() == 4)
                                .and_then(|part| part.parse().ok())
                        }),
                        rating: get_string(item, &["rating_5based", "rating"])
                            .and_then(|value| value.parse::<f32>().ok())
                            .filter(|value| *value > 0.0),
                        series_id: None,
                        season: None,
                        episode: None,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_series(value: &Value, _playlist: &Playlist) -> Vec<Series> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let id = get_i64_multi(item, &["series_id", "id"]);
                    let name = get_string(item, &["name"])?;
                    Some(Series {
                        id,
                        name,
                        cover: normalize_image(get_string(item, &["cover", "stream_icon"])),
                        plot: get_string(item, &["plot"]),
                        category_id: get_i64_multi(item, &["category_id"]),
                        episodes: Vec::new(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_vod_info(value: &Value) -> MovieInfo {
    let info = value
        .get("info")
        .or_else(|| value.get("movie_data"))
        .cloned()
        .unwrap_or(Value::Null);
    MovieInfo {
        plot: get_string(&info, &["plot", "description", "overview"]),
        cast: get_string(&info, &["cast", "actors"]),
        director: get_string(&info, &["director"]),
        genre: get_string(&info, &["genre", "genres"]),
        release_date: get_string(&info, &["releasedate", "release_date", "releaseDate"]),
        duration: get_string(&info, &["duration", "episode_run_time"]),
        rating: get_string(&info, &["rating", "rating_5based"]),
        cover: normalize_image(get_string(&info, &["movie_image", "cover", "stream_icon"])),
    }
}

pub fn parse_series_info(value: &Value) -> SeriesInfo {
    let info = value.get("info").cloned().unwrap_or(Value::Null);
    let series = Series {
        id: get_i64_multi(&info, &["series_id", "id"]),
        name: get_string(&info, &["name"]).unwrap_or_default(),
        cover: normalize_image(get_string(&info, &["cover"])),
        plot: get_string(&info, &["plot"]),
        category_id: get_i64_multi(&info, &["category_id"]),
        episodes: Vec::new(),
    };

    let mut seasons = Vec::new();
    if let Some(episodes) = value.get("episodes").and_then(Value::as_object) {
        for (season_key, list) in episodes {
            let number = season_key.parse::<i32>().unwrap_or(0);
            let episodes = list
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .map(|item| Episode {
                            id: get_i64_multi(item, &["id", "episode_id"]),
                            season: get_i64_multi(item, &["season"])
                                .try_into()
                                .unwrap_or(number),
                            number: get_i64_multi(item, &["episode_num", "num"])
                                .try_into()
                                .unwrap_or(0),
                            title: get_string(item, &["title", "name"]).unwrap_or_default(),
                            container: get_string(item, &["container_extension"]),
                            duration_secs: {
                                let seconds = get_i64_multi(item, &["duration_secs"]);
                                (seconds > 0).then_some(seconds)
                            },
                        })
                        .collect()
                })
                .unwrap_or_default();
            seasons.push(Season { number, episodes });
        }
    }
    seasons.sort_by_key(|season| season.number);

    SeriesInfo { info: series, seasons }
}

/// Los paneles suelen devolver rutas relativas de TMDB (`/abc.jpg`).
fn normalize_image(raw: Option<String>) -> Option<String> {
    let raw = raw?;
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.starts_with("http://") || raw.starts_with("https://") {
        return Some(raw.to_string());
    }
    if raw.starts_with('/') {
        return Some(format!("https://image.tmdb.org/t/p/w185{raw}"));
    }
    Some(format!("https://image.tmdb.org/t/p/w185/{raw}"))
}

/// Categoría de una película: `category_id` o el primer id de `categories_ids`.
fn vod_category(item: &Value) -> i64 {
    let direct = get_i64_multi(item, &["category_id", "category"]);
    if direct != 0 {
        return direct;
    }
    if let Some(list) = get_string(item, &["categories_ids", "categories_id"]) {
        if let Some(first) = list.split(',').next() {
            return first.trim().parse().unwrap_or(0);
        }
    }
    0
}

fn get_string(value: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        let Some(field) = value.get(*key) else {
            continue;
        };
        match field {
            Value::String(text) if !text.trim().is_empty() => return Some(text.clone()),
            Value::Number(number) => return Some(number.to_string()),
            _ => {}
        }
    }
    None
}

fn get_i64_multi(value: &Value, keys: &[&str]) -> i64 {
    for key in keys {
        if let Some(field) = value.get(*key) {
            if let Some(number) = as_i64(field) {
                return number;
            }
        }
    }
    0
}

fn as_i64(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64().or_else(|| {
            number
                .as_f64()
                .and_then(|float| if float.is_finite() { Some(float as i64) } else { None })
        }),
        Value::String(text) => {
            let text = text.trim();
            if text.is_empty() {
                Some(0)
            } else {
                text.parse::<i64>()
                    .ok()
                    .or_else(|| text.parse::<f64>().ok().map(|float| float as i64))
            }
        }
        Value::Bool(flag) => Some(i64::from(*flag)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn playlist() -> Playlist {
        Playlist::xtream("panel.example", "Panel", "user", "pass")
    }

    #[test]
    fn url_del_api() {
        let url = api_url(&playlist(), "get_live_streams", &[]);
        assert_eq!(
            url,
            "http://panel.example/player_api.php?username=user&password=pass&action=get_live_streams"
        );
    }

    #[test]
    fn url_del_generador_de_sesion() {
        assert_eq!(
            stream_gen_url(&playlist(), 635),
            "http://panel.example/stream/gen/635"
        );
    }

    #[test]
    fn url_secure_de_vivo() {
        let playlist = playlist();
        assert_eq!(
            secure_live_url(&playlist, 635, 635),
            "http://panel.example/stream/secure/635/635.m3u8"
        );
        assert_eq!(
            secure_live_url(&playlist, 0, 874),
            "http://panel.example/stream/secure/874/874.m3u8"
        );
        let value = json!([{"stream_id": 10, "name": "Canal", "license": 10, "category_id": 5}]);
        let streams = parse_live_streams(&value, &playlist);
        assert_eq!(
            streams[0].url,
            "http://panel.example/stream/secure/10/10.m3u8"
        );
    }

    #[test]
    fn host_de_streaming_alternativo() {
        let mut playlist = playlist();
        playlist.stream_base = "http://stream.example:8080".into();
        assert_eq!(
            live_url(&playlist, 10, "m3u8"),
            "http://stream.example:8080/live/user/pass/10.m3u8"
        );
        assert_eq!(
            api_url(&playlist, "get_live_streams", &[]),
            "http://panel.example/player_api.php?username=user&password=pass&action=get_live_streams"
        );
    }

    #[test]
    fn url_de_respaldo_m3u_plus() {
        let url = m3u_plus_url(&playlist());
        assert_eq!(
            url,
            "http://panel.example/get.php?username=user&password=pass&type=m3u_plus&output=ts"
        );
    }

    #[test]
    fn categorias() {
        let value = json!([
            {"category_id": 1, "category_name": "Deportes"},
            {"category_id": "2", "category_name": "Cine"},
            {"category_id": 3, "name": ""}
        ]);
        let categories = parse_categories(&value, MediaType::Live);
        assert_eq!(categories.len(), 2);
        assert_eq!(categories[1].id, 2);
        assert_eq!(categories[1].name, "Cine");
    }

    #[test]
    fn canales_en_vivo() {
        let value = json!([
            {"stream_id": 10, "name": "Canal A", "stream_icon": "http://logo/a.png",
             "category_id": "5", "tv_archive_duration": 0},
            {"stream_id": "11", "name": "Canal B", "url": "http://cdn/b.m3u8",
             "header": "User-Agent: VLC\nReferer: http://r", "category_id": 5}
        ]);
        let streams = parse_live_streams(&value, &playlist());
        assert_eq!(streams.len(), 2);
        assert_eq!(
            streams[0].url,
            "http://panel.example/stream/secure/10/10.m3u8"
        );
        assert_eq!(streams[0].category_id, 5);
        assert_eq!(streams[1].url, "http://cdn/b.m3u8");
        assert!(streams[1]
            .headers
            .iter()
            .any(|(k, v)| k == "User-Agent" && v == "VLC"));
    }

    #[test]
    fn peliculas_con_fallback() {
        let value = json!([
            {"id": 7, "name": "Peli", "container_extension": "mkv", "category_id": 2}
        ]);
        let streams = parse_vod_streams(&value, &playlist());
        assert_eq!(streams[0].url, "http://panel.example/live/user/pass/7.mkv");
        assert_eq!(streams[0].kind, MediaType::Movie);
    }

    #[test]
    fn logos_relativos_y_categorias_multiples() {
        let value = json!([{
            "stream_id": 9,
            "name": "Peli",
            "stream_icon": "/poster.jpg",
            "categories_ids": "1,15,401",
            "container_extension": "mkv"
        }]);
        let streams = parse_vod_streams(&value, &playlist());
        assert_eq!(
            streams[0].logo.as_deref(),
            Some("https://image.tmdb.org/t/p/w185/poster.jpg")
        );
        assert_eq!(streams[0].category_id, 1);
    }

    #[test]
    fn series_info_temporadas() {
        let value = json!({
            "info": {"series_id": 3, "name": "Serie", "cover": "http://c", "plot": "p"},
            "episodes": {
                "2": [{"id": 21, "episode_num": 1, "title": "E2.1", "container_extension": "mp4"}],
                "1": [{"id": 11, "episode_num": 1, "title": "E1.1", "container_extension": "mkv"}]
            }
        });
        let info = parse_series_info(&value);
        assert_eq!(info.info.name, "Serie");
        assert_eq!(info.seasons.len(), 2);
        assert_eq!(info.seasons[0].number, 1);
        assert_eq!(info.seasons[0].episodes[0].id, 11);
        assert_eq!(info.seasons[1].episodes[0].title, "E2.1");
    }

    #[test]
    fn links_de_episodio() {
        let value = json!([
            {"id": 701768, "url": "https://playmogo.com/e/qj43bh53w23w",
             "resolution": "", "quality": "HD", "language": "latino"},
            {"id": 701772, "url": "https://voe.example/e/x", "quality": "HD"}
        ]);
        let links = parse_episode_links(&value);
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].url, "https://playmogo.com/e/qj43bh53w23w");
        assert_eq!(links[0].language, "latino");
        assert_eq!(links[0].quality, "HD");
        assert_eq!(links[1].id, 701772);
    }

    #[test]
    fn url_de_links_de_episodio() {
        assert_eq!(
            episode_links_url(&playlist(), 4616, 1, 3),
            "http://panel.example/player_api.php?username=user&password=pass\
             &action=get_episode_links&serie=4616&season=1&episode=3"
        );
    }

    #[test]
    fn url_de_links_de_pelicula() {
        assert_eq!(
            vod_links_url(&playlist(), 14838),
            "http://panel.example/player_api.php?username=user&password=pass\
             &action=get_vod_links&vod_id=14838"
        );
    }
}
