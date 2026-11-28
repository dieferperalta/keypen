//! Lo que depende del sistema operativo: procesos, permisos, volúmenes, hora local
//! y lanzamiento en segundo plano. Hay dos implementaciones con la misma interfaz:
//! Unix (macOS y Linux) y Windows. El resto de keypen sólo usa este módulo.

use std::path::{Path, PathBuf};
#[cfg(test)]
use zeroize::Zeroizing;

/// Un proceso del usuario.
pub struct Proc {
    pub pid: i32,
    pub ppid: i32,
    /// Arranque en segundos Unix.
    pub started: Option<u64>,
}

/// Un proceso de la cadena que lanzó a keypen (ver `ancestors`).
pub struct Ancestor {
    /// Nombre corto: el del ejecutable, o el de la app en macOS (`Warp`, `Terminal`).
    pub name: String,
    /// Línea de órdenes: sirve para reconocer programas de node o python por su ruta.
    /// Puede contener cualquier cosa, así que nunca se escribe en ningún sitio.
    pub cmd: String,
}

pub use imp::*;

/// Entorno con el que arrancó `pid`: entradas `K=V` separadas por NUL.
#[cfg(test)]
pub fn environ(pid: i32) -> Option<Zeroizing<Vec<u8>>> {
    let mut found = None;
    with_environs(&[pid], |_, env| {
        found = Some(Zeroizing::new(env.to_vec()));
    });
    found
}

/// Carpeta personal del usuario.
pub fn home() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|h| h.is_absolute())
}

/// Carpeta de configuración de keypen en este ordenador: `~/.config/keypen` o
/// `%APPDATA%\keypen`.
pub fn config_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("keypen"))
    } else {
        home().map(|h| h.join(".config/keypen"))
    }
}

/// ¿Está `dir` en el mismo volumen que alguno de `others`?
pub fn same_volume(dir: &Path, others: &[PathBuf]) -> std::io::Result<bool> {
    let dev = device_id(dir)?;
    Ok(others.iter().any(|o| device_id(o).is_ok_and(|d| d == dev)))
}

#[cfg(unix)]
mod imp {
    use super::Proc;
    use std::fs::{self, DirBuilder, OpenOptions};
    use std::io;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    #[cfg(target_os = "macos")]
    use zeroize::Zeroize;
    use zeroize::Zeroizing;

