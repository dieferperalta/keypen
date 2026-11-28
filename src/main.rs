mod browser;
mod cli;
mod clip;
mod files;
mod guard;
mod harden;
mod help;
mod ia;
mod jwt;
mod runner;
mod scan;
mod secrets;
mod shell;
mod sweep;
mod sys;
mod usb;
mod vault;

use anyhow::{Context, Result, bail};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use std::fs::{self, OpenOptions};
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use vault::{Profile, SecretFile, Vault};
use zeroize::Zeroizing;

/// keypen: tu pendrive es la llave de tus credenciales.
///
/// Las variables viven cifradas en el pendrive y sólo existen, descifradas, dentro
/// de los procesos que lanza keypen. Si sacas el pendrive, esos procesos se cierran
/// y las variables desaparecen con ellos.
#[derive(Parser)]
#[command(name = "keypen", version)]
struct Cli {
    /// Pendrive o archivo vault.kp a usar; por defecto se busca solo
    #[arg(long, global = true, env = "KEYPEN_VAULT")]
    vault: Option<PathBuf>,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Prepara un pendrive: crea un vault cifrado vacío en <MONTAJE>/.keypen/vault.kp
    Init {
        /// Punto de montaje del pendrive (p. ej. /Volumes/LLAVE).
        /// Si ejecutas keypen desde el pendrive, por defecto es ese pendrive.
        mount: Option<PathBuf>,
        /// Permite crear el vault en un disco no extraíble (sólo para pruebas)
        #[arg(long)]
        force: bool,
    },
    /// Importa un archivo .env al pendrive (cifrado) dentro de un perfil
    Import {
        /// Archivo .env a importar
        file: PathBuf,
        /// Perfil destino (por defecto: nombre de la carpeta actual)
        #[arg(short, long)]
        profile: Option<String>,
        /// Vacía el perfil antes de importar en lugar de fusionar
        #[arg(long)]
        replace: bool,
        /// Sobrescribe y borra el .env original tras importarlo
        #[arg(long)]
        shred: bool,
    },
    /// Guarda una variable (el valor se pide sin eco, o se lee de stdin si viene por tubería)
    Set {
        /// Nombre de la variable, p. ej. STRIPE_KEY
        key: String,
        #[arg(short, long)]
        profile: Option<String>,
    },
    /// Guarda un archivo de credenciales (p. ej. client_secret.json) cifrado en un perfil.
    /// Al usar el perfil, el proceso recibe en una variable la ruta a una copia temporal
    /// privada que se borra al terminar o al sacar el pendrive.
    AddFile {
        /// Archivo a guardar (máximo 1 MiB)
        file: PathBuf,
        #[arg(short, long)]
        profile: Option<String>,
        /// Variable que recibirá la ruta (por defecto: client_secret.json → CLIENT_SECRET_PATH)
        #[arg(long)]
        env: Option<String>,
        /// Sobrescribe y borra el archivo original tras guardarlo
        #[arg(long)]
        shred: bool,
    },
    /// Elimina un archivo de un perfil
    RmFile {
        /// Nombre del archivo (como aparece en `keypen list <perfil>`)
        name: String,
        #[arg(short, long)]
        profile: Option<String>,
    },
    /// Elimina una variable de un perfil
    Unset {
        /// Variable a borrar
        key: String,
        #[arg(short, long)]
        profile: Option<String>,
    },
    /// Lista perfiles, o las variables de un perfil
    List {
        /// Perfil a mostrar; sin él, lista todos los perfiles
        profile: Option<String>,
        /// Muestra los valores en claro
        #[arg(long)]
        show: bool,
    },
    /// Borra un perfil completo
    RmProfile {
        /// Perfil a borrar (ver `keypen list`)
        profile: String,
    },
    /// Ejecuta un comando con las variables del perfil (se cierra si sacas el pendrive)
    #[command(trailing_var_arg = true)]
    Run {
        #[arg(short, long)]
        profile: Option<String>,
        /// Cierra la sesión pasado este tiempo, p. ej. 8h, 90m, 1h30m
        #[arg(long, env = "KEYPEN_MAX", value_parser = guard::parse_duration)]
        max: Option<std::time::Duration>,
        /// No cerrar la sesión al bloquear la pantalla o suspender el equipo
        #[arg(long, env = "KEYPEN_NO_LOCK", value_parser = clap::builder::BoolishValueParser::new())]
        no_lock: bool,
        /// El programa a lanzar, con sus argumentos (después de --)
        #[arg(required = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// Abre una shell con las variables del perfil (se cierra si sacas el pendrive)
    Shell {
        #[arg(short, long)]
        profile: Option<String>,
        /// Cierra la sesión pasado este tiempo, p. ej. 8h, 90m, 1h30m
        #[arg(long, env = "KEYPEN_MAX", value_parser = guard::parse_duration)]
        max: Option<std::time::Duration>,
        /// No cerrar la sesión al bloquear la pantalla o suspender el equipo
        #[arg(long, env = "KEYPEN_NO_LOCK", value_parser = clap::builder::BoolishValueParser::new())]
        no_lock: bool,
    },
    /// Abre Chrome/Brave con un perfil (sesiones, cookies, historial) guardado cifrado en el pendrive
    Browser {
        /// Nombre del perfil de navegador
        #[arg(default_value = "principal")]
        name: String,
        /// brave, chrome, chromium o edge (por defecto, el que se usó la última vez o el primero instalado)
        #[arg(long)]
        browser: Option<String>,
        /// Cierra (y guarda) el navegador pasado este tiempo, p. ej. 8h, 90m
        #[arg(long, env = "KEYPEN_MAX", value_parser = guard::parse_duration)]
        max: Option<std::time::Duration>,
        /// No cerrar al bloquear la pantalla o suspender el equipo
        #[arg(long, env = "KEYPEN_NO_LOCK", value_parser = clap::builder::BoolishValueParser::new())]
        no_lock: bool,
        /// URLs u opciones para el navegador, tras `--`: keypen browser trabajo -- https://mail.google.com
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Borra del pendrive un perfil de navegador
    RmBrowser {
        /// Perfil a borrar (ver `keypen list`)
        #[arg(required_unless_present = "todos", conflicts_with = "todos")]
        name: Option<String>,
        /// Borra todos los perfiles de navegador
        #[arg(long)]
        todos: bool,
    },
    /// Tokens de CLIs (gh, npm, vercel…): los guarda en el pendrive y sólo existen durante `run`/`shell`
    Cli {
        #[command(subcommand)]
        action: CliCmd,
    },
    /// Copia una variable al portapapeles y la borra pasados unos segundos o al sacar el pendrive
    Copy {
        /// Variable a copiar, p. ej. API_TOKEN
        key: String,
        #[arg(short, long)]
        profile: Option<String>,
        /// Segundos hasta borrar el portapapeles
        #[arg(long, default_value_t = 30)]
        segundos: u64,
    },
    /// (interno) borra el portapapeles más tarde (lo lanza `keypen copy`)
    #[command(hide = true)]
    ClipClear {
        #[arg(long)]
        secs: u64,
        #[arg(long)]
        dev: u64,
        #[arg(long = "vault-file")]
        vault_path: PathBuf,
    },
    /// Imprime `export …` del perfil para evaluarlo en la shell (lo usa `keypen-load`)
    Env {
        #[arg(short, long)]
        profile: Option<String>,
        /// Permite imprimir las credenciales en la terminal
        #[arg(long)]
        force: bool,
        /// (interno) pid de la shell que carga el perfil; nombra el directorio de archivos
        #[arg(long, hide = true)]
        pid: Option<i32>,
        /// Cierra la sesión pasado este tiempo, p. ej. 8h, 90m, 1h30m
        #[arg(long, env = "KEYPEN_MAX", value_parser = guard::parse_duration)]
        max: Option<std::time::Duration>,
        /// No cerrar la sesión al bloquear la pantalla o suspender el equipo
        #[arg(long, env = "KEYPEN_NO_LOCK", value_parser = clap::builder::BoolishValueParser::new())]
        no_lock: bool,
    },
    /// Imprime la integración para tu shell: añade `eval "$(keypen hook zsh)"` a ~/.zshrc
    Hook {
        /// zsh, bash o powershell (por defecto, según $SHELL; en Windows, powershell)
        shell: Option<String>,
    },
    /// Busca tus credenciales en archivos (código, logs…) y dice dónde aparecen, sin mostrarlas
    Scan {
        /// Archivos o carpetas (por defecto, la carpeta actual)
        paths: Vec<PathBuf>,
        /// Sólo este perfil (por defecto: el cargado en la terminal o, si no hay, todos)
        #[arg(short, long)]
        profile: Option<String>,
        /// Revisa lo preparado para el próximo commit (lo usa el hook de git)
        #[arg(long)]
        staged: bool,
        /// Busca todos los valores, aunque no parezcan secretos (más falsos positivos)
        #[arg(long)]
        all_values: bool,
    },
    /// Instala en este repositorio git un hook que impide commitear tus credenciales
    GitHook,
    /// Instala la integración en tu shell (~/.zshrc o ~/.bashrc). No guarda credenciales en la PC.
    Setup {
        /// zsh, bash o powershell (por defecto, según $SHELL; en Windows, powershell)
        shell: Option<String>,
    },
    /// (interno) vigila el pendrive para una shell con credenciales cargadas
    #[command(hide = true)]
    Watch {
        #[arg(long)]
        pid: i32,
        #[arg(long = "vault-file")]
        vault_path: PathBuf,
        #[arg(long)]
        dev: u64,
        #[arg(long, default_value = "")]
        exclude: String,
        #[arg(long = "files-dir", default_value = "")]
        files_dir: String,
    },
    /// (interno) borra las copias temporales de archivos de una sesión (lo usa `keypen-unload`)
    #[command(hide = true)]
    Wipe {
        #[arg(long)]
        dir: PathBuf,
    },
    /// Cambia la contraseña del vault
    Passwd,
    /// Muestra qué vault se ha detectado
    Status,
}

#[derive(Subcommand)]
enum CliCmd {
    /// Mueve al pendrive el archivo de login de una CLI y lo borra del ordenador
    Add {
        /// Archivo de login, p. ej. ~/.config/gh/hosts.yml
        file: PathBuf,
    },
    /// Deja de guardar ese archivo en el pendrive (no lo devuelve al ordenador)
    Rm {
        /// El mismo archivo que pasaste a `cli add`
        file: PathBuf,
    },
}

/// La shell indicada o, si no, la del usuario: PowerShell en Windows; bash o zsh
/// según `$SHELL` en el resto.
fn shell_name(given: Option<String>) -> String {
    given.unwrap_or_else(|| {
        if cfg!(windows) {
            return "powershell".into();
        }
        let s = std::env::var("SHELL").unwrap_or_default();
        if s.ends_with("bash") {
            "bash".into()
        } else {
            "zsh".into()
        }
    })
}

fn main() {
    harden::apply();
    files::sweep_on_start();
    let cli = help::localize(Cli::command())
        .try_get_matches()
        .and_then(|m| Cli::from_arg_matches(&m))
        .unwrap_or_else(|e| help::exit_with(e));
    match run(cli) {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("keypen: {e:#}");
            std::process::exit(1);
        }
    }
}

fn prompt(msg: &str) -> Result<Zeroizing<String>> {
    Ok(Zeroizing::new(
        rpassword::prompt_password(msg).context("no se pudo leer la contraseña")?,
    ))
}

/// Pide una contraseña nueva dos veces y comprueba que sea robusta.
fn new_password(msg: &str) -> Result<Zeroizing<String>> {
    let p1 = prompt(msg)?;
    harden::check_password(&p1)?;
    let p2 = prompt("Repite la contraseña: ")?;
    if *p1 != *p2 {
        bail!("las contraseñas no coinciden");
    }
    Ok(p1)
}

fn open_vault(explicit: Option<&Path>) -> Result<Vault> {
    let path = usb::find_vault(explicit)?;
    let pass = prompt(&format!("Contraseña de {}: ", path.display()))?;
    Vault::open(&path, &pass)
}

/// Perfil por defecto: nombre de la carpeta actual (así `cd miapp && keypen run -- …` funciona).
fn resolve_profile(p: Option<String>) -> Result<String> {
    if let Some(p) = p {
        return Ok(p);
    }
    let cwd = std::env::current_dir()?;
    cwd.file_name()
        .and_then(|n| n.to_str())
        .map(str::to_owned)
        .context("no se pudo deducir el perfil; usa -p <perfil>")
}

fn valid_key(k: &str) -> bool {
    let mut chars = k.chars();
    matches!(chars.next(), Some(c) if c == '_' || c.is_ascii_alphabetic())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
}

fn get_profile<'a>(v: &'a Vault, name: &str) -> Result<&'a Profile> {
    v.data.profiles.get(name).with_context(|| {
        let names: Vec<&str> = v.data.profiles.keys().map(String::as_str).collect();
        if names.is_empty() {
            format!("el perfil `{name}` no existe (el vault está vacío)")
        } else {
            format!(
                "el perfil `{name}` no existe. Perfiles disponibles: {}\n   \
                 Elige uno con -p, p. ej. `-p {}` (sin -p se usa el nombre de la carpeta actual)",
                names.join(", "),
                names[0]
            )
        }
    })
}

