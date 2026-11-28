//! Reconoce valores que son JWT (`cabecera.carga.firma`, en base64url) y lee su
//! caducidad (`exp`). No verifica la firma: sólo sirve para avisar de que un token
//! guardado ha caducado o está a punto de hacerlo.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use std::time::{SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

/// Avisa si el token caduca antes de este margen.
const SOON: u64 = 24 * 3600;

/// Estado de un JWT respecto a su caducidad.
#[derive(Debug, PartialEq)]
pub enum Expiry {
    /// No tiene `exp`.
    Never,
    /// Caduca en esta fecha (segundos Unix).
    At(u64),
}

fn b64(part: &str) -> Option<Zeroizing<Vec<u8>>> {
    // Algunos emisores añaden relleno `=`: se tolera.
    URL_SAFE_NO_PAD
        .decode(part.trim_end_matches('='))
        .ok()
        .map(Zeroizing::new)
}

/// Si `value` es un JWT, devuelve su caducidad. Acepta el prefijo `Bearer `.
pub fn expiry(value: &str) -> Option<Expiry> {
    let v = value.trim();
    let v = v.strip_prefix("Bearer ").unwrap_or(v);
    let mut parts = v.split('.');
    let (Some(h), Some(p), Some(_sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    if h.len() < 10 || p.is_empty() {
        return None;
    }
    let header: serde_json::Value = serde_json::from_slice(&b64(h)?).ok()?;
    header.get("alg")?;
    let payload: serde_json::Value = serde_json::from_slice(&b64(p)?).ok()?;
    if !payload.is_object() {
        return None;
    }
    Some(match payload.get("exp").and_then(|e| e.as_f64()) {
        Some(exp) if exp > 0.0 => Expiry::At(exp as u64),
        _ => Expiry::Never,
    })
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Fecha y hora local, p. ej. `2026-12-01 14:05`.
pub fn local_time(secs: u64) -> String {
    match crate::sys::local_time(secs) {
        Some((y, mo, d, h, mi)) => format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}"),
        None => format!("{secs} (Unix)"),
    }
}

/// «3 h», «2 días», «15 min».
fn span(secs: u64) -> String {
    match secs {
        s if s >= 2 * 86400 => format!("{} días", s / 86400),
        s if s >= 3600 => format!("{} h", s / 3600),
        s => format!("{} min", (s / 60).max(1)),
    }
}

/// Texto para `keypen list`: `JWT, caduca 2026-12-01 14:05`, `JWT CADUCADO …`.
pub fn describe(value: &str) -> Option<String> {
    Some(match expiry(value)? {
        Expiry::Never => "JWT sin caducidad".into(),
        Expiry::At(exp) if exp <= now() => format!("JWT CADUCADO el {}", local_time(exp)),
        Expiry::At(exp) => format!("JWT, caduca el {}", local_time(exp)),
    })
}

/// Aviso para la terminal si el JWT `name` caducó o caduca en menos de 24 h.
pub fn warning(name: &str, value: &str) -> Option<String> {
    let Expiry::At(exp) = expiry(value)? else {
        return None;
    };
    let now = now();
    if exp <= now {
        Some(format!(
            "⚠️  keypen: {name} es un JWT caducado desde hace {} ({}). Renuévalo con `keypen set {name}`",
            span(now - exp),
            local_time(exp)
        ))
    } else if exp - now < SOON {
        Some(format!(
            "⏳ keypen: {name} (JWT) caduca en {} ({})",
            span(exp - now),
            local_time(exp)
        ))
    } else {
        None
    }
}

/// Imprime los avisos de caducidad de todas las variables de un perfil.
pub fn warn_profile<'a>(vars: impl IntoIterator<Item = (&'a String, &'a String)>) {
    for (k, v) in vars {
        if let Some(w) = warning(k, v) {
            eprintln!("{w}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(payload: &str) -> String {
        format!(
            "{}.{}.firma-falsa",
            URL_SAFE_NO_PAD.encode(r#"{"alg":"HS256","typ":"JWT"}"#),
            URL_SAFE_NO_PAD.encode(payload)
        )
    }

    #[test]
    fn reads_expiry() {
        assert_eq!(
            expiry(&token(r#"{"sub":"1","exp":1900000000}"#)),
            Some(Expiry::At(1900000000))
        );
        assert_eq!(
            expiry(&format!("Bearer {}", token(r#"{"exp":5}"#))),
            Some(Expiry::At(5))
        );
        assert_eq!(expiry(&token(r#"{"sub":"1"}"#)), Some(Expiry::Never));
        assert!(
            warning("T", &token(r#"{"exp":5}"#))
                .unwrap()
                .contains("caducado")
        );
        let soon = now() + 3 * 3600;
        assert!(
            warning("T", &token(&format!(r#"{{"exp":{soon}}}"#)))
                .unwrap()
                .contains("caduca en")
        );
        assert!(warning("T", &token(r#"{"exp":4000000000}"#)).is_none());
    }

    #[test]
    fn ignores_non_jwt() {
        assert_eq!(expiry("valor-secreto-de-prueba-123"), None);
        assert_eq!(expiry("a.b.c"), None);
        assert_eq!(expiry("postgres://u:p@db.example.com/x"), None);
        assert_eq!(expiry("1.2.3"), None);
    }
}
