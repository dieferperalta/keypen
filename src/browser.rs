//! Perfiles de navegador (Chrome, Brave, Chromium, Edge) guardados cifrados en el
//! pendrive: cookies, sesiones iniciadas, historial y extensiones sólo existen en el
//! ordenador mientras el navegador está abierto con keypen.
//!
//! Cada perfil vive en `.keypen/browsers/<nombre>.kpb`, separado del vault porque
//! pesa decenas o cientos de MB. Se cifra con una clave aleatoria de 32 bytes que
//! está DENTRO del vault (así se abre con la misma contraseña y `keypen passwd` no
//! tiene que volver a cifrarlo).
//!
//! Formato del archivo:
//!
//! ```text
//! "KEYPENB1" (8) | prefijo del nonce (19) | bloque 0 | bloque 1 | … | bloque final
//! ```
//!
//! El contenido es un tar.gz del directorio completo del perfil, cifrado por
//! bloques de 1 MiB con XChaCha20-Poly1305 al estilo STREAM: el nonce de cada bloque
//! es `prefijo | contador (u32 BE) | 1 si es el último`, y el AAD es la cabecera más
//! el nombre del perfil. Así no hace falta tenerlo todo en memoria, y un archivo
//! recortado, reordenado o cambiado por el de otro perfil no se descifra.

use crate::files;
use anyhow::{Context, Result, bail};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use rand::RngCore;
use rand::rngs::OsRng;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"KEYPENB1";
const PREFIX_LEN: usize = 19;
const CHUNK: usize = 1 << 20;
const TAG_LEN: usize = 16;

/// Navegadores basados en Chromium que keypen sabe abrir.
struct Kind {
    id: &'static str,
    label: &'static str,
    mac: &'static str,
    linux: &'static [&'static str],
    /// Dentro de `%ProgramFiles%`, `%ProgramFiles(x86)%` o `%LOCALAPPDATA%`.
    windows: &'static str,
}

const KINDS: &[Kind] = &[
    Kind {
        id: "brave",
        label: "Brave",
        mac: "Brave Browser.app/Contents/MacOS/Brave Browser",
        linux: &["brave-browser", "brave", "brave-browser-stable"],
        windows: r"BraveSoftware\Brave-Browser\Application\brave.exe",
    },
    Kind {
        id: "chrome",
        label: "Google Chrome",
        mac: "Google Chrome.app/Contents/MacOS/Google Chrome",
        linux: &["google-chrome", "google-chrome-stable"],
        windows: r"Google\Chrome\Application\chrome.exe",
    },
    Kind {
        id: "chromium",
        label: "Chromium",
        mac: "Chromium.app/Contents/MacOS/Chromium",
        linux: &["chromium", "chromium-browser"],
        windows: r"Chromium\Application\chrome.exe",
    },
    Kind {
        id: "edge",
        label: "Microsoft Edge",
        mac: "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        linux: &["microsoft-edge", "microsoft-edge-stable"],
        windows: r"Microsoft\Edge\Application\msedge.exe",
    },
];

/// Se guarda TODO el perfil (historial, cookies, sesiones, contraseñas,
/// extensiones, ajustes y cachés). Sólo se omiten los bloqueos (`Singleton*` en
/// macOS y Linux, `lockfile` en Windows), que apuntan a este ordenador y harían
/// creer al navegador en otro equipo que el perfil sigue abierto. Enlaces, sockets
/// y demás archivos especiales no se copian.
fn skipped(name: &str) -> bool {
    name.starts_with("Singleton") || name == "lockfile"
}

pub fn label(id: &str) -> &'static str {
    KINDS
        .iter()
        .find(|k| k.id == id)
        .map_or("navegador", |k| k.label)
}

