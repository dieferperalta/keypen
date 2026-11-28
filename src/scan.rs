//! `keypen scan`: busca tus credenciales reales en archivos, logs o en lo que estás a
//! punto de commitear, y dice dónde aparecen sin mostrarlas.
//!
//! A diferencia de un escáner de secretos genérico, keypen sabe exactamente qué
//! valores buscar (los del vault), así que no adivina por patrones.

use crate::secrets::Needle;
use anyhow::{Context, Result, bail};
use memchr::memmem::Finder;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Carpetas que no se recorren: el historial de git y dependencias o compilados
/// regenerables, que suelen ser enormes.
const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".venv",
    "venv",
    "__pycache__",
];
const MAX_FILE: u64 = 100 * 1024 * 1024;
const MAX_HITS_PER_FILE: usize = 20;

fn collect(path: &Path, out: &mut Vec<PathBuf>) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.is_dir() {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if SKIP_DIRS.contains(&name) {
            return;
        }
        let Ok(entries) = fs::read_dir(path) else {
            return;
        };
        let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        children.sort();
        for child in children {
            collect(&child, out);
        }
    } else if meta.is_file() && meta.len() <= MAX_FILE {
        out.push(path.to_path_buf());
    }
}

/// Busca las agujas en `content` e imprime cada coincidencia como `ruta:línea`.
fn report(name: &str, content: &[u8], finders: &[(Finder, &Needle)]) -> usize {
    let mut hits: Vec<(usize, &str)> = Vec::new();
    for (finder, needle) in finders {
        for pos in finder.find_iter(content) {
            let line = memchr::memchr_iter(b'\n', &content[..pos]).count() + 1;
            hits.push((line, &needle.label));
        }
    }
    hits.sort();
    hits.dedup();
    for (line, label) in hits.iter().take(MAX_HITS_PER_FILE) {
        println!("⚠️  {name}:{line}  {label}");
    }
    if hits.len() > MAX_HITS_PER_FILE {
        println!("   … y {} más en {name}", hits.len() - MAX_HITS_PER_FILE);
    }
    hits.len()
}

fn finders(needles: &[Needle]) -> Vec<(Finder<'_>, &Needle)> {
    needles
        .iter()
        .map(|n| (Finder::new(n.bytes.as_slice()), n))
        .collect()
}

/// Recorre `paths` (archivos o carpetas). Devuelve cuántas coincidencias hubo.
pub fn paths(paths: &[PathBuf], needles: &[Needle]) -> Result<usize> {
    let mut list = Vec::new();
    for p in paths {
        if !p.exists() {
            bail!("no existe {}", p.display());
        }
        collect(p, &mut list);
    }
    let finders = finders(needles);
    let (mut hits, mut files_hit) = (0, 0);
    for file in &list {
        let Ok(content) = fs::read(file) else {
            continue;
        };
        let n = report(&file.display().to_string(), &content, &finders);
        hits += n;
        files_hit += usize::from(n > 0);
    }
    if hits == 0 {
        println!(
            "✅ Ninguna credencial encontrada en {} archivo(s) ({} valores buscados)",
            list.len(),
            needles.len()
        );
    } else {
        println!(
            "\n{hits} coincidencia(s) en {files_hit} archivo(s). Si alguna está en un archivo compartido o versionado, rota esa credencial."
        );
    }
    Ok(hits)
}

fn git(args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("git")
        .args(args)
        .output()
        .context("no se pudo ejecutar git")?;
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(out.stdout)
}

/// Revisa lo preparado para el próximo commit (`git add`). Lo usa el hook pre-commit.
pub fn staged(needles: &[Needle]) -> Result<usize> {
    let names = git(&[
        "diff",
        "--cached",
        "--name-only",
        "-z",
        "--diff-filter=ACMR",
    ])?;
    let finders = finders(needles);
    let mut hits = 0;
    for name in names.split(|&b| b == 0).filter(|n| !n.is_empty()) {
        let name = String::from_utf8_lossy(name);
        let content = git(&["show", &format!(":{name}")])?;
        hits += report(&name, &content, &finders);
    }
    Ok(hits)
}

const PRE_COMMIT: &str = r#"#!/bin/sh
# Windows (Git for Windows): lanzador verificado de PowerShell.
if [ -n "$APPDATA" ] && command -v cygpath >/dev/null 2>&1; then
  KP_LAUNCH="$(cygpath -u "$APPDATA")/keypen/launch.ps1"
  if [ -f "$KP_LAUNCH" ]; then
    powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$(cygpath -w "$KP_LAUNCH")" scan --staged
    code=$?
    [ $code -eq 1 ] && exit 1
    [ $code -ne 0 ] && echo "⚠️  keypen: no se pudo revisar el commit" >&2
    exit 0
  fi
fi
# keypen: impide commitear tus credenciales (instalado con `keypen git-hook`).
# Para saltarlo una vez, si es un falso positivo: git commit --no-verify
# Usa el lanzador verificado de `keypen setup`, que sólo ejecuta el programa del
# pendrive si es el autorizado en este ordenador.
if [ -f "$HOME/.config/keypen/launch" ]; then
  sh "$HOME/.config/keypen/launch" scan --staged
  code=$?
  # 1 = credenciales encontradas; cualquier otro fallo no bloquea el commit.
  [ $code -eq 1 ] && exit 1
  [ $code -ne 0 ] && echo "⚠️  keypen: no se pudo revisar el commit" >&2
  exit 0
fi
if command -v keypen >/dev/null 2>&1; then
  exec keypen scan --staged
fi
echo "⚠️  keypen: no se revisó el commit (conecta el pendrive para comprobar credenciales)" >&2
exit 0
"#;

/// Instala el hook pre-commit en el repositorio git actual.
pub fn install_git_hook() -> Result<()> {
    let hooks = PathBuf::from(
        String::from_utf8(git(&["rev-parse", "--git-path", "hooks"])?)
            .context("ruta de hooks inválida")?
            .trim(),
    );
    fs::create_dir_all(&hooks)?;
    let hook = hooks.join("pre-commit");
    if let Ok(current) = fs::read_to_string(&hook) {
        if !current.contains("keypen") {
            bail!(
                "ya existe un hook pre-commit en {} que no es de keypen. Añade esta línea donde corresponda:\n  keypen scan --staged || exit 1",
                hook.display()
            );
        }
    }
    fs::write(&hook, PRE_COMMIT)
        .with_context(|| format!("no se pudo escribir {}", hook.display()))?;
    crate::sys::make_executable(&hook)?;
    println!("✅ Hook instalado en {}", hook.display());
    println!(
        "   Cada commit se revisará en busca de tus credenciales (pide la contraseña si no hay un perfil cargado)."
    );
    Ok(())
}
