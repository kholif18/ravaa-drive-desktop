//! Autostart saat login (Milestone 2) — **bukan** service.
//!
//! Aplikasi desktop ini berjalan sebagai aplikasi user biasa yang
//! menyala mengikuti login, bukan daemon/service sistem:
//! - Linux: file `.desktop` di `~/.config/autostart/` (standar XDG,
//!   didukung KDE/GNOME/dll. — berisi path binary yang sedang berjalan);
//! - Windows: nilai `Run` di registry user (`HKCU\...\Run`) lewat
//!   `reg.exe` — per-user, tanpa perlu admin;
//! - macOS: LaunchAgent di `~/Library/LaunchAgents/` (dibaca launchd
//!   saat login; platform menyusul, file-nya sudah dibuat benar).
//!
//! Path binary diambil dari executable yang sedang jalan: autostart
//! yang dipasang dari build debug akan menunjuk binary debug — itu
//! jujur dan memang perilaku yang diinginkan saat pengembangan.

use std::path::{Path, PathBuf};

/// Nama aplikasi untuk entri autostart.
pub const APP_NAME: &str = "Ravaa Drive Desktop";
/// Nama nilai/file autostart.
pub const AUTOSTART_NAME: &str = "RavaaDriveDesktop";

/// Error autostart.
#[derive(Debug, thiserror::Error)]
pub enum AutostartError {
    /// Error IO saat menulis/menghapus file autostart.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Perintah/platform tidak mendukung atau gagal.
    #[error("autostart: {0}")]
    Message(String),
}

/// Pasang atau lepas autostart untuk binary di `exec_path`.
pub fn set_enabled(enabled: bool, exec_path: &Path) -> Result<(), AutostartError> {
    #[cfg(target_os = "linux")]
    {
        let dir = linux_config_dir();
        linux_set_enabled(&dir, exec_path, enabled)
    }
    #[cfg(target_os = "windows")]
    {
        windows_set_enabled(exec_path, enabled)
    }
    #[cfg(target_os = "macos")]
    {
        let dir = crate::config::expand_home(Path::new("~/Library/LaunchAgents"));
        macos_set_enabled(&dir, exec_path, enabled)
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        let _ = (enabled, exec_path);
        Err(AutostartError::Message(
            "platform ini belum didukung autostart".to_string(),
        ))
    }
}

/// Apakah autostart saat ini aktif untuk binary di `exec_path`?
pub fn is_enabled(exec_path: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        linux_is_enabled(&linux_config_dir(), exec_path)
    }
    #[cfg(target_os = "windows")]
    {
        windows_is_enabled(exec_path)
    }
    #[cfg(target_os = "macos")]
    {
        macos_is_enabled(&crate::config::expand_home(Path::new(
            "~/Library/LaunchAgents",
        )))
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        let _ = exec_path;
        false
    }
}

/// Pilih path yang ditulis ke entry autostart: di dalam AppImage,
/// `current_exe` menunjuk ke mount sementara (`/tmp/.mount_…`) yang
/// hilang sesudah aplikasi keluar — yang stabil adalah file
/// `.AppImage` itu sendiri dari env `APPIMAGE` yang diset runtime.
fn resolve_exec_path(appimage: Option<PathBuf>, current: PathBuf) -> PathBuf {
    match appimage {
        Some(path) if !path.as_os_str().is_empty() => path,
        _ => current,
    }
}

/// Path executable yang sedang berjalan (untuk `Exec=`/registry).
pub fn current_exe_path() -> Result<PathBuf, AutostartError> {
    let appimage = std::env::var_os("APPIMAGE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    Ok(resolve_exec_path(appimage, std::env::current_exe()?))
}

// ── Linux (.desktop XDG) ─────────────────────────────────────────────

#[cfg(target_os = "linux")]
fn linux_config_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg);
        }
    }
    crate::config::expand_home(Path::new("~/.config"))
}

#[cfg(target_os = "linux")]
fn linux_file(config_dir: &Path) -> PathBuf {
    config_dir
        .join("autostart")
        .join("ravaa-drive-desktop.desktop")
}

#[cfg(target_os = "linux")]
fn linux_desktop_content(exec_path: &Path) -> String {
    // Nilai Exec di-quote: path Windows/Linux sering berisi spasi.
    let exec = exec_path
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={APP_NAME}\n\
         Comment=Sinkronisasi dua arah Ravaa Drive (folder lokal + API server)\n\
         Exec=\"{exec}\" --hidden\n\
         Terminal=false\n\
         X-GNOME-Autostart-enabled=true\n\
         Categories=Network;FileTools;\n"
    )
}