    pub fn alive(pid: i32) -> bool {
        pid > 0
            && (unsafe { libc::kill(pid, 0) } == 0
                || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
    }

    /// Pide a los procesos que terminen (SIGTERM).
    pub fn terminate(pids: &[i32]) {
        for &p in pids {
            unsafe { libc::kill(p, libc::SIGTERM) };
        }
    }

    /// Termina el proceso sin darle opción (SIGKILL).
    pub fn kill(pid: i32) {
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }

    /// Avisa a la shell de que la sesión se cerró: su trap de SIGUSR1 borra las variables.
    pub fn notify_shell(pid: i32) {
        unsafe { libc::kill(pid, libc::SIGUSR1) };
    }

    pub fn parent_pid() -> i32 {
        unsafe { libc::getppid() }
    }

    /// Cadena de procesos desde el padre de keypen hacia arriba, sin init/launchd.
    pub fn ancestors() -> Vec<super::Ancestor> {
        let Ok(out) = Command::new("ps")
            .args(["-A", "-o", "pid=,ppid=,args="])
            .output()
        else {
            return Vec::new();
        };
        let text = String::from_utf8_lossy(&out.stdout);
        let mut procs = std::collections::HashMap::new();
        for line in text.lines() {
            let t = line.trim_start();
            let Some((pid, rest)) = t.split_once(char::is_whitespace) else {
                continue;
            };
            let rest = rest.trim_start();
            let (ppid, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            if let (Ok(pid), Ok(ppid)) = (pid.parse::<i32>(), ppid.parse::<i32>()) {
                procs.insert(pid, (ppid, args.trim()));
            }
        }
        let mut chain = Vec::new();
        let mut pid = parent_pid();
        while pid > 1 && chain.len() < 64 {
            let Some(&(ppid, args)) = procs.get(&pid) else {
                break;
            };
            chain.push(super::Ancestor {
                name: proc_name(args),
                cmd: args.to_string(),
            });
            pid = ppid;
        }
        chain
    }

    /// Nombre corto a partir de la línea de órdenes: `-zsh` → `zsh`,
    /// `/Applications/Warp.app/Contents/MacOS/stable …` → `Warp`.
    pub(crate) fn proc_name(args: &str) -> String {
        if let Some(i) = args.find(".app/")
            && let Some(app) = args[..i].rsplit('/').next().filter(|a| !a.is_empty())
        {
            return app.to_string();
        }
        let first = args.split_whitespace().next().unwrap_or("");
        let base = first.rsplit('/').next().unwrap_or(first);
        base.trim_start_matches('-').to_string()
    }

    fn uid() -> u32 {
        unsafe { libc::getuid() }
    }

    /// Raíz de las copias temporales: `$XDG_RUNTIME_DIR` (tmpfs en Linux) o
    /// `$TMPDIR` (privado por usuario en macOS).
    pub fn files_root() -> PathBuf {
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .or_else(|| std::env::var_os("TMPDIR"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        base.join(format!("keypen-files-{}", uid()))
    }

    /// Crea `dir` (sólo ese nivel) accesible únicamente para el usuario.
    pub fn create_private_dir(dir: &Path) -> io::Result<()> {
        DirBuilder::new().mode(0o700).create(dir)
    }

    /// Crea `dir` y los directorios que falten, privados.
    pub fn create_private_dirs(dir: &Path) -> io::Result<()> {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)
    }

    /// ¿Es del usuario actual?
    pub fn is_mine(meta: &fs::Metadata) -> bool {
        meta.uid() == uid()
    }

    /// Permisos 0700 (directorio) o 0600 (archivo).
    pub fn restrict(path: &Path, dir: bool) -> io::Result<()> {
        let mode = if dir { 0o700 } else { 0o600 };
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
    }

    /// Ejecutable para todos (hooks de git).
    pub fn make_executable(path: &Path) -> io::Result<()> {
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))
    }

    /// Un archivo nuevo sólo legible por el usuario.
    pub fn private_file(opts: &mut OpenOptions) -> &mut OpenOptions {
        opts.mode(0o600)
    }

    /// Identificador del volumen donde está `path`.
    pub fn device_id(path: &Path) -> io::Result<u64> {
        Ok(fs::metadata(path)?.dev())
    }

    /// Puntos de montaje donde puede estar el pendrive.
    pub fn mount_points() -> Vec<PathBuf> {
        let mut roots = vec![PathBuf::from("/Volumes")]; // macOS
        if let Ok(user) = std::env::var("USER") {
            roots.push(PathBuf::from(format!("/run/media/{user}"))); // Fedora/Arch
            roots.push(PathBuf::from(format!("/media/{user}"))); // Ubuntu/Debian
        }
        roots.push(PathBuf::from("/media"));
        roots.push(PathBuf::from("/mnt"));
        roots
            .iter()
            .filter_map(|r| fs::read_dir(r).ok())
            .flat_map(|entries| entries.flatten().map(|e| e.path()))
            .collect()
    }

    /// Lugares que están seguro en el disco interno.
    pub fn system_places() -> Vec<PathBuf> {
        let mut v = vec![PathBuf::from("/")];
        v.extend(super::home());
        v
    }

    /// La shell para `keypen shell`.
    pub fn default_shell() -> String {
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())
    }

    /// En Unix `Command` ya busca en el PATH.
    pub fn resolve_program(program: &str) -> String {
        program.to_string()
    }

    /// El proceso lanzado sobrevive a cerrar la terminal (sesión propia).
    pub fn detach(cmd: &mut Command) {
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }

    /// Reloj que se detiene mientras el equipo duerme.
    pub fn monotonic() -> Duration {
        thread_local! {
            static START: Instant = Instant::now();
        }
        START.with(|s| s.elapsed())
    }