/// Sobrescribe el archivo con ceros y lo elimina. En SSD/APFS no garantiza que
/// los datos no sean recuperables, pero evita dejarlo en claro a simple vista.
fn shred(path: &Path) -> Result<()> {
    let len = fs::metadata(path)?.len() as usize;
    {
        let mut f = OpenOptions::new().write(true).open(path)?;
        f.write_all(&vec![0u8; len])?;
        f.sync_all()?;
    }
    fs::remove_file(path)?;
    Ok(())
}

/// Error de parseo del .env SIN su contenido: el mensaje de dotenvy incluye la
/// línea completa, que puede ser parte de un secreto. Sólo se informa el número
/// de línea y la columna.
fn env_parse_error(e: dotenvy::Error, file: &Path) -> anyhow::Error {
    match e {
        dotenvy::Error::LineParse(fragment, col) => {
            let fragment = Zeroizing::new(fragment);
            let content = Zeroizing::new(fs::read_to_string(file).unwrap_or_default());
            let line = content
                .find(fragment.as_str())
                .filter(|_| !fragment.is_empty())
                .map(|pos| content[..pos].matches('\n').count() + 1);
            let at = match line {
                Some(n) => format!("línea {n}, columna {}", col + 1),
                None => format!("columna {}", col + 1),
            };
            anyhow::anyhow!(
                "error de formato en {} ({at}). Si es un valor de varias líneas (p. ej. una clave privada), ponlo entero entre comillas dobles",
                file.display()
            )
        }
        dotenvy::Error::Io(err) => {
            anyhow::anyhow!("no se pudo leer {}: {err}", file.display())
        }
        _ => anyhow::anyhow!("error leyendo {}", file.display()),
    }
}

