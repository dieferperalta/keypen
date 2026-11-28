//! Tokens de CLIs (gh, npm, vercel, firebase, docker…) que guardan su login en un
//! archivo de tu home, p. ej. `~/.config/gh/hosts.yml`.
//!
//! `keypen cli add <archivo>` lo mueve al vault y lo borra del ordenador. Durante
//! cada `keypen run` / `keypen shell`, la ruta original pasa a ser un ENLACE a una
//! copia privada (0600) de la sesión: la CLI funciona como siempre, pero el token
//! sólo existe mientras la sesión está abierta. Al terminar:
//!
//! - si la CLI cambió el archivo (token renovado), el cambio se guarda en el vault;
//! - si lo reemplazó por un archivo normal, se guarda y ese archivo se destruye;
//! - si lo borró (cerraste sesión en la CLI), se borra también del vault;
//! - el enlace y la copia se eliminan. Si el pendrive ya no está, no se guarda nada.
//!
//! En Windows crear enlaces exige permisos de administrador o el modo de
//! desarrollador, así que la copia se pone directamente en la ruta original y se
//! anota en `<copias>/cli-<pid>/targets` (con un hash de su contenido) para
//! destruirla aunque keypen muera de golpe: lo hace el barrido del siguiente keypen.

use crate::files;
use crate::sys;
use crate::vault::{CliFile, Resealer, VaultData};
use anyhow::{Context, Result, bail};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use zeroize::Zeroizing;

pub fn home() -> Result<PathBuf> {
    sys::home().context("no se encuentra tu carpeta personal")
}

/// Ruta en este ordenador de un archivo guardado (`.config/gh/hosts.yml`).
fn target_path(home: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(home.to_path_buf(), |p, c| p.join(c))
}

/// `~/.config/gh/hosts.yml` → `.config/gh/hosts.yml`. Sólo admite rutas dentro de
/// tu home, sin `..`. No hace falta que el archivo exista. Siempre con `/`, también
/// en Windows, para que el mismo pendrive sirva en todos los sistemas.
pub fn rel_path(file: &Path) -> Result<String> {
    let abs = if file.is_absolute() {
        file.to_path_buf()
    } else {
        std::env::current_dir()?.join(file)
    };
    let home = home()?;
    let rel = abs
        .strip_prefix(&home)
        .ok()
        .filter(|r| !r.as_os_str().is_empty())
        .with_context(|| format!("{} no está dentro de tu carpeta personal", abs.display()))?;
    let mut parts = Vec::new();
    for c in rel.components() {
        let Component::Normal(part) = c else {
            bail!("ruta no admitida: {}", file.display());
        };
        parts.push(
            part.to_str()
                .context("la ruta tiene caracteres no válidos")?,
        );
    }
    Ok(parts.join("/"))
}

/// `.config/gh/hosts.yml` → `~/.config/gh/hosts.yml`, para mostrar.
pub fn pretty(rel: &str) -> String {
    format!("~/{rel}")
}

struct Link {
    rel: String,
    target: PathBuf,
    /// La copia de la sesión (en Windows, la propia ruta original).
    #[cfg_attr(windows, allow(dead_code))]
    copy: PathBuf,
    original: Zeroizing<Vec<u8>>,
}

/// Enlaces activos de una sesión. Al soltarlo sin [`Linked::finish`] (p. ej. por
/// un error) se quitan los enlaces y las copias, sin guardar cambios.
pub struct Linked {
    dir: Option<PathBuf>,
    links: Vec<Link>,
}

enum Change {
    Updated(Zeroizing<Vec<u8>>),
    Deleted,
}

fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut f = sys::private_file(OpenOptions::new().write(true).create_new(true)).open(path)?;
    f.write_all(data)?;
    f.sync_all()
}

/// ¿`dest` es la copia de una sesión de keypen que sigue viva?
#[cfg(unix)]
fn live_session_copy(dest: &Path, root: &Path) -> bool {
    dest.strip_prefix(root)
        .ok()
        .and_then(|r| r.components().next())
        .and_then(|c| c.as_os_str().to_str())
        .and_then(files::session_pid)
        .is_some_and(files::alive)
}

