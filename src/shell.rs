//! Integración con la shell: cargar las credenciales como variables de entorno
//! de la terminal actual y borrarlas automáticamente al retirar el pendrive.
//!
//! Un proceso no puede modificar el entorno de la shell que lo lanzó, así que el
//! trabajo se reparte:
//! - `keypen env` imprime `export …` y la shell lo evalúa (`keypen-load`).
//! - `keypen watch` queda en segundo plano vigilando el pendrive. Si desaparece,
//!   mata los procesos lanzados desde esa shell después de la carga y le envía
//!   SIGUSR1; un trap en la shell hace `unset` de las variables.
//! - Además, un hook `precmd` comprueba el pendrive antes de cada prompt.
//!
//! La función `keypen` de la shell usa el keypen del pendrive conectado
//! (`<pendrive>/keypen`) y, si no hay, el instalado en la PC.
//!
//! En Windows la shell es PowerShell: `keypen env` imprime `$env:X = '…'`, lanza él
//! mismo el vigilante y, como no hay señales, el prompt comprueba antes de cada
//! orden si el vigilante sigue vivo.

use crate::files;
use crate::guard::Guard;
use crate::sweep;
use crate::sys;
use crate::usb;
use crate::vault::Profile;
use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// Con la terminal cerrada, cada cuánto se comprueba si quedan procesos con la marca.
const ORPHAN_CHECK: Duration = Duration::from_secs(5);

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Comillas simples de PowerShell: dentro sólo hay que duplicar la comilla, y
/// PowerShell también acepta como comilla simple las tipográficas ‘ ’ ‚ ‛.
fn ps_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    out
}

/// Una línea que define la variable `k` en la shell: `export k='v';` o, en
/// Windows (PowerShell), `$env:k = 'v'`.
pub fn export_line(k: &str, v: &str) -> String {
    if cfg!(windows) {
        format!("$env:{k} = {}\n", ps_quote(v))
    } else {
        format!("export {k}={};\n", sh_quote(v))
    }
}

/// Script `export …` para evaluar en la shell. `extra` son las variables con las
/// rutas de los archivos secretos, que viven en `files_dir`.
pub fn exports(
    env: &Profile,
    extra: &[(String, String)],
    files_dir: Option<&Path>,
    session_token: &str,
    profile: &str,
    vault: &Path,
    dev: u64,
) -> Zeroizing<String> {
    let mut out = Zeroizing::new(String::new());
    let mut keys: Vec<&str> = env.keys().map(String::as_str).collect();
    for (k, v) in env {
        out.push_str(&export_line(k, v));
    }
    for (k, v) in extra {
        out.push_str(&export_line(k, v));
        keys.push(k);
    }
    if let Some(dir) = files_dir {
        out.push_str(&export_line("KEYPEN_FILES_DIR", &dir.to_string_lossy()));
    }
    out.push_str(&export_line(sweep::MARKER, session_token));
    out.push_str(&export_line("KEYPEN_LOADED_KEYS", &keys.join(" ")));
    out.push_str(&export_line("KEYPEN_PROFILE", profile));
    out.push_str(&export_line("KEYPEN_VAULT_PATH", &vault.to_string_lossy()));
    out.push_str(&export_line("KEYPEN_DEV", &dev.to_string()));
    out.push_str(&export_line("KEYPEN_ACTIVE", "1"));
    out
}

pub fn hook(shell: &str) -> Result<String> {
    let text = match shell {
        "zsh" => ZSH_HOOK,
        "bash" => BASH_HOOK,
        "powershell" | "pwsh" => POWERSHELL_HOOK,
        other => bail!("shell no soportada: {other} (usa zsh, bash o powershell)"),
    };
    // La lista de asistentes sale de ia.rs, para no mantener dos copias.
    let agents: Vec<&str> = crate::ia::AGENTS.iter().map(|(prog, _)| *prog).collect();
    Ok(text.replace("__KEYPEN_IA__", &agents.join("|")))
}

/// Nombre del binario del pendrive para este sistema y arquitectura (como en `usb/keypen`).
fn platform_binary() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", _) => Some("keypen-macos"),
        ("linux", "x86_64") => Some("keypen-linux-x86_64"),
        ("linux", "aarch64") => Some("keypen-linux-aarch64"),
        // Windows en ARM ejecuta el de x86_64 por emulación.
        ("windows", _) => Some("keypen-windows-x86_64.exe"),
        _ => None,
    }
}