/// Comandos que dejan las credenciales donde quien lo lanzó puede leerlas: acción para el
/// registro, perfil, y si se bloquean cuando los lanza un asistente de IA.
fn sensitive(cmd: &Cmd) -> Option<(String, Option<String>, bool)> {
    let prof = |p: &Option<String>| resolve_profile(p.clone()).ok();
    Some(match cmd {
        Cmd::List {
            profile,
            show: true,
        } => ("list --show".into(), profile.clone(), true),
        Cmd::Copy { profile, .. } => ("copy".into(), prof(profile), true),
        Cmd::Env { profile, .. } => ("env".into(), prof(profile), true),
        Cmd::Run {
            profile, command, ..
        } => {
            let first = command.first().map(String::as_str).unwrap_or("");
            let prog = first.rsplit(['/', '\\']).next().unwrap_or(first);
            (format!("run {prog}"), prof(profile), true)
        }
        Cmd::Shell { profile, .. } => ("shell".into(), prof(profile), true),
        // El navegador no le pasa las credenciales a quien lo lanza: sólo se anota.
        Cmd::Browser { name, .. } => ("browser".into(), Some(name.clone()), false),
        _ => return None,
    })
}

/// Antes de pedir la contraseña: si un asistente de IA lanzó un comando que muestra
/// credenciales, se niega. Lo permitido y lo bloqueado queda en `.keypen/audit.log`.
fn check_origin(explicit: Option<&Path>, cmd: &Cmd) -> Result<()> {
    let Some((action, profile, blockable)) = sensitive(cmd) else {
        return Ok(());
    };
    let origin = ia::origin();
    let blocked = blockable && origin.agent.is_some();
    let vault = usb::find_vault(explicit).ok();
    if let Some(v) = &vault {
        ia::record(v, &action, profile.as_deref(), &origin, blocked);
    }
    if blocked {
        let agent = origin.agent.unwrap_or("un asistente de IA");
        let chain = origin.chain.join(" ← ");
        let logged = vault
            .map(|v| format!("\n   Queda anotado en {}", ia::log_path(&v).display()))
            .unwrap_or_default();
        bail!(
            "bloqueado: a este keypen lo lanzó {agent} ({chain}).\n   \
             `keypen {action}` deja las credenciales a la vista de quien lo ejecuta, así que sólo\n   \
             funciona desde una terminal tuya, no desde un asistente de IA.{logged}"
        );
    }
    Ok(())
}