/// Ejecutable del navegador `id`, si está instalado.
fn executable(kind: &Kind) -> Option<PathBuf> {
    if cfg!(windows) {
        ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
            .iter()
            .filter_map(std::env::var_os)
            .map(|r| PathBuf::from(r).join(kind.windows))
            .find(|p| p.is_file())
    } else if cfg!(target_os = "macos") {
        let mut roots = vec![PathBuf::from("/Applications")];
        if let Some(home) = std::env::var_os("HOME") {
            roots.push(PathBuf::from(home).join("Applications"));
        }
        roots
            .into_iter()
            .map(|r| r.join(kind.mac))
            .find(|p| p.is_file())
    } else {
        let path = std::env::var_os("PATH")?;
        kind.linux.iter().find_map(|name| {
            std::env::split_paths(&path)
                .map(|d| d.join(name))
                .find(|p| p.is_file())
        })
    }
}

/// Elige el navegador: el pedido, o el primero instalado (Brave, Chrome, Chromium, Edge).
pub fn find(wanted: Option<&str>) -> Result<(&'static str, PathBuf)> {
    let installed: Vec<(&Kind, PathBuf)> = KINDS
        .iter()
        .filter_map(|k| executable(k).map(|p| (k, p)))
        .collect();
    let names = installed
        .iter()
        .map(|(k, _)| k.id)
        .collect::<Vec<_>>()
        .join(", ");
    match wanted {
        Some(id) => {
            if !KINDS.iter().any(|k| k.id == id) {
                bail!("navegador desconocido: `{id}` (usa brave, chrome, chromium o edge)");
            }
            installed
                .into_iter()
                .find(|(k, _)| k.id == id)
                .map(|(k, p)| (k.id, p))
                .with_context(|| {
                    format!(
                        "{} no está instalado en este ordenador (instalados: {})",
                        label(id),
                        if names.is_empty() { "ninguno" } else { &names }
                    )
                })
        }
        None => installed
            .into_iter()
            .next()
            .map(|(k, p)| (k.id, p))
            .context(
                "no hay ningún navegador compatible instalado (Brave, Chrome, Chromium o Edge)",
            ),
    }
}

/// Nombres de perfil válidos: letras, números, `-` y `_`.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// `<pendrive>/.keypen/browsers/<nombre>.kpb`.
pub fn store_path(vault: &Path, name: &str) -> PathBuf {
    vault
        .parent()
        .unwrap_or(Path::new("."))
        .join("browsers")
        .join(format!("{name}.kpb"))
}

pub fn new_key() -> Zeroizing<[u8; 32]> {
    let mut key = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(key.as_mut());
    key
}

/// Opciones fijas para el navegador. El llavero del sistema guardaría en CADA
/// ordenador la clave con la que el navegador cifra cookies y contraseñas: el
/// perfil no funcionaría en otro equipo y quedaría un rastro en el llavero. Con
/// estas opciones esa clave es fija y la protección la da el cifrado de keypen.
pub fn launch_args(dir: &Path, extra: &[String]) -> Vec<String> {
    let mut args = vec![
        format!("--user-data-dir={}", dir.display()),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
    ];
    if cfg!(target_os = "macos") {
        args.push("--use-mock-keychain".into());
    } else if cfg!(target_os = "linux") {
        args.push("--password-store=basic".into());
    }
    // En Windows no hay opción equivalente: el navegador cifra cookies y
    // contraseñas con la protección de datos de Windows (DPAPI), ligada a tu
    // usuario. El perfil sólo conserva las sesiones en el mismo usuario de Windows.
    args.extend(extra.iter().cloned());
    args
}

/// Directorio privado para la copia descifrada del perfil. Falla si el mismo
/// perfil ya está abierto en este ordenador (dos navegadores guardarían encima).
pub fn session_dir(name: &str) -> Result<PathBuf> {
    let root = files::root();
    files::private_dir(&root)?;
    files::sweep_stale(&root);
    if let Some(pid) = open_pid(name) {
        bail!("el perfil de navegador `{name}` ya está abierto (pid {pid})");
    }
    let dir = root.join(format!("browser-{name}-{}", std::process::id()));
    if fs::symlink_metadata(&dir).is_ok() {
        files::wipe(&dir);
    }
    files::private_dir(&dir)?;
    Ok(dir)
}

