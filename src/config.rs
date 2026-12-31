//! Konfigurasi dev (Milestone 0): URL server, folder lokal, token.
//!
//! Token di M0 hanya boleh datang dari env (`RAVA_TOKEN`) atau file
//! `rt.txt` mode 600 — **bukan** keyring; itu pekerjaan Milestone 2.
//! File token yang izinnya terlalu terbuka ditolak keras di Unix,
//! karena token `ravaa_…` memberi akses drive penuh atas nama pemiliknya.
//!
//! Nilai token tidak pernah masuk `Debug`/pesan error (lihat implementasi
//! `Debug` manual [`DevConfig`] di bawah).

use std::fmt;
use std::path::{Path, PathBuf};

/// Sumber token yang terpakai (untuk status UI — isinya tidak pernah ditampilkan).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TokenSource {
    /// Belum diatur (UI pertama kali jalan — Pengaturan akan meminta token).
    None,
    /// Variabel lingkungan `RAVA_TOKEN`.
    Env,
    /// Keyring OS (Milestone 2; tempat resmi token perangkat).
    Keyring,
    /// File dev `rt.txt` mode 600 (sisa jalur dev).
    File,
}

impl TokenSource {
    /// Label Bahasa Indonesia untuk UI/status.
    pub fn label(self) -> &'static str {
        match self {
            TokenSource::None => "belum diatur",
            TokenSource::Env => "environment",
            TokenSource::Keyring => "keyring OS",
            TokenSource::File => "file dev rt.txt",
        }
    }
}

/// Nama variabel lingkungan yang dikenali config dev.
pub const ENV_SERVER_URL: &str = "RAVA_SERVER_URL";
/// Lihat [`ENV_SERVER_URL`].
pub const ENV_TOKEN: &str = "RAVA_TOKEN";
/// Path file token bila tidak memakai [`ENV_TOKEN`] (isi: token saja).
pub const ENV_TOKEN_FILE: &str = "RAVA_TOKEN_FILE";
/// Folder sinkron lokal bila tidak memakai default `~/Ravaa Drive`.
pub const ENV_SYNC_DIR: &str = "RAVA_SYNC_DIR";
/// Path state DB bila tidak memakai default per-OS.
pub const ENV_STATE_DB: &str = "RAVA_STATE_DB";

/// Default server dev lokal (port default server `ravaa-drive-rs`).
pub const DEFAULT_SERVER_URL: &str = "http://127.0.0.1:2713";
/// Nama file token dev di working directory.
const DEFAULT_TOKEN_FILE_NAME: &str = "rt.txt";

/// Error konfigurasi dev. Pesan **tidak** pernah memuat token.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// Token tidak ditemukan di env maupun file.
    #[error("token tidak ditemukan: set {ENV_TOKEN}, simpan via `token set` (keyring OS), atau buat file {DEFAULT_TOKEN_FILE_NAME} (mode 600)")]
    TokenNotFound,
    /// File token ada tetapi isinya kosong setelah di-trim.
    #[error("file token {0} kosong")]
    TokenFileEmpty(PathBuf),
    /// File token izinnya terlalu terbuka untuk token drive penuh.
    #[error("file token {0} izinnya terlalu terbuka (harus 600, tanpa akses group/other) — jalankan: chmod 600 {0:?}")]
    TokenFileTooOpen(PathBuf),
    /// Gagal membaca file token.
    #[error("gagal membaca file token {path}: {source}")]
    TokenFileRead {
        /// Path file token yang gagal dibaca.
        path: PathBuf,
        /// Penyebab dari OS.
        #[source]
        source: std::io::Error,
    },
}

/// Konfigurasi dev untuk menjalankan engine/CLI lokal.
///
/// `Debug` disengaja merahasiakan token: struct ini bisa saja ikut ke log
/// saat debugging, dan token di log = token bocor.
#[derive(Clone)]
pub struct DevConfig {
    /// URL dasar server, tanpa slash penutup (mis. `https://drive.example`).
    pub server_url: String,
    /// Folder lokal yang disinkronkan (path benar-benar ada di disk).
    pub sync_root: PathBuf,
    /// Token Bearer `ravaa_…` per perangkat. Hanya hidup di memori;
    /// tidak pernah di-log atau ditulis ke state DB.
    pub token: String,
    /// Dari mana token dimuat (env/keyring/file) — hanya untuk status.
    pub token_source: TokenSource,
    /// Path file SQLite state lokal (`entries` + `queue` + `meta`).
    pub state_db_path: PathBuf,
}

impl fmt::Debug for DevConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DevConfig")
            .field("server_url", &self.server_url)
            .field("sync_root", &self.sync_root)
            .field("token", &"<redacted>")
            .field("token_source", &self.token_source.label())
            .field("state_db_path", &self.state_db_path)
            .finish()
    }
}