fn run(cli: Cli) -> Result<i32> {
    let explicit = cli.vault.as_deref();
    check_origin(explicit, &cli.cmd)?;
    match cli.cmd {
        Cmd::Init { mount, force } => {
            let mount = match mount.or_else(|| std::env::var_os("KEYPEN_HOME").map(PathBuf::from)) {
                Some(m) => m,
                None => bail!("indica el punto de montaje: keypen init /Volumes/MI_PENDRIVE"),
            };
            if !force {
                usb::ensure_external(&mount)?;
            }
            let path = usb::vault_path_for_mount(&mount);
            let p1 = new_password("Nueva contraseña del vault: ")?;
            Vault::create(&path, &p1)?;
            println!("✅ Vault creado en {}", path.display());
        }

        Cmd::Import {
            file,
            profile,
            replace,
            shred: do_shred,
        } => {
            let profile = resolve_profile(profile)?;
            let mut entries: Vec<(String, Zeroizing<String>)> = Vec::new();
            for item in dotenvy::from_path_iter(&file)
                .with_context(|| format!("no se pudo leer {}", file.display()))?
            {
                let (k, v) = item.map_err(|e| env_parse_error(e, &file))?;
                entries.push((k, Zeroizing::new(v)));
            }
            let mut v = open_vault(explicit)?;
            let target = v.data.profiles.entry(profile.clone()).or_default();
            if replace {
                target.clear();
            }
            let n = entries.len();
            for (k, val) in entries {
                target.insert(k, val.to_string());
            }
            v.save()?;
            println!("✅ {n} variables importadas al perfil `{profile}`");
            if do_shred {
                shred(&file)?;
                println!("🗑  {} sobrescrito y eliminado", file.display());
            } else {
                println!(
                    "ℹ️  El archivo {} sigue en disco. Bórralo (o usa --shred) para no dejar credenciales en el ordenador.",
                    file.display()
                );
            }
        }

        Cmd::Set { key, profile } => {
            if !valid_key(&key) {
                bail!("nombre de variable inválido: `{key}`");
            }
            let profile = resolve_profile(profile)?;
            let mut v = open_vault(explicit)?;
            if let Some((name, _)) = v
                .data
                .files
                .get(&profile)
                .and_then(|m| m.iter().find(|(_, f)| f.env == key))
            {
                bail!("`{key}` ya la usa el archivo `{name}` del perfil `{profile}`");
            }
            let value = if io::stdin().is_terminal() {
                prompt(&format!("Valor de {key}: "))?
            } else {
                let mut s = Zeroizing::new(String::new());
                io::stdin().read_to_string(&mut s)?;
                let trimmed = Zeroizing::new(s.trim_end_matches(['\n', '\r']).to_string());
                trimmed
            };
            v.data
                .profiles
                .entry(profile.clone())
                .or_default()
                .insert(key.clone(), value.to_string());
            v.save()?;
            println!("✅ {key} guardada en `{profile}`");
        }

        Cmd::AddFile {
            file,
            profile,
            env,
            shred: do_shred,
        } => {
            let profile = resolve_profile(profile)?;
            let name = file
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_owned)
                .context("nombre de archivo inválido")?;
            let env = env.unwrap_or_else(|| files::default_env(&name));
            if !valid_key(&env) {
                bail!("nombre de variable inválido: `{env}`");
            }
            let meta = fs::metadata(&file)
                .with_context(|| format!("no se pudo leer {}", file.display()))?;
            if !meta.is_file() {
                bail!("{} no es un archivo", file.display());
            }
            if meta.len() > files::MAX_SIZE {
                bail!(
                    "{} ocupa más de 1 MiB; keypen está pensado para credenciales pequeñas",
                    file.display()
                );
            }
            let data = Zeroizing::new(
                fs::read(&file).with_context(|| format!("no se pudo leer {}", file.display()))?,
            );
            let mut v = open_vault(explicit)?;
            if v.data
                .profiles
                .get(&profile)
                .is_some_and(|p| p.contains_key(&env))
            {
                bail!(
                    "`{env}` ya es una variable del perfil `{profile}`; elige otro nombre con --env"
                );
            }
            let in_profile = v.data.files.entry(profile.clone()).or_default();
            if let Some((other, _)) = in_profile.iter().find(|(n, f)| f.env == env && **n != name) {
                bail!("`{env}` ya la usa el archivo `{other}`; elige otro nombre con --env");
            }
            in_profile.insert(
                name.clone(),
                SecretFile {
                    env: env.clone(),
                    data: files::encode(&data),
                },
            );
            v.data.profiles.entry(profile.clone()).or_default();
            v.save()?;
            println!("✅ {name} guardado en `{profile}`. Los procesos recibirán su ruta en ${env}");
            if do_shred {
                shred(&file)?;
                println!("🗑  {} sobrescrito y eliminado", file.display());
            } else {
                println!(
                    "ℹ️  El archivo {} sigue en disco. Bórralo (o usa --shred) para no dejar credenciales en el ordenador.",
                    file.display()
                );
            }
        }

        Cmd::RmFile { name, profile } => {
            let profile = resolve_profile(profile)?;
            let mut v = open_vault(explicit)?;
            let Some(in_profile) = v.data.files.get_mut(&profile) else {
                bail!("el perfil `{profile}` no tiene archivos");
            };
            if in_profile.remove(&name).is_none() {
                bail!("`{name}` no existe en `{profile}`");
            }
            if in_profile.is_empty() {
                v.data.files.remove(&profile);
            }
            v.save()?;
            println!("✅ {name} eliminado de `{profile}`");
        }

        Cmd::Unset { key, profile } => {
            let profile = resolve_profile(profile)?;
            let mut v = open_vault(explicit)?;
            let p = v
                .data
                .profiles
                .get_mut(&profile)
                .with_context(|| format!("el perfil `{profile}` no existe"))?;
            if p.remove(&key).is_none() {
                bail!("`{key}` no existe en `{profile}`");
            }
            v.save()?;
            println!("✅ {key} eliminada de `{profile}`");
        }

        Cmd::List { profile, show } => {
            let v = open_vault(explicit)?;
            match profile {
                None => {
                    if v.data.profiles.is_empty()
                        && v.data.browsers.is_empty()
                        && v.data.cli.is_empty()
                    {
                        println!(
                            "(vault vacío) Importa un .env con `keypen import .env -p <perfil>`"
                        );
                    }
                    for (name, p) in &v.data.profiles {
                        match v.data.files.get(name).map_or(0, |m| m.len()) {
                            0 => println!("{name}  ({} variables)", p.len()),
                            n => println!("{name}  ({} variables, {n} archivo(s))", p.len()),
                        }
                    }
                    for (name, b) in &v.data.browsers {
                        let size = fs::metadata(browser::store_path(&v.path, name))
                            .map(|m| format!("{:.1} MB", m.len() as f64 / 1e6))
                            .unwrap_or_else(|_| "sin guardar todavía".into());
                        println!("🌐 {name}  ({}, {size})", browser::label(&b.browser));
                    }
                    for (rel, f) in &v.data.cli {
                        println!(
                            "🔐 {}  (token de CLI, {} bytes)",
                            cli::pretty(rel),
                            files::decoded_len(&f.data)
                        );
                    }
                }
                Some(name) => {
                    for (k, val) in get_profile(&v, &name)? {
                        if show {
                            println!("{k}={val}");
                        } else {
                            let jwt = jwt::describe(val)
                                .map(|d| format!(", {d}"))
                                .unwrap_or_default();
                            println!("{k}=•••••• ({} caracteres{jwt})", val.chars().count());
                        }
                    }
                    for (file, f) in v.data.files.get(&name).into_iter().flatten() {
                        println!(
                            "📄 {file} → ${} ({} bytes)",
                            f.env,
                            files::decoded_len(&f.data)
                        );
                    }
                }
            }
        }

        Cmd::Cli { action } => match action {
            CliCmd::Add { file } => {
                let rel = cli::rel_path(&file)?;
                let path = cli::home()?.join(&rel);
                let meta = fs::symlink_metadata(&path)
                    .with_context(|| format!("no se pudo leer {}", cli::pretty(&rel)))?;
                if meta.file_type().is_symlink() {
                    bail!(
                        "{} es un enlace (¿ya lo gestiona keypen en una sesión abierta?)",
                        cli::pretty(&rel)
                    );
                }
                if !meta.is_file() {
                    bail!("{} no es un archivo", cli::pretty(&rel));
                }
                if meta.len() > files::MAX_SIZE {
                    bail!("{} ocupa más de 1 MiB", cli::pretty(&rel));
                }
                let data = Zeroizing::new(fs::read(&path)?);
                let mut v = open_vault(explicit)?;
                v.data.cli.insert(
                    rel.clone(),
                    vault::CliFile {
                        data: files::encode(&data),
                    },
                );
                v.save()?;
                shred(&path)?;
                println!(
                    "✅ {} guardado en el pendrive y borrado del ordenador.",
                    cli::pretty(&rel)
                );
                println!(
                    "   Esa CLI tendrá tu sesión iniciada sólo dentro de `keypen run` o `keypen shell`."
                );
            }
            CliCmd::Rm { file } => {
                let rel = cli::rel_path(&file)?;
                let mut v = open_vault(explicit)?;
                if v.data.cli.remove(&rel).is_none() {
                    bail!("{} no está guardado en el pendrive", cli::pretty(&rel));
                }
                v.save()?;
                println!("🗑  {} eliminado del pendrive", cli::pretty(&rel));
            }
        },

        Cmd::Copy {
            key,
            profile,
            segundos,
        } => {
            let profile = resolve_profile(profile)?;
            let v = open_vault(explicit)?;
            let dev = usb::device_id(&v.path)?;
            let value = get_profile(&v, &profile)?
                .get(&key)
                .with_context(|| format!("`{key}` no existe en `{profile}`"))?;
            if let Some(w) = jwt::warning(&key, value) {
                eprintln!("{w}");
            }
            clip::copy(value, segundos, &v.path, dev)?;
            println!(
                "📋 {key} copiada al portapapeles. Se borrará en {segundos} s o al sacar el pendrive."
            );
        }

        Cmd::ClipClear {
            secs,
            dev,
            vault_path,
        } => return clip::clear_later(secs, &vault_path, dev),

        Cmd::Browser {
            name,
            browser,
            max,
            no_lock,
            args,
        } => {
            let guard = guard::Guard::new(max.map(guard::deadline_after), !no_lock);
            return browser_session(explicit, &name, browser.as_deref(), &args, guard);
        }

        Cmd::RmBrowser { name, todos } => {
            let mut v = open_vault(explicit)?;
            let names: Vec<String> = match name {
                Some(n) if v.data.browsers.contains_key(&n) => vec![n],
                Some(n) => bail!("no hay ningún perfil de navegador `{n}`"),
                None => v.data.browsers.keys().cloned().collect(),
            };
            if todos && names.is_empty() {
                println!("(no hay perfiles de navegador guardados)");
                return Ok(0);
            }
            for n in &names {
                if let Some(pid) = browser::open_pid(n) {
                    bail!(
                        "el perfil de navegador `{n}` está abierto (pid {pid}); ciérralo antes de borrarlo"
                    );
                }
            }
            // Primero se quita la clave del vault: aunque falle el borrado del
            // archivo, lo que quede en el pendrive ya no se puede descifrar.
            for n in &names {
                v.data.browsers.remove(n);
            }
            v.save()?;
            for n in &names {
                browser::destroy(&browser::store_path(&v.path, n)).with_context(|| {
                    format!("la clave de `{n}` ya se borró, pero no se pudo eliminar su archivo")
                })?;
                println!(
                    "🗑  perfil de navegador `{n}` eliminado del pendrive (sesiones, cookies e historial)"
                );
            }
        }

        Cmd::RmProfile { profile } => {
            let mut v = open_vault(explicit)?;
            let had_files = v.data.files.remove(&profile).is_some();
            if v.data.profiles.remove(&profile).is_none() && !had_files {
                bail!("el perfil `{profile}` no existe");
            }
            v.save()?;
            println!("✅ perfil `{profile}` eliminado");
        }

        Cmd::Run {
            profile,
            command,
            max,
            no_lock,
        } => {
            let profile = resolve_profile(profile)?;
            if let Some(agent) = ia::launched_agent(&command) {
                eprintln!(
                    "⚠️  {agent} va a poder leer todas las credenciales de `{profile}` (con printenv, por ejemplo).\n   \
                     Si no las necesita, ábrelo en una terminal sin keypen."
                );
            }
            let guard = guard::Guard::new(max.map(guard::deadline_after), !no_lock);
            return exec_with_profile(explicit, &profile, &command[0], &command[1..], guard, None);
        }

        Cmd::Shell {
            profile,
            max,
            no_lock,
        } => {
            let guard = guard::Guard::new(max.map(guard::deadline_after), !no_lock);
            let profile = resolve_profile(profile)?;
            let shell = sys::default_shell();
            let banner = format!(
                "🔑 Shell con el perfil `{profile}`. Escribe `exit` para salir; si sacas el pendrive se cerrará."
            );
            let code = exec_with_profile(explicit, &profile, &shell, &[], guard, Some(&banner))?;
            eprintln!("🔒 Sesión de keypen cerrada.");
            return Ok(code);
        }

        Cmd::Env {
            profile,
            force,
            pid,
            max,
            no_lock,
        } => {
            if io::stdout().is_terminal() && !force {
                bail!(
                    "esto imprime las credenciales en claro. Úsalo con la función `keypen-load` (ver `keypen hook zsh`) o añade --force"
                );
            }
            let profile = resolve_profile(profile)?;
            let v = open_vault(explicit)?;
            let dev = usb::device_id(&v.path)?;
            let env = get_profile(&v, &profile)?;
            jwt::warn_profile(env.iter());
            if !v.data.cli.is_empty() {
                eprintln!(
                    "ℹ️  keypen: los tokens de CLI (keypen cli) sólo se activan con `keypen run` o `keypen shell`"
                );
            }
            let shell_pid = pid.unwrap_or_else(sys::parent_pid);
            let copies =
                files::materialize(v.data.files.get(&profile), &format!("shell-{shell_pid}"))?;
            // Sólo hace falta el token: `keypen watch` rehace la sesión desde su entorno.
            let session = sweep::Session::new(std::iter::empty());
            let mut script = shell::exports(
                env,
                &copies.vars,
                copies.dir(),
                &session.token,
                &profile,
                &v.path,
                dev,
            );
            // `keypen watch` hereda esta configuración desde el entorno de la shell.
            let mut config = Vec::new();
            if let Some(max) = max {
                config.push((
                    guard::DEADLINE_VAR.to_string(),
                    guard::deadline_after(max).to_string(),
                ));
            }
            if no_lock {
                config.push((guard::NO_LOCK_VAR.to_string(), "1".to_string()));
            }
            for (k, v) in &config {
                script.push_str(&shell::export_line(k, v));
            }
            // En Windows el vigilante lo lanza keypen (ver `shell::spawn_watcher`).
            #[cfg(windows)]
            {
                let mut keys: Vec<&str> = env.keys().map(String::as_str).collect();
                keys.extend(copies.vars.iter().map(|(k, _)| k.as_str()));
                let mut vars: Vec<(String, String)> = env
                    .iter()
                    .map(|(k, v)| (k.clone(), v.to_string()))
                    .chain(copies.vars.iter().cloned())
                    .chain(config.iter().cloned())
                    .collect();
                vars.push((sweep::MARKER.to_string(), session.token.clone()));
                vars.push(("KEYPEN_LOADED_KEYS".to_string(), keys.join(" ")));
                let watcher = shell::spawn_watcher(shell_pid, &v.path, dev, copies.dir(), vars)?;
                script.push_str(&format!("$global:_KeypenWatch = {watcher}\n"));
            }
            io::stdout().write_all(script.as_bytes())?;
            // Las copias siguen en disco para la shell: las borran `keypen watch`
            // (pendrive retirado o terminal cerrada) y `keypen-unload`.
            copies.keep();
        }

        Cmd::Hook { shell } => {
            print!("{}", shell::hook(&shell_name(shell))?);
        }

        Cmd::Setup { shell } => {
            shell::setup(&shell_name(shell))?;
        }

        Cmd::Watch {
            pid,
            vault_path,
            dev,
            exclude,
            files_dir,
        } => {
            let files_dir = (!files_dir.is_empty()).then(|| PathBuf::from(files_dir));
            return shell::watch(pid, &vault_path, dev, &exclude, files_dir.as_deref());
        }

        Cmd::Wipe { dir } => files::wipe_session_dir(&dir)?,

        Cmd::Scan {
            paths,
            profile,
            staged,
            all_values,
        } => {
            let needles = match scan_needles(explicit, profile.as_deref(), all_values) {
                Ok(n) => n,
                // En el hook de git no hay que bloquear el commit si no se puede
                // comprobar (sin pendrive, sin terminal para la contraseña…).
                Err(e) if staged => {
                    eprintln!(
                        "⚠️  keypen: no se revisó el commit en busca de credenciales ({e:#})"
                    );
                    return Ok(0);
                }
                Err(e) => return Err(e),
            };
            if needles.is_empty() {
                println!(
                    "No hay valores que parezcan secretos que buscar (prueba con --all-values)"
                );
                return Ok(0);
            }
            let hits = if staged {
                scan::staged(&needles)?
            } else if paths.is_empty() {
                scan::paths(&[PathBuf::from(".")], &needles)?
            } else {
                scan::paths(&paths, &needles)?
            };
            if hits > 0 {
                if staged {
                    eprintln!(
                        "\n❌ keypen: commit bloqueado, contiene credenciales. Quítalas del archivo (o, si es un falso positivo: git commit --no-verify)"
                    );
                }
                return Ok(1);
            }
        }

        Cmd::GitHook => scan::install_git_hook()?,

        Cmd::Passwd => {
            let mut v = open_vault(explicit)?;
            let p1 = new_password("Nueva contraseña: ")?;
            v.change_passphrase(&p1)?;
            println!("✅ Contraseña cambiada");
        }

        Cmd::Status => {
            let path = usb::find_vault(explicit)?;
            println!("Vault detectado: {}", path.display());
        }
    }
    Ok(0)
}