/// pid que tiene abierto el perfil `name` en este ordenador, si lo hay: el keypen
/// que lo vigila o, si keypen murió de golpe, el navegador que sigue abierto.
pub fn open_pid(name: &str) -> Option<i32> {
    let prefix = format!("browser-{name}-");
    fs::read_dir(files::root())
        .ok()?
        .flatten()
        .find_map(|entry| {
            let pid = entry
                .file_name()
                .to_str()?
                .strip_prefix(&prefix)?
                .parse::<i32>()
                .ok()?;
            if files::alive(pid) {
                Some(pid)
            } else {
                running_pid(&entry.path())
            }
        })
}

/// pid del navegador que usa el perfil descifrado en `dir`, si sigue abierto.
/// Chromium deja mientras tanto el enlace `SingletonLock` → `<host>-<pid>`.
#[cfg(unix)]
pub fn running_pid(dir: &Path) -> Option<i32> {
    let target = fs::read_link(dir.join("SingletonLock")).ok()?;
    let pid = target.to_str()?.rsplit_once('-')?.1.parse::<i32>().ok()?;
    files::alive(pid).then_some(pid)
}

/// En Windows el bloqueo (`lockfile`) no dice el pid: se busca el proceso
/// abierto con `--user-data-dir=<dir>`.
#[cfg(windows)]
pub fn running_pid(dir: &Path) -> Option<i32> {
    if !dir.join("lockfile").exists() {
        return None;
    }
    crate::sys::process_with_arg(&format!("--user-data-dir={}", dir.display()))
}

/// Borra del pendrive el perfil cifrado: lo sobrescribe con ceros y lo elimina
/// (también un `.kpb.tmp` que haya quedado de un guardado interrumpido). En una
/// memoria flash la sobrescritura no garantiza que sea irrecuperable, pero sin la
/// clave, que se borra del vault, el contenido cifrado no se puede leer.
pub fn destroy(store: &Path) -> io::Result<()> {
    let zeros = vec![0u8; CHUNK];
    for path in [store.to_path_buf(), store.with_extension("kpb.tmp")] {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_file() {
            if let Ok(mut f) = fs::OpenOptions::new().write(true).open(&path) {
                let mut left = meta.len();
                while left > 0 {
                    let n = left.min(CHUNK as u64) as usize;
                    f.write_all(&zeros[..n])?;
                    left -= n as u64;
                }
                f.sync_all()?;
            }
        }
        fs::remove_file(&path)?;
    }
    Ok(())
}

fn aad(prefix: &[u8; PREFIX_LEN], name: &str) -> Vec<u8> {
    let mut aad = MAGIC.to_vec();
    aad.extend_from_slice(prefix);
    aad.extend_from_slice(name.as_bytes());
    aad
}

fn nonce(prefix: &[u8; PREFIX_LEN], counter: u32, last: bool) -> XNonce {
    let mut n = [0u8; 24];
    n[..PREFIX_LEN].copy_from_slice(prefix);
    n[PREFIX_LEN..PREFIX_LEN + 4].copy_from_slice(&counter.to_be_bytes());
    n[23] = last as u8;
    XNonce::from(n)
}

/// Cifra por bloques lo que se le escribe.
struct Sealer<W: Write> {
    out: W,
    cipher: XChaCha20Poly1305,
    prefix: [u8; PREFIX_LEN],
    aad: Vec<u8>,
    counter: u32,
    buf: Zeroizing<Vec<u8>>,
}

impl<W: Write> Sealer<W> {
    fn new(mut out: W, key: &[u8; 32], name: &str) -> io::Result<Self> {
        let mut prefix = [0u8; PREFIX_LEN];
        OsRng.fill_bytes(&mut prefix);
        out.write_all(MAGIC)?;
        out.write_all(&prefix)?;
        Ok(Sealer {
            out,
            cipher: XChaCha20Poly1305::new(key.into()),
            aad: aad(&prefix, name),
            prefix,
            counter: 0,
            buf: Zeroizing::new(Vec::with_capacity(CHUNK + 1)),
        })
    }

