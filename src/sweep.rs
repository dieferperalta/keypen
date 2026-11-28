//! Busca procesos y contenedores con credenciales más allá del grupo de procesos.
//!
//! Cada sesión de keypen (`run`, `shell`, `keypen-load`) marca el entorno de sus
//! procesos con `KEYPEN_SESSION=<token aleatorio>`. Un proceso puede salirse del grupo
//! (`setsid`, `nohup`, demonios, trabajos de zsh, tmux…), pero conserva su entorno.
//! Así que, al cerrar la sesión, se revisan TODOS los procesos del usuario y se
//! terminan los que lleven la marca.
//!
//! Al retirar el pendrive se buscan además procesos y contenedores Docker sin marca
//! cuyo entorno contenga el valor de alguna credencial de la sesión. Para no guardar
//! los valores en memoria se comparan hashes BLAKE2s con una clave aleatoria, y sólo
//! cuentan los procesos iniciados después de la sesión (los anteriores no pudieron
//! recibir las credenciales de keypen).
//!
//! Se lee el entorno *con el que arrancó* cada proceso: `/proc/<pid>/environ` en Linux,
//! `sysctl KERN_PROCARGS2` en macOS (lo mismo que usa `ps eww`) y la memoria del
//! proceso en Windows (ver `sys`).

use crate::secrets;
use crate::sys;
use blake2::{Blake2s256, Digest};
use rand::RngCore;
use rand::rngs::OsRng;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

pub const MARKER: &str = "KEYPEN_SESSION";
const GRACE: Duration = Duration::from_secs(3);

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub struct Session {
    pub token: String,
    key: [u8; 32],
    hashes: HashSet<[u8; 32]>,
    /// Inicio de la sesión, en segundos Unix.
    start: u64,
}

impl Session {
    /// Sesión nueva para `run`/`shell`/`env`, con las variables del perfil.
    pub fn new<'a>(vars: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut raw = [0u8; 16];
        OsRng.fill_bytes(&mut raw);
        let token = raw.iter().map(|b| format!("{b:02x}")).collect();
        Self::build(token, vars)
    }

    /// Sesión de `keypen-load`, reconstruida por `keypen watch` a partir de su
    /// propio entorno (lo hereda de la shell justo después de cargar el perfil).
    pub fn from_env() -> Option<Self> {
        let token = std::env::var(MARKER).ok()?;
        let keys = std::env::var("KEYPEN_LOADED_KEYS").unwrap_or_default();
        let vars: Vec<(String, Zeroizing<String>)> = keys
            .split_whitespace()
            .filter_map(|k| {
                std::env::var(k)
                    .ok()
                    .map(|v| (k.to_string(), Zeroizing::new(v)))
            })
            .collect();
        Some(Self::build(
            token,
            vars.iter().map(|(k, v)| (k.as_str(), v.as_str())),
        ))
    }

    fn build<'a>(token: String, vars: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut key = [0u8; 32];
        OsRng.fill_bytes(&mut key);
        let mut session = Session {
            token,
            key,
            hashes: HashSet::new(),
            start: now_secs(),
        };
        for (k, v) in vars {
            if secrets::looks_secret(k, v, false) {
                let h = session.hash(v.as_bytes());
                session.hashes.insert(h);
            }
        }
        session
    }

    fn hash(&self, value: &[u8]) -> [u8; 32] {
        let mut h = Blake2s256::new();
        h.update(self.key);
        h.update(value);
        h.finalize().into()
    }

    /// ¿Pertenece a esta sesión un proceso o contenedor con este entorno
    /// (entradas `K=V` separadas por NUL) que arrancó en `started`?
    ///
    /// - Lleva nuestra marca → sí.
    /// - Lleva la marca de OTRA sesión → no (es de esa sesión).
    /// - Sin marca, con el valor de una credencial y arrancado después de la sesión
    ///   → sí, si `by_value`.
    fn matches(&self, env: &[u8], started: Option<u64>, by_value: bool) -> bool {
        let mut other_marker = false;
        let mut value_hit = false;
        for entry in env.split(|&b| b == 0) {
            let Some(eq) = entry.iter().position(|&b| b == b'=') else {
                continue;
            };
            let (k, v) = (&entry[..eq], &entry[eq + 1..]);
            if k == MARKER.as_bytes() {
                if v == self.token.as_bytes() {
                    return true;
                }
                other_marker = true;
            } else if by_value && !value_hit && v.len() >= 8 && !self.hashes.is_empty() {
                value_hit = self.hashes.contains(&self.hash(v));
            }
        }
        value_hit && !other_marker && started.is_some_and(|t| t + 2 >= self.start)
    }
}

