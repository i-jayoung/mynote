//! Device-local UI lock. Never include its verifier in a vault or synced desktop settings.
use crate::config::AppConfig;
use anyhow::{Result, anyhow, ensure};
use argon2::{
    Argon2,
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, io::ErrorKind, path::Path};

#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Options {
    pub minutes: u32,
    pub startup: bool,
    pub tray: bool,
    pub screen: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            minutes: 5,
            startup: true,
            tray: false,
            screen: true,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
pub struct Profile {
    verifier: Option<String>,
    pub options: Options,
}

pub fn scope(c: &AppConfig) -> String {
    if c.local_path.is_none() {
        return "local".into();
    }
    let key = format!("{}\0{}", c.server, c.username);
    format!("cloud-{:x}", Sha256::digest(key))
}

impl Profile {
    pub fn load(path: &Path) -> Result<Self> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.into()),
        };
        let profile: Self = serde_json::from_slice(&bytes)?;
        if let Some(hash) = &profile.verifier {
            let parsed = PasswordHash::new(hash).map_err(|_| anyhow!("应用锁配置无效"))?;
            ensure!(
                parsed.algorithm.as_str() == "argon2id"
                    && parsed.hash.is_some()
                    && parsed.salt.is_some(),
                "应用锁配置无效"
            );
        }
        Ok(profile)
    }

    pub fn enabled(&self) -> bool {
        self.verifier.is_some()
    }

    pub fn verify(&self, password: &str) -> bool {
        self.verifier
            .as_deref()
            .and_then(|s| PasswordHash::new(s).ok())
            .is_some_and(|hash| {
                Argon2::default()
                    .verify_password(password.as_bytes(), &hash)
                    .is_ok()
            })
    }

    // The caller authenticates the current password before any change.
    pub fn save(
        &mut self,
        path: &Path,
        options: Options,
        password: Option<&str>,
        disable: bool,
    ) -> Result<()> {
        let verifier = if disable {
            None
        } else if let Some(pass) = password {
            ensure!(pass.trim().chars().count() >= 6, "密码至少需要 6 个字符");
            let salt = SaltString::generate(&mut rand::rngs::OsRng);
            Some(
                Argon2::default()
                    .hash_password(pass.as_bytes(), &salt)
                    .map_err(|_| anyhow!("无法设置应用锁密码"))?
                    .to_string(),
            )
        } else {
            ensure!(self.enabled(), "请设置密码");
            self.verifier.clone()
        };
        let next = Self { verifier, options };
        crate::secure_vault::atomic(path, &serde_json::to_vec(&next)?)?;
        *self = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_cloud_and_accounts_have_independent_locks() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut cfg = AppConfig::default();
        let local = dir.path().join(scope(&cfg));
        cfg.local_path = Some(dir.path().into());
        cfg.server = "https://example.invalid".into();
        cfg.username = "one".into();
        let first = dir.path().join(scope(&cfg));
        cfg.username = "two".into();
        let second = dir.path().join(scope(&cfg));
        assert_ne!(first, second);
        assert_ne!(local, first);
        let mut profile = Profile::load(&local)?;
        let options = Options::default();
        assert!(profile.save(&local, options, Some("short"), false).is_err());
        profile.save(&local, options, Some("test-local"), false)?;
        let mut cloud = Profile::load(&first)?;
        assert!(!cloud.enabled());
        cloud.save(
            &first,
            Options {
                minutes: 15,
                ..options
            },
            Some("test-cloud"),
            false,
        )?;
        assert!(!Profile::load(&second)?.enabled());
        let local_profile = Profile::load(&local)?;
        assert!(local_profile.verify("test-local"));
        assert!(!local_profile.verify("test-cloud"));
        assert_eq!(local_profile.options.minutes, 5);
        assert_eq!(Profile::load(&first)?.options.minutes, 15);
        assert!(!fs::read_to_string(&local)?.contains("test-local"));
        profile.save(&local, options, None, true)?;
        assert!(!Profile::load(&local)?.enabled());
        assert!(Profile::load(&first)?.verify("test-cloud"));
        fs::write(&second, br#"{"verifier":"bad"}"#)?;
        assert!(Profile::load(&second).is_err());
        Ok(())
    }
}