/// `keypen browser`: descifra el perfil del navegador en un directorio privado,
/// abre el navegador con él y, al cerrarse, lo vuelve a cifrar en el pendrive.
/// Si el pendrive se retiró, no se guarda nada: sólo se borra la copia.
fn browser_session(
    explicit: Option<&Path>,
    name: &str,
    wanted: Option<&str>,
    extra_args: &[String],
    mut guard: guard::Guard,
) -> Result<i32> {
    if !browser::valid_name(name) {
        bail!("nombre de perfil inválido: `{name}` (usa letras, números, - y _)");
    }
    let mut v = open_vault(explicit)?;
    let dev = usb::device_id(&v.path)?;
    let remembered = v.data.browsers.get(name).map(|b| b.browser.clone());
    let (kind, exe) = browser::find(wanted.or(remembered.as_deref()))?;
    let secret: Zeroizing<[u8; 32]> = match v.data.browsers.get(name) {
        Some(b) => {
            let raw = files::decode(&b.key)?;
            if raw.len() != 32 {
                bail!("la clave del perfil de navegador `{name}` está dañada");
            }
            let mut k = Zeroizing::new([0u8; 32]);
            k.copy_from_slice(&raw);
            k
        }
        None => browser::new_key(),
    };
    if remembered.as_deref() != Some(kind) {
        v.data.browsers.insert(
            name.to_string(),
            vault::BrowserProfile {
                browser: kind.to_string(),
                key: files::encode(secret.as_ref()),
            },
        );
        v.save()?;
    }
    let vault_path = v.path.clone();
    // Del vault sólo hace falta la clave de este perfil (para volver a guardarlo).
    drop(v);

    let store = browser::store_path(&vault_path, name);
    let dir = browser::session_dir(name)?;
    // Pase lo que pase a partir de aquí, la copia descifrada se borra al salir.
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            files::wipe(&self.0);
        }
    }
    let cleanup = Cleanup(dir.clone());

    if store.exists() {
        let mb = fs::metadata(&store).map_or(0.0, |m| m.len() as f64 / 1e6);
        eprintln!("🔓 Descifrando el perfil `{name}` ({mb:.1} MB)…");
        browser::load(&store, &dir, &secret, name)?;
    } else {
        eprintln!(
            "🆕 Perfil de navegador nuevo: `{name}`. Inicia sesión en tus cuentas; se guardará cifrado al cerrar."
        );
    }

    let session = sweep::Session::new(std::iter::empty::<(&str, &str)>());
    let extra = vec![(sweep::MARKER.to_string(), session.token.clone())];
    let running = runner::spawn_quiet(
        &exe.to_string_lossy(),
        &browser::launch_args(&dir, extra_args),
        &extra,
        name,
    )?;
    let quit = if cfg!(target_os = "macos") {
        "Cmd+Q"
    } else {
        "cierra todas sus ventanas"
    };
    eprintln!(
        "🌐 {} con el perfil `{name}`. Para guardar, ciérralo ({quit}); si sacas el pendrive se cerrará sin guardar.",
        browser::label(kind)
    );
    let no_files = files::materialize(None, "")?;
    let (code, reason) =
        runner::watch_reason(running, &vault_path, dev, no_files, &session, &mut guard)?;

    if reason == Some(guard::Reason::Unplugged) || !usb::is_present(&vault_path, dev) {
        eprintln!(
            "🗑  Pendrive retirado: los cambios de esta sesión no se guardaron. Copia local borrada."
        );
        drop(cleanup);
        return Ok(code);
    }
    eprintln!("💾 Guardando el perfil `{name}` en el pendrive…");
    let saved = browser::save(&dir, &store, &secret, name);
    drop(cleanup);
    let size = saved?;
    eprintln!(
        "✅ Perfil `{name}` guardado ({:.1} MB). Copia local borrada.",
        size as f64 / 1e6
    );
    Ok(code)
}