/// Procesos de la sesión, sin contar a keypen ni a sus antecesores.
fn find(session: &Session, by_value: bool) -> Vec<i32> {
    let procs = sys::processes();
    let parent: HashMap<i32, i32> = procs.iter().map(|p| (p.pid, p.ppid)).collect();
    let started: HashMap<i32, Option<u64>> = procs.iter().map(|p| (p.pid, p.started)).collect();
    let mut keep = HashSet::new();
    let mut p = std::process::id() as i32;
    while p > 1 && keep.insert(p) {
        p = parent.get(&p).copied().unwrap_or(1);
    }
    let candidates: Vec<i32> = procs
        .iter()
        .map(|p| p.pid)
        .filter(|p| *p > 0 && !keep.contains(p))
        .collect();
    let mut hits = Vec::new();
    sys::with_environs(&candidates, |pid, env| {
        if session.matches(env, started.get(&pid).copied().flatten(), by_value) {
            hits.push(pid);
        }
    });
    hits
}

/// ¿Queda vivo algún proceso con la marca de la sesión?
pub fn has_processes(session: &Session) -> bool {
    !find(session, false).is_empty()
}

/// Pide que terminen (SIGTERM; en Windows, cerrar sus ventanas), da hasta
/// `GRACE` de margen y termina a la fuerza lo que quede.
fn terminate(pids: &[i32]) {
    sys::terminate(pids);
    let deadline = Instant::now() + GRACE;
    while Instant::now() < deadline && pids.iter().any(|&p| sys::alive(p)) {
        sleep(Duration::from_millis(100));
    }
    for &p in pids {
        if sys::alive(p) {
            sys::kill(p);
        }
    }
}

/// Termina los procesos de la sesión que sigan vivos y devuelve cuántos eran.
/// Repite la búsqueda por si alguno lanzó hijos mientras se cerraba.
pub fn processes(session: &Session, by_value: bool) -> usize {
    let mut total = 0;
    for _ in 0..3 {
        let targets = find(session, by_value);
        if targets.is_empty() {
            break;
        }
        total += targets.len();
        terminate(&targets);
    }
    total
}

/// Ejecuta un comando con límite de tiempo y devuelve su salida si terminó bien.
fn run_timeout(cmd: &mut Command, limit: Duration) -> Option<Zeroizing<Vec<u8>>> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Zeroizing::new(Vec::new());
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = reader.join().ok()?;
                return status.success().then_some(out);
            }
            Ok(None) if Instant::now() < deadline => sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Días desde 1970-01-01 (algoritmo de Howard Hinnant).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `2026-11-26T16:03:29.123Z` (UTC, como lo da Docker) → segundos Unix.
