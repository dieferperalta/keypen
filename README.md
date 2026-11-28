# keypen 🔑

**Your USB stick is the key to your credentials.** API keys, database passwords and files
like `client_secret.json` live encrypted on a USB stick. While it's plugged in, your
programs use them as usual. Pull it out, and those programs shut down and the credentials
are gone from the computer.

```text
   🔌 stick plugged in                         ⏏️  stick removed
 ┌──────────────────────┐                   ┌──────────────────────┐
 │ vault.kp (encrypted) │                   │                      │
 └──────────┬───────────┘                   │  keypen notices it   │
            │ password                      │  in under a second   │
            ▼                               └──────────┬───────────┘
   keypen decrypts in memory                           ▼
            │                               SIGTERM → 3 s → SIGKILL
            ▼                                          │
   npm run dev  ← API_KEY, DB_PASSWORD…                ▼
   (only this process and its children)     the credentials no longer
                                            exist in any process
```

> keypen's command-line messages are in Spanish. · [Leer en español](README.es.md)

---

## What problem does it solve?

The usual setup is a `.env` file in every project:

```sh
~/dev/myapp/.env      API_KEY=sk_live_...   ← plaintext, on disk, forever
```

Any program running as your user can read that file. It also ends up in backups, gets
committed to git by mistake, or stays on the disk of a stolen laptop.

With keypen:

| Without keypen | With keypen |
|---|---|
| Plaintext `.env` on disk | Encrypted on the stick (Argon2id + XChaCha20-Poly1305) |
| Credentials are always available | They only exist while the stick is plugged in |
| Any process can read the file | Only the processes you launch with keypen get them |
| A stolen laptop means stolen keys | Without the stick and the password there's nothing |

---

## Three ideas to understand it

1. **Vault**: the encrypted file `<stick>/.keypen/vault.kp`, opened with your password.
2. **Profile**: a named group of credentials, usually one per project. If you don't pass
   `-p <profile>`, keypen uses **the name of the current folder**, so
   `cd ~/dev/myapp && keypen run -- …` uses the `myapp` profile.
3. **A process's environment**: every program has its own environment variables. keypen
   puts the credentials only into the environment of the processes it launches, never into
   a file or your whole session.

---

## Tutorial: from `.env` to USB stick in 5 minutes

> Before you start, format the stick as **exFAT** if you want to use it on more than one
> system (macOS, Linux, Windows). The examples call it `KEY`.

### 1. Install keypen on the stick

From this repository (you need Rust and, for the Linux and Windows binaries, Docker):

```sh
scripts/build-usb.sh /Volumes/KEY
```

The stick ends up like this:

```text
KEY/
├── keypen                       ← launcher for macOS and Linux: picks the binary
├── keypen.cmd                   ← launcher for Windows
└── .keypen/
    ├── bin/keypen-macos         (Apple Silicon + Intel)
    ├── bin/keypen-linux-x86_64  (static)
    ├── bin/keypen-linux-aarch64 (static)
    ├── bin/keypen-windows-x86_64.exe
    └── vault.kp                 ← your encrypted credentials (created in step 2)
```

From then on, on any Mac or Linux machine, `sh /Volumes/KEY/keypen <command>` is all you
need, with nothing to install. Prefer having it installed on the computer? Run
`cargo install --path .`.

### 2. Create the vault

```console
$ sh /Volumes/KEY/keypen init
Nueva contraseña del vault:          (new vault password)
Repite la contraseña:                (repeat it)
✅ Vault creado en /Volumes/KEY/.keypen/vault.kp
```

The password must be at least 10 characters long and hard to guess: keypen rejects
dictionary words, names, dates and keyboard patterns (in English and Spanish). A phrase of
4 or 5 random words works well. **It cannot be recovered**: if you forget it, the vault is
unreadable.

### 3. Hook keypen into your shell (once per computer)

```console
$ sh /Volumes/KEY/keypen setup
🔏 Programa del pendrive autorizado en este ordenador: /Volumes/KEY/.keypen/bin/keypen-macos
✅ Integración instalada: ~/.config/keypen/keypen.zsh (enlazada desde ~/.zshrc)
```

This stores no secrets on the computer. It does two things:

- It defines a `keypen` function in zsh or bash (which uses the keypen on the plugged-in
  stick) plus the `keypen-load` and `keypen-unload` commands. Open a new terminal for it to
  take effect.
