//! Parser de listas M3U/M3U8 (el mismo subconjunto que usa Magma).
//!
//! Soporta `#EXTINF` con atributos, `#EXTGRP`, `#EXTVLCOPT`, URLs relativas y
//! opciones de header después de `|`. Es tolerante a BOM, CRLF y basura
//! intercalada.

use crate::headers;
use crate::model::MediaType;
use url::Url;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct M3uEntry {
    pub name: String,
    pub url: String,
    pub group: Option<String>,
    pub logo: Option<String>,
    pub tvg_id: Option<String>,
    pub tvg_name: Option<String>,
    pub quality: Option<String>,
    pub language: Option<String>,
    pub kind: MediaType,
    pub headers: Vec<(String, String)>,
}

/// Parsea el texto de una lista. `base` se usa para resolver URLs relativas.
pub fn parse(text: &str, base: Option<&Url>) -> Vec<M3uEntry> {
    let mut out = Vec::new();
    let mut pending: Option<M3uEntry> = None;
    let mut current_group: Option<String> = None;
    let mut carry_headers: Vec<(String, String)> = Vec::new();

    for raw in text.lines() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() {
            continue;
        }

        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            let mut entry = M3uEntry {
                name: name_after_comma(rest),
                headers: std::mem::take(&mut carry_headers),
                ..Default::default()
            };
            for (key, value) in attributes(rest) {
                match key.to_ascii_lowercase().as_str() {
                    "tvg-id" => entry.tvg_id = non_empty(value),
                    "tvg-name" => entry.tvg_name = non_empty(value.clone()),
                    "tvg-logo" => entry.logo = non_empty(value),
                    "tvg-type" => entry.kind = MediaType::from_tvg(&value),
                    "group-title" => entry.group = non_empty(value),
                    "quality" => entry.quality = non_empty(value),
                    "lang" | "language" => entry.language = non_empty(value),
                    _ => {}
                }
            }
            if entry.group.is_none() {
                entry.group = current_group.clone();
            }
            if entry.name.is_empty() {
                if let Some(tvg_name) = entry.tvg_name.clone() {
                    entry.name = tvg_name;
                }
            }
            pending = Some(entry);
            continue;
        }

        if let Some(rest) = line.strip_prefix("#EXTGRP:") {
            current_group = non_empty(rest.trim().to_string());
            continue;
        }

        if let Some(rest) = line.strip_prefix("#EXTVLCOPT:") {
            let opts = headers::parse_vlc_option(rest);
            if !opts.is_empty() {
                match pending.as_mut() {
                    Some(entry) => headers::merge(&mut entry.headers, opts),
                    None => headers::merge(&mut carry_headers, opts),
                }
            }
            continue;
        }

        if line.starts_with('#') {
            continue;
        }

        // Línea de URL.
        let (raw_url, options) = match line.split_once('|') {
            Some((url, suffix)) => (url.trim(), headers::parse_pipe_options(suffix)),
            None => (line, Vec::new()),
        };

        let mut entry = pending.take().unwrap_or_default();
        entry.url = resolve(raw_url, base);
        if entry.name.is_empty() {
            entry.name = fallback_name(&entry.url);
        }
        headers::merge(&mut entry.headers, options);
        if entry.kind == MediaType::Unspecified {
            entry.kind = MediaType::Live;
        }
        if !entry.url.is_empty() {
            out.push(entry);
        }
    }

    out
}

fn resolve(raw: &str, base: Option<&Url>) -> String {
    if raw.is_empty() {
        return String::new();
    }
    if let Ok(url) = Url::parse(raw) {
        return url.to_string();
    }
    match base {
        Some(base) => base
            .join(raw)
            .map(|url| url.to_string())
            .unwrap_or_else(|_| raw.to_string()),
        None => raw.to_string(),
    }
}

fn fallback_name(url: &str) -> String {
    Url::parse(url)
        .ok()
        .and_then(|url| {
            url.path_segments()
                .and_then(|mut segments| segments.next_back().map(str::to_string))
        })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| url.to_string())
}