/// Raíz del pendrive: la que indica el lanzador o la del vault detectado.
fn stick_root() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("KEYPEN_HOME") {
        return Some(PathBuf::from(home));
    }
    let vault = usb::find_vault(None).ok()?;
    Some(vault.parent()?.parent()?.to_path_buf())
}

fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Añade la huella del programa del pendrive a la lista de confianza de este
/// ordenador. Devuelve el binario autorizado, si había pendrive con programa.
fn trust_stick(dir: &Path) -> Result<Option<PathBuf>> {
    let Some(bin) = stick_root()
        .zip(platform_binary())
        .map(|(root, name)| root.join(".keypen/bin").join(name))
        .filter(|b| b.is_file())
    else {
        return Ok(None);
    };
    let hash =
        sha256_hex(&fs::read(&bin).with_context(|| format!("no se pudo leer {}", bin.display()))?);
    let file = dir.join("trusted");
    let mut lines: Vec<String> = fs::read_to_string(&file)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .filter(|l| !l.is_empty() && *l != hash)
        .collect();
    lines.push(hash);
    // Sólo las versiones más recientes (p. ej. el pendrive principal y su copia).
    let start = lines.len().saturating_sub(MAX_TRUSTED);
    write_private(&file, &(lines[start..].join("\n") + "\n"))?;
    Ok(Some(bin))
}

/// Escribe un archivo que sólo puede leer y modificar el usuario.
fn write_private(path: &Path, content: &str) -> Result<()> {
    let tmp = path.with_extension("tmp");
    sys::private_file(
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true),
    )
    .open(&tmp)?
    .write_all(content.as_bytes())?;
    sys::restrict(&tmp, false)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Los scripts de PowerShell 5 sólo se leen como UTF-8 si llevan BOM.
fn with_bom(s: &str) -> String {
    format!("\u{feff}{s}")
}

/// Guarda el hook y el lanzador verificado en ~/.config/keypen/, autoriza el
/// programa del pendrive conectado y enlaza el hook desde el rc de la shell.
pub fn setup(shell: &str) -> Result<()> {
    let snippet = hook(shell)?;
    let home = sys::home().context("no se encuentra tu carpeta personal")?;
    let dir = sys::config_dir().context("no se encuentra la carpeta de configuración")?;
    fs::create_dir_all(&dir)?;
    sys::restrict(&dir, true)?;
    let windows = matches!(shell, "powershell" | "pwsh");
    let hook_file = dir.join(if windows {
        "keypen.ps1".to_string()
    } else {
        format!("keypen.{shell}")
    });
    if windows {
        write_private(&hook_file, &with_bom(&snippet))?;
        write_private(&dir.join("launch.ps1"), &with_bom(LAUNCH_PS1))?;
    } else {
        write_private(&hook_file, &snippet)?;
        write_private(&dir.join("launch"), LAUNCH)?;
    }
    match trust_stick(&dir)? {
        Some(bin) => println!(
            "🔏 Programa del pendrive autorizado en este ordenador: {}\n   Si alguien lo modifica, keypen se negará a ejecutarlo. Tras actualizarlo, vuelve a ejecutar `keypen setup`.",
            bin.display()
        ),
        None => println!(
            "ℹ️  No hay un pendrive con keypen conectado: se usará el keypen instalado. Repite `keypen setup` con el pendrive para autorizarlo."
        ),
    }
    if windows {
        return setup_powershell(&hook_file);
    }

    let rc = home.join(if shell == "zsh" { ".zshrc" } else { ".bashrc" });
    let line = format!(
        "[ -f \"$HOME/.config/keypen/keypen.{shell}\" ] && . \"$HOME/.config/keypen/keypen.{shell}\"  # keypen"
    );
    let current = fs::read_to_string(&rc).unwrap_or_default();
    if current
        .lines()
        .any(|l| l.contains(".config/keypen/keypen."))
    {
        println!("✅ Hook actualizado en {}", hook_file.display());
    } else {
        let mut f = fs::OpenOptions::new().create(true).append(true).open(&rc)?;
        writeln!(f, "\n{line}")?;
        println!(
            "✅ Integración instalada: {} (enlazada desde {})",
            hook_file.display(),
            rc.display()
        );
    }
    println!("   Abre una terminal nueva y usa: keypen-load -p <perfil>");
    Ok(())
}