/// Pone en su sitio, como enlaces, los archivos de tokens guardados en el vault.
pub fn link(stored: &BTreeMap<String, CliFile>) -> Result<Linked> {
    let mut linked = Linked {
        dir: None,
        links: Vec::new(),
    };
    if stored.is_empty() {
        return Ok(linked);
    }
    let home = home()?;
    let root = files::root();
    files::private_dir(&root)?;
    files::sweep_stale(&root);
    let dir = root.join(format!("cli-{}", std::process::id()));
    if fs::symlink_metadata(&dir).is_ok() {
        files::wipe(&dir);
    }
    files::private_dir(&dir)?;
    linked.dir = Some(dir.clone());

    for (i, (rel, f)) in stored.iter().enumerate() {
        let target = target_path(&home, rel);
        #[cfg(unix)]
        match fs::symlink_metadata(&target) {
            Ok(m) if m.file_type().is_symlink() => {
                let dest = fs::read_link(&target).unwrap_or_default();
                if live_session_copy(&dest, &root) {
                    // Otra sesión de keypen ya lo tiene enlazado: la CLI funciona.
                    continue;
                }
                if dest.starts_with(&root) {
                    // Enlace roto de una sesión que terminó de golpe.
                    let _ = fs::remove_file(&target);
                } else {
                    eprintln!(
                        "⚠️  keypen: {} es un enlace que no es de keypen; no se toca",
                        pretty(rel)
                    );
                    continue;
                }
            }
            Ok(_) => {
                eprintln!(
                    "⚠️  keypen: {} existe fuera del pendrive (¿iniciaste sesión sin keypen?). Esta vez no se usa el del pendrive. Para guardarlo: keypen cli add {}",
                    pretty(rel),
                    pretty(rel)
                );
                continue;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                eprintln!("⚠️  keypen: no se pudo comprobar {}: {e}", pretty(rel));
                continue;
            }
        }
        #[cfg(windows)]
        match fs::symlink_metadata(&target) {
            Ok(_) if placed_by_live_session(&root, &target) => continue,
            Ok(_) => {
                eprintln!(
                    "⚠️  keypen: {} existe fuera del pendrive (¿iniciaste sesión sin keypen?). Esta vez no se usa el del pendrive. Para guardarlo: keypen cli add {}",
                    pretty(rel),
                    pretty(rel)
                );
                continue;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                eprintln!("⚠️  keypen: no se pudo comprobar {}: {e}", pretty(rel));
                continue;
            }
        }
        let data = files::decode(&f.data)?;
        if let Some(parent) = target.parent() {
            sys::create_private_dirs(parent)
                .with_context(|| format!("no se pudo crear {}", parent.display()))?;
        }
        #[cfg(unix)]
        let copy = {
            let copy = dir.join(i.to_string());
            write_private(&copy, &data)
                .with_context(|| format!("no se pudo escribir la copia de {}", pretty(rel)))?;
            std::os::unix::fs::symlink(&copy, &target)
                .with_context(|| format!("no se pudo enlazar {}", pretty(rel)))?;
            copy
        };
        #[cfg(windows)]
        let copy = {
            let _ = i;
            // Primero se anota y después se escribe: si keypen muere entre medias,
            // el barrido la encuentra igualmente.
            let mut manifest = OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("targets"))?;
            writeln!(manifest, "{}\t{}", hex_digest(&data), target.display())?;
            manifest.sync_all()?;
            write_private(&target, &data)
                .with_context(|| format!("no se pudo escribir {}", pretty(rel)))?;
            target.clone()
        };
        linked.links.push(Link {
            rel: rel.clone(),
            target,
            copy,
            original: data,
        });
    }
    if !linked.links.is_empty() {
        let names: Vec<String> = linked.links.iter().map(|l| pretty(&l.rel)).collect();
        eprintln!(
            "🔐 keypen: tokens de CLI activos en esta sesión: {}",
            names.join(", ")
        );
    }
    Ok(linked)
}

impl Linked {
    pub fn is_empty(&self) -> bool {
        self.links.is_empty()
    }

