//! Cuándo hay que cerrar una sesión con credenciales: además de retirar el
//! pendrive, al bloquear la pantalla, al suspender el equipo o al cumplirse el
//! tiempo máximo (`--max`).

use crate::{sys, usb};
use anyhow::{Result, bail};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Variables con las que `keypen env` pasa la configuración a `keypen watch`.
pub const DEADLINE_VAR: &str = "KEYPEN_DEADLINE";
pub const NO_LOCK_VAR: &str = "KEYPEN_NO_LOCK";

/// Cada cuánto se pregunta al sistema si la pantalla está bloqueada.
const LOCK_CHECK: Duration = Duration::from_secs(2);
/// Si el reloj de pared avanza esto más que el reloj monótono (que se detiene
/// mientras el equipo duerme), hubo una suspensión.
const SLEEP_GAP: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reason {
    Unplugged,
    Locked,
    Slept,
    Expired,
}

impl Reason {
    pub fn describe(self) -> &'static str {
        match self {
            Reason::Unplugged => "pendrive retirado",
            Reason::Locked => "pantalla bloqueada",
            Reason::Slept => "el equipo estuvo suspendido",
            Reason::Expired => "se cumplió el tiempo máximo de la sesión (--max)",
        }
    }
}

pub struct Guard {
    lock: bool,
    deadline: Option<u64>,
    last_wall: SystemTime,
    /// Reloj que se detiene mientras el equipo duerme (ver `sys::monotonic`).
    last_mono: Duration,
    last_lock_check: Instant,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Momento (segundos Unix) en que vence una sesión de duración `max`.
pub fn deadline_after(max: Duration) -> u64 {
    now_secs() + max.as_secs()
}

impl Guard {
    /// `deadline`: segundos Unix a partir de los cuales la sesión se cierra.
    /// `lock`: cerrar al bloquear la pantalla o suspender el equipo.
    pub fn new(deadline: Option<u64>, lock: bool) -> Guard {
        Guard {
            lock,
            deadline,
            last_wall: SystemTime::now(),
            last_mono: sys::monotonic(),
            last_lock_check: Instant::now(),
        }
    }

    /// Configuración heredada en el entorno (la exporta `keypen env`).
    pub fn from_env() -> Guard {
        let deadline = std::env::var(DEADLINE_VAR)
            .ok()
            .and_then(|v| v.parse().ok());
        let lock = !std::env::var(NO_LOCK_VAR).is_ok_and(|v| !v.is_empty() && v != "0");
        Guard::new(deadline, lock)
    }

    /// Devuelve el motivo para cerrar la sesión, si lo hay.
    pub fn check(&mut self, vault: &Path, dev: u64) -> Option<Reason> {
        if !usb::is_present(vault, dev) {
            return Some(Reason::Unplugged);
        }
        if self.deadline.is_some_and(|d| now_secs() >= d) {
            return Some(Reason::Expired);
        }
        if !self.lock {
            return None;
        }
        let (wall, mono) = (SystemTime::now(), sys::monotonic());
        let wall_step = wall.duration_since(self.last_wall).unwrap_or_default();
        let mono_step = mono.saturating_sub(self.last_mono);
        self.last_wall = wall;
        self.last_mono = mono;
        if wall_step > mono_step + SLEEP_GAP {
            return Some(Reason::Slept);
        }
        let now = Instant::now();
        if now.duration_since(self.last_lock_check) >= LOCK_CHECK {
            self.last_lock_check = now;
            match screen_locked() {
                Some(true) => return Some(Reason::Locked),
                Some(false) => {}
                // Sin sesión gráfica (ssh, servidor…) no hay pantalla que bloquear.
                None => self.lock_unknown(),
            }
        }
        None
    }

