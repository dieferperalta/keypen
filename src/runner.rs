//! Lanza un proceso con las credenciales en su entorno y lo vigila: si el
//! pendrive desaparece, se termina todo el grupo de procesos (y con él, las
//! variables de entorno, que sólo existen dentro de esos procesos). Los procesos
//! que se salieron del grupo se encuentran por la marca de sesión (ver `sweep`).
//!
//! «Grupo» es un grupo de procesos en Unix y un Job Object en Windows: el hijo y
//! todo lo que lance quedan dentro, y se pueden terminar juntos.

use crate::files::Materialized;
use crate::guard::{Guard, Reason};
use crate::sweep::{self, Session};
use crate::sys;
use crate::vault::Profile;
use anyhow::{Context, Result};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(300);
const GRACE: Duration = Duration::from_secs(3);

pub struct Running {
    child: Child,
    group: imp::Group,
}

/// Lanza `program args` con el perfil inyectado como variables de entorno.
/// El hijo va en su propio grupo (para poder terminar también a sus
/// descendientes) y, si hay terminal, Ctrl+C, editores, REPLs, etc. funcionan
/// con normalidad.
/// `extra`: variables con las rutas de los archivos secretos del perfil.
pub fn spawn(
    program: &str,
    args: &[String],
    env: &Profile,
    extra: &[(String, String)],
    profile: &str,
) -> Result<Running> {
    spawn_with(program, args, env, extra, profile, false)
}

/// Como [`spawn`], pero sin terminal: stdin, stdout y stderr van a /dev/null.
/// Para programas gráficos (el navegador), que llenarían la terminal de avisos.
pub fn spawn_quiet(
    program: &str,
    args: &[String],
    extra: &[(String, String)],
    profile: &str,
) -> Result<Running> {
    spawn_with(program, args, &Profile::new(), extra, profile, true)
}

fn spawn_with(
    program: &str,
    args: &[String],
    env: &Profile,
    extra: &[(String, String)],
    profile: &str,
    quiet: bool,
) -> Result<Running> {
    use std::io::IsTerminal;
    let interactive = !quiet && std::io::stdin().is_terminal();
    let mut cmd = Command::new(sys::resolve_program(program));
    if quiet {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
    }
    cmd.args(args)
        .envs(env.iter())
        .envs(extra.iter().map(|(k, v)| (k, v)))
        .env("KEYPEN_PROFILE", profile)
        .env("KEYPEN_ACTIVE", "1");
    imp::prepare(&mut cmd, interactive);
    let child = cmd
        .spawn()
        .with_context(|| format!("no se pudo ejecutar `{program}`"))?;
    let group = imp::Group::new(&child, interactive)?;
    Ok(Running { child, group })
}

/// Pide al grupo que termine, espera `GRACE` y termina a la fuerza lo que quede.
fn terminate_group(run: &mut Running) -> Option<ExitStatus> {
    run.group.terminate();
    let deadline = Instant::now() + GRACE;
    let mut status = None;
    while Instant::now() < deadline {
        if let Ok(Some(s)) = run.child.try_wait() {
            status = Some(s);
            break;
        }
        sleep(Duration::from_millis(50));
    }
    // Aunque el líder haya salido, puede haber nietos con las variables.
    run.group.kill();
    status.or_else(|| run.child.wait().ok())
}

/// Cierra los procesos de la sesión que se escaparon del grupo (`setsid`, `nohup`,
/// trabajos de una shell…). Con `unplugged`, busca también por valor y en Docker.
fn sweep_escaped(session: &Session, unplugged: bool) {
    let n = sweep::processes(session, unplugged);
    if n > 0 {
        eprintln!("🔒 keypen: cerrados {n} proceso(s) con credenciales fuera del grupo");
    }
    if unplugged {
        let d = sweep::docker(session);
        if d > 0 {
            eprintln!("🔒 keypen: parados {d} contenedor(es) Docker con credenciales");
        }
    }
}

/// Vigila el proceso hasta que termine, se retire el pendrive o `guard` indique
/// otro motivo (pantalla bloqueada, suspensión, tiempo máximo).
/// `files` (las copias de los archivos secretos) se borra al salir de esta función,
/// cuando ya no queda ningún proceso que pueda leerlas.
pub fn watch(
    run: Running,
    vault: &Path,
    dev: u64,
    files: Materialized,
    session: &Session,
    guard: &mut Guard,
) -> Result<i32> {
    watch_reason(run, vault, dev, files, session, guard).map(|(code, _)| code)
}

