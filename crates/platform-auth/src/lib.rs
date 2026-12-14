use argon2::{password_hash::SaltString, Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use rand::{rngs::OsRng, RngCore};
use sha2::{Digest, Sha256};

pub enum Check {
    Invalid,
    Valid,
    Upgrade(String),
}

pub fn hash(password: &str) -> Result<String, argon2::password_hash::Error> {
    let salt = SaltString::generate(&mut OsRng);
    Ok(Argon2::default()
        .hash_password(password.as_bytes(), &salt)?
        .to_string())
}

pub fn verify(password: &str, stored: &str) -> Result<Check, argon2::password_hash::Error> {
    if password.is_empty() {
        return Ok(Check::Invalid);
    }
    if stored.starts_with("$argon2id$") {
        return Ok(match PasswordHash::new(stored) {
            Ok(parsed)
                if Argon2::default()
                    .verify_password(password.as_bytes(), &parsed)
                    .is_ok() =>
            {
                Check::Valid
            }
            _ => Check::Invalid,
        });
    }
    // Do not bind an arbitrary suffix to an old bcrypt hash after its 72-byte cutoff.
    if matches!(stored.get(..4), Some("$2a$" | "$2b$" | "$2y$"))
        && password.len() <= 72
        && !password.contains('\0')
        && bcrypt::verify(password, stored).unwrap_or(false)
    {
        return hash(password).map(Check::Upgrade);
    }
    Ok(Check::Invalid)
}

pub fn issue_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

pub fn digest(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrades_only_after_valid_legacy_login() {
        let old = bcrypt::hash("测试-password", 4).unwrap();
        assert!(matches!(verify("wrong", &old), Ok(Check::Invalid)));
        let Check::Upgrade(new) = verify("测试-password", &old).unwrap() else {
            panic!()
        };
        assert!(new.starts_with("$argon2id$"));
        assert!(matches!(verify("测试-password", &new), Ok(Check::Valid)));
        assert!(matches!(verify("wrong", &new), Ok(Check::Invalid)));
    }

    #[test]
    fn rejects_malformed_and_truncated_inputs() {
        for invalid in ["", "$2b$broken", "$argon2id$broken", "not a hash"] {
            assert!(matches!(verify("test", invalid), Ok(Check::Invalid)));
        }
        let prefix = "a".repeat(72);
        let old = bcrypt::hash(&prefix, 4).unwrap();
        assert!(matches!(verify(&(prefix + "!"), &old), Ok(Check::Invalid)));
    }

    #[test]
    fn tokens_are_unique_and_have_fixed_size_digests() {
        let token = issue_token();
        assert_eq!(token.len(), 64);
        assert_ne!(token, issue_token());
        assert_eq!(digest(&token).len(), 32);
    }
}