    /// Quita enlaces y copias y devuelve los cambios que hizo la CLI.
    fn collect(&mut self) -> Vec<(String, Change)> {
        let mut changes = Vec::new();
        for l in self.links.drain(..) {
            #[cfg(windows)]
            let current = match fs::read(&l.target) {
                Ok(d) => {
                    files::shred_file(&l.target);
                    Some(Change::Updated(Zeroizing::new(d)))
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => Some(Change::Deleted),
                Err(_) => None,
            };
            #[cfg(unix)]
            let current = match fs::symlink_metadata(&l.target) {
                Ok(m) if m.file_type().is_symlink() => {
                    if fs::read_link(&l.target).ok().as_deref() == Some(l.copy.as_path()) {
                        let data = fs::read(&l.copy).ok().map(Zeroizing::new);
                        let _ = fs::remove_file(&l.target);
                        match data {
                            Some(d) => Some(Change::Updated(d)),
                            // La CLI borró el archivo al que apuntaba el enlace.
                            None => Some(Change::Deleted),
                        }
                    } else {
                        None
                    }
                }
                Ok(m) if m.is_file() => {
                    // La CLI reemplazó el enlace por un archivo normal: se recoge y se destruye.
                    let data = fs::read(&l.target).ok().map(Zeroizing::new);
                    files::shred_file(&l.target);
                    data.map(Change::Updated)
                }
                Ok(_) => None,
                Err(_) => Some(Change::Deleted),
            };
            match current {
                Some(Change::Updated(d)) if *d == *l.original => {}
                Some(c) => changes.push((l.rel, c)),
                None => {}
            }
        }
        if let Some(dir) = self.dir.take() {
            files::wipe(&dir);
        }
        changes
    }

    /// Fin de la sesión: guarda en el vault los tokens que la CLI renovó o borró
    /// (si el pendrive sigue conectado) y limpia el ordenador.
    pub fn finish(mut self, reseal: Option<&Resealer>, stick_present: bool) {
        let changes = self.collect();
        if changes.is_empty() {
            return;
        }
        let (Some(reseal), true) = (reseal, stick_present) else {
            eprintln!(
                "🗑  keypen: los cambios en los tokens de CLI no se guardaron (pendrive retirado)"
            );
            return;
        };
        let apply = |data: &mut VaultData| {
            for (rel, c) in &changes {
                match c {
                    Change::Updated(d) => {
                        data.cli.insert(
                            rel.clone(),
                            CliFile {
                                data: files::encode(d),
                            },
                        );
                    }
                    Change::Deleted => {
                        data.cli.remove(rel);
                    }
                }
            }
        };
        match reseal.update(apply) {
            Ok(()) => {
                for (rel, c) in &changes {
                    match c {
                        Change::Updated(_) => {
                            eprintln!("💾 keypen: {} actualizado en el pendrive", pretty(rel))
                        }
                        Change::Deleted => eprintln!(
                            "🗑  keypen: {} se borró (cerraste sesión en esa CLI): eliminado del pendrive",
                            pretty(rel)
                        ),
                    }
                }
            }
            Err(e) => eprintln!("⚠️  keypen: no se pudieron guardar los tokens de CLI: {e:#}"),
        }
    }
}

#[cfg(windows)]
fn hex_digest(data: &[u8]) -> String {
    use blake2::{Blake2s256, Digest};
    Blake2s256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Copias que anotó la sesión `cli-<pid>` en `dir`: (hash, ruta).
#[cfg(windows)]
fn manifest(dir: &Path) -> Vec<(String, PathBuf)> {
    fs::read_to_string(dir.join("targets"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(h, p)| (h.to_string(), PathBuf::from(p)))
        .collect()
}

/// ¿Puso `target` otra sesión de keypen que sigue abierta?
#[cfg(windows)]
fn placed_by_live_session(root: &Path, target: &Path) -> bool {
    let Ok(entries) = fs::read_dir(root) else {
        return false;
    };
    entries.flatten().any(|e| {
        let name = e.file_name();
        name.to_str()
            .and_then(|n| n.strip_prefix("cli-"))
            .and_then(|p| p.parse::<i32>().ok())
            .is_some_and(files::alive)
            && manifest(&e.path()).iter().any(|(_, p)| p == target)
    })
}

/// Barrido de una sesión `cli-<pid>` que terminó de golpe: en Windows destruye las
/// copias que dejó en tu home, si siguen como las dejó (si la CLI las cambió, no
/// se tocan y la próxima sesión avisa de que existen fuera del pendrive).
pub fn clean_stale(dir: &Path) {
    #[cfg(windows)]
    for (hash, target) in manifest(dir) {
        if fs::read(&target).is_ok_and(|d| hex_digest(&Zeroizing::new(d)) == hash) {
            files::shred_file(&target);
        }
    }
    #[cfg(unix)]
    let _ = dir;
}

impl Drop for Linked {
    fn drop(&mut self) {
        if self.dir.is_some() || !self.links.is_empty() {
            self.collect();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths() {
        let home = home().unwrap();
        assert_eq!(
            rel_path(&home.join(".config").join("gh").join("hosts.yml")).unwrap(),
            ".config/gh/hosts.yml"
        );
        assert_eq!(
            target_path(&home, ".config/gh/hosts.yml"),
            home.join(".config").join("gh").join("hosts.yml")
        );
        assert!(rel_path(Path::new("/etc/hosts")).is_err());
        assert!(rel_path(&home).is_err());
        assert!(rel_path(&home.join("a/../../etc")).is_err());
    }
}
