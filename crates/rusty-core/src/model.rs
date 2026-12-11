use serde::{Deserialize, Serialize};

/// Tipo de contenido. Espeja el enum original `UNSPECIFIED | TV | MOVIE | SERIE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MediaType {
    #[default]
    Unspecified,
    Live,
    Movie,
    Series,
}

impl MediaType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unspecified => "unspecified",
            Self::Live => "live",
            Self::Movie => "movie",
            Self::Series => "series",
        }
    }

    pub fn from_tvg(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "tv" | "live" | "channel" => Self::Live,
            "movie" | "film" | "vod" => Self::Movie,
            "serie" | "series" | "show" => Self::Series,
            _ => Self::Unspecified,
        }
    }
}

/// Lista cargada por el usuario.
///
/// Si `username` no está vacío se asume Xtream/Smarters; si no, es una URL M3U.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Playlist {
    pub id: i64,
    pub url: String,
    pub name: String,
    pub username: String,
    pub password: String,
    pub is_default: bool,
    /// Host alternativo para los streams (si el proveedor usa otro puerto/host
    /// para el video que para el API). Vacío = usar `url`.
    pub stream_base: String,
}

impl Playlist {
    pub fn new(url: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            name: name.into(),
            ..Default::default()
        }
    }

    pub fn xtream(
        host: impl Into<String>,
        name: impl Into<String>,
        username: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        Self {
            url: host.into(),
            name: name.into(),
            username: username.into(),
            password: password.into(),
            ..Default::default()
        }
    }

    pub fn is_xtream(&self) -> bool {
        !self.username.trim().is_empty()
    }

    /// Host normalizado: con esquema y sin barra final.
    pub fn host(&self) -> String {
        normalize_host(&self.url)
    }

    /// Host para las URLs de reproducción: `stream_base` si está definido.
    pub fn stream_host(&self) -> String {
        if self.stream_base.trim().is_empty() {
            self.host()
        } else {
            normalize_host(&self.stream_base)
        }
    }
}

pub fn normalize_host(raw: &str) -> String {
    let mut host = raw.trim().to_string();
    if host.is_empty() {
        return host;
    }
    if !host.starts_with("http://") && !host.starts_with("https://") {
        host = format!("http://{host}");
    }
    while host.ends_with('/') {
        host.pop();
    }
    host
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Category {
    pub id: i64,
    pub name: String,
    pub kind: MediaType,
}

/// Unidad reproducible: canal, película o capítulo.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Stream {
    pub id: i64,
    pub name: String,
    pub url: String,
    pub logo: Option<String>,
    pub group: Option<String>,
    pub kind: MediaType,
    pub category_id: i64,
    pub headers: Vec<(String, String)>,
    pub container: Option<String>,
    /// Texto de `container_extension` tal como lo informa el panel.
    pub extension: Option<String>,
    /// `true` si la URL vino del panel (`url`/`direct_source`), `false` si se
    /// generó con una ruta conocida.
    pub has_direct_url: bool,
    /// Año de estreno (VOD).
    pub year: Option<i32>,
    /// Puntuación del panel (0–10).
    pub rating: Option<f32>,
    /// Serie a la que pertenece un episodio (para `get_episode_links`).
    #[serde(default)]
    pub series_id: Option<i64>,
    /// Temporada del episodio.
    #[serde(default)]
    pub season: Option<i32>,
    /// Número de episodio dentro de la temporada.
    #[serde(default)]
    pub episode: Option<i32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Series {
    pub id: i64,
    pub name: String,
    pub cover: Option<String>,
    pub plot: Option<String>,
    pub category_id: i64,
    pub episodes: Vec<Episode>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Episode {
    pub id: i64,
    pub season: i32,
    pub number: i32,
    pub title: String,
    pub container: Option<String>,
    pub duration_secs: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovieInfo {
    pub plot: Option<String>,
    pub cast: Option<String>,
    pub director: Option<String>,
    pub genre: Option<String>,
    pub release_date: Option<String>,
    pub duration: Option<String>,
    pub rating: Option<String>,
    pub cover: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeriesInfo {
    pub info: Series,
    pub seasons: Vec<Season>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Season {
    pub number: i32,
    pub episodes: Vec<Episode>,
}

/// Progreso de reproducción ("continuar viendo").
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    pub playlist_id: i64,
    pub vod_id: i64,
    pub kind: String,
    pub time_ms: i64,
    pub updated_at: i64,
}
