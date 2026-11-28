//! Ayuda de la línea de comandos: la portada de `keypen --help` (comandos agrupados
//! por tarea, conceptos y primeros pasos), la explicación larga y los ejemplos de
//! cada comando, y los textos fijos de clap traducidos al español.

use clap::builder::styling::{AnsiColor, Style};
use clap::{Arg, ArgAction, Command};

const H: Style = Style::new().bold().underline();
const B: Style = Style::new().bold();
const D: Style = Style::new().dimmed();
const C: Style = AnsiColor::Green.on_default().bold();

/// El comando completo de clap, con la ayuda en español aplicada a todos los niveles.
pub fn localize(cmd: Command) -> Command {
    let cmd = cmd
        .help_template(portada())
        .arg_required_else_help(true)
        .disable_version_flag(true)
        .arg(
            Arg::new("version")
                .short('V')
                .long("version")
                .action(ArgAction::Version)
                .help("Muestra la versión"),
        );
    sub(cmd, "")
}

fn sub(cmd: Command, parent: &str) -> Command {
    let name = cmd.get_name().to_string();
    let path = if parent.is_empty() {
        String::new()
    } else if parent == "keypen" {
        name.clone()
    } else {
        format!("{parent} {name}")
    };
    let mut cmd = cmd
        .disable_help_flag(true)
        .arg(
            Arg::new("help")
                .short('h')
                .long("help")
                .action(ArgAction::Help)
                .help("Muestra la ayuda (-h resumida, --help con explicación y ejemplos)"),
        )
        .subcommand_value_name("COMANDO")
        .mut_args(spanish_arg);
    if !path.is_empty() {
        cmd = cmd.disable_help_subcommand(true);
        if let Some((long, examples)) = guide(&path) {
            cmd = cmd
                .long_about(long.trim_matches('\n').to_string())
                .after_help(format!(
                    "{D}Explicación y ejemplos: keypen {path} --help{D:#}"
                ))
                .after_long_help(format!(
                    "{H}Ejemplos:{H:#}\n{}",
                    examples.trim_matches('\n')
                ));
        }
    }
    let me = if path.is_empty() {
        "keypen".to_string()
    } else {
        path
    };
    cmd.mut_subcommands(|s| sub(s, &me))
}

/// Nombres de valor en español, texto para `-p` y la variable de entorno dentro
/// de la descripción (en lugar del `[env: …]` de clap, que alarga cada línea).
fn spanish_arg(a: Arg) -> Arg {
    let value = match a.get_id().as_str() {
        "profile" => "PERFIL",
        "vault" | "mount" => "PENDRIVE",
        "max" => "TIEMPO",
        "browser" => "NAVEGADOR",
        "env" | "key" => "VARIABLE",
        "segundos" => "SEGUNDOS",
        "file" => "ARCHIVO",
        "command" => "PROGRAMA",
        "name" => "NOMBRE",
        "paths" => "RUTA",
        "shell" => "SHELL",
        "args" => "ARGUMENTOS",
        _ => "",
    };
    let mut a = if value.is_empty() || !a.get_action().takes_values() {
        a
    } else {
        a.value_name(value)
    };
    if a.get_id() == "profile" && a.get_help().is_none() {
        a = a.help("Perfil a usar (por defecto, el nombre de la carpeta actual)");
    }
    if let Some(var) = a.get_env().map(|v| v.to_string_lossy().into_owned()) {
        let help = a.get_help().map(|h| h.to_string()).unwrap_or_default();
        a = a
            .hide_env(true)
            .help(format!("{help} (también con la variable {var})"));
    }
    a
}

/// Muestra la ayuda o el error de clap con sus textos fijos en español, y sale.
pub fn exit_with(e: clap::Error) -> ! {
    use std::io::IsTerminal;
    let to_err = e.use_stderr();
    let tty = if to_err {
        std::io::stderr().is_terminal()
    } else {
        std::io::stdout().is_terminal()
    };
    let styled = e.render();
    let text = if tty && std::env::var_os("NO_COLOR").is_none() {
        styled.ansi().to_string()
    } else {
        styled.to_string()
    };
    let text = translate(&text);
    if to_err {
        eprint!("{text}");
    } else {
        print!("{text}");
    }
    std::process::exit(e.exit_code());
}

