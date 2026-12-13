use anyhow::{Result, ensure};
use zeroize::Zeroizing;

pub fn load(name: &str) -> Result<Zeroizing<Vec<u8>>> {
    validate(name)?;
    #[cfg(windows)]
    {
        protect(&std::fs::read(path(name))?, false)
    }
    #[cfg(target_os = "macos")]
    {
        Ok(Zeroizing::new(
            security_framework::passwords::get_generic_password("MyNote.v3", name)?,
        ))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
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
    #[cfg(target_os = "macos")]
    security_framework::passwords::set_generic_password("MyNote.v3", name, value)?;
    ensure!(load(name)?.as_slice() == value, "保存凭据验证失败");
    Ok(())
}
#[cfg(windows)]
fn path(name: &str) -> std::path::PathBuf {
    crate::config_file_path()
        .parent()
        .unwrap()
        .join("credentials")
        .join(format!("{name}.bin"))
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

#[cfg(all(test, windows))]
#[test]
fn user_protected_roundtrip() {
    let secret = b"memory-only fixture";
    let encoded = protect(secret, true).unwrap();
    assert_ne!(&encoded[..], secret);
    assert_eq!(&protect(&encoded, false).unwrap()[..], secret);
}