    fn seal(&mut self, len: usize, last: bool) -> io::Result<()> {
        let n = nonce(&self.prefix, self.counter, last);
        let ct = self
            .cipher
            .encrypt(
                &n,
                Payload {
                    msg: &self.buf[..len],
                    aad: &self.aad,
                },
            )
            .map_err(|_| io::Error::other("error al cifrar el perfil"))?;
        self.out.write_all(&ct)?;
        self.buf.drain(..len);
        self.counter = self
            .counter
            .checked_add(1)
            .ok_or_else(|| io::Error::other("perfil demasiado grande"))?;
        Ok(())
    }

    /// Cifra el último bloque (puede estar vacío) y devuelve el destino.
    fn finish(mut self) -> io::Result<W> {
        let len = self.buf.len();
        self.seal(len, true)?;
        Ok(self.out)
    }
}

impl<W: Write> Write for Sealer<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        // `>` y no `>=`: el último bloque siempre existe, aunque quede vacío.
        while self.buf.len() > CHUNK {
            self.seal(CHUNK, false)?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

/// Descifra por bloques lo que se lee.
struct Opener<R: BufRead> {
    inp: R,
    cipher: XChaCha20Poly1305,
    prefix: [u8; PREFIX_LEN],
    aad: Vec<u8>,
    counter: u32,
    plain: Zeroizing<Vec<u8>>,
    pos: usize,
    done: bool,
}

fn corrupt() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "el perfil está dañado o fue manipulado",
    )
}

impl<R: BufRead> Opener<R> {
    fn new(mut inp: R, key: &[u8; 32], name: &str) -> io::Result<Self> {
        let mut magic = [0u8; 8];
        inp.read_exact(&mut magic).map_err(|_| corrupt())?;
        if &magic != MAGIC {
            return Err(corrupt());
        }
        let mut prefix = [0u8; PREFIX_LEN];
        inp.read_exact(&mut prefix).map_err(|_| corrupt())?;
        Ok(Opener {
            inp,
            cipher: XChaCha20Poly1305::new(key.into()),
            aad: aad(&prefix, name),
            prefix,
            counter: 0,
            plain: Zeroizing::new(Vec::new()),
            pos: 0,
            done: false,
        })
    }

    fn next_chunk(&mut self) -> io::Result<()> {
        let mut ct = vec![0u8; CHUNK + TAG_LEN];
        let mut n = 0;
        while n < ct.len() {
            match self.inp.read(&mut ct[n..])? {
                0 => break,
                k => n += k,
            }
        }
        if n < TAG_LEN {
            return Err(corrupt());
        }
        let last = n < ct.len() || self.inp.fill_buf()?.is_empty();
        let plain = self
            .cipher
            .decrypt(
                &nonce(&self.prefix, self.counter, last),
                Payload {
                    msg: &ct[..n],
                    aad: &self.aad,
                },
            )
            .map_err(|_| corrupt())?;
        self.plain = Zeroizing::new(plain);
        self.pos = 0;
        self.counter = self.counter.checked_add(1).ok_or_else(corrupt)?;
        self.done = last;
        Ok(())
    }
}

impl<R: BufRead> Read for Opener<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pos == self.plain.len() {
            if self.done {
                return Ok(0);
            }
            self.next_chunk()?;
        }
        let n = out.len().min(self.plain.len() - self.pos);
        out[..n].copy_from_slice(&self.plain[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// Añade al tar el contenido de `dir` (sólo archivos y carpetas; sin enlaces,
/// sockets ni cachés).
fn add_dir<W: Write>(tar: &mut tar::Builder<W>, dir: &Path, rel: &Path) -> io::Result<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if skipped(name_str) {
            continue;
        }
        let path = entry.path();
        let rel = rel.join(&name);
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            tar.append_dir(&rel, &path)?;
            add_dir(tar, &path, &rel)?;
        } else if meta.is_file() {
            match tar.append_path_with_name(&path, &rel) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                other => other?,
            }
        }
    }
    Ok(())
}