fn exec_with_profile(
    explicit: Option<&Path>,
    profile: &str,
    program: &str,
    args: &[String],
    mut guard: guard::Guard,
    banner: Option<&str>,
) -> Result<i32> {
    let v = open_vault(explicit)?;
    let dev = usb::device_id(&v.path)?;
    let vault_path = v.path.clone();
    // Sin perfil pero con tokens de CLI: la sesión sirve igual para usar esas CLIs.
    let empty = Profile::new();
    let env = match v.data.profiles.get(profile) {
        Some(p) => p,
        None if !v.data.cli.is_empty() => &empty,
        None => get_profile(&v, profile)?,
    };
    jwt::warn_profile(env.iter());
    // Tokens de CLIs: enlaces que desaparecen al terminar (ver `cli`).
    let linked = cli::link(&v.data.cli)?;
    // Sólo si hay tokens enlazados se conserva la clave, para guardar los que renueve la CLI.
    let reseal = (!linked.is_empty()).then(|| v.resealer());
    // Si algo falla a partir de aquí, `copies` se suelta y borra los archivos.
    let copies = files::materialize(
        v.data.files.get(profile),
        &format!("run-{}", std::process::id()),
    )?;
    // Marca de sesión: permite encontrar después los procesos que se salgan del grupo.
    let session = sweep::Session::new(env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let loaded: Vec<&str> = env
        .keys()
        .map(String::as_str)
        .chain(copies.vars.iter().map(|(k, _)| k.as_str()))
        .collect();
    let mut extra = copies.vars.clone();
    extra.push(("KEYPEN_LOADED_KEYS".into(), loaded.join(" ")));
    extra.push((sweep::MARKER.into(), session.token.clone()));
    // El aviso va aquí, con el perfil ya comprobado, y no antes de pedir la contraseña.
    if let Some(b) = banner {
        eprintln!("{b}");
    }
    let running = runner::spawn(program, args, env, &extra, profile)?;
    // Las credenciales ya están en el proceso hijo: las borramos de la memoria de keypen.
    drop(v);
    let code = runner::watch(running, &vault_path, dev, copies, &session, &mut guard)?;
    linked.finish(reseal.as_ref(), usb::is_present(&vault_path, dev));
    Ok(code)
}

/// Valores a buscar con `keypen scan`: los del perfil cargado en esta terminal
/// (sin pedir contraseña) o, si no hay, los del vault.
fn scan_needles(
    explicit: Option<&Path>,
    profile: Option<&str>,
    all_values: bool,
) -> Result<Vec<secrets::Needle>> {
    if profile.is_none() {
        if let Some(needles) = secrets::from_env(all_values) {
            eprintln!(
                "(buscando las credenciales del perfil cargado en esta terminal; usa -p para otro)"
            );
            return Ok(needles);
        }
    }
    let v = open_vault(explicit)?;
    if let Some(p) = profile {
        get_profile(&v, p)?;
    }
    Ok(secrets::from_vault(&v.data, profile, all_values))
}
