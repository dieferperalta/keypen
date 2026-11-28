//! Vault cifrado que vive en el pendrive.
//!
//! Formato del archivo (`.keypen/vault.kp`):
//!
//! ```text
//! magic "KEYPEN01" (8) | m_cost u32 LE | t_cost u32 LE | p_cost u32 LE | salt (16) | nonce (24) | ciphertext+tag
//! ```
//!
//! - Clave derivada de la contraseña con Argon2id.
//! - Datos cifrados con XChaCha20-Poly1305; la cabecera completa se autentica como AAD,
//!   así que cualquier manipulación (incluidos los parámetros de KDF) se detecta.

use anyhow::{Context, Result, anyhow, bail};
use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rand::RngCore;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use zeroize::{Zeroize, Zeroizing};

const MAGIC: &[u8; 8] = b"KEYPEN01";
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 24;
const HEADER_LEN: usize = 8 + 12 + SALT_LEN + NONCE_LEN;

#[derive(Clone, Copy)]
struct KdfParams {
    m_cost: u32,
    t_cost: u32,
    p_cost: u32,
}

/// 64 MiB, 3 iteraciones: ~0.3-0.5 s en un portátil moderno.
const DEFAULT_KDF: KdfParams = KdfParams {
    m_cost: 64 * 1024,
    t_cost: 3,
    p_cost: 1,
};

pub type Profile = BTreeMap<String, String>;

/// Archivo secreto guardado en el vault (p. ej. `client_secret.json`).
#[derive(Serialize, Deserialize)]
pub struct SecretFile {
    /// Variable de entorno que recibe la ruta de la copia temporal.
    pub env: String,
    /// Contenido en base64.
    pub data: String,
}

impl Drop for SecretFile {
    fn drop(&mut self) {
        self.data.zeroize();
    }
}

/// Perfil de navegador: el contenido vive cifrado en `.keypen/browsers/<nombre>.kpb`;
/// aquí sólo está su clave y el navegador que lo usa.
#[derive(Serialize, Deserialize)]
pub struct BrowserProfile {
    /// brave, chrome, chromium o edge.
    pub browser: String,
    /// Clave de 32 bytes en base64 con la que se cifra el `.kpb`.
    pub key: String,
}