/// Ejecuta una orden de PowerShell y devuelve su salida (en UTF-8).
fn powershell(exe: &str, script: &str) -> Option<String> {
    let out = Command::new(exe)
        .args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg(format!(
            "[Console]::OutputEncoding = [Text.Encoding]::UTF8; {script}"
        ))
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Enlaza el hook desde el perfil de Windows PowerShell y, si está instalado, de
/// PowerShell 7.
fn setup_powershell(hook_file: &Path) -> Result<()> {
    let line = r#"if (Test-Path "$env:APPDATA\keypen\keypen.ps1") { . "$env:APPDATA\keypen\keypen.ps1" }  # keypen"#;
    let mut linked = Vec::new();
    for exe in ["powershell.exe", "pwsh.exe"] {
        let Some(profile) =
            powershell(exe, "$PROFILE.CurrentUserAllHosts").filter(|p| !p.is_empty())
        else {
            continue;
        };
        let profile = PathBuf::from(profile);
        let current = fs::read(&profile).unwrap_or_default();
        let utf16 = current.starts_with(&[0xFF, 0xFE]);
        let text = if utf16 {
            let units: Vec<u16> = current[2..]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16_lossy(&units)
        } else {
            String::from_utf8_lossy(&current).into_owned()
        };
        if !text.contains("keypen\\keypen.ps1") {
            if let Some(parent) = profile.parent() {
                fs::create_dir_all(parent)?;
            }
            let add = format!("\r\n{line}\r\n");
            let bytes: Vec<u8> = if utf16 {
                add.encode_utf16().flat_map(u16::to_le_bytes).collect()
            } else {
                add.into_bytes()
            };
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&profile)?
                .write_all(&bytes)?;
        }
        linked.push(profile.display().to_string());
    }
    if linked.is_empty() {
        bail!("no se encontró PowerShell");
    }
    println!(
        "✅ Integración instalada: {} (enlazada desde {})",
        hook_file.display(),
        linked.join(" y ")
    );
    if powershell("powershell.exe", "Get-ExecutionPolicy")
        .is_some_and(|p| p == "Restricted" || p == "AllSigned")
    {
        println!(
            "⚠️  PowerShell no ejecuta scripts en este ordenador, así que no cargará la integración. Para permitir los tuyos:\n   Set-ExecutionPolicy -Scope CurrentUser RemoteSigned"
        );
    }
    println!("   Abre una terminal nueva y usa: keypen-load -p <perfil>");
    Ok(())
}

/// Cuántas huellas del programa del pendrive se recuerdan.
const MAX_TRUSTED: usize = 4;