#[cfg(target_os = "linux")]
fn linux_set_enabled(
    config_dir: &Path,
    exec_path: &Path,
    enabled: bool,
) -> Result<(), AutostartError> {
    let file = linux_file(config_dir);
    if enabled {
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&file, linux_desktop_content(exec_path))?;
    } else {
        match std::fs::remove_file(&file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(AutostartError::Io(e)),
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn linux_is_enabled(config_dir: &Path, exec_path: &Path) -> bool {
    let file = linux_file(config_dir);
    match std::fs::read_to_string(&file) {
        Ok(content) => {
            !content.contains("X-GNOME-Autostart-enabled=false")
                && content.contains(&exec_path.display().to_string())
        }
        Err(_) => false,
    }
}

// ── Windows (registry Run per-user) ──────────────────────────────────

#[cfg(target_os = "windows")]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

#[cfg(target_os = "windows")]
fn windows_set_enabled(exec_path: &Path, enabled: bool) -> Result<(), AutostartError> {
    let mut cmd = std::process::Command::new("reg");
    if enabled {
        // Nilai Run berisi path berekstensi .exe (biasanya tanpa spasi
        // untuk binary kita); tetap bungkus tanda kutip agar aman.
        let value = format!("\"{}\" --hidden", exec_path.display());
        cmd.args([
            "add",
            RUN_KEY,
            "/v",
            AUTOSTART_NAME,
            "/t",
            "REG_SZ",
            "/d",
            &value,
            "/f",
        ]);
    } else {
        cmd.args(["delete", RUN_KEY, "/v", AUTOSTART_NAME, "/f"]);
    }
    let output = cmd.output()?;
    if output.status.success() || !enabled {
        Ok(())
    } else {
        Err(AutostartError::Message(format!(
            "reg.exe gagal ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }
}

#[cfg(target_os = "windows")]
fn windows_is_enabled(exec_path: &Path) -> bool {
    let output = std::process::Command::new("reg")
        .args(["query", RUN_KEY, "/v", AUTOSTART_NAME])
        .output();
    match output {
        Ok(out) if out.status.success() => {
            String::from_utf8_lossy(&out.stdout).contains(&exec_path.display().to_string())
        }
        _ => false,
    }
}

// ── macOS (LaunchAgent) ──────────────────────────────────────────────

#[cfg(target_os = "macos")]
fn macos_plist_file(dir: &Path) -> PathBuf {
    dir.join("com.ravaa.drive-desktop.plist")
}

#[cfg(target_os = "macos")]
fn macos_plist_content(exec_path: &Path) -> String {
    let exec = exec_path
        .display()
        .to_string()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n\
         \t<key>Label</key><string>com.ravaa.drive-desktop</string>\n\
         \t<key>ProgramArguments</key>\n\t<array><string>{exec}</string><string>--hidden</string></array>\n\
         \t<key>RunAtLoad</key><true/>\n\
         </dict>\n</plist>\n"
    )
}

#[cfg(target_os = "macos")]
fn macos_set_enabled(dir: &Path, exec_path: &Path, enabled: bool) -> Result<(), AutostartError> {
    let file = macos_plist_file(dir);
    if enabled {
        std::fs::create_dir_all(dir)?;
        std::fs::write(&file, macos_plist_content(exec_path))?;
    } else {
        match std::fs::remove_file(&file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(AutostartError::Io(e)),
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn macos_is_enabled(dir: &Path) -> bool {
    macos_plist_file(dir).is_file()
}

#[test]
fn exec_path_menurut_appimage() {
    // Di dalam AppImage: file .AppImage yang stabil menang.
    assert_eq!(
        resolve_exec_path(
            Some(PathBuf::from("/home/u/Applications/RavaaDrive.AppImage")),
            PathBuf::from("/tmp/.mount_RavaaAb/ravaa-drive-desktop-tauri")
        ),
        PathBuf::from("/home/u/Applications/RavaaDrive.AppImage")
    );
    // Di luar AppImage: executable biasa.
    assert_eq!(
        resolve_exec_path(None, PathBuf::from("/usr/bin/ravaa-drive-desktop-tauri")),
        PathBuf::from("/usr/bin/ravaa-drive-desktop-tauri")
    );
    assert_eq!(
        resolve_exec_path(Some(PathBuf::new()), PathBuf::from("/usr/bin/app")),
        PathBuf::from("/usr/bin/app")
    );
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn autostart_linux_tulis_cek_hapus() {
        let dir = tempfile::tempdir().expect("tempdir");
        let exec = Path::new("/home/pengguna/.local/bin/ravaa drive desktop");
        assert!(!linux_is_enabled(dir.path(), exec));

        linux_set_enabled(dir.path(), exec, true).expect("pasang autostart");
        let file = linux_file(dir.path());
        let content = std::fs::read_to_string(&file).expect("baca .desktop");
        assert!(content.contains("Type=Application"));
        assert!(content.contains("X-GNOME-Autostart-enabled=true"));
        assert!(
            content.contains(" --hidden"),
            "autostart harus mulai tersembunyi di tray: {content}"
        );
        assert!(
            content.contains("ravaa drive desktop"),
            "Exec harus berisi path"
        );
        assert!(linux_is_enabled(dir.path(), exec));

        linux_set_enabled(dir.path(), exec, false).expect("lepas autostart");
        assert!(!file.exists());
        assert!(!linux_is_enabled(dir.path(), exec));
        // Lepas dua kali tetap aman (idempotent).
        linux_set_enabled(dir.path(), exec, false).expect("lepas kedua");
    }
}
