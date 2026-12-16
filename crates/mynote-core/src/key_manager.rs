//! Only wrapped keys leave the device. The authenticated header pins the storage mode.
pub mod capture;
use anyhow::{Result, anyhow, ensure};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305,
    aead::{Aead, Payload},
};
use hkdf::Hkdf;
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum VaultMode {
    #[default]
    Plain,
    Secure,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Header {
    pub format: u8,
    pub id: String,
    pub version: u32,
    pub mode: VaultMode,
    #[serde(default)]
    pub generation: u64,
    #[serde(default)]
    pub signature: String,
    pub salt: [u8; 16],
    pub wrapped: Vec<u8>,
    pub recovery: Vec<u8>,
}
pub struct KeyManager {
    pub header: Header,
    key: Zeroizing<[u8; 32]>,
}
pub fn random<const N: usize>() -> [u8; N] {
    let mut v = [0; N];
    OsRng.fill_bytes(&mut v);
    v
}
pub fn id() -> String {
    format!("{:032x}", u128::from_le_bytes(random()))
}
pub fn valid_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn derive(password: &str, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
    let mut k = Zeroizing::new([0; 32]);
    let params = Params::new(65536, 3, 4, Some(32)).map_err(|_| anyhow!("KDF 参数错误"))?;
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, &mut *k)
        .map_err(|_| anyhow!("无法派生密钥"))?;
    Ok(k)
}
fn seal(k: &[u8; 32], aad: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    let nonce = random::<24>();
    let mut out = nonce.to_vec();
    out.extend(
        XChaCha20Poly1305::new(k.into())
            .encrypt((&nonce).into(), Payload { msg: data, aad })
            .map_err(|_| anyhow!("加密失败"))?,
    );
    Ok(out)
}
fn unseal(k: &[u8; 32], aad: &[u8], data: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(data.len() >= 40, "密文不完整");
    XChaCha20Poly1305::new(k.into())
        .decrypt(
            data[..24].into(),
            Payload {
                msg: &data[24..],
                aad,
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| anyhow!("密码有误或数据校验失败"))
}
impl Header {
    fn aad(&self, domain: &str) -> Vec<u8> {
        format!(
            "MyNote/{}/{}/{}/{:?}/{domain}",
            self.format, self.id, self.version, self.mode
        )
        .into_bytes()
    }
    pub fn unlock(&self, pass: &str) -> Result<KeyManager> {
        self.open(&*derive(pass, &self.salt)?, false)
    }
    pub fn recover(&self, code: &str) -> Result<KeyManager> {
        let raw = Zeroizing::new(B64.decode(code.trim())?);
        self.open(
            raw.as_slice()
                .try_into()
                .map_err(|_| anyhow!("恢复密钥格式错误"))?,
            true,
        )
    }
    fn open(&self, key: &[u8; 32], recover: bool) -> Result<KeyManager> {
        ensure!(self.format == 1 && valid_id(&self.id), "未知的密钥格式");
        let (label, data) = if recover {
            ("recovery", &self.recovery)
        } else {
            ("password", &self.wrapped)
        };
        let bytes = unseal(key, &self.aad(label), data)?;
        let mut k = Zeroizing::new([0; 32]);
        ensure!(bytes.len() == 32, "密钥长度无效");
        k.copy_from_slice(&bytes);
        let keys = KeyManager {
            header: self.clone(),
            key: k,
        };
        ensure!(self.generation > 0, "密钥封装版本无效");
        keys.check_header(self)?;
        Ok(keys)
    }
}
impl KeyManager {
    pub fn create(mode: VaultMode, password: &str) -> Result<(Self, String)> {
        let mut keys = Self {
            key: Zeroizing::new(random()),
            header: Header {
                format: 1,
                id: id(),
                mode,
                version: 1,
                generation: 0,
                signature: String::new(),
                salt: random(),
                wrapped: vec![],
                recovery: vec![],
            },
        };
        keys.change_password(password)?;
        let code = keys.new_recovery()?;
        Ok((keys, code))
    }
    pub fn change_password(&mut self, password: &str) -> Result<()> {
        ensure!(password.chars().count() >= 10, "主密码至少 10 个字符");
        let salt = random();
        let k = derive(password, &salt)?;
        self.header.wrapped = seal(&k, &self.header.aad("password"), &*self.key)?;
        self.header.salt = salt;
        self.sign_header()
    }
    pub fn new_recovery(&mut self) -> Result<String> {
        let k = Zeroizing::new(random());
        self.header.recovery = seal(&k, &self.header.aad("recovery"), &*self.key)?;
        self.sign_header()?;
        Ok(B64.encode(*k))
    }
    fn sign_header(&mut self) -> Result<()> {
        self.header.generation = self
            .header
            .generation
            .checked_add(1)
            .ok_or_else(|| anyhow!("密钥封装版本无效"))?;
        self.header.signature.clear();
        self.header.signature = self.fingerprint(&serde_json::to_vec(&self.header)?);
        Ok(())
    }
    pub fn check_header(&self, h: &Header) -> Result<()> {
        ensure!(
            h.id == self.header.id
                && h.version == self.header.version
                && h.mode == self.header.mode
                && h.format == 1
                && h.generation > 0,
            "密钥封装不匹配"
        );
        let mut candidate = h.clone();
        let signature = std::mem::take(&mut candidate.signature);
        let expected = self.fingerprint(&serde_json::to_vec(&candidate)?);
        let eq = expected.len() == signature.len()
            && expected
                .as_bytes()
                .iter()
                .zip(signature.as_bytes().iter())
                .fold(0u8, |acc, (&a, &b)| acc | (a ^ b))
                == 0;
        ensure!(eq, "密钥封装签名无效");
        Ok(())
    }
    fn sub(&self, domain: &str) -> Zeroizing<[u8; 32]> {
        let mut k = Zeroizing::new([0; 32]);
        Hkdf::<Sha256>::new(Some(self.header.id.as_bytes()), &*self.key)
            .expand(domain.as_bytes(), &mut *k)
            .expect("fixed size");
        k
    }
    pub fn seal(&self, domain: &str, id: &str, data: &[u8]) -> Result<Vec<u8>> {
        seal(
            &self.sub(domain),
            &self.header.aad(&format!("{domain}/{id}")),
            data,
        )
    }
    pub fn open(&self, domain: &str, id: &str, data: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        unseal(
            &self.sub(domain),
            &self.header.aad(&format!("{domain}/{id}")),
            data,
        )
    }
    pub fn join_key(&self) -> ed25519_dalek::SigningKey {
        ed25519_dalek::SigningKey::from_bytes(&self.sub("device-join"))
    }
    pub fn fingerprint(&self, bytes: &[u8]) -> String {
        use hmac::Mac;
        let mut mac =
            <hmac::Hmac<Sha256> as Mac>::new_from_slice(&*self.sub("fingerprint")).unwrap();
        mac.update(bytes);
        B64.encode(mac.finalize().into_bytes())
    }
    pub fn remember_plain(&self) -> Result<()> {
        ensure!(self.header.mode == VaultMode::Plain, "安全库禁止保存密钥");
        crate::credentials::store(&format!("plain-{}", self.header.id), &*self.key)
    }
    pub fn load_plain(header: Header) -> Result<Self> {
        ensure!(
            header.mode == VaultMode::Plain && valid_id(&header.id),
            "无效的普通库"
        );
        let b = crate::credentials::load(&format!("plain-{}", header.id))?;
        ensure!(b.len() == 32, "无效的本机密钥");
        let mut key = Zeroizing::new([0; 32]);
        key.copy_from_slice(&b);
        let keys = Self { header, key };
        keys.check_header(&keys.header)?;
        Ok(keys)
    }
}
