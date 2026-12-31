//! Penyimpanan token di keyring OS (Milestone 2).
//!
//! Token `ravaa_…` adalah akses drive penuh, jadi tempatnya bukan file
//! biasa: Windows Credential Manager (DPAPI), Linux Secret Service
//! (`ksecretd`/`gnome-keyring` via D-Bus), macOS Keychain. File `rt.txt`
//! mode 600 hanya sisa jalur dev (lihat [`crate::config`]) dan sekarang
//! adalah prioritas **terakhir** setelah env dan keyring.
//!
//! Satu entri per URL server: account = URL server ternormalisasi,
//! sehingga token untuk server A tidak pernah terpakai ke server B
//! (token lokal tidak berlaku di server lain — 401 yang benar).
//!
//! Token tidak pernah masuk `Debug`/pesan error modul ini.

/// Nama service keyring (terlihat di Credential Manager / Seahorse / Kwallet).
pub const KEYRING_SERVICE: &str = "ravaa-drive-desktop";

/// Error penyimpanan keyring.
#[derive(Debug, thiserror::Error)]
pub enum TokenStoreError {
    /// Keyring OS mengembalikan error (backend tak tersedia, terkunci, …).
    /// Pesan keyring sendiri tidak memuat kredensial.
    #[error("keyring OS: {0}")]
    Keyring(#[from] keyring::Error),
    /// Token yang akan disimpan kosong.
    #[error("token kosong tidak disimpan ke keyring")]
    EmptyToken,
}

/// Akun keyring untuk satu server (URL tanpa slash penutup).
fn account_for(server_url: &str) -> String {
    server_url.trim().trim_end_matches('/').to_string()
}

/// Pesan Bahasa Indonesia untuk kegagalan keyring saat tampil di UI.
/// Kegagalan platform (Secret Service mati/terkunci, D-Bus menolak)
/// diterjemahkan menjadi petunjuk perbaikan, bukan teks mentah D-Bus.
pub fn friendly_message(err: &TokenStoreError) -> String {
    match err {
        TokenStoreError::Keyring(keyring::Error::PlatformFailure(_))
        | TokenStoreError::Keyring(keyring::Error::NoStorageAccess(_)) => {
            "Keyring OS tidak bisa diakses — pastikan Secret Service \
             (gnome-keyring/KWallet) sedang berjalan dan sesi desktop aktif, \
             lalu coba lagi"
                .to_string()
        }
        TokenStoreError::Keyring(other) => format!("keyring OS: {other}"),
        TokenStoreError::EmptyToken => "token kosong tidak disimpan ke keyring".to_string(),
    }
}

fn entry_for(server_url: &str) -> Result<keyring::Entry, TokenStoreError> {
    Ok(keyring::Entry::new(
        KEYRING_SERVICE,
        &account_for(server_url),
    )?)
}

/// Simpan (atau timpa) token perangkat untuk `server_url` di keyring OS.
pub fn set_token(server_url: &str, token: &str) -> Result<(), TokenStoreError> {
    let token = token.trim();
    if token.is_empty() {
        return Err(TokenStoreError::EmptyToken);
    }
    entry_for(server_url)?.set_password(token)?;
    Ok(())
}

/// Ambil token perangkat untuk `server_url`; `None` bila belum disimpan.
pub fn get_token(server_url: &str) -> Result<Option<String>, TokenStoreError> {
    match entry_for(server_url)?.get_password() {
        Ok(token) => Ok(Some(token)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(err) => Err(TokenStoreError::Keyring(err)),
    }
}

/// Hapus token perangkat untuk `server_url`; `true` bila memang ada.
pub fn delete_token(server_url: &str) -> Result<bool, TokenStoreError> {
    match entry_for(server_url)?.delete_credential() {
        Ok(()) => Ok(true),
        Err(keyring::Error::NoEntry) => Ok(false),
        Err(err) => Err(TokenStoreError::Keyring(err)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn akun_normalisasi_slash_penutup() {
        assert_eq!(
            account_for("https://drive.example/"),
            "https://drive.example"
        );
        assert_eq!(
            account_for("http://127.0.0.1:2713"),
            "http://127.0.0.1:2713"
        );
    }

    #[test]
    fn pesan_keyring_ramah_pengguna() {
        let platform = TokenStoreError::Keyring(keyring::Error::PlatformFailure(Box::new(
            std::io::Error::new(std::io::ErrorKind::Other, "dbus mati"),
        )));
        let msg = friendly_message(&platform);
        assert!(msg.contains("Keyring OS tidak bisa diakses"), "{msg}");
        assert!(msg.contains("Secret Service"), "{msg}");

        let no_entry = TokenStoreError::Keyring(keyring::Error::NoEntry);
        assert!(friendly_message(&no_entry).contains("keyring OS:"));
        assert_eq!(
            friendly_message(&TokenStoreError::EmptyToken),
            "token kosong tidak disimpan ke keyring"
        );
    }

    #[test]
    fn token_kosong_ditolak() {
        assert!(matches!(
            set_token("http://127.0.0.1:9", "  "),
            Err(TokenStoreError::EmptyToken)
        ));
    }

    #[test]
    fn roundtrip_keyring_bila_backend_tersedia() {
        // Akun unik per run test agar tidak menimpa token dev sungguhan.
        let unique = format!(
            "http://127.0.0.1:9/test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        // Di lingkungan tanpa secret-service (CI headless), backend akan
        // gagal dengan jelas — itu bukan kegagalan logika modul ini,
        // jadi test melewatkan diri dengan pesan, bukan gagal semu.
        if let Err(e) = set_token(&unique, "ravaa_test_roundtrip") {
            eprintln!("SKIP roundtrip keyring (backend tak tersedia di sesi ini): {e}");
            return;
        }
        let got = get_token(&unique)
            .expect("get token test")
            .expect("token ada");
        assert_eq!(got, "ravaa_test_roundtrip");
        assert!(delete_token(&unique).expect("delete token test"));
        assert_eq!(get_token(&unique).expect("get sesudah hapus"), None);
        assert!(!delete_token(&unique).expect("delete kedua"));
    }
}
