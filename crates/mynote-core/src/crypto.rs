//! Authenticated note encryption (PBKDF2-HMAC-SHA256 + ChaCha20 + Encrypt-then-MAC HMAC-SHA256).
//!
//! Encrypted note bodies are stored inside a clean Markdown fenced block so `.md` files remain
//! valid, portable, and Git-friendly while keeping zero plaintext on disk.

use anyhow::{Result, anyhow};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use chacha20::ChaCha20;
use chacha20::cipher::{KeyIvInit, StreamCipher};
use hmac::{Hmac, Mac};
use pbkdf2::pbkdf2_hmac;
use rand::RngCore;
use rand::rngs::OsRng;
use sha2::Sha256;
use zeroize::Zeroize;

type HmacSha256 = Hmac<Sha256>;

const MAGIC: &[u8; 4] = b"MN01";
const DOMAIN_SEP: &[u8] = b"MYNOTE-ENC-V1";
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const MAC_LEN: usize = 32;
const HEADER_LEN: usize = 4 + SALT_LEN + NONCE_LEN + MAC_LEN;
const PBKDF2_ITERS: u32 = 100_000;

const BLOCK_HEADER: &str = "<!-- mynote:encrypted:v1 -->\n```mynote-encrypted\n";
const BLOCK_FOOTER: &str = "\n```";

/// Returns `true` if `body` contains a valid MyNote encrypted payload block.
pub fn is_encrypted_payload(body: &str) -> bool {
    let Some(b64) = extract_b64_payload(body) else {
        return false;
    };
    let compact: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
    let Ok(blob) = B64.decode(compact.as_bytes()) else {
        return false;
    };
    blob.len() >= HEADER_LEN && &blob[..4] == MAGIC
}

/// Encrypts UTF-8 Markdown `plaintext` with `password` and wraps it in a fenced block.
pub fn encrypt_note_body(plaintext: &str, password: &str) -> Result<String> {
    if password.is_empty() {
        return Err(anyhow!("密码不能为空"));
    }

    let mut salt = [0u8; SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    OsRng.fill_bytes(&mut salt);
    OsRng.fill_bytes(&mut nonce);

    let mut key_material = [0u8; 64];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), &salt, PBKDF2_ITERS, &mut key_material);
    let mut enc_key = [0u8; 32];
    let mut mac_key = [0u8; 32];
    enc_key.copy_from_slice(&key_material[..32]);
    mac_key.copy_from_slice(&key_material[32..]);
    key_material.zeroize();

    let mut ciphertext = plaintext.as_bytes().to_vec();
    let mut cipher = ChaCha20::new(&enc_key.into(), &nonce.into());
    cipher.apply_keystream(&mut ciphertext);
    enc_key.zeroize();

    let mut mac = <HmacSha256 as Mac>::new_from_slice(&mac_key)
        .map_err(|_| anyhow!("HMAC initialization failed"))?;
    mac.update(DOMAIN_SEP);
    mac.update(MAGIC);
    mac.update(&salt);
    mac.update(&nonce);
    mac.update(&ciphertext);
    let tag = mac.finalize().into_bytes();
    mac_key.zeroize();

    let mut blob = Vec::with_capacity(HEADER_LEN + ciphertext.len());
    blob.extend_from_slice(MAGIC);
    blob.extend_from_slice(&salt);
    blob.extend_from_slice(&nonce);
    blob.extend_from_slice(&tag);
    blob.extend_from_slice(&ciphertext);

    let encoded = B64.encode(&blob);
    Ok(format!(
        "{}{}{}",
        BLOCK_HEADER,
        wrap_lines(&encoded, 76),
        BLOCK_FOOTER
    ))
}

