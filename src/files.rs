//! Archivos secretos (p. ej. el `client_secret.json` de Google): viven cifrados en
//! el vault y sólo aparecen en disco, en un directorio privado del usuario, mientras
//! haya un proceso de keypen que los necesite. El proceso recibe la RUTA del archivo
//! en una variable de entorno.
//!
//! Ubicación: `$XDG_RUNTIME_DIR` (tmpfs en Linux) o `$TMPDIR` (privado por usuario en
//! macOS), dentro de `keypen-files-<uid>/<run|shell>-<pid>/`; en Windows,
//! `%TEMP%\keypen-files\`. Al terminar, los
//! archivos se sobrescriben con ceros y se borran; si keypen muere de golpe, el
//! siguiente keypen limpia los directorios cuyo pid ya no existe.

use crate::sys;
use crate::vault::SecretFile;
use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

/// keypen está pensado para credenciales, no para archivos grandes.
pub const MAX_SIZE: u64 = 1024 * 1024;

pub fn encode(bytes: &[u8]) -> String {
    B64.encode(bytes)
}

pub fn decode(data: &str) -> Result<Zeroizing<Vec<u8>>> {
    Ok(Zeroizing::new(
        B64.decode(data).context("archivo corrupto en el vault")?,
    ))
}

/// ¿Es `value` la ruta de una copia temporal de keypen? (no es un secreto en sí).
pub fn is_copy_path(value: &str) -> bool {
    Path::new(value).starts_with(root())
}

/// Tamaño real del archivo a partir de su base64.
pub fn decoded_len(data: &str) -> usize {
    let pad = data.bytes().rev().take_while(|&b| b == b'=').count();
    data.len() / 4 * 3 - pad
}

pub(crate) fn alive(pid: i32) -> bool {
    sys::alive(pid)
}

/// Directorio raíz de las copias temporales de este usuario.
pub fn root() -> PathBuf {
    sys::files_root()
}

/// Crea `dir` con permisos 0700 o, si ya existe, comprueba que es un directorio
/// (no un enlace) del usuario actual.
pub(crate) fn private_dir(dir: &Path) -> Result<()> {
    match sys::create_private_dir(dir) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e).with_context(|| format!("no se pudo crear {}", dir.display())),
    }
    let m = fs::symlink_metadata(dir)?;
    if !m.is_dir() || !sys::is_mine(&m) {
        bail!("{} no es un directorio tuyo; abortando", dir.display());
    }
    sys::restrict(dir, true)?;
    Ok(())
}

/// Variable por defecto para un archivo: `client_secret.json` → `CLIENT_SECRET_PATH`.
pub fn default_env(name: &str) -> String {
    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(name);
    let mut env: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    if !env.starts_with(|c: char| c == '_' || c.is_ascii_alphabetic()) {
        env.insert(0, '_');
    }
    env.push_str("_PATH");
    env
}

/// Copias en disco de los archivos de un perfil. Se borran al soltar el valor,
/// salvo que se llame a [`Materialized::keep`].
pub struct Materialized {
    dir: Option<PathBuf>,
    /// Variables a inyectar: nombre → ruta de la copia.
    pub vars: Vec<(String, String)>,
}

impl Materialized {
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Deja las copias en disco: las borrará otro proceso (`keypen watch` o `keypen-unload`).
    pub fn keep(mut self) {
        self.dir = None;
    }
}

impl Drop for Materialized {
    fn drop(&mut self) {
        if let Some(dir) = self.dir.take() {
            wipe(&dir);
        }
    }
}

/// Escribe los archivos del perfil en `<root>/<tag>/` (0600) y devuelve sus rutas.
pub fn materialize(
    files: Option<&BTreeMap<String, SecretFile>>,
    tag: &str,
) -> Result<Materialized> {
    let mut m = Materialized {
        dir: None,
        vars: Vec::new(),
    };
    let Some(files) = files.filter(|f| !f.is_empty()) else {
        return Ok(m);
    };
    let root = root();
    private_dir(&root)?;
    sweep_stale(&root);
    let dir = root.join(tag);
    if fs::symlink_metadata(&dir).is_ok() {
        wipe(&dir);
    }
    private_dir(&dir)?;
    m.dir = Some(dir.clone());
    for (name, f) in files {
        let data = Zeroizing::new(
            B64.decode(&f.data)
                .with_context(|| format!("el archivo `{name}` del vault está corrupto"))?,
        );
        let path = dir.join(name);
        let mut out = sys::private_file(OpenOptions::new().write(true).create_new(true))
            .open(&path)
            .with_context(|| format!("no se pudo escribir {}", path.display()))?;
        out.write_all(&data)?;
        m.vars
            .push((f.env.clone(), path.to_string_lossy().into_owned()));
    }
    Ok(m)
}

