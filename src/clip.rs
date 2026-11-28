//! `keypen copy`: pone un valor en el portapapeles y lo borra pasados unos segundos
//! o al sacar el pendrive, lo que ocurra antes. Lo borra un proceso auxiliar en
//! segundo plano (`keypen clip-clear`), que sólo conoce un hash del valor: si
//! mientras tanto copiaste otra cosa, no la toca.
//!
//! En macOS el valor se marca como «oculto» y «temporal» (convención de
//! nspasteboard.org) para que los gestores de portapapeles no lo guarden en su
//! historial. En Windows se excluye del historial del portapapeles (Win+V), de la
//! sincronización con la nube y de los programas que vigilan el portapapeles.

use crate::{sys, usb};
#[cfg(unix)]
use anyhow::bail;
use anyhow::{Context, Result};
use blake2::{Blake2s256, Digest};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};
#[cfg(unix)]
use zeroize::Zeroizing;

/// En macOS: copia con NSPasteboard, marcando el valor como oculto y temporal.
#[cfg(unix)]
const MAC_COPY: &str = r#"
ObjC.import('AppKit');
var data = $.NSFileHandle.fileHandleWithStandardInput.readDataToEndOfFile;
var s = $.NSString.alloc.initWithDataEncoding(data, $.NSUTF8StringEncoding);
var pb = $.NSPasteboard.generalPasteboard;
pb.clearContents;
pb.setStringForType(s, $.NSPasteboardTypeString);
pb.setStringForType($(''), 'org.nspasteboard.ConcealedType');
pb.setStringForType($(''), 'org.nspasteboard.TransientType');
'';
"#;

#[cfg(unix)]
fn has(cmd: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(cmd).is_file()))
}

