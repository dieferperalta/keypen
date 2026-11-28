//! Protecciones del propio proceso de keypen, que tiene la contraseña, la clave
//! y las credenciales en memoria mientras abre el vault.

use anyhow::{Result, bail};
use zxcvbn::Score;

/// Protecciones del propio proceso (ver [`crate::sys::harden`]): sin volcados de
/// memoria y sin que otros procesos del usuario puedan leer su memoria.
pub fn apply() {
    crate::sys::harden();
}

/// Palabras propias de keypen: zxcvbn las trata como conocidas para que, p. ej.,
/// `keypen-usb-2024` no cuente como azar. Sus diccionarios ya cubren las palabras
/// comunes (también muchas en español, salen de filtraciones reales).
const APP_WORDS: &[&str] = &["keypen", "vault", "pendrive", "usb"];

/// Rechaza contraseñas fáciles de adivinar (diccionario, patrones de teclado,
/// fechas…). Si alguien copia `vault.kp`, puede probar contraseñas sin límite en
/// su propio ordenador: Argon2 lo frena, pero no salva una contraseña débil.
pub fn check_password(password: &str) -> Result<()> {
    if password.chars().count() < 10 {
        bail!(
            "la contraseña debe tener al menos 10 caracteres. Consejo: una frase de 4 o 5 palabras al azar es fácil de recordar y muy difícil de adivinar"
        );
    }
    let estimate = zxcvbn::zxcvbn(password, APP_WORDS);
    if estimate.score() < Score::Four {
        bail!(
            "contraseña demasiado fácil de adivinar (se parece a palabras comunes, nombres, fechas o patrones de teclado). Consejo: una frase de 4 o 5 palabras al azar, p. ej. «tetera nube ciclista marzo»"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_strength() {
        assert!(check_password("corta").is_err());
        assert!(check_password("password123").is_err());
        assert!(check_password("qwertyuiop").is_err());
        assert!(check_password("prueba-1234").is_err());
        assert!(check_password("contraseña2024").is_err());
        assert!(check_password("hola1234hola").is_err());
        assert!(check_password("keypen-usb-2024").is_err());
        assert!(check_password("tetera nube ciclista marzo").is_ok());
        assert!(check_password("K7#vq!m2Zp9w").is_ok());
    }
}
