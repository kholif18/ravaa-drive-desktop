//! Integration test fitur riwayat versi berkas melawan server fixture
//! lokal: upload v1 lalu timpa v2 menciptakan versi lama di server;
//! daftar versi dari service harus menampilkannya, unduh salinan
//! memberi byte v1 tanpa mengubah file asli, dan pulihkan menjadikan
//! isi lokal = v1 (dengan v2 tersimpan sebagai versi baru di server,
//! jadi selalu bisa dibatalkan).

mod common;

use common::{skip_message, start_fixture};
use ravaa_drive_desktop::config::{DevConfig, TokenSource};
use ravaa_drive_desktop::engine::service::SyncService;
use std::path::Path;

fn write_local(root: &Path, rel: &str, content: &[u8]) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mkdir lokal");
    }
    std::fs::write(&path, content).expect("tulis lokal");
}

fn read_local(root: &Path, rel: &str) -> Vec<u8> {
    std::fs::read(root.join(rel)).unwrap_or_else(|e| panic!("baca {rel}: {e}"))
}

#[tokio::test]
async fn m6_riwayat_versi_list_unduh_dan_pulihkan() {
    let Some(fixture) = start_fixture().await else {
        eprintln!("{}", skip_message());
        return;
    };
    let fixture_dir = fixture.dir().to_path_buf();
    let root = fixture_dir.join("sync");
    std::fs::create_dir_all(&root).expect("mkdir root sync");

    let service = SyncService::new(DevConfig {
        server_url: fixture.base_url().to_string(),
        sync_root: root.clone(),
        token: fixture.token().to_string(),
        token_source: TokenSource::Keyring,
        state_db_path: fixture_dir.join("state.db"),
    })
    .expect("service engine");

    const V1: &[u8] = b"versi satu isi awal\n";
    const V2: &[u8] = b"versi dua isi pengganti jauh lebih panjang\n";

    // v1 ter-upload, lalu v2 menimpanya → server menyimpan v1 sebagai versi lama.
    write_local(&root, "sejarah.txt", V1);
    let report = service.sync_now().await.expect("sync v1");
    assert!(report.failures.is_empty(), "{report:?}");

    // Status harus sudah memuat berkas ini di daftar Riwayat.
    let status = service.status().await.expect("status");
    assert_eq!(status.files_synced, 1);
    assert_eq!(status.files.len(), 1);
    assert_eq!(status.files[0].path, "sejarah.txt");
    assert_eq!(status.files[0].size, Some(V1.len() as i64));

    write_local(&root, "sejarah.txt", V2);
    let report = service.sync_now().await.expect("sync v2");
    assert!(report.failures.is_empty(), "{report:?}");

    let listed = service
        .list_versions("sejarah.txt")
        .await
        .expect("daftar versi");
    assert_eq!(listed.current.file_size, V2.len() as i64);
    assert_eq!(
        listed.versions.len(),
        1,
        "v1 harus tercatat sebagai versi lama"
    );
    let v1 = &listed.versions[0];
    assert_eq!(v1.file_size, V1.len() as i64);
    assert!(v1.created_at.is_some());

    // Unduh salinan v1: file lokal terpisah, file asli tetap v2.
    let dest = service
        .download_version_copy("sejarah.txt", &v1.id)
        .await
        .expect("unduh salinan versi");
    assert!(
        dest.contains("(version "),
        "nama salinan berpola versi: {dest}"
    );
    assert_eq!(read_local(&root, &dest), V1);
    assert_eq!(read_local(&root, "sejarah.txt"), V2);

    // Pulihkan v1: isi lokal menjadi v1, salinan unduhan tetap ada.
    let exec = service
        .restore_version("sejarah.txt", &v1.id)
        .await
        .expect("pulihkan versi");
    assert!(exec.failures.is_empty(), "{exec:?}");
    assert_eq!(read_local(&root, "sejarah.txt"), V1);
    assert!(root.join(&dest).exists());

    // Sesudah pulih, siklus berikut harus settled (tidak ada kerja).
    let settled = service.sync_now().await.expect("sync settled");
    assert_eq!(settled.planned_ops, 0, "{settled:?}");
    assert!(settled.conflicts.is_empty());

    // V2 sekarang menjadi versi lama terbaru — pemulihan bisa dibatalkan.
    let listed_after = service
        .list_versions("sejarah.txt")
        .await
        .expect("daftar versi sesudah pulih");
    assert_eq!(listed_after.current.file_size, V1.len() as i64);
    assert_eq!(
        listed_after.versions[0].file_size,
        V2.len() as i64,
        "v2 harus jadi versi lama sesudah pemulihan"
    );

    // Path tak dikenal ditolak dengan pesan jelas (bukan crash).
    let err = service
        .restore_version("tidak-ada.txt", "versi-apa")
        .await
        .expect_err("path tak dikenal harus gagal");
    assert!(err.to_string().contains("no recorded entry"), "{err}");
}
