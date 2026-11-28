//! Qué valores cuentan como secreto a la hora de buscarlos en archivos, procesos y
//! contenedores.
//!
//! Un `.env` mezcla secretos (`API_KEY`) con configuración (`NODE_ENV=production`,
//! `PORT=3000`). Buscar la configuración daría falsos positivos y, al limpiar
//! procesos, podría cerrar programas que no tienen nada que ver. Por eso sólo cuentan
//! los valores que parecen secretos: por el nombre de la variable, por llevar
//! credenciales en una URL o por ser largos y aleatorios.

use crate::files;
use crate::vault::VaultData;
use serde_json::Value;
use zeroize::Zeroizing;

/// Un valor a buscar y la descripción que se muestra (nunca el valor en sí).
pub struct Needle {
    pub label: String,
    pub bytes: Zeroizing<Vec<u8>>,
}

const SENSITIVE: &[&str] = &[
    "KEY",
    "SECRET",
    "TOKEN",
    "PASS",
    "PWD",
    "PRIVATE",
    "CREDENTIAL",
    "AUTH",
    "SIGNATURE",
    "CERT",
    "DSN",
    "SALT",
    "COOKIE",
    "SESSION",
];

/// Entropía de Shannon en bits por carácter: alta en claves aleatorias, baja en palabras.
fn entropy(s: &[u8]) -> f64 {
    let mut counts = [0usize; 256];
    for &b in s {
        counts[b as usize] += 1;
    }
    let n = s.len() as f64;
    counts
        .iter()
        .filter(|&&c| c > 0)
        .map(|&c| {
            let p = c as f64 / n;
            -p * p.log2()
        })
        .sum()
}

/// ¿Parece un secreto? `all` desactiva la heurística (más falsos positivos).
pub fn looks_secret(name: &str, value: &str, all: bool) -> bool {
    let up = name.to_ascii_uppercase();
    if up.starts_with("KEYPEN_") || files::is_copy_path(value) {
        return false;
    }
    if all {
        return value.len() >= 6;
    }
    if value.len() < 8 || up.contains("PUBLIC") || up.contains("PUBLISHABLE") {
        return false;
    }
    if SENSITIVE.iter().any(|s| up.contains(s)) {
        return true;
    }
    if value.contains("://") && value.contains('@') {
        return true; // URL con usuario y contraseña
    }
    value.len() >= 20 && entropy(value.as_bytes()) >= 3.5
}

/// Añade una aguja; si el mismo valor ya estaba (p. ej. dos perfiles con la misma
/// clave), sólo amplía su descripción.
fn push(out: &mut Vec<Needle>, label: String, value: &str) {
    if let Some(n) = out
        .iter_mut()
        .find(|n| n.bytes.as_slice() == value.as_bytes())
    {
        n.label.push_str(", ");
        n.label.push_str(&label);
    } else {
        out.push(Needle {
            label,
            bytes: Zeroizing::new(value.as_bytes().to_vec()),
        });
    }
}

/// Un valor de varias líneas (p. ej. una clave privada PEM) se busca línea a línea:
/// en otros archivos puede aparecer con `\n` reales o escapados.
fn pieces(value: &str) -> Vec<&str> {
    if value.contains('\n') {
        value
            .lines()
            .map(str::trim)
            .filter(|l| l.len() >= 24 && !l.starts_with("-----"))
            .collect()
    } else {
        vec![value]
    }
}

fn walk_json(v: &Value, key: &str, f: &mut dyn FnMut(&str, &str)) {
    match v {
        Value::String(s) => f(key, s),
        Value::Array(items) => items.iter().for_each(|i| walk_json(i, key, f)),
        Value::Object(map) => map.iter().for_each(|(k, i)| walk_json(i, k, f)),
        _ => {}
    }
}

/// Agujas de un archivo de credenciales: los valores secretos de un JSON
/// (`client_secret`, `private_key`…) o las líneas largas y aleatorias de un texto.
fn from_file(name: &str, profile: &str, content: &[u8], all: bool, out: &mut Vec<Needle>) {
    let Ok(text) = std::str::from_utf8(content) else {
        return;
    };
    if let Ok(json) = serde_json::from_str::<Value>(text) {
        walk_json(&json, "", &mut |key, value| {
            for piece in pieces(value) {
                if looks_secret(key, piece, all) {
                    push(out, format!("{name} → {key} ({profile})"), piece);
                }
            }
        });
    } else {
        for line in text.lines().map(str::trim) {
            if line.len() >= 24 && entropy(line.as_bytes()) >= 3.5 {
                push(out, format!("{name} ({profile})"), line);
            }
        }
    }
}

/// Agujas del vault: todos los perfiles, o sólo `only`.
pub fn from_vault(data: &VaultData, only: Option<&str>, all: bool) -> Vec<Needle> {
    let mut out = Vec::new();
    for (profile, vars) in &data.profiles {
        if only.is_some_and(|o| o != profile) {
            continue;
        }
        for (k, v) in vars {
            if looks_secret(k, v, all) {
                push(&mut out, format!("{k} ({profile})"), v);
            }
        }
        for (name, f) in data.files.get(profile).into_iter().flatten() {
            if let Ok(content) = files::decode(&f.data) {
                from_file(name, profile, &content, all, &mut out);
            }
        }
    }
    out
}

/// Agujas del perfil cargado en esta terminal (`keypen-load`, `keypen shell` o un
/// proceso de `keypen run`), sin abrir el vault. `None` si no hay ninguno cargado.
pub fn from_env(all: bool) -> Option<Vec<Needle>> {
    let keys = std::env::var("KEYPEN_LOADED_KEYS").ok()?;
    let profile = std::env::var("KEYPEN_PROFILE").unwrap_or_default();
    let mut out = Vec::new();
    for key in keys.split_whitespace() {
        let Ok(value) = std::env::var(key).map(Zeroizing::new) else {
            continue;
        };
        if files::is_copy_path(&value) {
            if let Ok(content) = std::fs::read(value.as_str()).map(Zeroizing::new) {
                let name = std::path::Path::new(value.as_str())
                    .file_name()
                    .map_or(key.to_string(), |n| n.to_string_lossy().into_owned());
                from_file(&name, &profile, &content, all, &mut out);
            }
        } else if looks_secret(key, &value, all) {
            push(&mut out, format!("{key} ({profile})"), &value);
        }
    }
    Some(out)
}