impl DevConfig {
    /// Baca konfigurasi dari environment (dengan fallback di bawah).
    ///
    /// Urutan sumber token: [`ENV_TOKEN`] → keyring OS → file
    /// [`ENV_TOKEN_FILE`] → `./rt.txt`. Keyring yang sedang tidak
    /// tersedia (sesi headless) tidak menggagalkan config — jalur file
    /// dev tetap dicoba. Variabel lain: [`ENV_SERVER_URL`],
    /// [`ENV_SYNC_DIR`], [`ENV_STATE_DB`] menimpa default per-OS.
    pub fn from_env() -> Result<Self, ConfigError> {
        let server_url =
            env_nonempty(ENV_SERVER_URL).unwrap_or_else(|| DEFAULT_SERVER_URL.to_string());
        let sync_root = env_nonempty(ENV_SYNC_DIR)
            .map(|s| expand_home(Path::new(&s)))
            .unwrap_or_else(|| expand_home(Path::new("~/Ravaa Drive")));
        let state_db_path = env_nonempty(ENV_STATE_DB)
            .map(|s| expand_home(Path::new(&s)))
            .unwrap_or_else(default_state_db_path);

        let server_url = trim_trailing_slash(&server_url);
        let (token, token_source) = match env_nonempty(ENV_TOKEN) {
            Some(t) => (t.trim().to_string(), TokenSource::Env),
            None => match crate::token_store::get_token(&server_url) {
                Ok(Some(t)) if !t.trim().is_empty() => (t.trim().to_string(), TokenSource::Keyring),
                _ => {
                    let token_file = env_nonempty(ENV_TOKEN_FILE)
                        .map(PathBuf::from)
                        .unwrap_or_else(|| PathBuf::from(DEFAULT_TOKEN_FILE_NAME));
                    if token_file.is_file() {
                        (load_token_file(&token_file)?, TokenSource::File)
                    } else {
                        return Err(ConfigError::TokenNotFound);
                    }
                }
            },
        };
        if token.is_empty() {
            return Err(ConfigError::TokenNotFound);
        }

        Ok(Self {
            server_url,
            sync_root,
            token,
            token_source,
            state_db_path,
        })
    }
}

/// Nilai env yang ada dan tidak hanya whitespace.
fn env_nonempty(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

/// Buang semua `/` penutup agar penggabungan path API tidak dobel slash.
pub fn trim_trailing_slash(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        url.trim().to_string()
    } else {
        trimmed.to_string()
    }
}

/// Perluas prefiks `~/` dengan `$HOME` (Unix) / `%USERPROFILE%` (Windows).
/// Path tanpa `~` dikembalikan apa adanya.
pub fn expand_home(path: &Path) -> PathBuf {
    if let Ok(rest) = path.strip_prefix("~") {
        if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
            if !home.is_empty() {
                return PathBuf::from(home).join(rest);
            }
        }
    }
    path.to_path_buf()
}

/// Path default state DB per-OS (spec §2):
/// Linux `~/.local/share/ravaa-drive/state.db`, Windows
/// `%APPDATA%\RavaaDrive\state.db`, macOS
/// `~/Library/Application Support/RavaaDrive/state.db`.
pub fn default_state_db_path() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            if !appdata.is_empty() {
                return PathBuf::from(appdata).join("RavaaDrive").join("state.db");
            }
        }
        expand_home(Path::new("~/AppData/Roaming/RavaaDrive/state.db"))
    }
    #[cfg(target_os = "macos")]
    {
        expand_home(Path::new(
            "~/Library/Application Support/RavaaDrive/state.db",
        ))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
            if !xdg.is_empty() {
                return PathBuf::from(xdg).join("ravaa-drive").join("state.db");
            }
        }
        expand_home(Path::new("~/.local/share/ravaa-drive/state.db"))
    }
}

/// Baca token dari file (isi file = token saja, whitespace tepi dibuang).
///
/// Di Unix, file dengan izin group/other (mis. 644) **ditolak**: token
/// drive penuh tidak boleh terbaca akun lain di mesin yang sama.
pub fn load_token_file(path: &Path) -> Result<String, ConfigError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = std::fs::metadata(path).map_err(|source| ConfigError::TokenFileRead {
            path: path.to_path_buf(),
            source,
        })?;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(ConfigError::TokenFileTooOpen(path.to_path_buf()));
        }
    }
    let raw = std::fs::read_to_string(path).map_err(|source| ConfigError::TokenFileRead {
        path: path.to_path_buf(),
        source,
    })?;
    let token = raw.trim().to_string();
    if token.is_empty() {
        return Err(ConfigError::TokenFileEmpty(path.to_path_buf()));
    }
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn trim_slash_penutup() {
        assert_eq!(
            trim_trailing_slash("https://drive.example/"),
            "https://drive.example"
        );
        assert_eq!(
            trim_trailing_slash("https://drive.example///"),
            "https://drive.example"
        );
        assert_eq!(
            trim_trailing_slash("http://127.0.0.1:2713"),
            "http://127.0.0.1:2713"
        );
    }

    #[test]
    fn debug_tidak_bocorkan_token() {
        let cfg = DevConfig {
            server_url: "http://127.0.0.1:2713".into(),
            sync_root: PathBuf::from("/tmp/sync"),
            token: "ravaa_RAHASIA123".into(),
            token_source: TokenSource::Keyring,
            state_db_path: PathBuf::from("/tmp/state.db"),
        };
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("RAHASIA123"), "token bocor ke Debug: {dbg}");
        assert!(dbg.contains("<redacted>"));
    }

    #[test]
    fn baca_token_file_dan_trim() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("rt.txt");
        let mut f = std::fs::File::create(&file).expect("buat rt.txt");
        writeln!(f, "  ravaa_abc123  ").expect("tulis");
        drop(f);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600))
                .expect("chmod 600");
        }
        assert_eq!(load_token_file(&file).expect("baca token"), "ravaa_abc123");
    }

    #[cfg(unix)]
    #[test]
    fn tolak_token_file_terbuka() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("rt.txt");
        std::fs::write(&file, "ravaa_abc123").expect("tulis");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).expect("chmod 644");
        assert!(matches!(
            load_token_file(&file),
            Err(ConfigError::TokenFileTooOpen(_))
        ));
    }

    #[test]
    fn tolak_token_file_kosong() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("rt.txt");
        std::fs::write(&file, "  \n").expect("tulis");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600))
                .expect("chmod 600");
        }
        assert!(matches!(
            load_token_file(&file),
            Err(ConfigError::TokenFileEmpty(_))
        ));
    }
}