/// Verifies the HMAC tag in constant time and decrypts an encrypted note payload.
pub fn decrypt_note_body(stored: &str, password: &str) -> Result<String> {
    if password.is_empty() {
        return Err(anyhow!("请输入密码"));
    }
    let b64 = extract_b64_payload(stored).ok_or_else(|| anyhow!("未找到有效的加密数据"))?;
    let compact: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
    let blob = B64
        .decode(compact.as_bytes())
        .map_err(|_| anyhow!("密文格式已损坏"))?;

    if blob.len() < HEADER_LEN || &blob[..4] != MAGIC {
        return Err(anyhow!("不支持或已损坏的加密格式"));
    }

    let salt = &blob[4..4 + SALT_LEN];
    let nonce_bytes = &blob[4 + SALT_LEN..4 + SALT_LEN + NONCE_LEN];
    let tag_bytes = &blob[4 + SALT_LEN + NONCE_LEN..HEADER_LEN];
    let ciphertext = &blob[HEADER_LEN..];

    let mut key_material = [0u8; 64];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, PBKDF2_ITERS, &mut key_material);
    let mut enc_key = [0u8; 32];
    let mut mac_key = [0u8; 32];
    enc_key.copy_from_slice(&key_material[..32]);
    mac_key.copy_from_slice(&key_material[32..]);
    key_material.zeroize();

    let mut mac = <HmacSha256 as Mac>::new_from_slice(&mac_key)
        .map_err(|_| anyhow!("HMAC initialization failed"))?;
    mac.update(DOMAIN_SEP);
    mac.update(MAGIC);
    mac.update(salt);
    mac.update(nonce_bytes);
    mac.update(ciphertext);
    let verify_res = mac.verify_slice(tag_bytes);
    mac_key.zeroize();

    if verify_res.is_err() {
        enc_key.zeroize();
        return Err(anyhow!("密码错误或密文已被篡改"));
    }

    let mut nonce = [0u8; NONCE_LEN];
    nonce.copy_from_slice(nonce_bytes);
    let mut plaintext = ciphertext.to_vec();
    let mut cipher = ChaCha20::new(&enc_key.into(), &nonce.into());
    cipher.apply_keystream(&mut plaintext);
    enc_key.zeroize();

    String::from_utf8(plaintext).map_err(|_| anyhow!("解密内容不是有效的 UTF-8 文本"))
}

fn extract_b64_payload(body: &str) -> Option<&str> {
    let start_marker = "```mynote-encrypted";
    let start_idx = body.find(start_marker)?;
    let after_marker = &body[start_idx + start_marker.len()..];
    let nl = after_marker.find('\n')?;
    let content_start = &after_marker[nl + 1..];
    let end_idx = content_start.find("```")?;
    Some(content_start[..end_idx].trim())
}

fn wrap_lines(s: &str, width: usize) -> String {
    let mut out = String::with_capacity(s.len() + s.len() / width + 2);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && i % width == 0 {
            out.push('\n');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encrypt_decrypt_roundtrip_and_tamper() {
        let plain = "# 绝密计划\n\n- 银行卡密码：123456\n- Rust 加密测试 🔒\n";
        let enc1 = encrypt_note_body(plain, "my-secret-pass").unwrap();
        let enc2 = encrypt_note_body(plain, "my-secret-pass").unwrap();

        assert!(is_encrypted_payload(&enc1));
        assert_ne!(
            enc1, enc2,
            "fresh salt & nonce must produce distinct ciphertexts"
        );
        assert!(!enc1.contains("绝密计划"));
        assert_eq!(decrypt_note_body(&enc1, "my-secret-pass").unwrap(), plain);
        assert!(decrypt_note_body(&enc1, "wrong-password").is_err());

        // Flip a character inside the base64 payload and ensure MAC rejects it
        let mut tampered = enc1.clone();
        if let Some(pos) = tampered.find("```mynote-encrypted\n") {
            let idx = pos + "```mynote-encrypted\n".len() + 10;
            let bytes = unsafe { tampered.as_bytes_mut() };
            bytes[idx] = if bytes[idx] == b'A' { b'B' } else { b'A' };
        }
        assert!(decrypt_note_body(&tampered, "my-secret-pass").is_err());
    }
}