fn translate(text: &str) -> String {
    const T: &[(&str, &str)] = &[
        ("Usage:", "Uso:"),
        ("Arguments:", "Argumentos:"),
        ("Options:", "Opciones:"),
        ("Commands:", "Comandos:"),
        ("[OPTIONS]", "[OPCIONES]"),
        ("unrecognized subcommand", "comando desconocido"),
        ("unexpected argument", "argumento inesperado"),
        ("found", "encontrado"),
        (
            "the following required arguments were not provided:",
            "faltan estos argumentos obligatorios:",
        ),
        ("a similar subcommand exists:", "hay un comando parecido:"),
        ("some similar subcommands exist:", "hay comandos parecidos:"),
        ("a similar argument exists:", "hay una opción parecida:"),
        ("some similar arguments exist:", "hay opciones parecidas:"),
        ("a similar value exists:", "hay un valor parecido:"),
        ("tip:", "consejo:"),
        ("to pass", "para pasar"),
        ("as a value, use", "como valor, usa"),
        ("For more information, try", "Más información:"),
        ("invalid value", "valor no válido"),
        ("for '", "para '"),
        ("a value is required for", "falta el valor de"),
        ("but none was supplied", "y no se indicó ninguno"),
        ("cannot be used with", "no se puede usar con"),
        ("the argument", "la opción"),
        ("[possible values:", "[valores posibles:"),
        ("unexpected value", "valor inesperado"),
        ("no more values expected", "no se esperaban más valores"),
    ];
    let mut s = text.to_string();
    for (en, es) in T {
        s = s.replace(en, es);
    }
    s
}

