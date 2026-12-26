pub mod app_lock;
pub mod backup;
pub mod clients;
pub mod clock;
pub mod config;
pub mod credentials;
pub mod crypto;
pub mod frontmatter;
pub mod history;
pub mod key_manager;
pub mod knowledge;
mod locations;
pub mod mcp;
pub mod models;
pub mod review;
pub mod secure_vault;
pub mod snapshot;
pub mod todos;
pub mod vault;

pub use backup::{
    BackupManifest, BackupRunResult, RemoteBackupItem, RestoreSummary, compute_vault_fingerprint,
    create_backup_archive, delete_remote_backup, format_bytes, list_remote_backups,
    restore_backup_archive, restore_remote_backup, run_backup, test_backup_connection,
};
pub use config::{
    AppConfig, BackupConfig, BackupInterval, BackupProviderKind, DesktopCardState, GitBackupConfig,
    GitHostKind, LocalBackupConfig, S3BackupConfig, ShortcutConfig, SpaceApiConfig,
    WebDavBackupConfig, config_file_path, format_shortcut_display, format_shortcut_display_for,
    generate_token, normalize_shortcut,
};
pub use crypto::{decrypt_note_body, encrypt_note_body, is_encrypted_payload};
pub use mcp::handle_mcp_payload;
pub use models::{
    ApiLogEntry, CreateNoteInput, FolderInfo, Note, NoteSummary, SearchFilter, TagInfo,
    UpdateNoteInput, VaultEvent,
};
pub use todos::TodoRecord;
pub use vault::{MigrationReport, Vault, VaultMigrationState, copy_vault_contents, migrate_vault};