/// Como [`watch`], pero además dice por qué se cerró la sesión (`None` si el
/// proceso terminó solo o keypen recibió una señal). `keypen browser` lo usa para
/// decidir si guarda el perfil.
pub fn watch_reason(
    mut run: Running,
    vault: &Path,
    dev: u64,
    files: Materialized,
    session: &Session,
    guard: &mut Guard,
) -> Result<(i32, Option<Reason>)> {
    let _files = files;
    let stop = imp::stop_flag()?;
    let result = loop {
        if let Some(status) = run.child.try_wait()? {
            // El proceso principal terminó: limpiamos posibles descendientes
            // que sigan vivos con las credenciales en su entorno.
            run.group.terminate();
            sleep(Duration::from_millis(200));
            run.group.kill();
            run.group.restore_tty();
            sweep_escaped(session, false);
            break (imp::exit_code(Some(status)), None);
        }

        if let Some(reason) = guard.check(vault, dev) {
            run.group.restore_tty();
            eprintln!(
                "\n🔒 keypen: {}. Terminando procesos y descartando credenciales…",
                reason.describe()
            );
            let _ = terminate_group(&mut run);
            run.group.restore_tty();
            sweep_escaped(session, true);
            break (137, Some(reason));
        }

        if stop.requested() {
            let status = terminate_group(&mut run);
            run.group.restore_tty();
            sweep_escaped(session, false);
            break (imp::exit_code(status), None);
        }

        sleep(POLL);
    };
    stop.done();
    Ok(result)
}

#[cfg(unix)]
mod imp {
    use anyhow::Result;
    use std::io;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Child, Command, ExitStatus};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    pub struct Group {
        pgid: i32,
        interactive: bool,
    }

    /// El hijo crea su propio grupo de procesos y, si hay terminal, pasa a ser el
    /// grupo en primer plano (así recibe Ctrl+C él, no keypen).
    pub fn prepare(cmd: &mut Command, interactive: bool) {
        unsafe {
            cmd.pre_exec(move || {
                if libc::setpgid(0, 0) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if interactive {
                    let prev = libc::signal(libc::SIGTTOU, libc::SIG_IGN);
                    libc::tcsetpgrp(libc::STDIN_FILENO, libc::getpid());
                    libc::signal(libc::SIGTTOU, prev);
                }
                Ok(())
            });
        }
    }

    impl Group {
        pub fn new(child: &Child, interactive: bool) -> Result<Group> {
            let pgid = child.id() as i32;
            // Evita la carrera con pre_exec: el padre también fija el grupo.
            unsafe {
                libc::setpgid(pgid, pgid);
            }
            Ok(Group { pgid, interactive })
        }

        pub fn terminate(&self) {
            unsafe { libc::killpg(self.pgid, libc::SIGTERM) };
        }

        pub fn kill(&self) {
            unsafe { libc::killpg(self.pgid, libc::SIGKILL) };
        }

        /// La terminal vuelve a keypen (y luego a la shell).
        pub fn restore_tty(&self) {
            if self.interactive {
                unsafe {
                    let prev = libc::signal(libc::SIGTTOU, libc::SIG_IGN);
                    libc::tcsetpgrp(libc::STDIN_FILENO, libc::getpgrp());
                    libc::signal(libc::SIGTTOU, prev);
                }
            }
        }
    }

    pub fn exit_code(status: Option<ExitStatus>) -> i32 {
        match status {
            Some(s) => s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(9)),
            None => 1,
        }
    }

    /// SIGHUP (terminal cerrada), SIGTERM y SIGINT: cerrar la sesión.
    pub struct Stop(Arc<AtomicBool>);

    pub fn stop_flag() -> Result<Stop> {
        let flag = Arc::new(AtomicBool::new(false));
        for sig in [libc::SIGHUP, libc::SIGTERM, libc::SIGINT] {
            signal_hook::flag::register(sig, Arc::clone(&flag))?;
        }
        Ok(Stop(flag))
    }

    impl Stop {
        pub fn requested(&self) -> bool {
            self.0.load(Ordering::Relaxed)
        }

        pub fn done(&self) {}
    }
}

