//! Localización del pendrive y detección de su retirada.

use crate::sys;
use anyhow::{Context, Result, bail};
use std::fs;
use std::path::{Path, PathBuf};

pub const VAULT_DIR: &str = ".keypen";
pub const VAULT_FILE: &str = "vault.kp";

pub fn vault_path_for_mount(mount: &Path) -> PathBuf {
    mount.join(VAULT_DIR).join(VAULT_FILE)
}

/// Busca `.keypen/vault.kp` en los volúmenes montados.
/// `explicit` (flag `--vault` o `KEYPEN_VAULT`) tiene prioridad: puede ser el
/// archivo del vault o el punto de montaje del pendrive.
pub fn find_vault(explicit: Option<&Path>) -> Result<PathBuf> {
    if let Some(p) = explicit {
        let candidate = if p.is_dir() {
            vault_path_for_mount(p)
        } else {
            p.to_path_buf()
        };
        if !candidate.is_file() {
            bail!("no existe el vault {}", candidate.display());
        }
        return Ok(candidate);
    }

    // Ejecutado desde el pendrive: el lanzador define KEYPEN_HOME con su raíz.
    if let Some(home) = std::env::var_os("KEYPEN_HOME") {
        let candidate = vault_path_for_mount(Path::new(&home));
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    // macOS: /Volumes/*; Linux: /run/media/$USER/*, /media/…, /mnt/*; Windows: D:\, E:\…
    let mut found = Vec::new();
    for mount in sys::mount_points() {
        let candidate = vault_path_for_mount(&mount);
        if candidate.is_file() && !found.contains(&candidate) {
            found.push(candidate);
        }
    }
    match found.len() {
        0 => bail!(
            "no se encontró ningún pendrive con keypen. Conéctalo o crea uno con `keypen init <punto-de-montaje>`"
        ),
        1 => Ok(found.remove(0)),
        _ => {
            let list: Vec<String> = found.iter().map(|p| format!("  {}", p.display())).collect();
            bail!(
                "hay varios pendrives con keypen; elige uno con --vault:\n{}",
                list.join("\n")
            )
        }
    }
}

/// Identificador del dispositivo (filesystem) donde está el vault.
pub fn device_id(path: &Path) -> Result<u64> {
    sys::device_id(path).with_context(|| format!("no se pudo acceder a {}", path.display()))
}

/// El pendrive sigue presente si el vault existe y está en el mismo dispositivo
/// que cuando se abrió (evita que otro volumen con el mismo nombre lo "suplante").
pub fn is_present(vault: &Path, dev: u64) -> bool {
    sys::device_id(vault).is_ok_and(|d| d == dev)
}

/// Comprueba que `mount` no está en el mismo disco que el sistema.
pub fn ensure_external(mount: &Path) -> Result<()> {
    let target = fs::metadata(mount).with_context(|| format!("no existe {}", mount.display()))?;
    if !target.is_dir() {
        bail!("{} no es un directorio (punto de montaje)", mount.display());
    }
    // La raíz del sistema (`/`, `C:\`) y la carpeta personal.
    if sys::same_volume(mount, &sys::system_places())? {
        bail!(
            "{} está en el disco interno, no en un pendrive (usa --force si de verdad lo quieres)",
            mount.display()
        );
    }
    Ok(())
}