impl Drop for BrowserProfile {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

/// Archivo de una CLI (gh, npm, vercel…) que guarda tokens en tu home. Sólo
/// aparece en el ordenador, como enlace, mientras hay una sesión de keypen.
#[derive(Serialize, Deserialize)]
pub struct CliFile {
    /// Contenido en base64.
    pub data: String,
}

impl Drop for CliFile {
    fn drop(&mut self) {
        self.data.zeroize();
    }
}

#[derive(Serialize, Deserialize, Default)]
pub struct VaultData {
    pub profiles: BTreeMap<String, Profile>,
    /// Archivos por perfil. Con `default` + `skip_serializing_if`, un vault sin
    /// archivos conserva exactamente el formato anterior.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub files: BTreeMap<String, BTreeMap<String, SecretFile>>,
    /// Perfiles de navegador (mismo criterio de compatibilidad que `files`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub browsers: BTreeMap<String, BrowserProfile>,
    /// Archivos de tokens de CLIs, por ruta relativa a $HOME (p. ej. `.config/gh/hosts.yml`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cli: BTreeMap<String, CliFile>,
}

impl Drop for VaultData {
    fn drop(&mut self) {
        for profile in self.profiles.values_mut() {
            for value in profile.values_mut() {
                value.zeroize();
            }
        }
    }
}

pub struct Vault {
    pub path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    salt: [u8; SALT_LEN],
    kdf: KdfParams,
    pub data: VaultData,
}

fn derive_key(pass: &str, salt: &[u8], kdf: KdfParams) -> Result<Zeroizing<[u8; 32]>> {
    let params = Params::new(kdf.m_cost, kdf.t_cost, kdf.p_cost, Some(32))
        .map_err(|e| anyhow!("parámetros argon2 inválidos: {e}"))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = Zeroizing::new([0u8; 32]);
    argon
        .hash_password_into(pass.as_bytes(), salt, key.as_mut())
        .map_err(|e| anyhow!("error derivando clave: {e}"))?;
    Ok(key)
}

impl Vault {
    pub fn create(path: &Path, pass: &str) -> Result<Self> {
        if path.exists() {
            bail!("ya existe un vault en {}", path.display());
        }
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)
                .with_context(|| format!("no se pudo crear {}", dir.display()))?;
        }
        let mut salt = [0u8; SALT_LEN];
        OsRng.fill_bytes(&mut salt);
        let kdf = DEFAULT_KDF;
        let vault = Vault {
            path: path.to_path_buf(),
            key: derive_key(pass, &salt, kdf)?,
            salt,
            kdf,
            data: VaultData::default(),
        };
        vault.save()?;
        Ok(vault)
    }

    /// Lee la cabecera: parámetros de Argon2id y sal.
    fn header(path: &Path, raw: &[u8]) -> Result<(KdfParams, [u8; SALT_LEN])> {
        if raw.len() < HEADER_LEN || &raw[..8] != MAGIC {
            bail!("{} no es un vault de keypen válido", path.display());
        }
        let u32_at = |i: usize| u32::from_le_bytes(raw[i..i + 4].try_into().unwrap());
        let kdf = KdfParams {
            m_cost: u32_at(8),
            t_cost: u32_at(12),
            p_cost: u32_at(16),
        };
        // Límites para que un archivo manipulado no pueda colgar la máquina.
        if kdf.m_cost > 4 * 1024 * 1024 || kdf.t_cost > 64 || kdf.p_cost > 16 {
            bail!("parámetros KDF fuera de rango: vault corrupto o manipulado");
        }
        let mut salt = [0u8; SALT_LEN];
        salt.copy_from_slice(&raw[20..20 + SALT_LEN]);
        Ok((kdf, salt))
    }

    fn decrypt(raw: &[u8], key: &[u8; 32]) -> Result<VaultData> {
        let nonce = XNonce::from_slice(&raw[20 + SALT_LEN..HEADER_LEN]);
        let cipher = XChaCha20Poly1305::new(key.into());
        let plain = Zeroizing::new(
            cipher
                .decrypt(
                    nonce,
                    Payload {
                        msg: &raw[HEADER_LEN..],
                        aad: &raw[..HEADER_LEN],
                    },
                )
                .map_err(|_| anyhow!("contraseña incorrecta o vault corrupto"))?,
        );
        serde_json::from_slice(&plain).context("contenido del vault ilegible")
    }

    pub fn open(path: &Path, pass: &str) -> Result<Self> {
        let raw = fs::read(path).with_context(|| format!("no se pudo leer {}", path.display()))?;
        let (kdf, salt) = Self::header(path, &raw)?;
        let key = derive_key(pass, &salt, kdf)?;
        let data = Self::decrypt(&raw, &key)?;
        Ok(Vault {
            path: path.to_path_buf(),
            key,
            salt,
            kdf,
            data,
        })
    }

    /// Lo necesario para volver a guardar el vault más tarde sin la contraseña y
    /// sin tener su contenido descifrado en memoria mientras tanto.
    pub fn resealer(&self) -> Resealer {
        Resealer {
            path: self.path.clone(),
            key: self.key.clone(),
            salt: self.salt,
            kdf: self.kdf,
        }
    }

    /// Re-cifra y escribe el vault de forma atómica (tmp + fsync + rename).
    pub fn save(&self) -> Result<()> {
        let mut header = Vec::with_capacity(HEADER_LEN);
        header.extend_from_slice(MAGIC);
        header.extend_from_slice(&self.kdf.m_cost.to_le_bytes());
        header.extend_from_slice(&self.kdf.t_cost.to_le_bytes());
        header.extend_from_slice(&self.kdf.p_cost.to_le_bytes());
        header.extend_from_slice(&self.salt);
        let mut nonce = [0u8; NONCE_LEN];
        OsRng.fill_bytes(&mut nonce);
        header.extend_from_slice(&nonce);

        let plain = Zeroizing::new(serde_json::to_vec(&self.data)?);
        let cipher = XChaCha20Poly1305::new(self.key.as_ref().into());
        let ct = cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &plain,
                    aad: &header,
                },
            )
            .map_err(|_| anyhow!("error cifrando el vault"))?;

        let tmp = self.path.with_extension("kp.tmp");
        {
            let mut f = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&tmp)
                .with_context(|| format!("no se pudo escribir {}", tmp.display()))?;
            f.write_all(&header)?;
            f.write_all(&ct)?;
            f.sync_all()?;
        }
        fs::rename(&tmp, &self.path)
            .with_context(|| format!("no se pudo reemplazar {}", self.path.display()))?;
        if let Some(dir) = self.path.parent() {
            if let Ok(d) = File::open(dir) {
                let _ = d.sync_all();
            }
        }
        Ok(())
    }

    pub fn change_passphrase(&mut self, new_pass: &str) -> Result<()> {
        OsRng.fill_bytes(&mut self.salt);
        self.kdf = DEFAULT_KDF;
        self.key = derive_key(new_pass, &self.salt, self.kdf)?;
        self.save()
    }
}

/// Clave derivada del vault, para modificarlo al final de una sesión (p. ej. un
/// token de CLI renovado). Se borra de la memoria al soltarla.
pub struct Resealer {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    salt: [u8; SALT_LEN],
    kdf: KdfParams,
}

impl Resealer {
    /// Relee el vault del pendrive (por si otra sesión lo cambió), aplica `f` y
    /// lo guarda. Falla si la contraseña cambió mientras tanto.
    pub fn update(&self, f: impl FnOnce(&mut VaultData)) -> Result<()> {
        let raw = fs::read(&self.path)
            .with_context(|| format!("no se pudo leer {}", self.path.display()))?;
        let (kdf, salt) = Vault::header(&self.path, &raw)?;
        if salt != self.salt
            || (kdf.m_cost, kdf.t_cost, kdf.p_cost)
                != (self.kdf.m_cost, self.kdf.t_cost, self.kdf.p_cost)
        {
            bail!("la contraseña del vault cambió durante la sesión");
        }
        let mut data = Vault::decrypt(&raw, &self.key)?;
        f(&mut data);
        Vault {
            path: self.path.clone(),
            key: self.key.clone(),
            salt,
            kdf,
            data,
        }
        .save()
    }
}