#[cfg(windows)]
mod imp {
    use anyhow::{Result, bail};
    use std::os::windows::io::AsRawHandle;
    use std::process::{Child, Command, ExitStatus};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Console::{
        CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicProcessIdList,
        JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
        TerminateJobObject,
    };

    /// Job Object con el hijo y todo lo que lance. Si keypen muere de golpe, el
    /// sistema cierra el job y termina sus procesos (`KILL_ON_JOB_CLOSE`).
    pub struct Group {
        job: HANDLE,
    }

    /// En Windows no hace falta preparar nada antes de lanzar: el hijo comparte la
    /// consola y recibe Ctrl+C por sí mismo.
    pub fn prepare(_cmd: &mut Command, interactive: bool) {
        INTERACTIVE.store(interactive, Ordering::Relaxed);
    }

    impl Group {
        pub fn new(child: &Child, _interactive: bool) -> Result<Group> {
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    bail!(
                        "no se pudo crear el grupo de procesos: {}",
                        std::io::Error::last_os_error()
                    );
                }
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                // Lo que el hijo lance en los primeros instantes, antes de esto, no
                // queda en el job; lo encuentra igualmente la marca de sesión (`sweep`).
                if AssignProcessToJobObject(job, child.as_raw_handle()) == 0 {
                    let e = std::io::Error::last_os_error();
                    CloseHandle(job);
                    bail!("no se pudo vigilar el proceso: {e}");
                }
                Ok(Group { job })
            }
        }

        fn pids(&self) -> Vec<u32> {
            #[repr(C)]
            struct List {
                assigned: u32,
                listed: u32,
                ids: [usize; 1024],
            }
            let mut list: List = unsafe { std::mem::zeroed() };
            let ok = unsafe {
                QueryInformationJobObject(
                    self.job,
                    JobObjectBasicProcessIdList,
                    (&mut list as *mut List).cast(),
                    std::mem::size_of::<List>() as u32,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Vec::new();
            }
            let n = (list.listed as usize).min(list.ids.len());
            list.ids[..n].iter().map(|&p| p as u32).collect()
        }

        /// Cierra las ventanas de los procesos del grupo, como al pulsar la X (el
        /// navegador guarda su estado). Los programas de consola se terminan en [`kill`].
        pub fn terminate(&self) {
            crate::sys::close_windows(&self.pids());
        }

        pub fn kill(&self) {
            unsafe { TerminateJobObject(self.job, 1) };
        }

        pub fn restore_tty(&self) {}
    }

    impl Drop for Group {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.job) };
        }
    }

    pub fn exit_code(status: Option<ExitStatus>) -> i32 {
        status.and_then(|s| s.code()).unwrap_or(1)
    }

    static INTERACTIVE: AtomicBool = AtomicBool::new(false);
    static STOP: AtomicBool = AtomicBool::new(false);
    static DONE: AtomicBool = AtomicBool::new(false);

    /// Ctrl+C con un programa interactivo: lo recibe él (comparte la consola) y
    /// keypen lo ignora. Sin programa interactivo (el navegador), o al cerrar la
    /// ventana, se cierra la sesión. Al cerrar la ventana Windows da unos
    /// segundos: se esperan para limpiar antes de que termine el proceso.
    unsafe extern "system" fn on_ctrl(kind: u32) -> i32 {
        if (kind == CTRL_C_EVENT || kind == CTRL_BREAK_EVENT) && INTERACTIVE.load(Ordering::Relaxed)
        {
            return 1;
        }
        STOP.store(true, Ordering::Relaxed);
        if kind != CTRL_C_EVENT && kind != CTRL_BREAK_EVENT {
            let deadline = Instant::now() + Duration::from_secs(4);
            while !DONE.load(Ordering::Relaxed) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        1
    }

    pub struct Stop;

    pub fn stop_flag() -> Result<Stop> {
        unsafe { SetConsoleCtrlHandler(Some(on_ctrl), 1) };
        Ok(Stop)
    }

    impl Stop {
        pub fn requested(&self) -> bool {
            STOP.load(Ordering::Relaxed)
        }

        pub fn done(&self) {
            DONE.store(true, Ordering::Relaxed);
        }
    }
}
