//! Sematkan folder sinkron ke sidebar file manager OS (Milestone 5+).
//!
//! Pengguna terbiasa menemukan folder sinkron di sidebar kiri file
//! manager (Places Dolphin/Nautilus, Quick Access Explorer, Favorites
//! Finder) — seperti OneDrive/Google Drive. Di model folder-lokal kita
//! penyematan itu murni bookmark ke folder yang sudah ada:
//!
//! - **Linux**: GTK bookmarks (`~/.config/gtk-3.0/bookmarks`, dibaca
//!   Nautilus/Thunar/dialog GTK) dan KDE user-places
//!   (`~/.local/share/user-places.xbel`, dibaca Dolphin/Plasma) —
//!   keduanya ditulis idempoten (tidak dobel).
//! - **Windows/macOS**: belum didukung di sini (`Ok(false)`) — Quick
//!   Access/Favorites tidak punya format berkas teks yang aman ditulis
//!   dari luar; folder default di profil pengguna tetap mudah dicari.
//!   Dicatat sebagai tindak lanjut, bukan disembunyikan.

use std::path::Path;

/// Label bookmark di sidebar.
pub const BOOKMARK_LABEL: &str = "Ravaa Drive";

#[cfg(target_os = "linux")]
fn xdg_config_home() -> std::path::PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return std::path::PathBuf::from(xdg);
        }
    }
    crate::config::expand_home(Path::new("~/.config"))
}

#[cfg(target_os = "linux")]
fn xdg_data_home() -> std::path::PathBuf {
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        if !xdg.is_empty() {
            return std::path::PathBuf::from(xdg);
        }
    }
    crate::config::expand_home(Path::new("~/.local/share"))
}

/// Percent-encode path untuk URI `file://` (ruang & non-ASCII aman).
#[cfg(target_os = "linux")]
fn file_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for byte in path.to_string_lossy().bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Tambahkan bookmark GTK bila belum ada; kembalikan true bila ditulis.
#[cfg(target_os = "linux")]
fn pin_gtk_bookmark(config_dir: &Path, target: &Path) -> std::io::Result<bool> {
    let file = config_dir.join("gtk-3.0/bookmarks");
    let uri = file_uri(target);
    let existing = std::fs::read_to_string(&file).unwrap_or_default();
    if existing.lines().any(|line| line.starts_with(&uri)) {
        return Ok(false);
    }
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut content = existing;
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    content.push_str(&format!("{uri} {BOOKMARK_LABEL}\n"));
    std::fs::write(&file, content)?;
    Ok(true)
}

/// Escape minimal untuk nilai atribut & teks XML.
#[cfg(target_os = "linux")]
fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Sisipkan bookmark KDE (XBEL) bila href-nya belum ada.
/// Berkas baru dibuat dengan kerangka XBEL minimal yang valid.
#[cfg(target_os = "linux")]
fn pin_kde_place(data_dir: &Path, target: &Path) -> std::io::Result<bool> {
    let file = data_dir.join("user-places.xbel");
    let uri = file_uri(target);
    let existing = std::fs::read_to_string(&file).unwrap_or_default();
    if existing.contains(&format!("href=\"{uri}\"")) {
        return Ok(false);
    }
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bookmark = format!(
        "  <bookmark href=\"{}\">\n    <title>{BOOKMARK_LABEL}</title>\n  </bookmark>\n",
        xml_escape(&uri)
    );
    let content = if existing.is_empty() {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <xbel xmlns=\"http://www.freedesktop.org\" xmlns:kde=\"http://www.kde.org\">\n\
             {bookmark}</xbel>\n"
        )
    } else if let Some(pos) = existing.rfind("</xbel>") {
        let (head, tail) = existing.split_at(pos);
        format!("{head}{bookmark}{tail}")
    } else {
        // Berkas ada tapi bukan XBEL yang bisa disisipi — jangan rusak.
        return Ok(false);
    };
    std::fs::write(&file, content)?;
    Ok(true)
}

/// Sematkan `target` ke sidebar file manager bila platform mendukung.
/// Mengembalikan `true` bila ada bookmark yang ditulis/dipastikan.
pub fn pin_to_file_manager_sidebar(target: &Path) -> Result<bool, std::io::Error> {
    #[cfg(target_os = "linux")]
    {
        let gtk = pin_gtk_bookmark(&xdg_config_home(), target)?;
        let kde = pin_kde_place(&xdg_data_home(), target)?;
        Ok(gtk || kde)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = target;
        Ok(false)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn gtk_bookmark_ditulis_idempoten() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = Path::new("/home/pengguna/Ravaa Drive");
        assert!(pin_gtk_bookmark(dir.path(), target).expect("tulis"));
        let content = std::fs::read_to_string(dir.path().join("gtk-3.0/bookmarks")).expect("baca");
        assert!(content.contains("file:///home/pengguna/Ravaa%20Drive Ravaa Drive"));
        assert!(
            !pin_gtk_bookmark(dir.path(), target).expect("tulis kedua"),
            "kedua tidak boleh mendobel"
        );
    }

    #[test]
    fn kde_place_disisipkan_ke_xbel_baru_dan_lama() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = Path::new("/home/pengguna/Ravaa Drive");
        assert!(pin_kde_place(dir.path(), target).expect("tulis baru"));
        let content = std::fs::read_to_string(dir.path().join("user-places.xbel")).expect("baca");
        assert!(content.contains("<xbel"), "{content}");
        assert!(content.contains("Ravaa%20Drive"), "{content}");
        assert!(!pin_kde_place(dir.path(), target).expect("tulis kedua"));

        // Berkas lama dengan bookmark lain: sisip sebelum </xbel>, isi lama utuh.
        let other = dir.path().join("user-places.xbel");
        std::fs::write(
            &other,
            "<?xml version=\"1.0\"?>\n<xbel>\n  <bookmark href=\"file:///home/pengguna/Lain\"><title>Lain</title></bookmark>\n</xbel>\n",
        )
        .expect("tulis xbel lama");
        let target2 = Path::new("/home/pengguna/Dokumen");
        assert!(pin_kde_place(dir.path(), target2).expect("sisip"));
        let updated = std::fs::read_to_string(&other).expect("baca ulang");
        assert!(
            updated.contains("file:///home/pengguna/Lain"),
            "bookmark lama hilang: {updated}"
        );
        assert!(
            updated.contains("file:///home/pengguna/Dokumen"),
            "{updated}"
        );
    }
}
