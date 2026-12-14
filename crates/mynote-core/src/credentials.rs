use anyhow::{Result, ensure};
use std::path::PathBuf;
use zeroize::Zeroizing;

#[cfg(any(unix, test))]
use anyhow::anyhow;

#[cfg(any(unix, test))]
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
#[cfg(any(unix, test))]
use hkdf::Hkdf;
#[cfg(any(unix, test))]
use rand::{RngCore, rngs::OsRng};
#[cfg(any(unix, test))]
use sha2::Sha256;

#[cfg(any(unix, test))]
const CRED_MAGIC: &[u8; 4] = b"MNC1";

pub fn load(name: &str) -> Result<Zeroizing<Vec<u8>>> {
    validate(name)?;
    #[cfg(windows)]
    {
        protect(&std::fs::read(path(name))?, false)
    }
    #[cfg(unix)]
    {
        unix_store::load(name)
    }
    #[cfg(not(any(windows, unix)))]
    {
        anyhow::bail!("此系统没有受支持的凭据存储")
    }
}

fn validate(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name.len() < 160
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)),
        "凭据名称无效"
    );
    Ok(())
}

pub fn store(name: &str, value: &[u8]) -> Result<()> {
    validate(name)?;
    #[cfg(windows)]
    {
        let dst = path(name);
        std::fs::create_dir_all(dst.parent().unwrap())?;
        crate::secure_vault::atomic(&dst, &protect(value, true)?)?;
    }
    #[cfg(unix)]
    {
        unix_store::store(name, value)?;
    }
    #[cfg(not(any(windows, unix)))]
    {
        anyhow::bail!("此系统没有受支持的凭据存储");
    }
    ensure!(load(name)?.as_slice() == value, "保存凭据验证失败");
    Ok(())
}

pub(crate) fn seal_local(_context: &str, value: &[u8]) -> Result<Vec<u8>> {
    #[cfg(windows)]
    {
        Ok(protect(value, true)?.to_vec())
    }
    #[cfg(unix)]
    {
        let dir = credentials_dir();
        let seed = unix_store::load_or_create_seed(&dir)?;
        aead_seal(&seed, &dir.to_string_lossy(), _context, value)
    }
    #[cfg(not(any(unix, windows)))]
    anyhow::bail!("当前系统不支持本机历史保护")
}

pub(crate) fn open_local(_context: &str, value: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    #[cfg(windows)]
    {
        protect(value, false)
    }
    #[cfg(unix)]
    {
        let dir = credentials_dir();
        let seed = unix_store::read_seed(&dir.join(".vault-seed"))?;
        aead_open(&seed, &dir.to_string_lossy(), _context, value)
    }
    #[cfg(not(any(unix, windows)))]
    anyhow::bail!("当前系统不支持本机历史保护")
}

fn credentials_dir() -> PathBuf {
    crate::config_file_path()
        .parent()
        .unwrap()
        .join("credentials")
}

fn path(name: &str) -> PathBuf {
    credentials_dir().join(format!("{name}.bin"))
}

#[cfg(any(unix, test))]
fn derive_cred_key(seed: &[u8; 32], scope: &str, name: &str) -> Result<Zeroizing<[u8; 32]>> {
    let hk = Hkdf::<Sha256>::new(Some(b"MyNote.v3.credentials"), seed);
    let mut key = Zeroizing::new([0u8; 32]);
    let info = format!("{scope}\0{name}");
    hk.expand(info.as_bytes(), &mut *key)
        .map_err(|_| anyhow!("凭据密钥派生失败"))?;
    Ok(key)
}

#[cfg(any(unix, test))]
fn aead_seal(seed: &[u8; 32], scope: &str, name: &str, plaintext: &[u8]) -> Result<Vec<u8>> {
    let key = derive_cred_key(seed, scope, name)?;
    let cipher = XChaCha20Poly1305::new_from_slice(&*key)
        .map_err(|_| anyhow!("初始化凭据加密器失败"))?;
    let mut nonce = [0u8; 24];
    OsRng.fill_bytes(&mut nonce);
    let aad = format!("MyNote.v3:{name}");
    let ct = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: plaintext,
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| anyhow!("凭据加密失败"))?;
    let mut out = Vec::with_capacity(CRED_MAGIC.len() + nonce.len() + ct.len());
    out.extend_from_slice(CRED_MAGIC);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    Ok(out)
}

#[cfg(any(unix, test))]
fn aead_open(
    seed: &[u8; 32],
    scope: &str,
    name: &str,
    blob: &[u8],
) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(
        blob.len() >= CRED_MAGIC.len() + 24 + 16 && &blob[..4] == CRED_MAGIC,
        "凭据文件格式无效"
    );
    let key = derive_cred_key(seed, scope, name)?;
    let cipher = XChaCha20Poly1305::new_from_slice(&*key)
        .map_err(|_| anyhow!("初始化凭据解密器失败"))?;
    let nonce = XNonce::from_slice(&blob[4..28]);
    let aad = format!("MyNote.v3:{name}");
    let pt = cipher
        .decrypt(
            nonce,
            Payload {
                msg: &blob[28..],
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| anyhow!("凭据解密失败"))?;
    Ok(Zeroizing::new(pt))
}

