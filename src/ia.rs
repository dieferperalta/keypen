//! Asistentes de IA (Claude Code, Codex, Gemini CLI…): detectar si uno lanzó a keypen y
//! anotar en el pendrive cada comando que muestra credenciales.
//!
//! Un asistente ejecuta sus comandos como procesos hijos suyos, así que basta con subir
//! por la cadena de procesos padre buscando su programa. Además se mira la variable que
//! algunos ponen en sus terminales (`CLAUDECODE`). Un asistente podría borrar esa
//! variable, pero no cambiar quién es su padre; sí podría desvincularse de la cadena
//! (lanzar un proceso huérfano), así que esto es una barrera más, no la principal: la
//! principal es la contraseña, que se pide en la terminal (`/dev/tty`) y un asistente no
//! tiene.

use crate::sys;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Programas de asistentes: nombre del ejecutable → nombre a mostrar.
pub const AGENTS: [(&str, &str); 8] = [
    ("claude", "Claude Code"),
    ("codex", "Codex"),
    ("gemini", "Gemini CLI"),
    ("copilot", "GitHub Copilot CLI"),
    ("cursor-agent", "Cursor Agent"),
    ("aider", "Aider"),
    ("opencode", "opencode"),
    ("goose", "Goose"),
];

/// Asistentes que corren como script de node o python: se reconocen por la ruta.
const AGENT_PATHS: [(&str, &str); 5] = [
    ("@anthropic-ai/claude-code", "Claude Code"),
    ("@openai/codex", "Codex"),
    ("@google/gemini-cli", "Gemini CLI"),
    ("@github/copilot", "GitHub Copilot CLI"),
    ("/bin/aider", "Aider"),
];

/// Variables que ponen algunos asistentes en las terminales de sus comandos.
const MARKERS: [(&str, &str); 2] = [
    ("CLAUDECODE", "Claude Code"),
    ("CLAUDE_CODE_ENTRYPOINT", "Claude Code"),
];

/// Quién lanzó a keypen.
pub struct Origin {
    /// El asistente de IA, si hay uno en la cadena.
    pub agent: Option<&'static str>,
    /// Nombres de los procesos, del padre hacia arriba (`zsh ← claude ← zsh ← Warp`).
    pub chain: Vec<String>,
}

pub fn origin() -> Origin {
    let ancestors = sys::ancestors();
    let marker = MARKERS
        .iter()
        .find(|(var, _)| std::env::var_os(var).is_some_and(|v| !v.is_empty()))
        .map(|&(_, label)| label);
    Origin {
        agent: marker.or_else(|| ancestors.iter().find_map(|a| agent_of(&a.name, &a.cmd))),
        chain: ancestors.into_iter().map(|a| a.name).collect(),
    }
}

/// El asistente que es este proceso, por su nombre o por la ruta de su línea de órdenes.
fn agent_of(name: &str, cmd: &str) -> Option<&'static str> {
    let name = name.to_lowercase();
    if let Some(&(_, label)) = AGENTS.iter().find(|(prog, _)| *prog == name) {
        return Some(label);
    }
    let cmd = cmd.to_lowercase().replace('\\', "/");
    AGENT_PATHS
        .iter()
        .find(|(path, _)| cmd.contains(path))
        .map(|&(_, label)| label)
}

/// El asistente que se va a lanzar con `keypen run -- <command…>`, si lo es.
pub fn launched_agent(command: &[String]) -> Option<&'static str> {
    let first = command.first()?;
    let base = first.rsplit(['/', '\\']).next().unwrap_or(first);
    let base = base.strip_suffix(".exe").unwrap_or(base);
    agent_of(base, &command.join(" "))
}

/// Archivo del registro: junto al vault, en `.keypen/audit.log`.
pub fn log_path(vault: &Path) -> PathBuf {
    vault.with_file_name("audit.log")
}