    /// Fecha y hora local: (año, mes, día, hora, minuto).
    pub fn local_time(secs: u64) -> Option<(i32, u32, u32, u32, u32)> {
        let t = secs as libc::time_t;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
            return None;
        }
        Some((
            tm.tm_year + 1900,
            (tm.tm_mon + 1) as u32,
            tm.tm_mday as u32,
            tm.tm_hour as u32,
            tm.tm_min as u32,
        ))
    }

    /// Sin volcados de memoria (core dumps): un fallo de keypen no debe dejar en el
    /// disco un archivo con la contraseña o las credenciales. En Linux, además, el
    /// proceso deja de ser inspeccionable por otros procesos del mismo usuario
    /// (`ptrace`, `/proc/<pid>/mem`). En macOS eso ya lo impide el sistema salvo
    /// con el modo desarrollador activado.
    pub fn harden() {
        unsafe {
            let mut rl = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            if libc::getrlimit(libc::RLIMIT_CORE, &mut rl) == 0 {
                // Sólo el límite actual: los programas lanzados pueden volver a subirlo.
                rl.rlim_cur = 0;
                libc::setrlimit(libc::RLIMIT_CORE, &rl);
            }
            #[cfg(target_os = "linux")]
            libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0);
        }
    }

    /// `[[dd-]hh:]mm:ss` → segundos.
    pub(crate) fn parse_etime(s: &str) -> Option<u64> {
        let (days, rest) = match s.split_once('-') {
            Some((d, r)) => (d.parse::<u64>().ok()?, r),
            None => (0, s),
        };
        let mut secs = 0u64;
        for part in rest.split(':') {
            secs = secs * 60 + part.parse::<u64>().ok()?;
        }
        Some(days * 86_400 + secs)
    }

    /// Procesos del usuario actual según `ps`.
    pub fn processes() -> Vec<Proc> {
        let uid = uid();
        let Ok(out) = Command::new("ps")
            .args(["-A", "-o", "pid=,ppid=,uid=,etime="])
            .output()
        else {
            return Vec::new();
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| {
                let f: Vec<&str> = line.split_whitespace().collect();
                if f.len() < 4 || f[2].parse::<u32>().ok()? != uid {
                    return None;
                }
                Some(Proc {
                    pid: f[0].parse().ok()?,
                    ppid: f[1].parse().ok()?,
                    started: parse_etime(f[3]).map(|age| now.saturating_sub(age)),
                })
            })
            .collect()
    }

    /// Llama a `f` con el entorno de arranque de cada proceso de `pids` que se pueda leer.
    pub fn with_environs(pids: &[i32], mut f: impl FnMut(i32, &[u8])) {
        for &pid in pids {
            if let Some(env) = environ_of(pid) {
                f(pid, &env);
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn environ_of(pid: i32) -> Option<Zeroizing<Vec<u8>>> {
        fs::read(format!("/proc/{pid}/environ"))
            .ok()
            .map(Zeroizing::new)
    }

    /// `KERN_PROCARGS2` devuelve: argc (i32) | ruta del ejecutable | NULs de relleno |
    /// argv[0..argc] | entorno | (cadenas internas de Apple tras otro NUL).
    #[cfg(target_os = "macos")]
    fn environ_of(pid: i32) -> Option<Zeroizing<Vec<u8>>> {
        let mut argmax: libc::c_int = 0;
        let mut size = std::mem::size_of::<libc::c_int>();
        let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
        let rc = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                2,
                (&mut argmax as *mut libc::c_int).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 || argmax <= 0 {
            return None;
        }
        // Un búfer por hilo, reutilizado: reservar y borrar `argmax` bytes (≈1 MiB)
        // por cada proceso del sistema hacía la búsqueda lentísima. Sólo se borra
        // la parte que escribió el sistema.
        thread_local! {
            static BUF: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        BUF.with(|cell| {
            let mut buf = cell.borrow_mut();
            if buf.len() < argmax as usize {
                buf.resize(argmax as usize, 0);
            }
            let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
            let mut size = buf.len();
            let rc = unsafe {
                libc::sysctl(
                    mib.as_mut_ptr(),
                    3,
                    buf.as_mut_ptr().cast(),
                    &mut size,
                    std::ptr::null_mut(),
                    0,
                )
            };
            let size = size.min(buf.len());
            let found = if rc == 0 {
                parse_procargs(&buf[..size])
            } else {
                None
            };
            buf[..size].zeroize();
            found
        })
    }

    /// Extrae las variables del formato de `KERN_PROCARGS2`.
    #[cfg(target_os = "macos")]
    fn parse_procargs(data: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        if data.len() < 4 {
            return None;
        }
        let argc = i32::from_ne_bytes(data[..4].try_into().ok()?) as usize;
        let mut rest = &data[4..];
        let exec_end = rest.iter().position(|&b| b == 0)?;
        rest = &rest[exec_end..];
        let args_start = rest.iter().position(|&b| b != 0)?;
        let mut parts = rest[args_start..].split(|&b| b == 0);
        for _ in 0..argc {
            parts.next()?;
        }
        let mut out = Zeroizing::new(Vec::new());
        for part in parts.take_while(|p| !p.is_empty()) {
            out.extend_from_slice(part);
            out.push(0);
        }
        Some(out)
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn environ_of(_pid: i32) -> Option<Zeroizing<Vec<u8>>> {
        None
    }
}

#[cfg(windows)]
mod imp {
    use super::Proc;
    use std::ffi::OsStr;
    use std::fs::{self, OpenOptions};
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::Duration;
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, FILETIME, GetLastError, HWND, LPARAM, STILL_ACTIVE,
        SYSTEMTIME,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES,
        GetDriveTypeW, GetFileInformationByHandle, GetLogicalDrives,
    };
    use windows_sys::Win32::System::Threading::{
        CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS, GetCurrentProcess, OpenProcess,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, TerminateProcess,
    };
    use windows_sys::Win32::System::WindowsProgramming::{
        DRIVE_CDROM, DRIVE_NO_ROOT_DIR, DRIVE_REMOTE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
    };
    use zeroize::Zeroizing;

    fn wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }

    pub fn alive(pid: i32) -> bool {
        if pid <= 0 {
            return false;
        }
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid as u32);
            if h.is_null() {
                // Existe, pero no nos deja mirarlo (otro usuario, otro keypen).
                return GetLastError() == ERROR_ACCESS_DENIED;
            }
            let mut code = 0u32;
            let ok = windows_sys::Win32::System::Threading::GetExitCodeProcess(h, &mut code) != 0;
            CloseHandle(h);
            ok && code == STILL_ACTIVE as u32
        }
    }

    /// Pide a los procesos que terminen: cierra sus ventanas (como pulsar la X). Los
    /// programas de consola no tienen ventana y se terminan después con [`kill`].
    pub fn terminate(pids: &[i32]) {
        let pids: Vec<u32> = pids.iter().map(|&p| p as u32).collect();
        close_windows(&pids);
    }

    pub(crate) fn close_windows(pids: &[u32]) {
        unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> i32 {
            let pids = unsafe { &*(lp as *const Vec<u32>) };
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(hwnd, &mut pid);
                if pids.contains(&pid) && IsWindowVisible(hwnd) != 0 {
                    PostMessageW(hwnd, WM_CLOSE, 0, 0);
                }
            }
            1
        }
        let v = pids.to_vec();
        unsafe {
            EnumWindows(Some(each), &v as *const Vec<u32> as LPARAM);
        }
    }

    pub fn kill(pid: i32) {
        unsafe {
            let h = OpenProcess(PROCESS_TERMINATE, 0, pid as u32);
            if !h.is_null() {
                TerminateProcess(h, 1);
                CloseHandle(h);
            }
        }
    }

    /// PowerShell no tiene señales: el prompt comprueba antes de cada orden si el
    /// vigilante sigue vivo, y descarga las variables si terminó.
    pub fn notify_shell(_pid: i32) {}

    pub fn parent_pid() -> i32 {
        let me = Pid::from_u32(std::process::id());
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[me]),
            true,
            ProcessRefreshKind::nothing(),
        );
        sys.process(me)
            .and_then(|p| p.parent())
            .map_or(0, |p| p.as_u32() as i32)
    }

    /// Cadena de procesos desde el padre de keypen hacia arriba.
    pub fn ancestors() -> Vec<super::Ancestor> {
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
        );
        let mut chain = Vec::new();
        let mut next = sys
            .process(Pid::from_u32(std::process::id()))
            .and_then(|p| p.parent());
        // Windows reutiliza los pid: el tope evita dar vueltas si un padre ya murió.
        while let Some(pid) = next {
            if chain.len() >= 64 {
                break;
            }
            let Some(p) = sys.process(pid) else { break };
            let name = p.name().to_string_lossy();
            let name = name
                .strip_suffix(".exe")
                .or_else(|| name.strip_suffix(".EXE"))
                .unwrap_or(&name)
                .to_string();
            let cmd = p
                .cmd()
                .iter()
                .map(|a| a.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" ");
            chain.push(super::Ancestor { name, cmd });
            next = p.parent();
        }
        chain
    }

    /// `%TEMP%\keypen-files`: `%TEMP%` está dentro del perfil del usuario y sólo
    /// lo pueden leer él, los administradores y el sistema.
    pub fn files_root() -> PathBuf {
        std::env::temp_dir().join("keypen-files")
    }

    /// En Windows los permisos se heredan de la carpeta padre (privada del usuario).
    pub fn create_private_dir(dir: &Path) -> io::Result<()> {
        fs::create_dir(dir)
    }

    pub fn create_private_dirs(dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)
    }

    pub fn is_mine(_meta: &fs::Metadata) -> bool {
        true
    }

    pub fn restrict(_path: &Path, _dir: bool) -> io::Result<()> {
        Ok(())
    }

    pub fn make_executable(_path: &Path) -> io::Result<()> {
        Ok(())
    }

    pub fn private_file(opts: &mut OpenOptions) -> &mut OpenOptions {
        opts
    }

    /// Número de serie del volumen donde está `path`.
    pub fn device_id(path: &Path) -> io::Result<u64> {
        let f = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.dwVolumeSerialNumber as u64)
    }

    /// Las unidades (`D:\`, `E:\`…), sin A:, B:, lectores de CD ni unidades de red
    /// (que pueden tardar en responder).
    pub fn mount_points() -> Vec<PathBuf> {
        let mask = unsafe { GetLogicalDrives() };
        (2..26u32)
            .filter(|i| mask & (1 << i) != 0)
            .map(|i| format!("{}:\\", (b'A' + i as u8) as char))
            .filter(|root| {
                let t = unsafe { GetDriveTypeW(wide(OsStr::new(root)).as_ptr()) };
                !matches!(t, DRIVE_REMOTE | DRIVE_CDROM | DRIVE_NO_ROOT_DIR)
            })
            .map(PathBuf::from)
            .collect()
    }

    pub fn system_places() -> Vec<PathBuf> {
        let mut v = Vec::new();
        if let Some(d) = std::env::var_os("SystemDrive") {
            let mut p = d;
            p.push("\\");
            v.push(PathBuf::from(p));
        }
        v.extend(super::home());
        v
    }

    fn on_path(name: &str) -> Option<PathBuf> {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .map(|d| d.join(name))
            .find(|p| p.is_file())
    }

    /// PowerShell 7 (`pwsh`) si está instalado; si no, Windows PowerShell.
    pub fn default_shell() -> String {
        if on_path("pwsh.exe").is_some() {
            "pwsh.exe".into()
        } else {
            "powershell.exe".into()
        }
    }

    /// `npm` → `C:\…\npm.cmd`: `Command` sólo encuentra `.exe` por su cuenta, y
    /// muchas herramientas (npm, yarn, firebase…) se instalan como `.cmd`.
    pub fn resolve_program(program: &str) -> String {
        if Path::new(program).extension().is_some() || program.contains(['\\', '/']) {
            return program.to_string();
        }
        let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        exts.split(';')
            .filter(|e| !e.is_empty())
            .find_map(|e| on_path(&format!("{program}{}", e.to_ascii_lowercase())))
            .map_or_else(|| program.to_string(), |p| p.to_string_lossy().into_owned())
    }

    /// Sin consola y en su propio grupo: sobrevive a cerrar la terminal.
    pub fn detach(cmd: &mut Command) {
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }

    /// Reloj que NO avanza mientras el equipo duerme (el `Instant` de Windows sí).
    pub fn monotonic() -> Duration {
        let mut t = 0u64;
        unsafe {
            windows_sys::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTime(&mut t);
        }
        Duration::from_nanos(t.saturating_mul(100))
    }

    pub fn local_time(secs: u64) -> Option<(i32, u32, u32, u32, u32)> {
        use windows_sys::Win32::System::Time::{
            FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime,
        };
        let ft = (secs + 11_644_473_600) * 10_000_000;
        let ft = FILETIME {
            dwLowDateTime: ft as u32,
            dwHighDateTime: (ft >> 32) as u32,
        };
        let mut utc: SYSTEMTIME = unsafe { std::mem::zeroed() };
        let mut local: SYSTEMTIME = unsafe { std::mem::zeroed() };
        unsafe {
            if FileTimeToSystemTime(&ft, &mut utc) == 0
                || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0
            {
                return None;
            }
        }
        Some((
            local.wYear as i32,
            local.wMonth as u32,
            local.wDay as u32,
            local.wHour as u32,
            local.wMinute as u32,
        ))
    }

    /// - Sin ventanas de error del sistema (p. ej. «inserte un disco» al buscar el
    ///   pendrive en una unidad vacía) ni el diálogo de fallo.
    /// - Otros procesos del usuario no pueden leer ni escribir la memoria de keypen
    ///   (donde están la contraseña y las credenciales): sólo pueden ver que existe,
    ///   esperar a que termine o cerrarlo. Un administrador sí podría.
    pub fn harden() {
        use windows_sys::Win32::Security::Authorization::{SE_KERNEL_OBJECT, SetSecurityInfo};
        use windows_sys::Win32::Security::{
            ACL, ACL_REVISION, AddAccessAllowedAce, CreateWellKnownSid, DACL_SECURITY_INFORMATION,
            InitializeAcl, WinWorldSid,
        };
        use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;
        use windows_sys::Win32::System::Diagnostics::Debug::{
            SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SEM_NOOPENFILEERRORBOX, SetErrorMode,
        };
        unsafe {
            SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX);
            let mut sid = [0u8; 68];
            let mut sid_len = sid.len() as u32;
            if CreateWellKnownSid(
                WinWorldSid,
                std::ptr::null_mut(),
                sid.as_mut_ptr().cast(),
                &mut sid_len,
            ) == 0
            {
                return;
            }
            let mut acl = [0u64; 32];
            let acl_ptr = acl.as_mut_ptr() as *mut ACL;
            if InitializeAcl(acl_ptr, 256, ACL_REVISION) == 0
                || AddAccessAllowedAce(
                    acl_ptr,
                    ACL_REVISION,
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | SYNCHRONIZE,
                    sid.as_mut_ptr().cast(),
                ) == 0
            {
                return;
            }
            SetSecurityInfo(
                GetCurrentProcess(),
                SE_KERNEL_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                acl_ptr,
                std::ptr::null(),
            );
        }
    }

    /// Procesos que se pueden ver (los de otros usuarios aparecen, pero no se
    /// puede leer su entorno).
    pub fn processes() -> Vec<Proc> {
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing(),
        );
        sys.processes()
            .values()
            .map(|p| Proc {
                pid: p.pid().as_u32() as i32,
                ppid: p.parent().map_or(0, |x| x.as_u32() as i32),
                started: Some(p.start_time()),
            })
            .collect()
    }

    /// Lee el entorno de arranque de los procesos (del bloque de memoria del
    /// proceso, como el Process Explorer) de una sola pasada.
    pub fn with_environs(pids: &[i32], mut f: impl FnMut(i32, &[u8])) {
        let list: Vec<Pid> = pids.iter().map(|&p| Pid::from_u32(p as u32)).collect();
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&list),
            true,
            ProcessRefreshKind::nothing().with_environ(UpdateKind::Always),
        );
        let mut buf = Zeroizing::new(Vec::new());
        for p in &list {
            let Some(proc) = sys.process(*p) else {
                continue;
            };
            buf.clear();
            for e in proc.environ() {
                buf.extend_from_slice(e.as_encoded_bytes());
                buf.push(0);
            }
            if !buf.is_empty() {
                f(p.as_u32() as i32, &buf);
            }
        }
    }

    /// pid de un proceso cuya línea de órdenes contiene `needle` (p. ej. el
    /// navegador abierto con `--user-data-dir=<dir>`).
    pub fn process_with_arg(needle: &str) -> Option<i32> {
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
        );
        let needle = needle.to_lowercase();
        sys.processes()
            .values()
            .find(|p| {
                p.cmd()
                    .iter()
                    .any(|a| a.to_string_lossy().to_lowercase().contains(&needle))
            })
            .map(|p| p.pid().as_u32() as i32)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn etime() {
        use super::imp::parse_etime;
        assert_eq!(parse_etime("05"), Some(5));
        assert_eq!(parse_etime("01:05"), Some(65));
        assert_eq!(parse_etime("02:01:05"), Some(7_265));
        assert_eq!(parse_etime("3-02:01:05"), Some(3 * 86_400 + 7_265));
    }

    #[cfg(unix)]
    #[test]
    fn nombre_de_proceso() {
        use super::imp::proc_name;
        assert_eq!(proc_name("-zsh -g --no_rcs"), "zsh");
        assert_eq!(proc_name("claude"), "claude");
        assert_eq!(
            proc_name("/usr/local/bin/node /x/@openai/codex/bin/codex.js"),
            "node"
        );
        assert_eq!(
            proc_name("/Applications/Warp.app/Contents/MacOS/stable terminal-server"),
            "Warp"
        );
        assert_eq!(
            proc_name("/Applications/Visual Studio Code.app/Contents/MacOS/Electron"),
            "Visual Studio Code"
        );
        assert_eq!(proc_name(""), "");
    }

    #[test]
    fn local_time_works() {
        let (y, m, d, _, _) = super::local_time(1_900_000_000).unwrap();
        assert!(y == 2030 && m == 3 && (16..=18).contains(&d));
    }
}