/// Programas para escribir y leer el portapapeles en este sistema.
#[cfg(unix)]
fn tools() -> Result<(Vec<&'static str>, Vec<&'static str>)> {
    if cfg!(target_os = "macos") {
        return Ok((vec!["pbcopy"], vec!["pbpaste"]));
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_some() && has("wl-copy") {
        return Ok((vec!["wl-copy"], vec!["wl-paste", "--no-newline"]));
    }
    if has("xclip") {
        return Ok((
            vec!["xclip", "-selection", "clipboard"],
            vec!["xclip", "-selection", "clipboard", "-o"],
        ));
    }
    if has("xsel") {
        return Ok((
            vec!["xsel", "--clipboard", "--input"],
            vec!["xsel", "--clipboard", "--output"],
        ));
    }
    bail!("no encuentro cómo usar el portapapeles: instala wl-clipboard (Wayland) o xclip (X11)")
}

#[cfg(unix)]
fn pipe_into(cmd: &[&str], data: &[u8]) -> Result<()> {
    let mut child = Command::new(cmd[0])
        .args(&cmd[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("no se pudo ejecutar {}", cmd[0]))?;
    child.stdin.take().context("sin stdin")?.write_all(data)?;
    if !child.wait()?.success() {
        bail!("{} falló", cmd[0]);
    }
    Ok(())
}

#[cfg(unix)]
fn write(data: &[u8]) -> Result<()> {
    if cfg!(target_os = "macos")
        && pipe_into(&["osascript", "-l", "JavaScript", "-e", MAC_COPY], data).is_ok()
    {
        return Ok(());
    }
    pipe_into(&tools()?.0, data)
}

#[cfg(unix)]
fn read() -> Option<Zeroizing<Vec<u8>>> {
    let (_, paste) = tools().ok()?;
    let out = Command::new(paste[0])
        .args(&paste[1..])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    Some(Zeroizing::new(out.stdout))
}

#[cfg(windows)]
use win::{read, write};

#[cfg(windows)]
mod win {
    use anyhow::{Result, bail};
    use std::thread::sleep;
    use std::time::Duration;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW,
        SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
    };
    use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
    use zeroize::{Zeroize, Zeroizing};

    /// Otro programa puede tener el portapapeles abierto un instante.
    fn open() -> bool {
        for _ in 0..40 {
            if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                return true;
            }
            sleep(Duration::from_millis(25));
        }
        false
    }

    /// Copia `bytes` a memoria global para el portapapeles.
    unsafe fn global(bytes: &[u8]) -> *mut core::ffi::c_void {
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1));
            if h.is_null() {
                return h;
            }
            let p = GlobalLock(h) as *mut u8;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            GlobalUnlock(h);
            h
        }
    }

    /// Formatos con los que Windows decide qué guardar: con valor 0, el contenido
    /// no entra en el historial (Win+V) ni se sube a la nube.
    const PRIVATE: [&str; 3] = [
        "CanIncludeInClipboardHistory",
        "CanUploadToCloudClipboard",
        "ExcludeClipboardContentFromMonitorProcessing",
    ];

    pub fn write(data: &[u8]) -> Result<()> {
        let text = std::str::from_utf8(data)?;
        let mut wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        if !open() {
            wide.zeroize();
            bail!("el portapapeles está ocupado por otro programa");
        }
        unsafe {
            EmptyClipboard();
            if !text.is_empty() {
                let bytes = std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2);
                SetClipboardData(CF_UNICODETEXT as u32, global(bytes));
                for name in PRIVATE {
                    let w: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
                    let fmt = RegisterClipboardFormatW(w.as_ptr());
                    if fmt != 0 {
                        SetClipboardData(fmt, global(&0u32.to_le_bytes()));
                    }
                }
            }
            CloseClipboard();
        }
        wide.zeroize();
        Ok(())
    }

    pub fn read() -> Option<Zeroizing<Vec<u8>>> {
        if !open() {
            return None;
        }
        let mut out = Zeroizing::new(Vec::new());
        unsafe {
            let h = GetClipboardData(CF_UNICODETEXT as u32);
            if !h.is_null() {
                let p = GlobalLock(h) as *const u16;
                if !p.is_null() {
                    let max = GlobalSize(h) / 2;
                    let units = std::slice::from_raw_parts(p, max);
                    let len = units.iter().position(|&u| u == 0).unwrap_or(max);
                    let text = Zeroizing::new(String::from_utf16_lossy(&units[..len]));
                    out.extend_from_slice(text.as_bytes());
                    GlobalUnlock(h);
                }
            }
            CloseClipboard();
        }
        Some(out)
    }
}

fn digest(data: &[u8]) -> [u8; 32] {
    Blake2s256::digest(data).into()
}

/// Copia `value` y deja en segundo plano un proceso que lo borrará.
pub fn copy(value: &str, secs: u64, vault: &Path, dev: u64) -> Result<()> {
    write(value.as_bytes())?;
    let exe = std::env::current_exe().context("no se encuentra el ejecutable de keypen")?;
    let mut cmd = Command::new(exe);
    cmd.args([
        "clip-clear",
        "--secs",
        &secs.to_string(),
        "--dev",
        &dev.to_string(),
        "--vault-file",
    ])
    .arg(vault)
    .stdin(Stdio::piped())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    // Sesión propia: sobrevive a cerrar la terminal.
    sys::detach(&mut cmd);
    let mut child = cmd
        .spawn()
        .context("no se pudo programar el borrado del portapapeles")?;
    // El hash va por stdin: no aparece en la lista de procesos.
    child
        .stdin
        .take()
        .context("sin stdin")?
        .write_all(&digest(value.as_bytes()))?;
    Ok(())
}

/// Proceso auxiliar: espera `secs` segundos (o a que se retire el pendrive) y
/// vacía el portapapeles si todavía contiene el valor copiado.
pub fn clear_later(secs: u64, vault: &Path, dev: u64) -> Result<i32> {
    let mut expected = [0u8; 32];
    std::io::stdin().read_exact(&mut expected)?;
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline && usb::is_present(vault, dev) {
        sleep(Duration::from_millis(300));
    }
    if read().is_some_and(|now| digest(&now) == expected) {
        write(b"")?;
    }
    Ok(0)
}