/// Cifra el directorio del perfil en el pendrive. Escritura atómica: si el
/// pendrive desaparece a mitad, el perfil anterior queda intacto.
/// Devuelve el tamaño del archivo cifrado.
pub fn save(dir: &Path, store: &Path, key: &[u8; 32], name: &str) -> Result<u64> {
    let parent = store.parent().context("ruta de perfil inválida")?;
    fs::create_dir_all(parent)?;
    let tmp = store.with_extension("kpb.tmp");
    let write = || -> io::Result<()> {
        let file = File::create(&tmp)?;
        let sealer = Sealer::new(BufWriter::with_capacity(CHUNK, file), key, name)?;
        let mut tar = tar::Builder::new(GzEncoder::new(sealer, Compression::fast()));
        tar.follow_symlinks(false);
        add_dir(&mut tar, dir, Path::new(""))?;
        let file = tar
            .into_inner()?
            .finish()?
            .finish()?
            .into_inner()
            .map_err(|e| e.into_error())?;
        file.sync_all()?;
        Ok(())
    };
    if let Err(e) = write() {
        let _ = fs::remove_file(&tmp);
        return Err(e).context("no se pudo guardar el perfil en el pendrive");
    }
    fs::rename(&tmp, store)?;
    if let Ok(d) = File::open(parent) {
        let _ = d.sync_all();
    }
    Ok(fs::metadata(store)?.len())
}

/// Descifra el perfil del pendrive en `dir`.
pub fn load(store: &Path, dir: &Path, key: &[u8; 32], name: &str) -> Result<()> {
    let file =
        File::open(store).with_context(|| format!("no se pudo abrir {}", store.display()))?;
    let opener = Opener::new(BufReader::with_capacity(CHUNK, file), key, name)?;
    let mut archive = tar::Archive::new(GzDecoder::new(opener));
    archive.set_preserve_permissions(true);
    archive.set_overwrite(true);
    archive
        .unpack(dir)
        .context("no se pudo descifrar el perfil (¿pendrive dañado o archivo manipulado?)")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(size: usize) {
        let key = [7u8; 32];
        let data: Vec<u8> = (0..size).map(|i| (i * 31 % 251) as u8).collect();
        let mut s = Sealer::new(Vec::new(), &key, "p").unwrap();
        s.write_all(&data).unwrap();
        let sealed = s.finish().unwrap();
        let mut out = Vec::new();
        Opener::new(&sealed[..], &key, "p")
            .unwrap()
            .read_to_end(&mut out)
            .unwrap();
        assert_eq!(out, data, "tamaño {size}");

        // Otro nombre de perfil (AAD distinto): no se descifra.
        let mut o = Opener::new(&sealed[..], &key, "otro").unwrap();
        assert!(o.read_to_end(&mut Vec::new()).is_err());
        // Recortado justo en un límite de bloque: se detecta.
        if size > CHUNK {
            let cut = 8 + PREFIX_LEN + CHUNK + TAG_LEN;
            let mut o = Opener::new(&sealed[..cut], &key, "p").unwrap();
            assert!(o.read_to_end(&mut Vec::new()).is_err());
        }
        // Un byte cambiado: se detecta.
        let mut bad = sealed.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        let mut o = Opener::new(&bad[..], &key, "p").unwrap();
        assert!(o.read_to_end(&mut Vec::new()).is_err());
    }

    #[test]
    fn stream_roundtrip() {
        for size in [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, 2 * CHUNK, 2 * CHUNK + 17] {
            roundtrip(size);
        }
    }

    #[test]
    fn names() {
        assert!(valid_name("trabajo"));
        assert!(valid_name("cliente-2_b"));
        assert!(!valid_name(""));
        assert!(!valid_name("../x"));
        assert!(!valid_name("a b"));
    }
}