/// Sobrescribe con ceros y borra los archivos de `dir` (también en subcarpetas, como
/// las de un perfil de navegador), y después el directorio. Los enlaces se borran
/// sin seguirlos. En SSD/APFS no garantiza que sean irrecuperables, pero no quedan
/// a la vista.
pub fn wipe(dir: &Path) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_dir() => wipe(&path),
                Ok(_) => shred_file(&path),
                Err(_) => {}
            }
        }
    }
    let _ = fs::remove_dir(dir);
}

/// Sobrescribe con ceros un archivo normal y lo borra. Un enlace se borra sin
/// seguirlo.
pub fn shred_file(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.is_file() {
            if let Ok(mut f) = OpenOptions::new().write(true).open(path) {
                let zeros = vec![0u8; 1 << 16];
                let mut left = meta.len();
                while left > 0 {
                    let n = left.min(zeros.len() as u64) as usize;
                    if f.write_all(&zeros[..n]).is_err() {
                        break;
                    }
                    left -= n as u64;
                }
                let _ = f.sync_all();
            }
        }
    }
    let _ = fs::remove_file(path);
}

/// Como [`wipe`], pero sólo acepta directorios de sesión de keypen. Es lo que usan
/// `keypen watch` y `keypen wipe`, que reciben la ruta desde la shell.
pub fn wipe_session_dir(dir: &Path) -> Result<()> {
    let is_session = dir.parent() == Some(root().as_path())
        && dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("run-") || n.starts_with("shell-"));
    if !is_session {
        bail!("{} no es un directorio de keypen", dir.display());
    }
    wipe(dir);
    Ok(())
}

/// pid dueño de un directorio de sesión (`run-<pid>`, `shell-<pid>`, `cli-<pid>`,
/// `browser-<nombre>-<pid>`).
pub(crate) fn session_pid(name: &str) -> Option<i32> {
    name.strip_prefix("run-")
        .or_else(|| name.strip_prefix("shell-"))
        .or_else(|| name.strip_prefix("cli-"))
        .or_else(|| {
            name.strip_prefix("browser-")
                .and_then(|r| r.rsplit_once('-'))
                .map(|(_, pid)| pid)
        })
        .and_then(|p| p.parse::<i32>().ok())
}

/// Barrido al arrancar cualquier comando: así las copias que dejó un cierre brusco
/// (apagón, keypen matado con SIGKILL) no esperan a la próxima sesión con archivos.
/// No crea el directorio, y no toca nada si no es un directorio (no un enlace) del
/// usuario actual.
pub fn sweep_on_start() {
    let root = root();
    match fs::symlink_metadata(&root) {
        Ok(m) if m.is_dir() && sys::is_mine(&m) => sweep_stale(&root),
        _ => {}
    }
}

/// Borra las copias que dejó un keypen o una shell que ya no existe: archivos
/// secretos, tokens de CLIs y perfiles de navegador.
pub(crate) fn sweep_stale(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let pid = session_pid(name);
        if pid.is_some_and(|p| !alive(p)) {
            // keypen murió de golpe con el navegador abierto: borrarle el perfil
            // debajo lo rompería. Se avisa y se borra cuando lo cierres.
            if name.starts_with("browser-") {
                if let Some(b) = crate::browser::running_pid(&entry.path()) {
                    eprintln!(
                        "⚠️  keypen: hay un navegador (pid {b}) abierto sin vigilancia con un perfil del pendrive; sacar el pendrive ya no lo cierra y sus cambios no se guardarán. Ciérralo."
                    );
                    continue;
                }
            }
            if name.starts_with("cli-") {
                crate::cli::clean_stale(&entry.path());
            }
            wipe(&entry.path());
        }
    }
}