    /// Si no se puede saber si la pantalla está bloqueada, se deja de preguntar
    /// (la suspensión se sigue detectando con los relojes).
    fn lock_unknown(&mut self) {
        self.last_lock_check = Instant::now() + Duration::from_secs(3600 * 24 * 365);
    }
}

/// Interpreta duraciones como `8h`, `90m`, `1h30m`, `45s` o `2d`.
pub fn parse_duration(s: &str) -> Result<Duration> {
    let mut total = 0u64;
    let mut num = String::new();
    for c in s.trim().chars() {
        if c.is_ascii_digit() {
            num.push(c);
            continue;
        }
        let n: u64 = match num.parse() {
            Ok(n) => n,
            Err(_) => bail!("duración inválida: `{s}` (ejemplos: 8h, 90m, 1h30m)"),
        };
        num.clear();
        total += n * match c {
            's' => 1,
            'm' => 60,
            'h' => 3600,
            'd' => 86400,
            _ => bail!("unidad desconocida `{c}` en `{s}` (usa s, m, h o d)"),
        };
    }
    if !num.is_empty() || total == 0 {
        bail!("duración inválida: `{s}` (ejemplos: 8h, 90m, 1h30m)");
    }
    Ok(Duration::from_secs(total))
}

#[cfg(target_os = "macos")]
fn screen_locked() -> Option<bool> {
    use std::ffi::{c_char, c_void};
    type CFRef = *const c_void;
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGSessionCopyCurrentDictionary() -> CFRef;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFDictionaryGetValue(dict: CFRef, key: CFRef) -> CFRef;
        fn CFStringCreateWithCString(alloc: CFRef, s: *const c_char, encoding: u32) -> CFRef;
        fn CFGetTypeID(x: CFRef) -> usize;
        fn CFBooleanGetTypeID() -> usize;
        fn CFBooleanGetValue(b: CFRef) -> u8;
        fn CFRelease(x: CFRef);
    }
    const UTF8: u32 = 0x0800_0100;
    unsafe {
        let dict = CGSessionCopyCurrentDictionary();
        if dict.is_null() {
            return None;
        }
        let flag = |name: &std::ffi::CStr| -> Option<bool> {
            let key = CFStringCreateWithCString(std::ptr::null(), name.as_ptr(), UTF8);
            let v = CFDictionaryGetValue(dict, key);
            CFRelease(key);
            (!v.is_null() && CFGetTypeID(v) == CFBooleanGetTypeID())
                .then(|| CFBooleanGetValue(v) != 0)
        };
        // Pantalla bloqueada, o la sesión no está en la consola (cambio rápido de usuario).
        let locked = flag(c"CGSSessionScreenIsLocked") == Some(true)
            || flag(c"kCGSSessionOnConsoleKey") == Some(false);
        CFRelease(dict);
        Some(locked)
    }
}

#[cfg(target_os = "linux")]
fn screen_locked() -> Option<bool> {
    let session = std::env::var("XDG_SESSION_ID").unwrap_or_else(|_| "auto".into());
    let out = std::process::Command::new("loginctl")
        .args(["show-session", &session, "-p", "LockedHint", "--value"])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    match String::from_utf8_lossy(&out.stdout).trim() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

/// Estado de la sesión de Windows según los Servicios de Escritorio Remoto
/// (también vale para la sesión local).
#[cfg(windows)]
fn screen_locked() -> Option<bool> {
    use windows_sys::Win32::System::RemoteDesktop::{
        WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTSFreeMemory, WTSINFOEXW,
        WTSQuerySessionInformationW, WTSSessionInfoEx,
    };
    // WTS_SESSIONSTATE_LOCK / UNLOCK
    const LOCKED: i32 = 0;
    const UNLOCKED: i32 = 1;
    unsafe {
        let mut buf: windows_sys::core::PWSTR = std::ptr::null_mut();
        let mut len = 0u32;
        if WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut buf,
            &mut len,
        ) == 0
            || buf.is_null()
        {
            return None;
        }
        let info = &*(buf as *const WTSINFOEXW);
        let state = if info.Level == 1 {
            match info.Data.WTSInfoExLevel1.SessionFlags as i32 {
                LOCKED => Some(true),
                UNLOCKED => Some(false),
                _ => None,
            }
        } else {
            None
        };
        WTSFreeMemory(buf.cast());
        state
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn screen_locked() -> Option<bool> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_duration("8h").unwrap(), Duration::from_secs(8 * 3600));
        assert_eq!(parse_duration("1h30m").unwrap(), Duration::from_secs(5400));
        assert_eq!(parse_duration("45s").unwrap(), Duration::from_secs(45));
        assert!(parse_duration("8").is_err());
        assert!(parse_duration("8x").is_err());
        assert!(parse_duration("0m").is_err());
    }

    #[test]
    fn screen_is_not_locked_now() {
        // Con la pantalla desbloqueada (o sin sesión gráfica) nunca debe decir "bloqueada".
        let state = screen_locked();
        eprintln!("screen_locked() = {state:?}");
        assert_ne!(state, Some(true));
    }

    #[test]
    fn detects_sleep_and_deadline() {
        let vault = std::env::current_exe().unwrap();
        let dev = usb::device_id(&vault).unwrap();
        let mut g = Guard::new(None, true);
        assert_eq!(g.check(&vault, dev), None);
        // El reloj de pared avanzó un minuto más que el monótono: hubo suspensión.
        g.last_wall -= Duration::from_secs(60);
        assert_eq!(g.check(&vault, dev), Some(Reason::Slept));
        // Con --no-lock no se vigila la suspensión.
        let mut g = Guard::new(None, false);
        g.last_wall -= Duration::from_secs(60);
        assert_eq!(g.check(&vault, dev), None);
        // Tiempo máximo cumplido.
        let mut g = Guard::new(Some(now_secs() - 1), false);
        assert_eq!(g.check(&vault, dev), Some(Reason::Expired));
        // Pendrive retirado.
        assert_eq!(
            g.check(Path::new("/no/existe"), dev),
            Some(Reason::Unplugged)
        );
    }
}