fn parse_rfc3339(s: &str) -> Option<u64> {
    let num = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let days = days_from_civil(num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let secs = days * 86_400 + num(11, 13)? * 3_600 + num(14, 16)? * 60 + num(17, 19)?;
    u64::try_from(secs).ok()
}

/// Para los contenedores Docker con la marca de la sesión o con el valor de una
/// credencial (iniciados después de la sesión). Devuelve cuántos. Si Docker no está
/// instalado o no responde, no hace nada.
pub fn docker(session: &Session) -> usize {
    let Some(ids) = run_timeout(
        Command::new("docker").args(["ps", "-q", "--no-trunc"]),
        Duration::from_secs(5),
    ) else {
        return 0;
    };
    let ids: Vec<String> = String::from_utf8_lossy(&ids)
        .split_whitespace()
        .map(String::from)
        .collect();
    if ids.is_empty() {
        return 0;
    }
    // Una línea por contenedor: `id|inicio\0VAR=valor\0VAR=valor…`
    let format = r#"{{.Id}}|{{.State.StartedAt}}{{range .Config.Env}}{{"\x00"}}{{.}}{{end}}"#;
    let Some(out) = run_timeout(
        Command::new("docker")
            .args(["inspect", "--format", format])
            .args(&ids),
        Duration::from_secs(10),
    ) else {
        return 0;
    };
    let mut hits = Vec::new();
    for line in out.split(|&b| b == b'\n') {
        let (head, env) = match line.iter().position(|&b| b == 0) {
            Some(i) => (&line[..i], &line[i + 1..]),
            None => (line, &[][..]),
        };
        let head = String::from_utf8_lossy(head);
        let Some((id, started)) = head.split_once('|') else {
            continue;
        };
        if session.matches(env, parse_rfc3339(started), true) {
            hits.push(id.to_string());
        }
    }
    if !hits.is_empty() {
        let _ = run_timeout(
            Command::new("docker")
                .args(["stop", "--time", "3"])
                .args(&hits),
            Duration::from_secs(30),
        );
    }
    hits.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Proceso auxiliar para el test siguiente: sólo espera.
    #[test]
    #[ignore]
    fn helper_wait() {
        sleep(Duration::from_secs(30));
    }

    /// Se lanza el propio binario de tests y no `/bin/sleep`: macOS oculta el
    /// entorno de los programas del sistema (protegidos por SIP), incluso a `ps -E`.
    #[test]
    fn reads_environment_of_other_process() {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "sweep::tests::helper_wait"])
            .env("KEYPEN_TEST_VAR", "valor-de-prueba")
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        sleep(Duration::from_millis(300));
        let env = sys::environ(child.id() as i32);
        let _ = child.kill();
        let _ = child.wait();
        let env = env.expect("no se pudo leer el entorno");
        let text = String::from_utf8_lossy(&env);
        assert!(
            text.contains("KEYPEN_TEST_VAR=valor-de-prueba"),
            "entorno leído: {text:.300}"
        );
    }

    #[test]
    fn rfc3339() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_rfc3339("2026-11-26T16:03:29.123456789Z"),
            Some(1_795_709_009)
        );
    }

    #[test]
    fn matching() {
        let s = Session::new([
            ("API_KEY", "valor-secreto-de-prueba-123"),
            ("NODE_ENV", "production"),
        ]);
        let mine = format!("PATH=/bin\0{MARKER}={}\0", s.token);
        assert!(s.matches(mine.as_bytes(), None, false));
        // Otra sesión con la misma clave: es suya, no nuestra.
        let other = format!("{MARKER}=otra\0API_KEY=valor-secreto-de-prueba-123\0");
        assert!(!s.matches(other.as_bytes(), Some(now_secs()), true));
        // Sin marca, con la clave y posterior a la sesión: sólo por valor.
        let leaked = "X=valor-secreto-de-prueba-123\0";
        assert!(!s.matches(leaked.as_bytes(), Some(now_secs()), false));
        assert!(s.matches(leaked.as_bytes(), Some(now_secs()), true));
        // ...pero no si arrancó antes de la sesión.
        assert!(!s.matches(leaked.as_bytes(), Some(s.start - 60), true));
        // La configuración (`NODE_ENV`) nunca cuenta.
        assert!(!s.matches(b"NODE_ENV=production\0", Some(now_secs()), true));
    }
}
