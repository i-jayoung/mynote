use serde::{Deserialize, Serialize};
pub struct Suite;
impl opaque_ke::CipherSuite for Suite {
    type OprfCs = opaque_ke::Ristretto255;
    type KeyExchange = opaque_ke::TripleDh<opaque_ke::Ristretto255, sha2::Sha512>;
    type Ksf = opaque_ke::argon2::Argon2<'static>;
}
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct SyncOperation {
    pub object: String,
    pub op: String,
    pub base: i64,
    pub deleted: bool,
    pub digest: String,
    pub key_version: u32,
    #[serde(default)]
    pub seq: i64,
    #[serde(default)]
    pub device: String,
}
#[derive(Serialize, Deserialize)]
pub struct Session {
    pub device: String,
    pub access: String,
    pub refresh: String,
    pub expires: i64,
}
pub fn challenge(vault: &str, device: &str, nonce: &str) -> String {
    format!("mynote/join/v1/{vault}/{device}/{nonce}")
}
pub fn digest(d: &[u8]) -> String {
    use sha2::Digest;
    use std::fmt::Write;
    let mut result = String::with_capacity(64);
    for byte in sha2::Sha256::digest(d) {
        write!(result, "{byte:02x}").expect("writing to a string");
    }
    result
}
