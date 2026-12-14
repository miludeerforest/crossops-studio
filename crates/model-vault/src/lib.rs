use anyhow::{anyhow, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::{
    aead::{self, Aad, LessSafeKey, Nonce},
    hmac,
    rand::{SecureRandom, SystemRandom},
};

fn key() -> Result<LessSafeKey> {
    let root = std::env::var("CROSSOPS_CARRIER_KEY")?;
    anyhow::ensure!(
        root.len() == 64 && root.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid vault root"
    );
    let derived = hmac::sign(
        &hmac::Key::new(hmac::HMAC_SHA256, root.as_bytes()),
        b"crossops:model:v1",
    );
    Ok(LessSafeKey::new(
        aead::UnboundKey::new(&aead::AES_256_GCM, derived.as_ref())
            .map_err(|_| anyhow!("vault unavailable"))?,
    ))
}
pub fn sensitive(name: &str) -> bool {
    name.ends_with("_key") || name.ends_with("_secret") || name.ends_with("_token")
}
pub fn seal(name: &str, value: &str) -> Result<String> {
    if value.is_empty() {
        return Ok(String::new());
    }
    let mut nonce = [0; 12];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| anyhow!("entropy unavailable"))?;
    let mut data = value.as_bytes().to_vec();
    key()?
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(name.as_bytes()),
            &mut data,
        )
        .map_err(|_| anyhow!("seal failed"))?;
    Ok(STANDARD.encode([nonce.as_slice(), data.as_slice()].concat()))
}
pub fn open(name: &str, value: &str) -> Result<String> {
    if value.is_empty() {
        return Ok(String::new());
    }
    let mut data = STANDARD.decode(value)?;
    anyhow::ensure!(data.len() >= 28, "invalid secret");
    let (nonce, payload) = data.split_at_mut(12);
    let plain = key()?
        .open_in_place(
            Nonce::assume_unique_for_key(nonce.try_into()?),
            Aad::from(name.as_bytes()),
            payload,
        )
        .map_err(|_| anyhow!("open failed"))?;
    Ok(std::str::from_utf8(plain)?.to_owned())
}