/// Lanzador verificado (`~/.config/keypen/launch`). Vive en el ordenador, no en
/// el pendrive: copia el programa del pendrive a un directorio privado,
/// comprueba que su SHA-256 esté en `~/.config/keypen/trusted` y sólo entonces
/// lo ejecuta. Así, quien manipule el pendrive no puede hacer que ejecutes otro
/// programa (que podría robar tu contraseña).
const LAUNCH: &str = r#"#!/bin/sh
# keypen: lanzador verificado, instalado por `keypen setup`. No lo edites a mano.
# Sus propios fallos salen con código 2 (el 1 lo usa `scan` para "credenciales encontradas").
TRUST="$HOME/.config/keypen/trusted"
ROOT=
for f in /Volumes/*/keypen /run/media/"$USER"/*/keypen /media/"$USER"/*/keypen /media/*/keypen /mnt/*/keypen; do
  if [ -f "$f" ] && [ -d "${f%/keypen}/.keypen/bin" ]; then ROOT=${f%/keypen}; break; fi
done
if [ -z "$ROOT" ]; then
  if command -v keypen >/dev/null 2>&1; then exec keypen "$@"; fi
  echo "keypen: conecta el pendrive" >&2; exit 2
fi
case "$(uname -s)-$(uname -m)" in
  Darwin-*)                  NAME=keypen-macos ;;
  Linux-x86_64|Linux-amd64)  NAME=keypen-linux-x86_64 ;;
  Linux-aarch64|Linux-arm64) NAME=keypen-linux-aarch64 ;;
  *) echo "keypen: sistema no soportado: $(uname -s) $(uname -m)" >&2; exit 2 ;;
esac
BIN="$ROOT/.keypen/bin/$NAME"
[ -f "$BIN" ] || { echo "keypen: falta $BIN en el pendrive" >&2; exit 2; }
CACHE="${XDG_RUNTIME_DIR:-${TMPDIR:-/tmp}}"
CACHE="${CACHE%/}/keypen-$(id -u)"
( umask 077; mkdir -p "$CACHE" ) || exit 2
[ -O "$CACHE" ] || { echo "keypen: $CACHE no te pertenece; abortando" >&2; exit 2; }
chmod 700 "$CACHE"
# Se verifica la COPIA, que es lo que se ejecuta: el pendrive podría cambiar entre medias.
TMP="$CACHE/keypen.$$"
cp "$BIN" "$TMP" || exit 2
if command -v sha256sum >/dev/null 2>&1; then SUM=$(sha256sum < "$TMP"); else SUM=$(shasum -a 256 < "$TMP"); fi
SUM=${SUM%% *}
if ! grep -qx "$SUM" "$TRUST" 2>/dev/null; then
  rm -f "$TMP"
  echo "❌ keypen: el programa del pendrive ($ROOT) no es el que autorizaste en este ordenador." >&2
  echo "   Si alguien pudo manipular el pendrive, NO escribas tu contraseña." >&2
  echo "   Si lo actualizaste tú, autorízalo con: sh '$ROOT/keypen' setup" >&2
  exit 2
fi
chmod 700 "$TMP" && mv -f "$TMP" "$CACHE/keypen-verified" || exit 2
KEYPEN_HOME="$ROOT" exec "$CACHE/keypen-verified" "$@"
"#;

/// Lanzador verificado de Windows (`%APPDATA%\keypen\launch.ps1`): lo mismo que
/// [`LAUNCH`]. Cada ejecución usa una copia con nombre propio, porque Windows no
/// deja reemplazar un programa en marcha (p. ej. el vigilante de `keypen-load`).
const LAUNCH_PS1: &str = r#"# keypen: lanzador verificado, instalado por `keypen setup`. No lo edites a mano.
# Sus propios fallos salen con código 2 (el 1 lo usa `scan` para "credenciales encontradas").
$ErrorActionPreference = 'Stop'
$trust = Join-Path $env:APPDATA 'keypen\trusted'
$root = $null
foreach ($d in [IO.DriveInfo]::GetDrives()) {
  if ($d.DriveType -eq 'Network' -or $d.DriveType -eq 'CDRom' -or -not $d.IsReady) { continue }
  $r = $d.RootDirectory.FullName
  if ((Test-Path -LiteralPath (Join-Path $r 'keypen.cmd')) -and (Test-Path -LiteralPath (Join-Path $r '.keypen\bin'))) { $root = $r; break }
}
if (-not $root) {
  $inst = Get-Command keypen.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($inst) { & $inst.Source @args; exit $LASTEXITCODE }
  [Console]::Error.WriteLine('keypen: conecta el pendrive'); exit 2
}
$bin = Join-Path $root '.keypen\bin\keypen-windows-x86_64.exe'
if (-not (Test-Path -LiteralPath $bin)) { [Console]::Error.WriteLine("keypen: falta $bin en el pendrive"); exit 2 }
$cache = Join-Path $env:LOCALAPPDATA 'keypen\cache'
New-Item -ItemType Directory -Force -Path $cache | Out-Null
# Copias de otras veces (las que siguen en marcha no se pueden borrar y se quedan).
Get-ChildItem -LiteralPath $cache -Filter 'keypen-*.exe' -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue
$exe = Join-Path $cache ('keypen-' + [guid]::NewGuid().ToString('N').Substring(0, 12) + '.exe')
# Se verifica la COPIA, que es lo que se ejecuta: el pendrive podría cambiar entre medias.
Copy-Item -LiteralPath $bin -Destination $exe
$sum = (Get-FileHash -Algorithm SHA256 -LiteralPath $exe).Hash.ToLower()
if (-not ((Test-Path -LiteralPath $trust) -and ((Get-Content -LiteralPath $trust) -contains $sum))) {
  Remove-Item -Force -LiteralPath $exe
  [Console]::Error.WriteLine("❌ keypen: el programa del pendrive ($root) no es el que autorizaste en este ordenador.")
  [Console]::Error.WriteLine('   Si alguien pudo manipular el pendrive, NO escribas tu contraseña.')
  [Console]::Error.WriteLine("   Si lo actualizaste tú, autorízalo con: ${root}keypen.cmd setup")
  exit 2
}
$prev = $env:KEYPEN_HOME
$env:KEYPEN_HOME = $root
try { & $exe @args; $code = $LASTEXITCODE } finally { $env:KEYPEN_HOME = $prev }
Remove-Item -Force -LiteralPath $exe -ErrorAction SilentlyContinue
exit $code
"#;

const POWERSHELL_HOOK: &str = r#"# --- keypen (PowerShell) ---
# `keypen` usa el lanzador verificado que instala `keypen setup`: sólo ejecuta el
# programa del pendrive si es el que autorizaste en este ordenador.
function global:keypen {
  $launch = Join-Path $env:APPDATA 'keypen\launch.ps1'
  if (Test-Path -LiteralPath $launch) {
    & $launch @args
  } elseif (Get-Command keypen.exe -CommandType Application -ErrorAction SilentlyContinue) {
    & keypen.exe @args
  } else {
    [Console]::Error.WriteLine("keypen: ejecuta una vez 'E:\keypen.cmd setup' (la letra de tu pendrive) para autorizarlo en este ordenador")
    $global:LASTEXITCODE = 1
  }
}
function global:keypen-load {
  keypen-unload -Quiet
  # La salida de keypen va en UTF-8: sin esto, PowerShell estropearía los acentos.
  $enc = [Console]::OutputEncoding
  [Console]::OutputEncoding = [Text.Encoding]::UTF8
  try { $out = keypen env --pid $PID @args } finally { [Console]::OutputEncoding = $enc }
  if ($LASTEXITCODE -ne 0 -or -not $out) { return }
  Invoke-Expression ($out -join "`n")
  Remove-Variable out
  $n = @($env:KEYPEN_LOADED_KEYS -split ' ' | Where-Object { $_ }).Count
  Write-Host "🔑 keypen: perfil '$env:KEYPEN_PROFILE' cargado ($n variables)"
}
function global:keypen-unload {
  param([switch]$Quiet)
  if ($global:_KeypenWatch) {
    $w = Get-Process -Id $global:_KeypenWatch -ErrorAction SilentlyContinue
    if ($w -and $w.ProcessName -like 'keypen*') { Stop-Process -Id $w.Id -Force -ErrorAction SilentlyContinue }
  }
  if ($env:KEYPEN_FILES_DIR) { keypen wipe --dir $env:KEYPEN_FILES_DIR *> $null }
  $global:_KeypenWatch = $null
  if (-not $env:KEYPEN_LOADED_KEYS) { Remove-Item Env:KEYPEN_FILES_DIR -ErrorAction SilentlyContinue; return }
  foreach ($k in ($env:KEYPEN_LOADED_KEYS -split ' ')) { if ($k) { Remove-Item "Env:$k" -ErrorAction SilentlyContinue } }
  foreach ($k in 'KEYPEN_LOADED_KEYS', 'KEYPEN_PROFILE', 'KEYPEN_VAULT_PATH', 'KEYPEN_DEV', 'KEYPEN_ACTIVE', 'KEYPEN_FILES_DIR', 'KEYPEN_SESSION', 'KEYPEN_DEADLINE', 'KEYPEN_NO_LOCK') {
    Remove-Item "Env:$k" -ErrorAction SilentlyContinue
  }
  if (-not $Quiet) { Write-Host "🔒 keypen: credenciales descargadas" }
}
# Antes de cada prompt: si el pendrive no está o el vigilante ya terminó (pendrive
# retirado, pantalla bloqueada, suspensión o tiempo máximo), se descarga.
function global:_keypen_check {
  # Sólo lo cargado con keypen-load (que fija KEYPEN_VAULT_PATH); dentro de
  # `keypen shell` ya vigila keypen y cierra la terminal entera.
  if (-not $env:KEYPEN_LOADED_KEYS -or -not $env:KEYPEN_VAULT_PATH) { return }
  $gone = -not (Test-Path -LiteralPath $env:KEYPEN_VAULT_PATH)
  if (-not $gone -and $global:_KeypenWatch) { $gone = -not (Get-Process -Id $global:_KeypenWatch -ErrorAction SilentlyContinue) }
  if ($gone) {
    keypen-unload -Quiet
    Write-Host "🔒 keypen: sesión cerrada (pendrive retirado, pantalla bloqueada, suspensión o tiempo máximo). Credenciales eliminadas de esta terminal"
  }
}
if (-not $global:_KeypenPrompt) {
  $global:_KeypenPrompt = $function:prompt
  function global:prompt { _keypen_check; & $global:_KeypenPrompt }
}
# --- fin keypen ---
"#;

const ZSH_HOOK: &str = r#"# --- keypen (zsh) ---
# `keypen` usa el lanzador verificado que instala `keypen setup`: sólo ejecuta el
# programa del pendrive si es el que autorizaste en este ordenador.
keypen() {
  if [[ -f $HOME/.config/keypen/launch ]]; then
    sh "$HOME/.config/keypen/launch" "$@"
  elif whence -p keypen >/dev/null; then
    command keypen "$@"
  else
    print -u2 "keypen: ejecuta una vez 'sh /Volumes/<PENDRIVE>/keypen setup' para autorizar el pendrive en este ordenador"; return 1
  fi
}
keypen-load() {
  keypen-unload --quiet
  local _kp_pre _kp_out
  _kp_pre="$(command pgrep -P $$ | tr '\n' ' ')"
  _kp_out="$(keypen env --pid $$ "$@")" || return 1
  eval "$_kp_out"; unset _kp_out
  keypen watch --pid $$ --vault-file "$KEYPEN_VAULT_PATH" --dev "$KEYPEN_DEV" --exclude "$_kp_pre" --files-dir "$KEYPEN_FILES_DIR" </dev/null >/dev/null 2>&1 &!
  _KEYPEN_WATCH=$!
  local -a _kp_keys=(${=KEYPEN_LOADED_KEYS})
  print "🔑 keypen: perfil '$KEYPEN_PROFILE' cargado (${#_kp_keys} variables)"
}
keypen-unload() {
  command pkill -f -- "watch --pid $$ --vault-file" 2>/dev/null
  [[ -n $KEYPEN_FILES_DIR ]] && keypen wipe --dir "$KEYPEN_FILES_DIR" >/dev/null 2>&1
  [[ -z $KEYPEN_LOADED_KEYS ]] && { unset KEYPEN_FILES_DIR; return 0 }
  local _kp_k
  for _kp_k in ${=KEYPEN_LOADED_KEYS}; do unset $_kp_k; done
  unset KEYPEN_LOADED_KEYS KEYPEN_PROFILE KEYPEN_VAULT_PATH KEYPEN_DEV KEYPEN_ACTIVE KEYPEN_FILES_DIR KEYPEN_SESSION KEYPEN_DEADLINE _KEYPEN_WATCH
  [[ $1 != --quiet ]] && print "🔒 keypen: credenciales descargadas"
  return 0
}
_keypen_expire() {
  [[ -z $KEYPEN_LOADED_KEYS ]] && return 0
  keypen-unload --quiet
  print "🔒 keypen: sesión cerrada (pendrive retirado, pantalla bloqueada, suspensión o tiempo máximo). Credenciales eliminadas de esta terminal"
}
# Antes de cada prompt: si el pendrive no está o el vigilante ya terminó, se descarga.
_keypen_check() {
  # Sólo lo cargado con keypen-load (que fija KEYPEN_VAULT_PATH); dentro de
  # `keypen shell` ya vigila keypen y cierra la terminal entera.
  [[ -z $KEYPEN_LOADED_KEYS || -z $KEYPEN_VAULT_PATH ]] && return 0
  if [[ ! -e $KEYPEN_VAULT_PATH ]] || { [[ -n $_KEYPEN_WATCH ]] && ! kill -0 $_KEYPEN_WATCH 2>/dev/null }; then
    _keypen_expire
  fi
}
# El vigilante envía SIGUSR1 al cerrar la sesión.
TRAPUSR1() { zle -I 2>/dev/null; _keypen_expire }
# Aviso al abrir un asistente de IA con credenciales cargadas: podrá leerlas todas.
_keypen_ia() {
  [[ -z $KEYPEN_LOADED_KEYS ]] && return 0
  local _kp_w=${${(z)1}[1]}
  case ${_kp_w:t} in
    (__KEYPEN_IA__)
      print -u2 "⚠️  keypen: ${_kp_w:t} va a poder leer las credenciales de '${KEYPEN_PROFILE:-este perfil}' (con printenv, por ejemplo)."
      print -u2 "   Si no las necesita, ábrelo en una terminal sin keypen." ;;
  esac
}
autoload -Uz add-zsh-hook
add-zsh-hook precmd _keypen_check
add-zsh-hook preexec _keypen_ia
# --- fin keypen ---
"#;

const BASH_HOOK: &str = r#"# --- keypen (bash) ---
# `keypen` usa el lanzador verificado que instala `keypen setup`: sólo ejecuta el
# programa del pendrive si es el que autorizaste en este ordenador.
keypen() {
  if [ -f "$HOME/.config/keypen/launch" ]; then
    sh "$HOME/.config/keypen/launch" "$@"
  elif type -P keypen >/dev/null; then
    command keypen "$@"
  else
    echo "keypen: ejecuta una vez 'sh /media/<PENDRIVE>/keypen setup' para autorizar el pendrive en este ordenador" >&2; return 1
  fi
}
keypen-load() {
  keypen-unload --quiet
  local _kp_pre _kp_out
  _kp_pre="$(command pgrep -P $$ | tr '\n' ' ')"
  _kp_out="$(keypen env --pid $$ "$@")" || return 1
  eval "$_kp_out"; unset _kp_out
  keypen watch --pid $$ --vault-file "$KEYPEN_VAULT_PATH" --dev "$KEYPEN_DEV" --exclude "$_kp_pre" --files-dir "$KEYPEN_FILES_DIR" </dev/null >/dev/null 2>&1 &
  _KEYPEN_WATCH=$!
  disown $! 2>/dev/null
  echo "🔑 keypen: perfil '$KEYPEN_PROFILE' cargado"
}
keypen-unload() {
  command pkill -f -- "watch --pid $$ --vault-file" 2>/dev/null
  [ -n "$KEYPEN_FILES_DIR" ] && keypen wipe --dir "$KEYPEN_FILES_DIR" >/dev/null 2>&1
  [ -z "$KEYPEN_LOADED_KEYS" ] && { unset KEYPEN_FILES_DIR; return 0; }
  local _kp_k
  for _kp_k in $KEYPEN_LOADED_KEYS; do unset "$_kp_k"; done
  unset KEYPEN_LOADED_KEYS KEYPEN_PROFILE KEYPEN_VAULT_PATH KEYPEN_DEV KEYPEN_ACTIVE KEYPEN_FILES_DIR KEYPEN_SESSION KEYPEN_DEADLINE _KEYPEN_WATCH
  [ "$1" != --quiet ] && echo "🔒 keypen: credenciales descargadas"
  return 0
}
_keypen_expire() {
  [ -z "$KEYPEN_LOADED_KEYS" ] && return 0
  keypen-unload --quiet
  echo "🔒 keypen: sesión cerrada (pendrive retirado, pantalla bloqueada, suspensión o tiempo máximo). Credenciales eliminadas de esta terminal"
}
# Antes de cada prompt: si el pendrive no está o el vigilante ya terminó, se descarga.
_keypen_check() {
  # Sólo lo cargado con keypen-load (que fija KEYPEN_VAULT_PATH); dentro de
  # `keypen shell` ya vigila keypen y cierra la terminal entera.
  { [ -z "$KEYPEN_LOADED_KEYS" ] || [ -z "$KEYPEN_VAULT_PATH" ]; } && return 0
  if [ ! -e "$KEYPEN_VAULT_PATH" ] || { [ -n "$_KEYPEN_WATCH" ] && ! kill -0 "$_KEYPEN_WATCH" 2>/dev/null; }; then
    _keypen_expire
  fi
}
# El vigilante envía SIGUSR1 al cerrar la sesión.
trap '_keypen_expire' USR1
PROMPT_COMMAND="_keypen_check${PROMPT_COMMAND:+;$PROMPT_COMMAND}"
# --- fin keypen ---
"#;

struct Tree {
    children: HashMap<i32, Vec<i32>>,
    parent: HashMap<i32, i32>,
}

/// Árbol de procesos del usuario.
fn process_tree() -> Tree {
    let mut tree = Tree {
        children: HashMap::new(),
        parent: HashMap::new(),
    };
    for p in sys::processes() {
        tree.children.entry(p.ppid).or_default().push(p.pid);
        tree.parent.insert(p.pid, p.ppid);
    }
    tree
}

/// Hijos que tiene ahora la shell `shell_pid`, sin contar a keypen: en Windows,
/// `keypen env` se los pasa al vigilante para no tocarlos (no tienen las credenciales).
#[cfg(windows)]
pub fn shell_children(shell_pid: i32) -> String {
    let me = std::process::id() as i32;
    sys::processes()
        .iter()
        .filter(|p| p.ppid == shell_pid && p.pid != me)
        .map(|p| p.pid.to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

/// En Windows lo lanza `keypen env` (PowerShell no puede dejar un trabajo en
/// segundo plano que sobreviva a la terminal). Recibe en su entorno las
/// credenciales y la marca de la sesión, como el vigilante de zsh y bash.
#[cfg(windows)]
pub fn spawn_watcher(
    shell_pid: i32,
    vault: &Path,
    dev: u64,
    files_dir: Option<&Path>,
    env: impl IntoIterator<Item = (String, String)>,
) -> Result<u32> {
    let exe = std::env::current_exe().context("no se encuentra el ejecutable de keypen")?;
    let mut cmd = Command::new(exe);
    cmd.args([
        "watch",
        "--pid",
        &shell_pid.to_string(),
        "--dev",
        &dev.to_string(),
    ])
    .arg("--vault-file")
    .arg(vault)
    .args(["--exclude", &shell_children(shell_pid)])
    .arg("--files-dir")
    .arg(files_dir.map(|d| d.as_os_str()).unwrap_or_default())
    .envs(env)
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null());
    sys::detach(&mut cmd);
    Ok(cmd
        .spawn()
        .context("no se pudo lanzar el vigilante del pendrive")?
        .id())
}

/// Descendientes (hijos, nietos…) de `root`.
fn descendants(tree: &Tree, root: i32) -> Vec<i32> {
    let mut result = Vec::new();
    let mut stack = vec![root];
    while let Some(p) = stack.pop() {
        for &k in tree.children.get(&p).into_iter().flatten() {
            result.push(k);
            stack.push(k);
        }
    }
    result
}

/// Proceso en segundo plano que vigila el pendrive para una shell concreta.
/// `exclude`: hijos que la shell ya tenía antes de cargar las credenciales
/// (no las tienen en su entorno, así que no se tocan, ni a ellos ni a sus descendientes).
/// `files_dir`: copias de los archivos secretos; se borran al retirar el pendrive o
/// cuando ya no queda nadie que pueda usarlas.
///
/// Si la terminal se cierra pero quedan procesos con la marca de la sesión (p. ej.
/// un `nohup` lanzado desde ella), el vigilante sigue activo hasta que terminen o se
/// retire el pendrive.
pub fn watch(
    shell_pid: i32,
    vault: &Path,
    dev: u64,
    exclude: &str,
    files_dir: Option<&Path>,
) -> Result<i32> {
    let me = std::process::id() as i32;
    let exclude: Vec<i32> = exclude
        .split_whitespace()
        .filter_map(|p| p.parse().ok())
        .collect();
    let wipe_files = || {
        if let Some(dir) = files_dir {
            let _ = files::wipe_session_dir(dir);
        }
    };
    // Las credenciales y la marca de la sesión llegan en el entorno del propio vigilante.
    let session = sweep::Session::from_env();
    let mut guard = Guard::from_env();
    let mut shell_gone = false;
    let mut last_orphan_check: Option<Instant> = None;

    loop {
        if !shell_gone && !sys::alive(shell_pid) {
            shell_gone = true;
        }
        if shell_gone && last_orphan_check.is_none_or(|t| t.elapsed() >= ORPHAN_CHECK) {
            last_orphan_check = Some(Instant::now());
            if !session.as_ref().is_some_and(sweep::has_processes) {
                wipe_files(); // terminal cerrada y ningún proceso con credenciales
                return Ok(0);
            }
        }
        if guard.check(vault, dev).is_some() {
            if shell_gone {
                if let Some(s) = &session {
                    sweep::processes(s, true);
                    sweep::docker(s);
                }
                wipe_files();
                return Ok(0);
            }
            let tree = process_tree();
            let mut keep: HashSet<i32> = HashSet::new();
            // El propio vigilante y sus ancestros (lanzador sh, subshell…).
            let mut p = me;
            while p > 1 && p != shell_pid && keep.insert(p) {
                p = tree.parent.get(&p).copied().unwrap_or(1);
            }
            for &p in &exclude {
                keep.insert(p);
                keep.extend(descendants(&tree, p));
            }
            let targets: Vec<i32> = descendants(&tree, shell_pid)
                .into_iter()
                .filter(|p| !keep.contains(p))
                .collect();
            sys::terminate(&targets);
            sleep(Duration::from_secs(2));
            for &p in &targets {
                if sys::alive(p) {
                    sys::kill(p);
                }
            }
            // Además de los descendientes de la shell: los que se escaparon del
            // árbol (demonios, `setsid`…) y los contenedores con las credenciales.
            if let Some(s) = &session {
                sweep::processes(s, true);
                sweep::docker(s);
            }
            wipe_files();
            sys::notify_shell(shell_pid);
            return Ok(0);
        }
        sleep(Duration::from_millis(300));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn powershell_quoting() {
        assert_eq!(ps_quote("abc"), "'abc'");
        assert_eq!(ps_quote("it's"), "'it''s'");
        assert_eq!(ps_quote("a\u{2019}b"), "'a\u{2019}\u{2019}b'");
        assert_eq!(ps_quote("$(rm x) `n"), "'$(rm x) `n'");
    }
}
