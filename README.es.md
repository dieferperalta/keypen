# keypen 🔑

**Tu pendrive es la llave de tus credenciales.** Claves de API, contraseñas de bases de
datos y archivos como `client_secret.json` viven cifrados en un pendrive. Mientras está
conectado, tus programas los usan con normalidad. Al sacarlo, esos programas se cierran y
las credenciales desaparecen del ordenador.

```text
   🔌 pendrive conectado                       ⏏️  pendrive retirado
 ┌──────────────────────┐                   ┌──────────────────────┐
 │ vault.kp (cifrado)   │                   │                      │
 └──────────┬───────────┘                   │  keypen lo detecta   │
            │ contraseña                    │  en menos de 1 s     │
            ▼                               └──────────┬───────────┘
   keypen descifra en memoria                          ▼
            │                               SIGTERM → 3 s → SIGKILL
            ▼                                          │
   npm run dev  ← API_KEY, DB_PASSWORD…                ▼
   (sólo este proceso y sus hijos)          las credenciales ya no existen
                                            en ningún proceso
```

> [Read in English](README.md)

---

## ¿Qué problema resuelve?

Lo habitual es tener un `.env` en cada proyecto:

```sh
~/dev/miapp/.env      API_KEY=sk_live_...   ← en claro, en el disco, para siempre
```

Ese archivo lo puede leer cualquier programa que corra con tu usuario. También acaba en
copias de seguridad, se sube a git por error o se queda en el disco de un portátil robado.

Con keypen:

| Sin keypen | Con keypen |
|---|---|
| `.env` en claro en el disco | Cifrado en el pendrive (Argon2id + XChaCha20-Poly1305) |
| Las credenciales están siempre disponibles | Sólo existen mientras el pendrive está conectado |
| Cualquier proceso puede leer el archivo | Sólo las reciben los procesos que lanzas con keypen |
| Si te roban el portátil, se llevan las claves | Sin el pendrive y la contraseña no hay nada |

---

## Tres ideas para entenderlo

1. **Vault**: el archivo cifrado `<pendrive>/.keypen/vault.kp`. Se abre con tu contraseña.
2. **Perfil**: un grupo de credenciales con nombre, normalmente uno por proyecto. Si no
   indicas `-p <perfil>`, keypen usa **el nombre de la carpeta actual**, así que
   `cd ~/dev/miapp && keypen run -- …` usa el perfil `miapp`.
3. **El entorno de un proceso**: cada programa tiene sus propias variables de entorno.
   keypen pone las credenciales sólo en el entorno de los procesos que lanza, nunca en un
   archivo ni en toda tu sesión.

---

## Tutorial: del `.env` al pendrive en 5 minutos

> Antes de empezar, formatea el pendrive como **exFAT** si quieres usarlo en más de un
> sistema (macOS, Linux, Windows). En los ejemplos se llama `LLAVE`.

### 1. Instala keypen en el pendrive

Desde este repositorio (hace falta Rust y, para los binarios de Linux y Windows, Docker):

```sh
scripts/build-usb.sh /Volumes/LLAVE
```

El pendrive queda así:

```text
LLAVE/
├── keypen                       ← lanzador de macOS y Linux: elige el binario
├── keypen.cmd                   ← lanzador de Windows
└── .keypen/
    ├── bin/keypen-macos         (Apple Silicon + Intel)
    ├── bin/keypen-linux-x86_64  (estático)
    ├── bin/keypen-linux-aarch64 (estático)
    ├── bin/keypen-windows-x86_64.exe
    └── vault.kp                 ← tus credenciales cifradas (lo crea el paso 2)
```

A partir de aquí, en cualquier Mac o Linux basta con `sh /Volumes/LLAVE/keypen <comando>`,
sin instalar nada. ¿Prefieres tenerlo instalado en el ordenador? Usa `cargo install --path .`.

### 2. Crea el vault

```console
$ sh /Volumes/LLAVE/keypen init
Nueva contraseña del vault:
Repite la contraseña:
✅ Vault creado en /Volumes/LLAVE/.keypen/vault.kp
```

La contraseña debe tener al menos 10 caracteres y ser difícil de adivinar: keypen rechaza
palabras de diccionario, nombres, fechas y patrones de teclado (en español y en inglés). Una
frase de 4 o 5 palabras al azar funciona muy bien. **No se puede recuperar**: si la olvidas,
el vault queda inaccesible.

### 3. Integra keypen con tu shell (una vez por ordenador)

```console
$ sh /Volumes/LLAVE/keypen setup
🔏 Programa del pendrive autorizado en este ordenador: /Volumes/LLAVE/.keypen/bin/keypen-macos
✅ Integración instalada: ~/.config/keypen/keypen.zsh (enlazada desde ~/.zshrc)
```

Esto no guarda ningún secreto en el ordenador. Hace dos cosas:

- Define en zsh o bash la función `keypen` (que usa el keypen del pendrive conectado) y los
  comandos `keypen-load` y `keypen-unload`. Abre una terminal nueva para que tenga efecto.