- It **authorizes the program on the stick**: it records its SHA-256 fingerprint on this
  computer. From then on, if someone tampers with the program on your stick (to steal your
  password, for example), keypen refuses to run it. See [Verified program](#verified-program).

### 4. Move your `.env` onto the stick

```console
$ cd ~/dev/myapp
$ keypen import .env --shred
Contraseña de /Volumes/KEY/.keypen/vault.kp:
✅ 3 variables importadas al perfil `myapp`
🗑  .env sobrescrito y eliminado
```

`--shred` overwrites the `.env` with zeros and deletes it. To add a single key:

```console
$ keypen set STRIPE_KEY
Contraseña de /Volumes/KEY/.keypen/vault.kp:
Valor de STRIPE_KEY:            ← what you type isn't shown
✅ STRIPE_KEY guardada en `myapp`
```

### 5. Use your credentials

```console
$ keypen run -- npm run dev
Contraseña de /Volumes/KEY/.keypen/vault.kp:
> myapp@1.0.0 dev
Server listening on http://localhost:3000
```

Now **pull out the stick**:

```console
🔒 keypen: pendrive retirado. Terminando procesos y descartando credenciales…
```

The server shuts down along with all its child processes, and the credentials go with it.

---

## Three ways to use your credentials

A program can't change the variables of the shell that launched it, so keypen offers three
options:

| Command | Use it to | Where the credentials live | When the stick is removed |
|---|---|---|---|
| `keypen run -- <cmd>` | Launch one specific app | Only in that process and its children | The whole process group is shut down |
| `keypen shell` | Work for a while with several tools | In a new shell and whatever you launch from it | That shell closes and you're back in yours |
| `keypen-load` | Have them in **your** current terminal | Exported in this terminal | Processes started after the load are shut down and the terminal runs `unset` |

### `keypen-load`, step by step

```console
$ keypen-load -p myapp
🔑 keypen: perfil 'myapp' cargado (3 variables)
$ echo $API_KEY
ak_7f3c9e21b0
$ npm run dev &          ← inherits the credentials
$ keypen-unload          ← to unload them manually
🔒 keypen: credenciales descargadas
```

While they're loaded, a background watcher (`keypen watch`) keeps checking the stick. If you
pull it out:

1. It shuts down the processes you started **after** `keypen-load`. Processes that were
   already running before, like an editor, are left alone, since they never had the
   credentials.
2. It signals the shell, which runs `unset` on every variable in the profile.

If that signal doesn't arrive, the shell checks anyway before showing the next prompt.

---

## Automatic lock: when you walk away

Pulling the stick out isn't the only way a session ends. With `run`, `shell` and
`keypen-load`, keypen also closes the session when:

| Event | What keypen sees | Turn it off |
|---|---|---|
| You lock the screen | macOS: the session reports a locked screen. Linux: `loginctl` (`LockedHint`) | `--no-lock` |
| The computer sleeps | The wall clock jumped ahead while the monotonic clock stood still | `--no-lock` |
| The time limit runs out | `--max 8h` (or `90m`, `1h30m`, `2d`) has passed | don't pass `--max` |

```console
$ keypen run --max 8h -- npm run dev
…
🔒 keypen: se cumplió el tiempo máximo de la sesión (--max). Terminando procesos y descartando credenciales…
```

It's on by default because the most common way a session leaks is a laptop left
unlocked or asleep with the stick still in. You can set your preferences once in your
shell config: `export KEYPEN_MAX=8h` or `export KEYPEN_NO_LOCK=1`.

---

## Verified program

The stick carries the keypen program, and that's a weak spot: someone who has your stick
for a few minutes could replace the program with one that records your password the next
time you type it.

To prevent that, `keypen setup` records the program's **SHA-256 fingerprint** on your
computer (`~/.config/keypen/trusted`) and installs a small launcher there
(`~/.config/keypen/launch`). Every time you run `keypen`, the launcher:

1. copies the program off the stick into a private directory,
2. checks the copy's fingerprint against the ones you authorized,
3. runs it only if it matches. Otherwise:

```console
$ keypen list
❌ keypen: el programa del pendrive (/Volumes/KEY) no es el que autorizaste en este ordenador.
   Si alguien pudo manipular el pendrive, NO escribas tu contraseña.
   Si lo actualizaste tú, autorízalo con: sh '/Volumes/KEY/keypen' setup
```

After you update keypen on the stick yourself, run `sh /Volumes/KEY/keypen setup` again to
authorize the new version. The git hook uses the same launcher.

---

## Credential files (`client_secret.json` and the like)

Some libraries (Google, Firebase, certificates…) don't want a variable but the **path to a
file**. keypen stores those encrypted too:

```console
$ keypen add-file client_secret.json --shred
✅ client_secret.json guardado en `myapp`. Los procesos recibirán su ruta en $CLIENT_SECRET_PATH

$ keypen add-file service-account.json --env GOOGLE_APPLICATION_CREDENTIALS --shred
$ keypen list myapp
API_KEY=•••••• (12 caracteres)
📄 client_secret.json → $CLIENT_SECRET_PATH (92 bytes)
📄 service-account.json → $GOOGLE_APPLICATION_CREDENTIALS (2318 bytes)
```

The variable name comes from the file name (`client_secret.json` → `CLIENT_SECRET_PATH`),
or you choose it with `--env`. Your code only has to read that path:

```python
flow = InstalledAppFlow.from_client_secrets_file(os.environ["CLIENT_SECRET_PATH"], SCOPES)
```

**What happens under the hood:** when you use the profile, keypen writes a copy into a
private directory (mode `0600`, readable only by your user) and puts its path in the
variable. The copy is overwritten with zeros and deleted when the process exits, when the
stick is removed, or on `keypen-unload`. If keypen is ever killed abruptly, the next run
cleans up whatever was left behind.

> On Linux the copy lives in memory (`$XDG_RUNTIME_DIR`). On macOS it sits on disk while in
> use (`$TMPDIR`), protected by FileVault if you have it turned on. Maximum 1 MiB per file.

---

## Browser: your Chrome and Brave sessions on the stick

`keypen browser` stores a whole Chrome, Brave, Chromium or Edge profile encrypted on the
stick: logged-in sessions, cookies, history, saved passwords, extensions, settings and
cache. Your accounts (Gmail, AWS, GitHub…) are only signed in while the stick is plugged
in.

```console
$ keypen browser trabajo
🆕 Perfil de navegador nuevo: `trabajo`. Inicia sesión en tus cuentas; se guardará cifrado al cerrar.
🌐 Brave con el perfil `trabajo`. Para guardar, ciérralo (Cmd+Q); si sacas el pendrive se cerrará sin guardar.
💾 Guardando el perfil `trabajo` en el pendrive…
✅ Perfil `trabajo` guardado (64.3 MB). Copia local borrada.

$ keypen browser trabajo -- https://mail.google.com     # open a URL
$ keypen browser personal --browser chrome              # another profile, in Chrome
$ keypen list
🌐 personal  (Google Chrome, 41.0 MB)
🌐 trabajo  (Brave, 64.3 MB)
```

- **When you quit the browser** (Cmd+Q on macOS): keypen re-encrypts the profile onto the
  stick and deletes the copy on the computer.
- **When you pull the stick**: the browser closes in under a second and that session's
  changes are **not saved**. The profile on the stick stays as it was last time.
- **When the screen locks, the laptop sleeps or `--max` runs out**: the browser closes and
  the profile is saved, because the stick is still there.

**WhatsApp Web** works the same way, in a profile of its own:

```console
$ keypen browser whatsapp -- https://web.whatsapp.com
```

The first time, scan the QR code with your phone (WhatsApp → Linked devices → Link a
device) and quit the browser to save. After that it opens already signed in, on any
computer. Messages are synced from the phone, so pulling the stick loses nothing. Your phone
must go online at least every 14 days, or WhatsApp unlinks the device. If you lose the
stick, you can also unlink it from the phone. The profile grows with the photos and audio
cached by WhatsApp. This doesn't cover the WhatsApp desktop app, only WhatsApp Web.

To delete saved sessions:

```console
$ keypen rm-browser trabajo
🗑  perfil de navegador `trabajo` eliminado del pendrive (sesiones, cookies e historial)
$ keypen rm-browser --todos
```

`rm-browser` first removes the profile's key from the vault, then overwrites and deletes
the encrypted file. It refuses to delete a profile that is open.

**What happens underneath:** each profile is a file `.keypen/browsers/<name>.kpb`, a tar.gz
of the profile directory encrypted in 1 MiB chunks with XChaCha20-Poly1305. Its random key
lives inside the vault, so the same password opens it. The browser is started with
`--user-data-dir` pointing at a private copy (`0700`), and with the system keychain turned
off: otherwise each computer would keep the cookie encryption key in its keychain and the
profile wouldn't work on another machine.

> The browser writes cookies to disk every ~30 s. If the session closes because of a lock,
> sleep or `--max`, you may lose the last few seconds. Quitting with Cmd+Q saves everything.

---

## Tokens (JWTs and the like): only on the stick

A token can live in four places. keypen covers all four:

| Where you use it | How | Where it exists |
|---|---|---|
| Your code reads it from a variable (`API_TOKEN`, `JWT_SECRET`…) | `keypen set API_TOKEN` | Only inside `run`, `shell` or `keypen-load` processes |
| A CLI stores it when you log in (`gh`, `npm`, `vercel`, `firebase`…) | `keypen cli add ~/.config/gh/hosts.yml` | Only during `keypen run` or `keypen shell`, as a link |
| A website keeps it in cookies or localStorage | `keypen browser` | Inside the encrypted browser profile |
| You copy and paste it (Postman, curl, a dashboard) | `keypen copy API_TOKEN` | In the clipboard, for 30 s at most |

**Expiry.** If a value is a JWT, keypen reads its `exp`. `keypen list` shows it, and
`run`, `shell`, `keypen-load` and `copy` warn you when it has expired or expires within
24 h:

```console
$ keypen list demo
API_TOKEN=•••••• (183 caracteres, JWT, caduca el 2026-12-01 14:05)
$ keypen run -p demo -- npm test
⏳ keypen: API_TOKEN (JWT) caduca en 3 h (2026-12-01 14:05)
```

### CLI tokens

Many CLIs keep your login in a file in your home directory. `keypen cli add` moves it
onto the stick and deletes it from the computer:

```console
$ keypen cli add ~/.config/gh/hosts.yml
✅ ~/.config/gh/hosts.yml guardado en el pendrive y borrado del ordenador.
   Esa CLI tendrá tu sesión iniciada sólo dentro de `keypen run` o `keypen shell`.

$ gh pr list                        # outside keypen: not logged in
$ keypen shell -p myapp             # inside: gh works
🔐 keypen: tokens de CLI activos en esta sesión: ~/.config/gh/hosts.yml
$ gh pr list
```

During the session, `~/.config/gh/hosts.yml` is a **link** to a private copy (`0600`).
When the session ends:

- if the CLI renewed the token, the change is saved onto the stick;
- if you logged out of the CLI (it deleted the file), it is deleted from the stick too;
- the link and the copy disappear. If you pulled the stick, nothing is saved.

To stop storing it: `keypen cli rm ~/.config/gh/hosts.yml`. Common files:

| CLI | File |
|---|---|
| GitHub (`gh`) | `~/.config/gh/hosts.yml` |
| npm | `~/.npmrc` |
| Vercel | `~/Library/Application Support/com.vercel.cli/auth.json` (macOS) |
| Firebase | `~/.config/configstore/firebase-tools.json` |
| Docker | `~/.docker/config.json` |
| Fly.io | `~/.fly/config.yml` |

> Some CLIs keep the token in the **system keychain** instead of a file: `gh` on macOS
> (log in again with `gh auth login --insecure-storage`) or Docker with `credsStore`.
> keypen can only protect tokens that live in a file.

### Copy and paste

```console
$ keypen copy API_TOKEN -p demo
📋 API_TOKEN copiada al portapapeles. Se borrará en 30 s o al sacar el pendrive.
$ keypen copy API_TOKEN --segundos 10
```

A background process empties the clipboard when the time is up or when you pull the
stick. It only keeps a hash of the value: if you copied something else in the meantime,
it leaves it alone. On macOS the value is marked as concealed and transient, so
clipboard managers don't keep it in their history.

## AI assistants (Claude Code, Codex…)

An AI assistant that runs commands on your computer could ask keypen for your keys and
read the answer. keypen stops that in three ways:

- **The password is asked on the terminal** (`/dev/tty`), and an assistant's commands have
  none. This is the main barrier: never type the vault password into a chat.
- **Commands that put keys in front of whoever runs them refuse to work when an assistant
  launched them**: `list --show`, `copy`, `env`, `run` and `shell`. keypen walks up its
  chain of parent processes looking for Claude Code, Codex, Gemini CLI, GitHub Copilot CLI,
  Cursor Agent, Aider, opencode or Goose (also as node/python scripts), and checks the
  `CLAUDECODE` variable. This happens before the password is asked.
- **Everything is logged** on the stick, in `.keypen/audit.log`, allowed or blocked. It
  holds the time, command, profile and process names, never values or arguments:

```console
$ keypen list tienda --show          # run by Claude Code
keypen: bloqueado: a este keypen lo lanzó Claude Code (zsh ← claude ← zsh ← Warp).
   `keypen list --show` deja las credenciales a la vista de quien lo ejecuta, así que sólo
   funciona desde una terminal tuya, no desde un asistente de IA.
   Queda anotado en /Volumes/LLAVE/.keypen/audit.log

$ cat /Volumes/LLAVE/.keypen/audit.log
2026-12-01 10:22  BLOQUEADO  list --show  perfil tienda  IA: Claude Code  procesos: zsh ← claude ← zsh ← Warp
2026-12-01 10:30  permitido  copy  perfil tienda  procesos: zsh ← Warp
```

The other way round is also covered: `keypen run -- claude`, or typing `claude` (zsh) in a
terminal with `keypen-load` or `keypen shell`, prints a warning, because the assistant will
be able to read every loaded key (with `printenv`, for instance). Open assistants in a
terminal without keypen.

Limits: an assistant that knows your password and detaches its process from its own tree
can get past the check, but the log shows it (a real terminal always ends in your terminal
app, `… ← Warp`). An assistant built into an editor (Cursor, VS Code) runs commands in the
editor's own terminal, so it can't be told apart from you. The zsh warning doesn't exist in
bash or PowerShell yet.

## Windows

The same stick works on Windows, from **PowerShell** (5 or 7). It carries one launcher per
system: `keypen` for macOS and Linux, `keypen.cmd` for Windows. The vault is the same file,
so your profiles work everywhere. Format the stick as exFAT.

```console
PS> E:\keypen.cmd setup
🔏 Programa del pendrive autorizado en este ordenador: E:\.keypen\bin\keypen-windows-x86_64.exe
✅ Integración instalada: C:\Users\ana\AppData\Roaming\keypen\keypen.ps1 (enlazada desde C:\Users\ana\Documents\WindowsPowerShell\profile.ps1)
```

(`E:` is your stick's drive letter.) `setup` adds keypen to your PowerShell profile and
writes the verified launcher (`%APPDATA%\keypen\launch.ps1`, which checks the SHA-256 with
`Get-FileHash`). If it warns that PowerShell doesn't run scripts on this computer, allow
your own with:

```powershell
Set-ExecutionPolicy -Scope CurrentUser RemoteSigned
```

Then open a new terminal. Everything works as on macOS and Linux: `keypen run`,
`keypen shell` (PowerShell by default), `keypen-load` / `keypen-unload`, `keypen browser`,
`keypen cli`, `keypen copy`, `keypen scan` and the git pre-commit hook (from Git for
Windows). The `--` before the program is optional: PowerShell strips it when calling
functions, and keypen works the same without it.

```powershell
keypen run npm run dev
keypen-load -p shop        # $env:STRIPE_KEY… until you pull the stick
```

What changes under the hood:

| | macOS and Linux | Windows |
|---|---|---|
| Stick launcher | `keypen` (sh) | `keypen.cmd`: copies the `.exe` to `%LOCALAPPDATA%\keypen\cache` and runs it from there |
| Shutting processes down | process group: SIGTERM → 3 s → SIGKILL | Job Object: closes their windows → 3 s → `TerminateJobObject`. No child can leave the Job |
| Telling the shell | SIGUSR1 | no signals: before each prompt the shell checks that the stick and the watcher are still there |
| Screen lock | CoreGraphics / `loginctl` | `WTSQuerySessionInformation` |
| Sleep | wall clock vs. monotonic clock | `QueryUnbiasedInterruptTime` (doesn't count time asleep) |
| Temporary copies | `$TMPDIR` / `$XDG_RUNTIME_DIR`, 0700/0600 | `%TEMP%\keypen-files`, inside your user folder |
| CLI tokens | symlink to the session's copy | the copy is written straight to the path (symlinks need admin rights) and removed at the end |
| Browser | no system keychain: the profile travels whole | cookies are encrypted with your Windows user (DPAPI) |
| Clipboard | concealed and transient (macOS) | excluded from the Win+V history and cloud sync |
| keypen's own memory | no core dumps; Linux: `PR_SET_DUMPABLE 0` | no error dialogs; the process ACL stops other programs of your user from reading it |
| Finding the stick | `/Volumes`, `/media`, `/mnt`… | drive letters (skipping A:, B:, network drives and CDs) |

Windows-specific limits:

- A console program without a window has no gentle shutdown like SIGTERM: it is killed
  outright after 3 s.
- An administrator of the computer can still read keypen's memory.
- A browser profile keeps your logins only under the same Windows user. Opened on another
  computer or user, the websites ask you to sign in again.
- If a session ends abruptly (power loss), a CLI token copy may stay at its path until the
  next keypen command, which deletes it if nobody changed it.

---

## Command reference

| Command | What it does |
|---|---|
| `keypen init [<mount>]` | Creates an empty vault on the stick |
| `keypen import <file.env> [-p profile] [--replace] [--shred]` | Imports a `.env`. `--replace` empties the profile first |
| `keypen set <VAR> [-p profile]` | Stores a variable (prompts for the value or reads it from a pipe) |
| `keypen unset <VAR> [-p profile]` | Deletes a variable |
| `keypen add-file <file> [-p profile] [--env VAR] [--shred]` | Stores a credential file |
| `keypen rm-file <name> [-p profile]` | Deletes a file |
| `keypen list [profile] [--show]` | Lists profiles, or the contents of one (masked unless `--show`) |
| `keypen rm-profile <profile>` | Deletes a whole profile |
| `keypen browser [name] [--browser brave\|chrome\|chromium\|edge] [--max 8h] [--no-lock] [-- URL…]` | Opens the browser with a profile stored encrypted on the stick |
| `keypen rm-browser <name>` / `--todos` | Deletes a browser profile from the stick (sessions, cookies, history) |
| `keypen cli add <file>` / `keypen cli rm <file>` | Stores (or stops storing) a CLI's login file on the stick |
| `keypen copy <VAR> [-p profile] [--segundos 30]` | Copies a variable to the clipboard and empties it later or when the stick is pulled |
| `keypen run [-p profile] [--max 8h] [--no-lock] -- <cmd>` | Runs a command with the credentials |
| `keypen shell [-p profile] [--max 8h] [--no-lock]` | Opens a shell with the credentials |
| `keypen-load [-p profile] [--max 8h] [--no-lock]` / `keypen-unload` | Loads or unloads the credentials in the current terminal |
| `keypen setup [zsh\|bash]` | Installs the shell integration and authorizes the program on the stick |
| `keypen passwd` | Changes the vault password |
| `keypen status` | Shows which vault was found |
| `keypen scan [paths…] [-p profile] [--all-values]` | Finds your real credentials in files and logs, without printing them |
| `keypen git-hook` | Installs a pre-commit hook that blocks commits containing your credentials |

Launched processes also get `KEYPEN_ACTIVE=1` and `KEYPEN_PROFILE=<profile>`, so your app
can tell it's running under keypen.

---

## Examples: one per command

Each example is a small, realistic situation. The password prompt
(`Contraseña de …:`) is left out except where it matters.

### `init` — prepare a new stick

You just bought a stick and want to keep your keys on it.

```console
$ keypen init /Volumes/KEY
Nueva contraseña del vault:
Repite la contraseña:
✅ Vault creado en /Volumes/KEY/.keypen/vault.kp
```

keypen refuses your internal disk (`/` or `$HOME`): a vault there wouldn't be a key you
can pull out. `--force` exists only for testing.

### `import` — move an existing `.env`

Your project already has a `.env`. Load it into the `shop` profile and delete the
plaintext copy:

```console
$ cd ~/dev/shop
$ keypen import .env --shred
✅ 4 variables importadas al perfil `shop`
🗑  .env sobrescrito y eliminado
```

Imports merge by default. Use `--replace` when the `.env` is the new source of truth and
old keys should go away.

### `set` — add or change one key

Stripe gave you a new key. Type it without it showing on screen or in your shell history:

```console
$ keypen set STRIPE_KEY -p shop
Valor de STRIPE_KEY:
✅ STRIPE_KEY guardada en `shop`
```

From a script, pipe the value in: `pass show stripe | keypen set STRIPE_KEY -p shop`.

### `unset` — remove one key

You stopped using Mailgun:

```console
$ keypen unset MAILGUN_KEY -p shop
✅ MAILGUN_KEY eliminada de `shop`
```

### `add-file` — store a credential file

Google gave you a `client_secret.json`. Store it and remove the original:

```console
$ keypen add-file client_secret.json -p shop --shred
✅ client_secret.json guardado en `shop`. Los procesos recibirán su ruta en $CLIENT_SECRET_PATH
```

Your app reads `os.environ["CLIENT_SECRET_PATH"]`. Need a specific variable name? Add
`--env GOOGLE_APPLICATION_CREDENTIALS`.

### `rm-file` — remove a credential file

```console
$ keypen rm-file client_secret.json -p shop
✅ client_secret.json eliminado de `shop`
```

### `list` — see what's stored

```console
$ keypen list
blog  (2 variables)
shop  (4 variables, 1 archivo(s))

$ keypen list shop
API_KEY=•••••• (24 caracteres)
DB_PASSWORD=•••••• (16 caracteres)
📄 client_secret.json → $CLIENT_SECRET_PATH (412 bytes)
```

Values are masked. `--show` prints them in plain text, so use it only when nobody is
looking at your screen.

### `rm-profile` — forget a whole project

The `blog` project is archived:

```console
$ keypen rm-profile blog
✅ perfil `blog` eliminado
```

### `run` — start one app with its keys

```console
$ cd ~/dev/shop
$ keypen run -- npm run dev
```

The profile is `shop` because that's the folder name. From anywhere else, name it:
`keypen run -p shop -- npm run dev`. Pull the stick out, lock the screen or put the
laptop to sleep, and the app stops. For a hard limit on top of that, add `--max`:

```console
$ keypen run --max 2h -- npm run dev
```

### `shell` — a terminal session with the keys

You want to try a few things by hand: a migration, a script, a `curl`.

```console
$ keypen shell -p shop
🔑 Shell con el perfil `shop`. Escribe `exit` para salir; si sacas el pendrive se cerrará.
$ npm run migrate
$ exit
🔒 Sesión de keypen cerrada.
```

### `keypen-load` / `keypen-unload` — keys in your current terminal

You'd rather stay in the terminal you already have open, with its history and directory:

```console
$ keypen-load -p shop
🔑 keypen: perfil 'shop' cargado (5 variables)
$ python manage.py shell
$ keypen-unload
🔒 keypen: credenciales descargadas
```

### `env` — what `keypen-load` uses internally

`keypen-load` is built on `keypen env`, which prints `export …` lines for the shell to
evaluate. It refuses to print secrets straight to your screen:

```console
$ keypen env -p shop
keypen: esto imprime las credenciales en claro. Úsalo con la función `keypen-load` (ver `keypen hook zsh`) o añade --force
```

### `setup` — connect keypen to your shell (once per computer)

```console
$ keypen setup
🔏 Programa del pendrive autorizado en este ordenador: /Volumes/KEY/.keypen/bin/keypen-macos
✅ Integración instalada: ~/.config/keypen/keypen.zsh (enlazada desde ~/.zshrc)
   Abre una terminal nueva y usa: keypen-load -p <perfil>
```

Run it again after updating keypen on the stick, to refresh the hook and authorize the new
version.

### `hook` — the same integration, by hand

If you manage your dotfiles yourself, add this to `~/.zshrc` instead of using `setup`:

```sh
eval "$(keypen hook zsh)"     # or: keypen hook bash
```

### `passwd` — change the vault password

You typed your password in front of someone:

```console
$ keypen passwd
Contraseña de /Volumes/KEY/.keypen/vault.kp:
Nueva contraseña:
Repite la contraseña:
✅ Contraseña cambiada
```

The whole vault is re-encrypted with a new key. Backup copies of `vault.kp` keep the old
password.

### `status` — which stick is keypen using?

```console
$ keypen status
Vault detectado: /Volumes/KEY/.keypen/vault.kp
```

With two keypen sticks plugged in, it asks you to pick one with `--vault`.

### `scan` — did a key leak into a file?

Your app crashed and dumped its config into a log. Check whether any of your real
credentials ended up in the project:

```console
$ keypen scan . -p shop
⚠️  logs/app.log:3  DATABASE_URL (shop)
⚠️  docs/setup.md:41  STRIPE_KEY (shop)

2 coincidencia(s) en 2 archivo(s). Si alguna está en un archivo compartido o versionado, rota esa credencial.
```

keypen searches for the exact values in your vault, so it doesn't guess. It also skips
plain configuration such as `NODE_ENV=production` or `PORT=3000`, which would only cause
false alarms. Use `--all-values` to search for those too. If a profile is already loaded
in your terminal (`keypen-load` or `keypen shell`), it uses that one and doesn't ask for the
password.

### `git-hook` — never commit a key again

Install the hook once per repository:

```console
$ keypen git-hook
✅ Hook instalado en .git/hooks/pre-commit
```

From then on, every commit is checked:

```console
$ git commit -m "add config"
⚠️  config.py:1  API_TOKEN (shop)

❌ keypen: commit bloqueado, contiene credenciales. Quítalas del archivo (o, si es un falso positivo: git commit --no-verify)
```

If the stick isn't plugged in, the hook warns you and lets the commit through rather than
blocking your work.

---

## FAQ

**How do I use my credentials on different computers?** Plug the stick into the other
computer. Everything keypen needs travels with it: the vault and the program for macOS
and Linux. With no installation, `sh /Volumes/KEY/keypen run -- npm run dev` already works.
For `keypen-load` and the short `keypen …` command, run `sh /Volumes/KEY/keypen setup` once
on that computer. It only writes the shell hook and the program's fingerprint, never a
secret. Only run `setup` while you're sure nobody has tampered with the stick: that's the
moment the computer learns which program to trust. The vault is never copied
to the computer, so pulling the stick out leaves nothing behind. Windows isn't supported.

**What if I lose the stick?** The vault is encrypted: without the password it can't be
read. Still, rotate your most sensitive credentials.

**What if I forget the password?** There's no way to recover it, which is why a backup is
a good idea.

**How do I back it up?** Copy `.keypen/vault.kp` to a second stick. It stays encrypted with
the same password. The copies don't sync: a key you add later only exists on the stick you
added it to, so copy the file again after making changes.

**I have several keypen sticks plugged in.** Pick one with `--vault /Volumes/KEY` or the
`KEYPEN_VAULT` variable.

**Why does the launcher copy the program off the stick?** If keypen ran from the stick, the
system would kill it on removal before it could shut down your processes. Also, Linux
usually mounts FAT/exFAT sticks without execute permission. Only the *program* is copied,
never the vault.

**keypen says the program on the stick isn't the one I authorized.** If you just updated
keypen on the stick, run `sh /Volumes/KEY/keypen setup` to authorize the new version. If
you didn't, someone may have modified it: don't type your password, and rebuild the stick
from this repository.

**My session closed while I was at lunch.** That's the automatic lock (screen locked or
laptop asleep). Load the profile again, or use `--no-lock` if you really need the process
to keep running.

**Could another stick with the same name impersonate mine?** No. When it opens the vault,
keypen records the physical device. If the file reappears on a different device, it counts
as the stick being removed.

---

## How it works

- **Encryption**: Argon2id (64 MiB, 3 iterations) derives the key from your password, and
  the data is encrypted with XChaCha20-Poly1305. The file header is authenticated too, so
  any tampering, including with the encryption parameters, is detected.
- **Safe writes**: every save uses a fresh nonce and is written atomically (temp file →
  fsync → rename), so a power cut can't corrupt the vault.
- **Discovery**: it looks for `.keypen/vault.kp` under `/Volumes/*` (macOS) and under
  `/media`, `/run/media/$USER` and `/mnt` (Linux).
- **Watching**: `run` and `shell` check the vault every 300 ms. If it disappears, they send
  SIGTERM to the **whole process group** (children and grandchildren included), wait 3 s,
  then finish with SIGKILL. When the main process exits, they also clean up any leftover
  descendants.
- **Session marker**: every process launched by keypen gets `KEYPEN_SESSION=<random token>`
  in its environment. A process can leave the process group (`setsid`, `nohup`, daemons,
  shell background jobs, tmux), but it keeps its environment. So when the session ends,
  keypen checks **every process of your user** and closes the ones carrying the marker.
- **Search by value**: when the stick is removed, keypen also closes processes and **Docker
  containers** whose environment holds one of your credentials, even without the marker.
  It compares keyed BLAKE2s hashes rather than keeping the values in memory, and only
  counts what started after the session, so an older, unrelated process is never touched.
  Only values that look like secrets count, so `NODE_ENV=production` never matches.
- **Hardened process**: keypen disables core dumps, so a crash can't write your password
  to disk. On Linux it also marks itself non-dumpable, so other processes of your user
  can't read its memory. (macOS already blocks that unless developer mode is on.)
- **Strong passwords**: new passwords go through [zxcvbn](https://github.com/dropbox/zxcvbn)
  with an extra list of common Spanish words, and must get the top score. Someone who
  copies `vault.kp` can try passwords offline without any limit, so Argon2 slows them down,
  but only a strong password stops them.
- **Verified program**: see [above](#verified-program).
- **Automatic lock**: the watcher compares the wall clock with the monotonic clock (which
  stops while the computer sleeps) and asks the system whether the screen is locked every
  2 s.

## Limitations (important)

- If an app writes the credentials somewhere (logs, files, another computer over the
  network), keypen can't erase them there. It can help you find them with `keypen scan`.
- On macOS, Apple's own programs (`/bin/sleep`, `/bin/zsh`, `perl`…) hide their environment,
  so if one of them escapes the process group, the marker can't find it. Your apps (`node`,
  `python` from Homebrew, any compiled program) aren't affected. Linux has no such
  restriction.
- A Docker container is only found if it received the credentials as environment variables
  (`-e` or `env_file`). If they were baked into the image at build time, keypen can't tell.
- The password is the only thing protecting the vault if you lose the stick. keypen
  forces a strong one, but there's no second factor (such as a YubiKey) yet.
- Program verification starts with `keypen setup`. The first time you use the stick on a
  computer, nothing has been authorized yet, so `sh /Volumes/KEY/keypen` runs whatever is
  on the stick. Run `setup` on your own computers while you're sure the stick is yours.
- The screen-lock check needs a graphical session: on macOS, your desktop; on Linux,
  systemd-logind. Over SSH only sleep detection and `--max` apply.
- Closing a session on lock or sleep happens when the computer wakes up again, so during
  sleep the credentials are still in memory (and in the hibernation file, if any).
- `--shred` overwrites the file before deleting it, but on SSD/APFS that doesn't guarantee
  it can't be recovered. If a `.env` spent a long time on disk, rotate those credentials.
- Update the keypen on the stick and the one installed on the computer together: an older
  version that saves the vault drops any files added with `add-file`.
- While the browser is open, its decrypted profile is on the computer's disk (`$TMPDIR` on
  macOS, protected by FileVault if you have it on). It is deleted when the browser closes.
  Downloads go to your normal Downloads folder and are not deleted; macOS also records the
  URL of each download.
- After an abrupt shutdown (power loss, keypen killed with `kill -9`) the decrypted copy
  stays in the temp folder until the next keypen command, which deletes it. If keypen died
  with the browser open, the browser stays open **unwatched** (pulling the stick doesn't
  close it and its changes aren't saved): keypen warns you and deletes the copy once you
  close it.
- `keypen set` asks for the value without echo. If you pipe it in (`echo value | keypen set X`),
  it ends up in your shell history.
- Memory can be swapped to disk: on macOS swap is encrypted; on Linux it usually isn't,
  unless you use LUKS or encrypted swap.
- During a session, the CLI may copy its token elsewhere (a log, a cache): keypen only
  controls the file you stored with `cli add`.
- While a value is copied, Apple's Universal Clipboard (Handoff) can send it to your
  other devices.

## Development

```sh
cargo build                          # build
cargo test                           # unit tests
cargo audit                          # known vulnerabilities in dependencies (cargo install cargo-audit)
cargo install --path .               # install on the computer
scripts/build-usb.sh [/Volumes/KEY]  # binaries for the stick (macOS; Linux + Windows via Docker)
```

To test without a real stick: `keypen init <folder> --force`, then `--vault <folder>` (or
`KEYPEN_VAULT=<folder>`).

## License

[MIT](LICENSE)
