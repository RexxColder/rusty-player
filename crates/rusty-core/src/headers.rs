//! Utilidades para headers HTTP por stream.
//!
//! Magma los toma de tres fuentes: `#EXTVLCOPT:http-user-agent=...`,
//! el sufijo `url|User-Agent=...` de la lista M3U y el campo `header` del panel
//! Xtream (líneas `Clave: Valor`).

/// Parsea un bloque con líneas `Clave: Valor` (campo `header` de Xtream).
pub fn parse_header_block(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some((key, value)) = line.split_once(':') {
            let key = key.trim();
            let value = value.trim();
            if !key.is_empty() && !value.is_empty() {
                out.push((key.to_string(), value.to_string()));
            }
        }
    }
    out
}

/// Parsea las opciones de `#EXTVLCOPT:` (después de los dos puntos).
pub fn parse_vlc_option(text: &str) -> Vec<(String, String)> {
    let text = text.trim();
    if let Some((key, value)) = text.split_once('=') {
        let key_lower = key.trim().to_ascii_lowercase();
        let key = match key_lower.as_str() {
            "http-user-agent" => "User-Agent",
            "http-referer" | "http-referrer" => "Referer",
            "http-origin" => "Origin",
            "http-cookie" => "Cookie",
            other => other,
        };
        if key == "c-id" {
            // No es un header: lo usa el parser para la categoría.
            return Vec::new();
        }
        let value = value.trim().trim_matches('"').to_string();
        if !value.is_empty() {
            return vec![(key.to_string(), value)];
        }
    }
    Vec::new()
}

/// Parsea el sufijo `?`/`|` de una URL M3U: `url|User-Agent=X&Referer=Y`.
pub fn parse_pipe_options(suffix: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for pair in suffix.split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if key.is_empty() || value.is_empty() {
            continue;
        }
        out.push((key.to_string(), value.to_string()));
    }
    out
}

/// Inserta o reemplaza headers (comparación case-insensitive).
pub fn merge(base: &mut Vec<(String, String)>, extra: Vec<(String, String)>) {
    for (key, value) in extra {
        if let Some(slot) = base
            .iter_mut()
            .find(|(existing, _)| existing.eq_ignore_ascii_case(&key))
        {
            slot.1 = value;
        } else {
            base.push((key, value));
        }
    }
}

/// Formato que espera mpv en `--http-header-fields`.
pub fn to_mpv_header_fields(headers: &[(String, String)]) -> String {
    headers
        .iter()
        .map(|(key, value)| format!("{key}: {value}"))
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bloque_de_headers() {
        let got = parse_header_block("User-Agent: Foo/1.0\nReferer: http://x\nmalo\n");
        assert_eq!(
            got,
            vec![
                ("User-Agent".into(), "Foo/1.0".into()),
                ("Referer".into(), "http://x".into())
            ]
        );
    }

    #[test]
    fn opciones_pipe() {
        let got = parse_pipe_options("User-Agent=VLC&Referer=http://r");
        assert_eq!(
            got,
            vec![
                ("User-Agent".into(), "VLC".into()),
                ("Referer".into(), "http://r".into())
            ]
        );
    }

    #[test]
    fn merge_case_insensitive() {
        let mut base = vec![("user-agent".to_string(), "viejo".to_string())];
        merge(&mut base, vec![("User-Agent".into(), "nuevo".into())]);
        assert_eq!(base, vec![("user-agent".to_string(), "nuevo".to_string())]);
    }
}