- **Autoriza el programa del pendrive**: guarda su huella SHA-256 en este ordenador. A
  partir de ahí, si alguien modifica el programa de tu pendrive (por ejemplo, para robarte
  la contraseña), keypen se niega a ejecutarlo. Ver [Programa verificado](#programa-verificado).

### 4. Mueve tu `.env` al pendrive

```console
$ cd ~/dev/miapp
$ keypen import .env --shred
Contraseña de /Volumes/LLAVE/.keypen/vault.kp:
✅ 3 variables importadas al perfil `miapp`
🗑  .env sobrescrito y eliminado
```

`--shred` sobrescribe el `.env` con ceros y lo borra. Para añadir una clave suelta:

```console
$ keypen set STRIPE_KEY
Contraseña de /Volumes/LLAVE/.keypen/vault.kp:
Valor de STRIPE_KEY:            ← no se muestra lo que escribes
✅ STRIPE_KEY guardada en `miapp`
```

### 5. Usa tus credenciales

```console
$ keypen run -- npm run dev
Contraseña de /Volumes/LLAVE/.keypen/vault.kp:
> miapp@1.0.0 dev
Servidor en http://localhost:3000
```

Ahora **saca el pendrive**:

```console
🔒 keypen: pendrive retirado. Terminando procesos y descartando credenciales…
```

El servidor se cierra junto con todos sus procesos hijos, y las credenciales desaparecen
con él.

---

## Tres formas de usar las credenciales

Un programa no puede cambiar las variables de la shell que lo lanzó. Por eso keypen ofrece
tres caminos:

| Comando | Para qué | Dónde están las credenciales | Al sacar el pendrive |
|---|---|---|---|
| `keypen run -- <cmd>` | Lanzar una app concreta | Sólo en ese proceso y sus hijos | Se cierra todo el grupo de procesos |
| `keypen shell` | Trabajar un rato con varias herramientas | En una shell nueva y lo que lances desde ella | Se cierra esa shell y vuelves a la tuya |
| `keypen-load` | Tenerlas en **tu** terminal actual | Exportadas en esta terminal | Se cierran los procesos lanzados tras la carga y la terminal hace `unset` |

### `keypen-load`, paso a paso

```console
$ keypen-load -p miapp
🔑 keypen: perfil 'miapp' cargado (3 variables)
$ echo $API_KEY
ak_7f3c9e21b0
$ npm run dev &          ← hereda las credenciales
$ keypen-unload          ← para descargarlas a mano
🔒 keypen: credenciales descargadas
```

Mientras están cargadas, un vigilante en segundo plano (`keypen watch`) comprueba el
pendrive. Si lo sacas:

1. Cierra los procesos que lanzaste **después** de `keypen-load`. Los que ya estaban
   abiertos antes, como un editor, no se tocan, porque nunca tuvieron las credenciales.
2. Avisa a la shell, que hace `unset` de todas las variables del perfil.

Si ese aviso no llega, la shell lo comprueba igualmente antes de mostrar el siguiente prompt.

---

## Bloqueo automático: cuando te alejas

Sacar el pendrive no es la única forma de cerrar una sesión. Con `run`, `shell` y
`keypen-load`, keypen también la cierra cuando:

| Evento | Qué detecta keypen | Para desactivarlo |
|---|---|---|
| Bloqueas la pantalla | macOS: la sesión indica pantalla bloqueada. Linux: `loginctl` (`LockedHint`) | `--no-lock` |
| El equipo se suspende | El reloj de pared saltó mientras el reloj monótono estaba parado | `--no-lock` |
| Se acaba el tiempo | Pasó el plazo de `--max 8h` (o `90m`, `1h30m`, `2d`) | no usar `--max` |

```console
$ keypen run --max 8h -- npm run dev
…
🔒 keypen: se cumplió el tiempo máximo de la sesión (--max). Terminando procesos y descartando credenciales…
```

Viene activado por defecto porque la fuga más habitual es un portátil desbloqueado o
suspendido con el pendrive puesto. Puedes fijar tus preferencias una vez en la
configuración de tu shell: `export KEYPEN_MAX=8h` o `export KEYPEN_NO_LOCK=1`.

---

## Programa verificado

El pendrive lleva el programa keypen, y ése es un punto débil: alguien que tenga tu pendrive
unos minutos podría cambiar el programa por otro que guarde tu contraseña la próxima vez
que la escribas.

Para evitarlo, `keypen setup` guarda la **huella SHA-256** del programa en tu ordenador
(`~/.config/keypen/trusted`) e instala allí un pequeño lanzador (`~/.config/keypen/launch`).
Cada vez que ejecutas `keypen`, el lanzador:

1. copia el programa del pendrive a un directorio privado,
2. compara la huella de la copia con las que autorizaste,
3. sólo la ejecuta si coincide. Si no:

```console
$ keypen list
❌ keypen: el programa del pendrive (/Volumes/LLAVE) no es el que autorizaste en este ordenador.
   Si alguien pudo manipular el pendrive, NO escribas tu contraseña.
   Si lo actualizaste tú, autorízalo con: sh '/Volumes/LLAVE/keypen' setup
```

Cuando actualices tú el keypen del pendrive, vuelve a ejecutar `sh /Volumes/LLAVE/keypen setup`
para autorizar la nueva versión. El hook de git usa el mismo lanzador.

---

## Archivos de credenciales (`client_secret.json` y similares)

Algunas librerías (Google, Firebase, certificados…) no piden una variable sino la **ruta a
un archivo**. keypen también los guarda cifrados:

```console
$ keypen add-file client_secret.json --shred
✅ client_secret.json guardado en `miapp`. Los procesos recibirán su ruta en $CLIENT_SECRET_PATH

$ keypen add-file cuenta-servicio.json --env GOOGLE_APPLICATION_CREDENTIALS --shred
$ keypen list miapp
API_KEY=•••••• (12 caracteres)
📄 client_secret.json → $CLIENT_SECRET_PATH (92 bytes)
📄 cuenta-servicio.json → $GOOGLE_APPLICATION_CREDENTIALS (2318 bytes)
```

El nombre de la variable sale del archivo (`client_secret.json` → `CLIENT_SECRET_PATH`) o
lo eliges con `--env`. Tu código sólo tiene que leer esa ruta:

```python
flow = InstalledAppFlow.from_client_secrets_file(os.environ["CLIENT_SECRET_PATH"], SCOPES)
```

**Qué pasa por debajo:** al usar el perfil, keypen escribe una copia en un directorio
privado (permisos `0600`, sólo tu usuario puede leerla) y pone su ruta en la variable. La
copia se sobrescribe con ceros y se borra cuando el proceso termina, al sacar el pendrive o
con `keypen-unload`. Si keypen muriera de golpe, el siguiente arranque limpia lo que quede.

> En Linux la copia vive en memoria (`$XDG_RUNTIME_DIR`). En macOS está en el disco mientras
> se usa (`$TMPDIR`), protegida por FileVault si lo tienes activado. Máximo 1 MiB por archivo.

---

## Navegador: tus sesiones de Chrome y Brave en el pendrive

`keypen browser` guarda un perfil completo de Chrome, Brave, Chromium o Edge cifrado en el
pendrive: sesiones iniciadas, cookies, historial, contraseñas guardadas, extensiones,
ajustes y caché. Tus cuentas (Gmail, AWS, GitHub…) sólo están abiertas con el pendrive
puesto.

```console
$ keypen browser trabajo
🆕 Perfil de navegador nuevo: `trabajo`. Inicia sesión en tus cuentas; se guardará cifrado al cerrar.
🌐 Brave con el perfil `trabajo`. Para guardar, ciérralo (Cmd+Q); si sacas el pendrive se cerrará sin guardar.
💾 Guardando el perfil `trabajo` en el pendrive…
✅ Perfil `trabajo` guardado (64.3 MB). Copia local borrada.

$ keypen browser trabajo -- https://mail.google.com     # abre una URL
$ keypen browser personal --browser chrome              # otro perfil, con Chrome
$ keypen list
🌐 personal  (Google Chrome, 41.0 MB)
🌐 trabajo  (Brave, 64.3 MB)
```

- **Al cerrar el navegador** (Cmd+Q en macOS): keypen vuelve a cifrar el perfil en el
  pendrive y borra la copia del ordenador.
- **Al sacar el pendrive**: el navegador se cierra en menos de un segundo y **no se guarda**
  lo hecho en esa sesión. El perfil del pendrive queda como estaba la última vez.
- **Al bloquear la pantalla, suspender o cumplirse `--max`**: el navegador se cierra y el
  perfil se guarda, porque el pendrive sigue ahí.

**WhatsApp Web** funciona igual, en un perfil propio:

```console
$ keypen browser whatsapp -- https://web.whatsapp.com
```

La primera vez escanea el código QR con el teléfono (WhatsApp → Dispositivos vinculados →
Vincular un dispositivo) y cierra el navegador para guardar. Desde entonces se abre con la
sesión iniciada, en cualquier ordenador. Los mensajes se sincronizan desde el teléfono, así
que sacar el pendrive no pierde nada. El teléfono tiene que conectarse al menos cada 14
días o WhatsApp desvincula el dispositivo. Si pierdes el pendrive, también puedes
desvincularlo desde el teléfono. El perfil crece con las fotos y audios que WhatsApp guarda
en caché. Esto no sirve para la app de escritorio de WhatsApp, sólo para WhatsApp Web.

Para borrar sesiones guardadas:

```console
$ keypen rm-browser trabajo
🗑  perfil de navegador `trabajo` eliminado del pendrive (sesiones, cookies e historial)
$ keypen rm-browser --todos
```

`rm-browser` borra primero la clave del perfil del vault y después sobrescribe y elimina el
archivo cifrado. No deja borrar un perfil que está abierto.

**Qué pasa por debajo:** cada perfil es un archivo `.keypen/browsers/<nombre>.kpb`, un
tar.gz del directorio del perfil cifrado por bloques de 1 MiB con XChaCha20-Poly1305. Su
clave aleatoria vive dentro del vault, así que se abre con la misma contraseña. El
navegador se lanza con `--user-data-dir` apuntando a una copia privada (`0700`), y con el
llavero del sistema desactivado: si no, cada ordenador guardaría en su llavero la clave de
las cookies y el perfil no funcionaría en otro equipo.

> El navegador escribe las cookies en el disco cada ~30 s. Si la sesión se cierra por
> bloqueo, suspensión o `--max`, puedes perder lo de los últimos segundos. Cerrar con Cmd+Q
> lo guarda todo.

---

## Tokens (JWT y similares): sólo en el pendrive

Un token puede vivir en cuatro sitios. keypen cubre los cuatro:

| Dónde lo usas | Cómo | Dónde existe |
|---|---|---|
| Tu código lo lee de una variable (`API_TOKEN`, `JWT_SECRET`…) | `keypen set API_TOKEN` | Sólo dentro de los procesos de `run`, `shell` o `keypen-load` |
| Una CLI lo guarda al hacer login (`gh`, `npm`, `vercel`, `firebase`…) | `keypen cli add ~/.config/gh/hosts.yml` | Sólo durante `keypen run` o `keypen shell`, como enlace |
| Una web lo guarda en cookies o localStorage | `keypen browser` | Dentro del perfil de navegador cifrado |
| Lo copias y pegas (Postman, curl, un panel) | `keypen copy API_TOKEN` | En el portapapeles, 30 s como máximo |

**Caducidad.** Si un valor es un JWT, keypen lee su `exp`. `keypen list` lo muestra, y
`run`, `shell`, `keypen-load` y `copy` avisan si caducó o caduca en menos de 24 h:

```console
$ keypen list demo
API_TOKEN=•••••• (183 caracteres, JWT, caduca el 2026-12-01 14:05)
$ keypen run -p demo -- npm test
⏳ keypen: API_TOKEN (JWT) caduca en 3 h (2026-12-01 14:05)
```

### Tokens de CLIs

Muchas CLIs guardan tu login en un archivo de tu home. `keypen cli add` lo mueve al
pendrive y lo borra del ordenador:

```console
$ keypen cli add ~/.config/gh/hosts.yml
✅ ~/.config/gh/hosts.yml guardado en el pendrive y borrado del ordenador.
   Esa CLI tendrá tu sesión iniciada sólo dentro de `keypen run` o `keypen shell`.

$ gh pr list                        # fuera de keypen: no hay sesión iniciada
$ keypen shell -p miapp             # dentro: gh funciona
🔐 keypen: tokens de CLI activos en esta sesión: ~/.config/gh/hosts.yml
$ gh pr list
```

Durante la sesión, `~/.config/gh/hosts.yml` es un **enlace** a una copia privada (`0600`).
Al terminar:

- si la CLI renovó el token, el cambio se guarda en el pendrive;
- si cerraste sesión en la CLI (borró el archivo), se borra también del pendrive;
- el enlace y la copia desaparecen. Si sacaste el pendrive, no se guarda nada.

Para dejar de guardarlo: `keypen cli rm ~/.config/gh/hosts.yml`. Archivos habituales:

| CLI | Archivo |
|---|---|
| GitHub (`gh`) | `~/.config/gh/hosts.yml` |
| npm | `~/.npmrc` |
| Vercel | `~/Library/Application Support/com.vercel.cli/auth.json` (macOS) |
| Firebase | `~/.config/configstore/firebase-tools.json` |
| Docker | `~/.docker/config.json` |
| Fly.io | `~/.fly/config.yml` |

> Algunas CLIs guardan el token en el **llavero del sistema** en lugar de un archivo:
> `gh` en macOS (vuelve a hacer login con `gh auth login --insecure-storage`) o Docker
> con `credsStore`. keypen sólo puede proteger tokens que estén en un archivo.

### Copiar y pegar

```console
$ keypen copy API_TOKEN -p demo
📋 API_TOKEN copiada al portapapeles. Se borrará en 30 s o al sacar el pendrive.
$ keypen copy API_TOKEN --segundos 10
```

Un proceso en segundo plano vacía el portapapeles al cumplirse el plazo o al sacar el
pendrive. Sólo guarda un hash del valor: si mientras tanto copiaste otra cosa, no la
toca. En macOS el valor se marca como oculto y temporal, para que los gestores de
portapapeles no lo guarden en su historial.

## Asistentes de IA (Claude Code, Codex…)

Un asistente de IA que ejecuta comandos en tu ordenador podría pedirle las claves a keypen y
leer la respuesta. keypen lo frena de tres formas:

- **La contraseña se pide en la terminal** (`/dev/tty`), y los comandos de un asistente no
  tienen una. Es la barrera principal: nunca escribas la contraseña del vault en un chat.
- **Los comandos que dejan las claves a la vista de quien los ejecuta se niegan si los
  lanzó un asistente**: `list --show`, `copy`, `env`, `run` y `shell`. keypen sube por su
  cadena de procesos padre buscando Claude Code, Codex, Gemini CLI, GitHub Copilot CLI,
  Cursor Agent, Aider, opencode o Goose (también como scripts de node o python), y mira la
  variable `CLAUDECODE`. Todo esto antes de pedir la contraseña.
- **Todo queda anotado** en el pendrive, en `.keypen/audit.log`, permitido o bloqueado. Lleva
  la hora, el comando, el perfil y los nombres de los procesos, nunca valores ni argumentos:

```console
$ keypen list tienda --show          # lanzado por Claude Code
keypen: bloqueado: a este keypen lo lanzó Claude Code (zsh ← claude ← zsh ← Warp).
   `keypen list --show` deja las credenciales a la vista de quien lo ejecuta, así que sólo
   funciona desde una terminal tuya, no desde un asistente de IA.
   Queda anotado en /Volumes/LLAVE/.keypen/audit.log

$ cat /Volumes/LLAVE/.keypen/audit.log
2026-12-01 10:22  BLOQUEADO  list --show  perfil tienda  IA: Claude Code  procesos: zsh ← claude ← zsh ← Warp
2026-12-01 10:30  permitido  copy  perfil tienda  procesos: zsh ← Warp
```

También al revés: `keypen run -- claude`, o escribir `claude` (en zsh) en una terminal con
`keypen-load` o `keypen shell`, muestra un aviso, porque el asistente podrá leer todas las
claves cargadas (con `printenv`, por ejemplo). Abre los asistentes en una terminal sin keypen.

Límites: un asistente que conozca tu contraseña y desvincule su proceso de su propio árbol
puede saltarse la comprobación, pero el registro lo delata (una terminal tuya siempre
termina en tu app de terminal, `… ← Warp`). Un asistente integrado en un editor (Cursor,
VS Code) ejecuta los comandos en la terminal del propio editor, así que no se distingue de
ti. El aviso de zsh todavía no existe en bash ni en PowerShell.

## Windows

El mismo pendrive funciona en Windows, desde **PowerShell** (5 o 7). Lleva un lanzador para
cada sistema: `keypen` para macOS y Linux, `keypen.cmd` para Windows. El vault es el mismo
archivo, así que tus perfiles valen en todos. Formatea el pendrive como exFAT.

```console
PS> E:\keypen.cmd setup
🔏 Programa del pendrive autorizado en este ordenador: E:\.keypen\bin\keypen-windows-x86_64.exe
✅ Integración instalada: C:\Users\ana\AppData\Roaming\keypen\keypen.ps1 (enlazada desde C:\Users\ana\Documents\WindowsPowerShell\profile.ps1)
```

(`E:` es la letra de tu pendrive.) `setup` añade keypen a tu perfil de PowerShell y
escribe el lanzador verificado (`%APPDATA%\keypen\launch.ps1`, que comprueba el SHA-256 con
`Get-FileHash`). Si avisa de que PowerShell no ejecuta scripts en este ordenador, permite
los tuyos con:

```powershell
Set-ExecutionPolicy -Scope CurrentUser RemoteSigned
```

Después abre una terminal nueva. Todo funciona como en macOS y Linux: `keypen run`,
`keypen shell` (PowerShell por defecto), `keypen-load` / `keypen-unload`, `keypen browser`,
`keypen cli`, `keypen copy`, `keypen scan` y el hook pre-commit de git (desde Git for
Windows). El `--` antes del programa es opcional: PowerShell lo quita al llamar a
funciones, y keypen funciona igual sin él.

```powershell
keypen run npm run dev
keypen-load -p tienda      # $env:STRIPE_KEY… hasta que saques el pendrive
```

Qué cambia por dentro:

| | macOS y Linux | Windows |
|---|---|---|
| Lanzador del pendrive | `keypen` (sh) | `keypen.cmd`: copia el `.exe` a `%LOCALAPPDATA%\keypen\cache` y lo ejecuta desde ahí |
| Cerrar los procesos | grupo de procesos: SIGTERM → 3 s → SIGKILL | Job Object: cierra sus ventanas → 3 s → `TerminateJobObject`. Ningún hijo puede salirse del Job |
| Avisar a la terminal | SIGUSR1 | no hay señales: antes de cada prompt la terminal comprueba que siguen el pendrive y el vigilante |
| Pantalla bloqueada | CoreGraphics / `loginctl` | `WTSQuerySessionInformation` |
| Suspensión | reloj de pared contra reloj monótono | `QueryUnbiasedInterruptTime` (no cuenta el tiempo suspendido) |
| Copias temporales | `$TMPDIR` / `$XDG_RUNTIME_DIR`, 0700/0600 | `%TEMP%\keypen-files`, dentro de tu carpeta de usuario |
| Tokens de CLIs | enlace a la copia de la sesión | la copia se escribe directamente en la ruta (los enlaces exigen permisos de administrador) y se borra al terminar |
| Navegador | sin llavero del sistema: el perfil viaja entero | las cookies van cifradas con tu usuario de Windows (DPAPI) |
| Portapapeles | oculto y temporal (macOS) | fuera del historial Win+V y de la sincronización en la nube |
| Memoria de keypen | sin volcados; Linux: `PR_SET_DUMPABLE 0` | sin cuadros de error; la ACL del proceso impide a otros programas de tu usuario leerla |
| Buscar el pendrive | `/Volumes`, `/media`, `/mnt`… | letras de unidad (sin A:, B:, unidades de red ni CD) |

Límites propios de Windows:

- Un programa de consola sin ventana no tiene un cierre suave como SIGTERM: se cierra de
  golpe a los 3 s.
- Un administrador del ordenador sí puede leer la memoria de keypen.
- Un perfil de navegador conserva tus sesiones sólo en el mismo usuario de Windows. Abierto
  en otro ordenador u otro usuario, las webs te piden iniciar sesión otra vez.
- Si una sesión termina de golpe (un apagón), la copia de un token de CLI puede quedarse en
  su ruta hasta el siguiente comando de keypen, que la borra si nadie la cambió.

---

## Referencia de comandos

| Comando | Qué hace |
|---|---|
| `keypen init [<montaje>]` | Crea un vault vacío en el pendrive |
| `keypen import <archivo.env> [-p perfil] [--replace] [--shred]` | Importa un `.env`. `--replace` vacía antes el perfil |
| `keypen set <VAR> [-p perfil]` | Guarda una variable (pide el valor o lo lee de una tubería) |
| `keypen unset <VAR> [-p perfil]` | Borra una variable |
| `keypen add-file <archivo> [-p perfil] [--env VAR] [--shred]` | Guarda un archivo de credenciales |
| `keypen rm-file <nombre> [-p perfil]` | Borra un archivo |
| `keypen list [perfil] [--show]` | Lista perfiles, o el contenido de uno (enmascarado salvo `--show`) |
| `keypen rm-profile <perfil>` | Borra un perfil entero |
| `keypen browser [nombre] [--browser brave\|chrome\|chromium\|edge] [--max 8h] [--no-lock] [-- URL…]` | Abre el navegador con un perfil guardado cifrado en el pendrive |
| `keypen rm-browser <nombre>` / `--todos` | Borra del pendrive un perfil de navegador (sesiones, cookies, historial) |
| `keypen cli add <archivo>` / `keypen cli rm <archivo>` | Guarda (o deja de guardar) en el pendrive el archivo de login de una CLI |
| `keypen copy <VAR> [-p perfil] [--segundos 30]` | Copia una variable al portapapeles y lo vacía después o al sacar el pendrive |
| `keypen run [-p perfil] [--max 8h] [--no-lock] -- <cmd>` | Lanza un comando con las credenciales |
| `keypen shell [-p perfil] [--max 8h] [--no-lock]` | Abre una shell con las credenciales |
| `keypen-load [-p perfil] [--max 8h] [--no-lock]` / `keypen-unload` | Carga o descarga las credenciales en la terminal actual |
| `keypen setup [zsh\|bash]` | Instala la integración con la shell y autoriza el programa del pendrive |
| `keypen passwd` | Cambia la contraseña del vault |
| `keypen status` | Muestra qué vault ha encontrado |
| `keypen scan [rutas…] [-p perfil] [--all-values]` | Busca tus credenciales reales en archivos y logs, sin mostrarlas |
| `keypen git-hook` | Instala un hook pre-commit que bloquea los commits con tus credenciales |

Los procesos lanzados reciben además `KEYPEN_ACTIVE=1` y `KEYPEN_PROFILE=<perfil>`, para
que tu app sepa que corre bajo keypen.

---

## Ejemplos: uno por comando

Cada ejemplo es una situación pequeña y realista. Omito la petición de contraseña
(`Contraseña de …:`) salvo donde importa.

### `init`: preparar un pendrive nuevo

Acabas de comprar un pendrive y quieres guardar tus claves en él.

```console
$ keypen init /Volumes/LLAVE
Nueva contraseña del vault:
Repite la contraseña:
✅ Vault creado en /Volumes/LLAVE/.keypen/vault.kp
```

keypen rechaza tu disco interno (`/` o `$HOME`): un vault ahí no sería una llave que se
pueda sacar. `--force` existe sólo para pruebas.

### `import`: mover un `.env` que ya tienes

Tu proyecto ya tiene un `.env`. Cárgalo en el perfil `tienda` y borra la copia en claro:

```console
$ cd ~/dev/tienda
$ keypen import .env --shred
✅ 4 variables importadas al perfil `tienda`
🗑  .env sobrescrito y eliminado
```

Por defecto, la importación fusiona. Usa `--replace` cuando el `.env` sea la nueva versión
buena y las claves viejas deban desaparecer.

### `set`: añadir o cambiar una clave

Stripe te dio una clave nueva. Escríbela sin que se vea en pantalla ni quede en el
historial de la shell:

```console
$ keypen set STRIPE_KEY -p tienda
Valor de STRIPE_KEY:
✅ STRIPE_KEY guardada en `tienda`
```

Desde un script, pásale el valor por una tubería: `pass show stripe | keypen set STRIPE_KEY -p tienda`.

### `unset`: quitar una clave

Dejaste de usar Mailgun:

```console
$ keypen unset MAILGUN_KEY -p tienda
✅ MAILGUN_KEY eliminada de `tienda`
```

### `add-file`: guardar un archivo de credenciales

Google te dio un `client_secret.json`. Guárdalo y borra el original:

```console
$ keypen add-file client_secret.json -p tienda --shred
✅ client_secret.json guardado en `tienda`. Los procesos recibirán su ruta en $CLIENT_SECRET_PATH
```

Tu app lee `os.environ["CLIENT_SECRET_PATH"]`. ¿Necesitas otro nombre de variable? Añade
`--env GOOGLE_APPLICATION_CREDENTIALS`.

### `rm-file`: quitar un archivo de credenciales

```console
$ keypen rm-file client_secret.json -p tienda
✅ client_secret.json eliminado de `tienda`
```

### `list`: ver qué hay guardado

```console
$ keypen list
blog  (2 variables)
tienda  (4 variables, 1 archivo(s))

$ keypen list tienda
API_KEY=•••••• (24 caracteres)
DB_PASSWORD=•••••• (16 caracteres)
📄 client_secret.json → $CLIENT_SECRET_PATH (412 bytes)
```

Los valores salen enmascarados. `--show` los muestra en claro, así que úsalo sólo cuando
nadie esté mirando tu pantalla.

### `rm-profile`: olvidar un proyecto entero

El proyecto `blog` está archivado:

```console
$ keypen rm-profile blog
✅ perfil `blog` eliminado
```

### `run`: lanzar una app con sus claves

```console
$ cd ~/dev/tienda
$ keypen run -- npm run dev
```

El perfil es `tienda` porque así se llama la carpeta. Desde cualquier otro sitio, indícalo:
`keypen run -p tienda -- npm run dev`. Saca el pendrive, bloquea la pantalla o suspende el
portátil, y la app se cierra. Si además quieres un límite fijo, añade `--max`:

```console
$ keypen run --max 2h -- npm run dev
```

### `shell`: una sesión de terminal con las claves

Quieres probar unas cuantas cosas a mano: una migración, un script, un `curl`.

```console
$ keypen shell -p tienda
🔑 Shell con el perfil `tienda`. Escribe `exit` para salir; si sacas el pendrive se cerrará.
$ npm run migrate
$ exit
🔒 Sesión de keypen cerrada.
```

### `keypen-load` / `keypen-unload`: las claves en tu terminal actual

Prefieres seguir en la terminal que ya tienes abierta, con su historial y su carpeta:

```console
$ keypen-load -p tienda
🔑 keypen: perfil 'tienda' cargado (5 variables)
$ python manage.py shell
$ keypen-unload
🔒 keypen: credenciales descargadas
```

### `env`: lo que usa `keypen-load` por dentro

`keypen-load` se apoya en `keypen env`, que imprime líneas `export …` para que la shell las
evalúe. Se niega a imprimir secretos directamente en tu pantalla:

```console
$ keypen env -p tienda
keypen: esto imprime las credenciales en claro. Úsalo con la función `keypen-load` (ver `keypen hook zsh`) o añade --force
```

### `setup`: conectar keypen con tu shell (una vez por ordenador)

```console
$ keypen setup
🔏 Programa del pendrive autorizado en este ordenador: /Volumes/LLAVE/.keypen/bin/keypen-macos
✅ Integración instalada: ~/.config/keypen/keypen.zsh (enlazada desde ~/.zshrc)
   Abre una terminal nueva y usa: keypen-load -p <perfil>
```

Vuelve a ejecutarlo después de actualizar el keypen del pendrive, para refrescar el hook y
autorizar la nueva versión.

### `hook`: la misma integración, a mano

Si gestionas tú tus dotfiles, añade esto a `~/.zshrc` en lugar de usar `setup`:

```sh
eval "$(keypen hook zsh)"     # o: keypen hook bash
```

### `passwd`: cambiar la contraseña del vault

Escribiste la contraseña delante de alguien:

```console
$ keypen passwd
Contraseña de /Volumes/LLAVE/.keypen/vault.kp:
Nueva contraseña:
Repite la contraseña:
✅ Contraseña cambiada
```

Todo el vault se vuelve a cifrar con una clave nueva. Las copias de seguridad de `vault.kp`
conservan la contraseña antigua.

### `status`: ¿qué pendrive está usando keypen?

```console
$ keypen status
Vault detectado: /Volumes/LLAVE/.keypen/vault.kp
```

Con dos pendrives de keypen conectados, te pide que elijas uno con `--vault`.

### `scan`: ¿se filtró una clave en algún archivo?

Tu app falló y volcó su configuración en un log. Comprueba si alguna de tus credenciales
reales acabó en el proyecto:

```console
$ keypen scan . -p tienda
⚠️  logs/app.log:3  DATABASE_URL (tienda)
⚠️  docs/setup.md:41  STRIPE_KEY (tienda)

2 coincidencia(s) en 2 archivo(s). Si alguna está en un archivo compartido o versionado, rota esa credencial.
```

keypen busca los valores exactos de tu vault, así que no adivina. Además ignora la
configuración normal, como `NODE_ENV=production` o `PORT=3000`, que sólo daría falsas
alarmas. Usa `--all-values` para buscarla también. Si ya tienes un perfil cargado en la
terminal (`keypen-load` o `keypen shell`), usa ése y no pide la contraseña.

### `git-hook`: no vuelvas a commitear una clave

Instala el hook una vez en cada repositorio:

```console
$ keypen git-hook
✅ Hook instalado en .git/hooks/pre-commit
```

A partir de ahí se revisa cada commit:

```console
$ git commit -m "añadir config"
⚠️  config.py:1  API_TOKEN (tienda)

❌ keypen: commit bloqueado, contiene credenciales. Quítalas del archivo (o, si es un falso positivo: git commit --no-verify)
```

Si el pendrive no está conectado, el hook avisa y deja pasar el commit en lugar de
bloquear tu trabajo.

---

## Preguntas frecuentes

**¿Cómo uso mis credenciales en distintos ordenadores?** Conecta el pendrive en el otro
ordenador. Todo lo que keypen necesita viaja con él: el vault y el programa para macOS y
Linux. Sin instalar nada, `sh /Volumes/LLAVE/keypen run -- npm run dev` ya funciona. Para
`keypen-load` y el comando corto `keypen …`, ejecuta `sh /Volumes/LLAVE/keypen setup` una
vez en ese ordenador. Sólo escribe el hook de la shell y la huella del programa, nunca un
secreto. Ejecuta `setup` sólo cuando estés seguro de que nadie manipuló el pendrive: es el
momento en que el ordenador aprende en qué programa confiar. El vault no se
copia nunca al ordenador, así que al sacar el pendrive no queda nada. Windows no está
soportado.

**¿Y si pierdo el pendrive?** El vault está cifrado: sin la contraseña no se puede leer.
Aun así, cambia las credenciales más sensibles.

**¿Y si olvido la contraseña?** No hay forma de recuperarla. Por eso conviene tener una copia.

**¿Cómo hago una copia de seguridad?** Copia `.keypen/vault.kp` a un segundo pendrive.
Sigue cifrado con la misma contraseña. Las copias no se sincronizan: una clave que añadas
después sólo existe en el pendrive donde la añadiste, así que vuelve a copiar el archivo
después de hacer cambios.

**Tengo varios pendrives con keypen conectados.** Elige uno con `--vault /Volumes/LLAVE` o
con la variable `KEYPEN_VAULT`.

**¿Por qué el lanzador copia el programa fuera del pendrive?** Si keypen corriera desde el
pendrive, al sacarlo el sistema lo mataría antes de que pudiera cerrar tus procesos. Además,
Linux suele montar los pendrives FAT/exFAT sin permiso de ejecución. Sólo se copia el
*programa*, nunca el vault.

**keypen dice que el programa del pendrive no es el que autoricé.** Si acabas de
actualizar el keypen del pendrive, ejecuta `sh /Volumes/LLAVE/keypen setup` para autorizar
la nueva versión. Si no lo actualizaste, alguien pudo modificarlo: no escribas tu contraseña
y vuelve a preparar el pendrive desde este repositorio.

**Se me cerró la sesión mientras comía.** Es el bloqueo automático (pantalla bloqueada o
portátil suspendido). Vuelve a cargar el perfil, o usa `--no-lock` si de verdad necesitas
que el proceso siga en marcha.

**¿Puede otro pendrive llamado igual hacerse pasar por el mío?** No. Al abrir el vault,
keypen anota el dispositivo físico. Si el archivo reaparece en otro dispositivo, cuenta como
pendrive retirado.

---

## Cómo funciona por dentro

- **Cifrado**: Argon2id (64 MiB, 3 iteraciones) deriva la clave de tu contraseña, y los
  datos se cifran con XChaCha20-Poly1305. La cabecera del archivo también va autenticada,
  así que cualquier manipulación, incluida la de los parámetros del cifrado, se detecta.
- **Escritura segura**: cada guardado usa un nonce nuevo y se escribe de forma atómica
  (archivo temporal → fsync → rename), así que un corte de luz no corrompe el vault.
- **Detección**: busca `.keypen/vault.kp` en `/Volumes/*` (macOS) y en `/media`,
  `/run/media/$USER` y `/mnt` (Linux).
- **Vigilancia**: `run` y `shell` comprueban el vault cada 300 ms. Si desaparece, envían
  SIGTERM a **todo el grupo de procesos** (hijos y nietos incluidos), esperan 3 s y rematan
  con SIGKILL. Cuando el proceso principal termina, también limpian los descendientes que
  queden.
- **Marca de sesión**: cada proceso que lanza keypen lleva `KEYPEN_SESSION=<token aleatorio>`
  en su entorno. Un proceso puede salirse del grupo (`setsid`, `nohup`, demonios, trabajos en
  segundo plano de la shell, tmux), pero conserva su entorno. Así que, al terminar la sesión,
  keypen revisa **todos los procesos de tu usuario** y cierra los que llevan la marca.
- **Búsqueda por valor**: al sacar el pendrive, keypen también cierra procesos y
  **contenedores Docker** cuyo entorno contenga alguna de tus credenciales, aunque no lleven
  la marca. Compara hashes BLAKE2s con clave en vez de guardar los valores en memoria, y
  sólo cuenta lo que arrancó después de la sesión, así que nunca toca un proceso anterior
  que no tenga nada que ver. Sólo cuentan los valores que parecen secretos, de modo que
  `NODE_ENV=production` nunca coincide.
- **Proceso protegido**: keypen desactiva los volcados de memoria, así que un fallo no
  puede escribir tu contraseña en el disco. En Linux, además, se marca como no
  inspeccionable, de modo que otros procesos de tu usuario no pueden leer su memoria
  (macOS ya lo impide salvo con el modo desarrollador activado).
- **Contraseñas robustas**: las contraseñas nuevas pasan por
  [zxcvbn](https://github.com/dropbox/zxcvbn), con una lista extra de palabras habituales en
  español, y deben sacar la nota máxima. Quien copie `vault.kp` puede probar contraseñas en
  su ordenador sin límite: Argon2 lo frena, pero sólo una contraseña robusta lo detiene.
- **Programa verificado**: ver [más arriba](#programa-verificado).
- **Bloqueo automático**: el vigilante compara el reloj de pared con el monótono (que se
  detiene mientras el equipo duerme) y pregunta cada 2 s al sistema si la pantalla está
  bloqueada.

## Límites (importante)

- Si una app escribe las credenciales en algún sitio (logs, archivos, otro ordenador por la
  red), keypen no puede borrarlas de ahí. Sí puede ayudarte a encontrarlas con `keypen scan`.
- En macOS, los programas del propio sistema (`/bin/sleep`, `/bin/zsh`, `perl`…) ocultan su
  entorno, así que si uno de ellos se sale del grupo de procesos, la marca no lo encuentra.
  Tus apps (`node`, `python` de Homebrew, cualquier programa compilado) no están afectadas.
  En Linux no existe esa restricción.
- Un contenedor Docker sólo se encuentra si recibió las credenciales como variables de
  entorno (`-e` o `env_file`). Si se metieron en la imagen al construirla, keypen no puede
  saberlo.
- La contraseña es lo único que protege el vault si pierdes el pendrive. keypen obliga a
  que sea robusta, pero todavía no hay un segundo factor (como una YubiKey).
- La verificación del programa empieza con `keypen setup`. La primera vez que usas el
  pendrive en un ordenador todavía no hay nada autorizado, así que `sh /Volumes/LLAVE/keypen`
  ejecuta lo que haya en el pendrive. Haz el `setup` en tus ordenadores cuando estés seguro de
  que el pendrive es el tuyo.
- Detectar el bloqueo de pantalla requiere una sesión gráfica: en macOS, tu escritorio; en
  Linux, systemd-logind. Por SSH sólo se aplican la detección de suspensión y `--max`.
- El cierre por bloqueo o suspensión ocurre cuando el equipo vuelve a despertar: mientras
  duerme, las credenciales siguen en memoria (y en el archivo de hibernación, si lo hay).
- `--shred` sobrescribe el archivo antes de borrarlo, pero en SSD/APFS no garantiza que sea
  irrecuperable. Si un `.env` pasó mucho tiempo en el disco, cambia esas credenciales.
- Actualiza a la vez el keypen del pendrive y el instalado en el ordenador: una versión
  antigua que guarde el vault descarta los archivos añadidos con `add-file`.
- Mientras el navegador está abierto, su perfil descifrado está en el disco del ordenador
  (`$TMPDIR` en macOS, protegido por FileVault si lo tienes activado). Se borra al cerrar.
  Lo que descargues va a tu carpeta de Descargas normal y no se borra; macOS además anota
  la URL de cada descarga.
- Tras un cierre brusco (apagón, keypen matado con `kill -9`) la copia descifrada queda en
  la carpeta temporal hasta el siguiente comando de keypen, que la borra. Si keypen murió
  con el navegador abierto, el navegador sigue abierto **sin vigilancia** (sacar el
  pendrive no lo cierra y sus cambios no se guardan): keypen lo avisa y borra la copia
  cuando lo cierres.
- `keypen set` pide el valor sin eco. Si lo pasas por tubería (`echo valor | keypen set X`),
  queda en el historial de la shell.
- La memoria puede ir al swap: en macOS va cifrado; en Linux normalmente no, salvo que uses
  LUKS o swap cifrado.
- Mientras dura una sesión, la CLI puede copiar su token a otro sitio (un log, una caché):
  keypen sólo controla el archivo que guardaste con `cli add`.
- El portapapeles puede llegar a otros dispositivos con el portapapeles universal de Apple
  (Handoff) durante los segundos que está copiado.

## Desarrollo

```sh
cargo build                            # compilar
cargo test                             # tests unitarios
cargo audit                            # vulnerabilidades conocidas en dependencias (cargo install cargo-audit)
cargo install --path .                 # instalar en el ordenador
scripts/build-usb.sh [/Volumes/LLAVE]  # binarios para el pendrive (macOS; Linux + Windows vía Docker)
```

Para probar sin un pendrive real: `keypen init <carpeta> --force` y después
`--vault <carpeta>` (o `KEYPEN_VAULT=<carpeta>`).

## Licencia

[MIT](LICENSE)