/// Anota una línea en el registro. Nunca escribe valores ni argumentos (podrían llevar
/// credenciales): sólo la acción, el perfil y los nombres de los procesos.
pub fn record(vault: &Path, action: &str, profile: Option<&str>, origin: &Origin, blocked: bool) {
    let path = log_path(vault);
    // Que no crezca sin límite: a partir de 256 KiB se guarda el anterior y se empieza otro.
    if fs::metadata(&path).is_ok_and(|m| m.len() > 256 * 1024) {
        let _ = fs::rename(&path, path.with_extension("log.1"));
    }
    let line = entry(&now(), action, profile, origin, blocked);
    let opened = sys::private_file(OpenOptions::new().create(true).append(true)).open(&path);
    if let Ok(mut f) = opened {
        let _ = f.write_all(line.as_bytes());
    }
}

fn now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    match sys::local_time(secs) {
        Some((y, mo, d, h, mi)) => format!("{y}-{mo:02}-{d:02} {h:02}:{mi:02}"),
        None => secs.to_string(),
    }
}

/// Sin saltos de línea ni caracteres de control, para que nadie pueda inventarse líneas.
fn clean(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

fn entry(
    when: &str,
    action: &str,
    profile: Option<&str>,
    origin: &Origin,
    blocked: bool,
) -> String {
    let mut line = format!(
        "{when}  {}  {}",
        if blocked { "BLOQUEADO" } else { "permitido" },
        clean(action)
    );
    if let Some(p) = profile {
        line.push_str(&format!("  perfil {}", clean(p)));
    }
    if let Some(a) = origin.agent {
        line.push_str(&format!("  IA: {a}"));
    }
    let chain: Vec<String> = origin.chain.iter().map(|n| clean(n)).collect();
    line.push_str(&format!(
        "  procesos: {}\n",
        if chain.is_empty() {
            "?".to_string()
        } else {
            chain.join(" ← ")
        }
    ));
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconoce_asistentes() {
        assert_eq!(agent_of("claude", "claude"), Some("Claude Code"));
        assert_eq!(
            agent_of("Claude", "/Applications/Claude.app/Contents/MacOS/Claude"),
            Some("Claude Code")
        );
        assert_eq!(
            agent_of(
                "node",
                "node /usr/local/lib/node_modules/@anthropic-ai/claude-code/cli.js"
            ),
            Some("Claude Code")
        );
        assert_eq!(
            agent_of(
                "node",
                "node C:\\npm\\node_modules\\@openai\\codex\\bin\\codex.js"
            ),
            Some("Codex")
        );
        assert_eq!(agent_of("zsh", "-zsh"), None);
        assert_eq!(
            agent_of("Warp", "/Applications/Warp.app/Contents/MacOS/stable"),
            None
        );
        assert_eq!(agent_of("node", "node server.js --name claude"), None);
    }

    #[test]
    fn programa_lanzado() {
        let cmd = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(launched_agent(&cmd(&["claude"])), Some("Claude Code"));
        assert_eq!(
            launched_agent(&cmd(&["/opt/homebrew/bin/codex", "--full-auto"])),
            Some("Codex")
        );
        assert_eq!(
            launched_agent(&cmd(&["npx", "@google/gemini-cli"])),
            Some("Gemini CLI")
        );
        assert_eq!(launched_agent(&cmd(&["npm", "run", "dev"])), None);
        assert_eq!(launched_agent(&[]), None);
    }

    #[test]
    fn linea_del_registro() {
        let o = Origin {
            agent: Some("Claude Code"),
            chain: vec!["zsh".into(), "claude".into(), "Warp".into()],
        };
        assert_eq!(
            entry("2026-12-01 10:22", "list --show", Some("casa"), &o, true),
            "2026-12-01 10:22  BLOQUEADO  list --show  perfil casa  IA: Claude Code  procesos: zsh ← claude ← Warp\n"
        );
        let o = Origin {
            agent: None,
            chain: vec!["zsh\nfalso".into()],
        };
        assert_eq!(
            entry("2026-12-01 10:23", "copy", None, &o, false),
            "2026-12-01 10:23  permitido  copy  procesos: zsh?falso\n"
        );
        assert_eq!(
            log_path(Path::new("/Volumes/LLAVE/.keypen/vault.kp")),
            Path::new("/Volumes/LLAVE/.keypen/audit.log")
        );
    }
}