/// Prompt-free, owner-only (`0700`/`0600`) AEAD-encrypted credential store for macOS & Linux.
///
/// Using per-user `0600` XChaCha20-Poly1305 files inside `Application Support/MyNote/credentials/`
/// avoids the macOS legacy Login Keychain ACL dialog storm on ad-hoc signed builds and upgrades,
/// while keeping `mynote` and `mynote-mcp` cleanly synchronized.
#[cfg(unix)]
mod unix_store {
    use super::{aead_open, aead_seal, credentials_dir, path};
    use anyhow::{Result, ensure};
    use rand::{RngCore, rngs::OsRng};
    use std::fs::{self, DirBuilder, OpenOptions, Permissions};
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    use std::path::Path;
    use zeroize::Zeroizing;

    fn ensure_dir(dir: &Path) -> Result<()> {
        if !dir.exists() {
            DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        }
        fs::set_permissions(dir, Permissions::from_mode(0o700))?;
        Ok(())
    }

    fn write_atomic_0600(dst: &Path, data: &[u8]) -> Result<()> {
        let parent = dst.parent().unwrap();
        ensure_dir(parent)?;
        let tmp = parent.join(format!(".tmp-{:016x}", OsRng.next_u64()));
        let res = (|| -> Result<()> {
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)?;
            f.write_all(data)?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, dst)?;
            Ok(())
        })();
        if res.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        res
    }

    pub(super) fn read_seed(seed_path: &Path) -> Result<Zeroizing<[u8; 32]>> {
        let existing = Zeroizing::new(fs::read(seed_path)?);
        ensure!(existing.len() == 32, "本地凭据种子文件已损坏");
        let mut buf = Zeroizing::new([0u8; 32]);
        buf.copy_from_slice(&existing);
        Ok(buf)
    }

    pub(super) fn load_or_create_seed(dir: &Path) -> Result<Zeroizing<[u8; 32]>> {
        ensure_dir(dir)?;
        let seed_path = dir.join(".vault-seed");
        if seed_path.exists() {
            return read_seed(&seed_path);
        }

        // Write and sync the full 32-byte seed to a 0600 temp file BEFORE publishing via
        // hard_link so concurrent mynote/mynote-mcp startups or crashes never leave a 0-byte seed.
        let mut fresh = Zeroizing::new([0u8; 32]);
        OsRng.fill_bytes(&mut *fresh);
        let tmp = dir.join(format!(".seed-tmp-{:016x}", OsRng.next_u64()));
        let prep = (|| -> Result<()> {
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)?;
            f.write_all(&*fresh)?;
            f.sync_all()?;
            Ok(())
        })();
        if let Err(e) = prep {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        let link_res = fs::hard_link(&tmp, &seed_path);
        let _ = fs::remove_file(&tmp);
        match link_res {
            Ok(()) => Ok(fresh),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => read_seed(&seed_path),
            Err(e) => Err(e.into()),
        }
    }

    pub(super) fn load(name: &str) -> Result<Zeroizing<Vec<u8>>> {
        let dir = credentials_dir();
        let raw = fs::read(path(name))?;
        let seed = read_seed(&dir.join(".vault-seed"))?;
        let scope = dir.to_string_lossy();
        aead_open(&seed, &scope, name, &raw)
    }

    pub(super) fn store(name: &str, value: &[u8]) -> Result<()> {
        let dir = credentials_dir();
        let seed = load_or_create_seed(&dir)?;
        let scope = dir.to_string_lossy();
        let sealed = aead_seal(&seed, &scope, name, value)?;
        write_atomic_0600(&path(name), &sealed)
    }
}

#[cfg(windows)]
fn protect(data: &[u8], encrypt: bool) -> Result<Zeroizing<Vec<u8>>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    use zeroize::Zeroize;
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len().try_into()?,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // DPAPI owns the output buffer until LocalFree. Use user scope only.
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        if output.pbData.is_null() {
            ensure!(output.cbData == 0, "凭据解密缓冲区无效");
            return Ok(Zeroizing::new(Vec::new()));
        }
        let buffer = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = Zeroizing::new(buffer.to_vec());
        buffer.zeroize();
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_aead_roundtrip_and_tamper_rejection() {
        let seed = [0x42u8; 32];
        let secret = b"session-token-fixture";
        let blob = aead_seal(&seed, "/tmp/mynote/credentials", "session-demo", secret).unwrap();
        assert_ne!(&blob[..], secret);
        assert_eq!(
            &aead_open(&seed, "/tmp/mynote/credentials", "session-demo", &blob)
                .unwrap()
                .as_slice(),
            &secret.as_slice()
        );
        // Wrong slot name (AAD mismatch) must fail
        assert!(aead_open(&seed, "/tmp/mynote/credentials", "other-slot", &blob).is_err());
        // Tampered ciphertext must fail
        let mut tampered = blob.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        assert!(aead_open(&seed, "/tmp/mynote/credentials", "session-demo", &tampered).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn user_protected_roundtrip() {
        let secret = b"memory-only fixture";
        let encoded = protect(secret, true).unwrap();
        assert_ne!(&encoded[..], secret);
        assert_eq!(&protect(&encoded, false).unwrap()[..], secret);
    }
}