fn non_empty(value: String) -> Option<String> {
    let value = value.trim().to_string();
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

/// Devuelve el texto después de la última coma *fuera* de comillas.
fn name_after_comma(line: &str) -> String {
    let mut in_quotes = false;
    let mut last_comma = None;
    for (index, ch) in line.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => last_comma = Some(index),
            _ => {}
        }
    }
    match last_comma {
        Some(index) => line[index + 1..].trim().to_string(),
        None => String::new(),
    }
}

/// Extrae pares `clave="valor"` de una línea `#EXTINF`.
fn attributes(line: &str) -> Vec<(String, String)> {
    let bytes = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        while i < bytes.len() && !bytes[i].is_ascii_alphabetic() {
            i += 1;
        }
        let key_start = i;
        while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        let key = &line[key_start..i];
        i += 1;
        if i >= bytes.len() || bytes[i] != b'"' {
            continue;
        }
        i += 1;
        let value_start = i;
        while i < bytes.len() && bytes[i] != b'"' {
            i += 1;
        }
        if i > value_start {
            out.push((key.to_string(), line[value_start..i].to_string()));
        }
        i += 1;
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lista_basica_con_atributos() {
        let text = "\u{feff}#EXTM3U\r\n\
            #EXTINF:-1 tvg-id=\"canal1\" tvg-name=\"Canal Uno\" tvg-logo=\"http://img/1.png\" \
            group-title=\"Noticias, Mundo\",Canal Uno HD\r\n\
            http://host/live/1.m3u8\r\n";
        let entries = parse(text, None);
        assert_eq!(entries.len(), 1);
        let e = &entries[0];
        assert_eq!(e.name, "Canal Uno HD");
        assert_eq!(e.group.as_deref(), Some("Noticias, Mundo"));
        assert_eq!(e.tvg_id.as_deref(), Some("canal1"));
        assert_eq!(e.logo.as_deref(), Some("http://img/1.png"));
        assert_eq!(e.url, "http://host/live/1.m3u8");
    }

    #[test]
    fn extgrp_y_relativas() {
        let base = Url::parse("http://host/lists/tv.m3u").unwrap();
        let text = "#EXTM3U\n#EXTGRP:Deportes\n#EXTINF:-1,Canal\ncanal/1.m3u8\n";
        let entries = parse(text, Some(&base));
        assert_eq!(entries[0].group.as_deref(), Some("Deportes"));
        assert_eq!(entries[0].url, "http://host/lists/canal/1.m3u8");
    }

    #[test]
    fn opciones_vlc_y_pipe() {
        let text = "#EXTM3U\n\
            #EXTVLCOPT:http-user-agent=VLC/3\r\n\
            #EXTINF:-1,Canal\n\
            http://host/x.m3u8|Referer=http://ref&Origin=http://origin\n";
        let entries = parse(text, None);
        let h = &entries[0].headers;
        assert!(h.iter().any(|(k, v)| k == "User-Agent" && v == "VLC/3"));
        assert!(h.iter().any(|(k, v)| k == "Referer" && v == "http://ref"));
        assert!(h.iter().any(|(k, v)| k == "Origin" && v == "http://origin"));
        assert_eq!(entries[0].url, "http://host/x.m3u8");
    }

    #[test]
    fn tipo_tvg() {
        let text = "#EXTM3U\n#EXTINF:-1 tvg-type=\"movie\",Peli\nhttp://host/p.mp4\n";
        assert_eq!(parse(text, None)[0].kind, MediaType::Movie);
    }

    #[test]
    fn url_sin_extinf() {
        let text = "#EXTM3U\nhttp://host/a/b.ts\n";
        let entries = parse(text, None);
        assert_eq!(entries[0].name, "b.ts");
        assert_eq!(entries[0].url, "http://host/a/b.ts");
    }
}