/// Ejemplos según el sistema: (macOS, Linux, Windows).
fn os(mac: &'static str, linux: &'static str, win: &'static str) -> &'static str {
    if cfg!(windows) {
        win
    } else if cfg!(target_os = "macos") {
        mac
    } else {
        linux
    }
}

fn portada() -> String {
    let row = |c: &str, d: &str| format!("  {C}{c:<12}{C:#} {d}\n");
    let launcher = os(
        "sh /Volumes/LLAVE/keypen",
        "sh /media/$USER/LLAVE/keypen",
        r"E:\keypen.cmd",
    );
    let project = os("cd ~/dev/tienda", "cd ~/dev/tienda", r"cd C:\dev\tienda");
    let mut s = format!(
        "{B}keypen {}{B:#} · tu pendrive es la llave de tus credenciales\n\n",
        env!("CARGO_PKG_VERSION")
    );
    s += "Tus claves (variables de un .env, tokens, client_secret.json, sesiones del\n\
          navegador) viven cifradas en el pendrive. Sólo existen, descifradas, dentro de\n\
          los programas que lanza keypen. Si sacas el pendrive, bloqueas la pantalla o\n\
          suspendes el equipo, esos programas se cierran y las claves desaparecen del\n\
          ordenador.\n\n";
    s += &format!("{H}Uso:{H:#} keypen <COMANDO> [OPCIONES]\n\n");

    s += &format!("{H}Primeros pasos{H:#}\n");
    s += &row("init", "Crea el vault cifrado en el pendrive (una vez)");
    s += &row(
        "setup",
        "Conecta keypen con tu terminal (una vez por ordenador)",
    );
    s += &row(
        "import",
        "Mueve un .env al pendrive y, con --shred, lo borra del disco",
    );
    s += &format!("\n{H}Guardar credenciales{H:#}\n");
    s += &row(
        "set",
        "Guarda o cambia una variable, sin que se vea al escribirla",
    );
    s += &row("unset", "Borra una variable");
    s += &row(
        "add-file",
        "Guarda un archivo de credenciales (client_secret.json, .pem…)",
    );
    s += &row("rm-file", "Borra un archivo guardado");
    s += &row(
        "cli",
        "Guarda el login de una CLI (gh, npm, vercel…): cli add | cli rm",
    );
    s += &row(
        "list",
        "Muestra los perfiles y lo que hay en cada uno (valores ocultos)",
    );
    s += &row("rm-profile", "Borra un perfil entero");
    s += &format!("\n{H}Usar las credenciales{H:#}\n");
    s += &row(
        "run",
        "Lanza un programa con las claves:  keypen run -- npm run dev",
    );
    s += &row("shell", "Abre una terminal nueva con las claves");
    s += &row(
        "keypen-load",
        "Carga las claves en la terminal actual (keypen-unload las quita)",
    );
    s += &row(
        "browser",
        "Abre Brave, Chrome o Edge con tus sesiones guardadas en el pendrive",
    );
    s += &row(
        "copy",
        "Copia una clave al portapapeles y la borra a los 30 s",
    );
    s += &format!("\n{H}Evitar fugas{H:#}\n");
    s += &row(
        "scan",
        "Busca tus claves en archivos y logs, sin mostrarlas",
    );
    s += &row(
        "git-hook",
        "Impide hacer commit de tus claves en este repositorio",
    );
    s += &format!("\n{H}Mantenimiento{H:#}\n");
    s += &row("passwd", "Cambia la contraseña del vault");
    s += &row("status", "Dice qué pendrive está usando keypen");
    s += &row("rm-browser", "Borra un perfil de navegador");
    s += &row(
        "hook, env",
        "Piezas de la integración con la terminal (las usa setup)",
    );

    s += &format!("\n{H}Conceptos{H:#}\n");
    s += &format!(
        "  {B}Vault{B:#}    El archivo cifrado del pendrive (.keypen/vault.kp). Se abre con tu\n\
         \x20          contraseña, que no se puede recuperar.\n\
         \x20 {B}Perfil{B:#}   Un grupo de variables, normalmente uno por proyecto. Por defecto se\n\
         \x20          llama como la carpeta en la que estás: en ~/dev/tienda, «tienda».\n\
         \x20          Elige otro con -p.\n\
         \x20 {B}Sesión{B:#}   Lo que dura run, shell o keypen-load. Termina al sacar el pendrive,\n\
         \x20          bloquear la pantalla, suspender o cumplirse --max.\n"
    );

    s += &format!("\n{H}Empezar en 4 pasos{H:#}\n");
    s += &format!(
        "  1. {C}{launcher} init{C:#}\n     {D}crea el vault; elige una frase de 4 o 5 palabras{D:#}\n"
    );
    s += &format!("  2. {C}{launcher} setup{C:#}\n     {D}y abre una terminal nueva{D:#}\n");
    s += &format!(
        "  3. {C}{project}{C:#} y {C}keypen import .env --shred{C:#}\n     {D}tus claves pasan al pendrive{D:#}\n"
    );
    s += &format!(
        "  4. {C}keypen run -- npm run dev{C:#}\n     {D}…y saca el pendrive: la app se cierra y las claves desaparecen{D:#}\n"
    );

    s += &format!("\n{H}Opciones{H:#}\n{{options}}\n");
    s += &format!("\n{D}Más ayuda: keypen <COMANDO> --help  (p. ej. keypen run --help){D:#}\n");
    s
}

/// Explicación larga y ejemplos de cada comando (ruta: "run", "cli add"…).
fn guide(path: &str) -> Option<(&'static str, &'static str)> {
    Some(match path {
        "init" => (
            "Prepara un pendrive para keypen: crea <pendrive>/.keypen/vault.kp, un archivo
cifrado con tu contraseña (Argon2id + XChaCha20-Poly1305).

La contraseña debe tener al menos 10 caracteres y ser difícil de adivinar: una
frase de 4 o 5 palabras al azar funciona bien. No se puede recuperar: si la
olvidas, el vault queda ilegible.

keypen se niega a crear el vault en el disco interno: tiene que estar en algo
que puedas sacar.",
            os(
                "  sh /Volumes/LLAVE/keypen init       desde el pendrive
  keypen init /Volumes/LLAVE          indicando el pendrive
  keypen init /tmp/prueba --force     vault de prueba en una carpeta",
                "  sh /media/$USER/LLAVE/keypen init   desde el pendrive
  keypen init /media/$USER/LLAVE      indicando el pendrive
  keypen init /tmp/prueba --force     vault de prueba en una carpeta",
                r"  E:\keypen.cmd init                  desde el pendrive
  keypen init E:\                     indicando el pendrive
  keypen init C:\prueba --force       vault de prueba en una carpeta",
            ),
        ),
        "import" => (
            "Lee un archivo .env y guarda sus variables, cifradas, en un perfil del
pendrive. El perfil se llama como la carpeta actual (o el que digas con -p), y
las variables se suman a las que ya tenga.

Con --shred el .env original se sobrescribe con ceros y se borra: desde ese
momento las claves sólo están en el pendrive.",
            "  keypen import .env --shred                       perfil = carpeta actual
  keypen import .env.production -p tienda-prod
  keypen import .env --replace                     el perfil queda igual que el .env",
        ),
        "set" => (
            "Guarda una variable en un perfil, o cambia su valor. keypen te pide el valor
sin mostrarlo en pantalla, así no queda en el historial de la terminal. Si el
valor llega por una tubería, lo lee de ahí.",
            "  keypen set STRIPE_KEY
  keypen set DATABASE_URL -p tienda
  pass show stripe | keypen set STRIPE_KEY         desde un gestor de contraseñas",
        ),
        "unset" => (
            "Borra una variable de un perfil.",
            "  keypen unset MAILGUN_KEY
  keypen unset MAILGUN_KEY -p tienda",
        ),
        "add-file" => (
            "Guarda un archivo de credenciales (hasta 1 MiB) cifrado en un perfil. Sirve
para lo que una librería quiere leer de disco: client_secret.json de Google,
cuentas de servicio, certificados .pem…

Cuando usas el perfil, keypen escribe una copia privada en una carpeta temporal
y le pasa a tu programa su RUTA en una variable (client_secret.json →
CLIENT_SECRET_PATH, o la que digas con --env). La copia se borra al terminar o
al sacar el pendrive.",
            "  keypen add-file client_secret.json --shred
  keypen add-file cuenta.json --env GOOGLE_APPLICATION_CREDENTIALS
  keypen run -- node app.js          la app lee la ruta de $CLIENT_SECRET_PATH",
        ),
        "rm-file" => (
            "Borra del perfil un archivo guardado con add-file. El nombre es el que
aparece en `keypen list <perfil>`.",
            "  keypen rm-file client_secret.json -p tienda",
        ),
        "list" => (
            "Sin argumentos, lista los perfiles (cuántas variables y archivos tiene cada
uno) y los perfiles de navegador. Con un perfil, muestra sus variables con el
valor oculto (sólo su longitud), sus archivos y cuándo caducan los tokens JWT.

--show muestra los valores en claro. Si lo lanza un asistente de IA (Claude
Code, Codex, Gemini CLI…), keypen se niega, y lo anota en .keypen/audit.log
del pendrive.",
            "  keypen list
  keypen list tienda
  keypen list tienda --show          muestra los valores en claro: cuidado con quién mira",
        ),
        "rm-profile" => (
            "Borra un perfil entero: sus variables y sus archivos. No se puede deshacer.",
            "  keypen rm-profile blog",
        ),
        "run" => (
            "Lanza un programa con las variables del perfil en su entorno, como si
existiera el .env. Sólo ese programa y los que él lance reciben las claves:
keypen olvida el vault en cuanto lo arranca.

keypen vigila cada 300 ms y cierra el programa y sus hijos cuando:
  · sacas el pendrive
  · bloqueas la pantalla o suspendes el equipo (salvo con --no-lock)
  · se cumple el tiempo de --max

Todo lo que va después de -- es el programa que se ejecuta.

Si lo lanza un asistente de IA (Claude Code, Codex, Gemini CLI…), keypen se
niega, y lo anota en .keypen/audit.log del pendrive. Y si el programa que
lanzas es un asistente (keypen run -- claude), te avisa de que podrá leer todas
las claves.",
            "  keypen run -- npm run dev
  keypen run -p tienda -- python manage.py runserver
  keypen run --max 8h -- docker compose up
  keypen run --no-lock -- ./backup.sh       sigue aunque bloquees la pantalla",
        ),
        "shell" => (
            "Abre una terminal nueva (tu shell de siempre) con las variables del perfil.
Todo lo que lances desde ella las tiene. Escribe exit para salir; también se
cierra al sacar el pendrive, bloquear la pantalla, suspender o cumplirse --max.

¿Prefieres cargar las claves en la terminal en la que ya estás? Usa
keypen-load (lo instala keypen setup) y keypen-unload para quitarlas.

Si lo lanza un asistente de IA (Claude Code, Codex, Gemini CLI…), keypen se
niega, y lo anota en .keypen/audit.log del pendrive.",
            "  keypen shell
  keypen shell -p tienda --max 2h",
        ),
        "browser" => (
            "Abre Brave, Chrome, Chromium o Edge con un perfil propio cuyo contenido entero
(sesiones iniciadas, cookies, historial, contraseñas, extensiones) vive cifrado
en el pendrive.

Al abrir, keypen descifra el perfil en una carpeta privada; al cerrar el
navegador, lo vuelve a cifrar en el pendrive y borra la copia. Si sacas el
pendrive con el navegador abierto, lo cierra sin guardar.

La primera vez el perfil está vacío: inicia sesión en tus cuentas y cierra el
navegador para guardarlo.",
            "  keypen browser                            perfil «principal»
  keypen browser trabajo --browser brave
  keypen browser trabajo -- https://mail.google.com
  keypen browser whatsapp -- https://web.whatsapp.com
  keypen browser personal --max 2h

  WhatsApp Web: la primera vez escanea el QR con el teléfono (Dispositivos
  vinculados) y cierra el navegador; las siguientes entras sin QR.",
        ),
        "rm-browser" => (
            "Borra del pendrive un perfil de navegador (o todos con --todos).",
            "  keypen rm-browser trabajo
  keypen rm-browser --todos",
        ),
        "cli" => (
            "Muchas CLIs (gh, npm, vercel, firebase, docker…) guardan tu login en un
archivo de tu carpeta de usuario: quien lo copie entra en tu cuenta.

`keypen cli add` mueve ese archivo al pendrive y lo borra del ordenador. Durante
`keypen run` o `keypen shell` vuelve a aparecer en su sitio; al terminar, keypen
guarda los cambios (un token renovado, un logout) y lo quita otra vez.",
            "  keypen cli add ~/.config/gh/hosts.yml
  keypen cli add ~/.npmrc
  keypen shell                       aquí dentro gh y npm tienen tu login
  keypen cli rm ~/.npmrc",
        ),
        "cli add" => (
            "Mueve al pendrive el archivo de login de una CLI y lo borra del ordenador.
A partir de ahí sólo existe durante `keypen run` y `keypen shell`.",
            "  keypen cli add ~/.config/gh/hosts.yml
  keypen cli add ~/.docker/config.json",
        ),
        "cli rm" => (
            "Deja de guardar ese archivo en el pendrive. No lo devuelve al ordenador: la
CLI te pedirá iniciar sesión de nuevo.",
            "  keypen cli rm ~/.npmrc",
        ),
        "copy" => (
            "Pone el valor de una variable en el portapapeles para pegarlo en el navegador,
Postman o curl, y lo borra a los 30 segundos (o los que digas con --segundos) o
en cuanto sacas el pendrive. Si mientras tanto copias otra cosa, no la toca.

En macOS el valor se marca como oculto para que los gestores de portapapeles no
lo guarden; en Windows queda fuera del historial (Win+V).

Si lo lanza un asistente de IA (Claude Code, Codex, Gemini CLI…), keypen se
niega, y lo anota en .keypen/audit.log del pendrive.",
            "  keypen copy API_TOKEN
  keypen copy STRIPE_KEY -p tienda --segundos 10",
        ),
        "env" => (
            "Imprime las variables del perfil listas para cargarlas en la terminal (export
en zsh y bash, $env: en PowerShell) y arranca el vigilante del pendrive. Es la
pieza que usa keypen-load: normalmente no lo ejecutas tú.

Para no dejar claves a la vista, se niega a escribir en la terminal sin --force.

Si lo lanza un asistente de IA (Claude Code, Codex, Gemini CLI…), keypen se
niega, y lo anota en .keypen/audit.log del pendrive.",
            "  eval \"$(keypen env -p tienda)\"     lo que hace keypen-load por dentro",
        ),
        "hook" => (
            "Imprime el código que define keypen, keypen-load y keypen-unload en tu
terminal. `keypen setup` lo instala por ti: usa hook sólo si prefieres hacerlo
a mano.",
            "  eval \"$(keypen hook zsh)\"                      en ~/.zshrc
  keypen hook powershell | Out-String | Invoke-Expression    en tu $PROFILE",
        ),
        "scan" => (
            "Busca el valor exacto de tus credenciales en archivos y carpetas (código, logs,
volcados…) y dice dónde aparece cada una: archivo, línea y nombre de la
variable. Nunca muestra el valor.

Si hay claves cargadas en la terminal (keypen-load), usa esas sin pedir
contraseña; si no, abre el vault. Termina con código 1 si encuentra algo, así
sirve en scripts y en CI.",
            "  keypen scan                        la carpeta actual
  keypen scan logs/ dist/
  keypen scan --staged               lo que vas a commitear
  keypen scan -p tienda --all-values",
        ),
        "git-hook" => (
            "Instala un hook pre-commit en el repositorio git actual. Antes de cada commit
revisa lo que vas a subir (keypen scan --staged) y lo detiene si contiene
alguna de tus claves. Si no puede comprobarlo (por ejemplo, sin el pendrive),
avisa y deja pasar el commit. No pisa un hook que ya exista.",
            "  cd ~/dev/tienda && keypen git-hook",
        ),
        "setup" => (
            "Hazlo una vez en cada ordenador, con el pendrive puesto:
  · añade keypen, keypen-load y keypen-unload a tu terminal (zsh, bash o
    PowerShell)
  · autoriza el programa del pendrive: guarda su huella SHA-256, y si alguien
    lo modifica, keypen se negará a ejecutarlo

No guarda ninguna credencial en el ordenador. Después abre una terminal nueva.
Cuando actualices keypen en el pendrive, vuelve a ejecutarlo.",
            os(
                "  sh /Volumes/LLAVE/keypen setup",
                "  sh /media/$USER/LLAVE/keypen setup",
                r"  E:\keypen.cmd setup",
            ),
        ),
        "passwd" => (
            "Cambia la contraseña del vault: todo el vault se vuelve a cifrar con una
clave nueva. Las copias antiguas de vault.kp (backups) siguen abriéndose con
la contraseña vieja.",
            "  keypen passwd",
        ),
        "status" => (
            "Dice qué vault ha encontrado keypen. Lo busca en este orden: --vault o
KEYPEN_VAULT, el pendrive desde el que se ejecuta (KEYPEN_HOME) y los discos
conectados (/Volumes, /media, /mnt… o las letras de unidad en Windows). Si hay
dos pendrives con keypen, te pide que elijas uno con --vault.",
            "  keypen status
  keypen status --vault /Volumes/OTRA",
        ),
        _ => return None,
    })
}
