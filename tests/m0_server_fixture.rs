//! Integration test Milestone 0 melawan **server fixture lokal sungguhan**
//! (binary `ravaa-drive` dari repo server — harness di `tests/common/`).
//!
//! Diuji di sini (gerbang M0): mobile-login → token, `me`, mapping 401,
//! buat folder, upload multipart, listing rekursif (`fileSize` string,
//! `updatedAt`, folder kosong), download raw + Range resume, dan
//! pagination >100 file + >100 subfolder pada satu folder (kasus quirk
//! cursor server yang bisa memotong subfolder — lihat `client.rs`).

mod common;

use common::{skip_message, start_fixture, FIXTURE_EMAIL};
use ravaa_drive_desktop::client::{ClientError, ServerClient};

#[tokio::test]
async fn m0_kontrak_api_vs_server_fixture_lokal() {
    let Some(fixture) = start_fixture().await else {
        eprintln!("{}", skip_message());
        return;
    };
    let client = fixture.client();
    let base_dir = fixture.dir().to_path_buf();

    let me = client.me().await.expect("GET /api/auth/me");
    assert_eq!(me.email, FIXTURE_EMAIL);
    assert!(!me.id.is_empty());

    // Token salah → 401 yang terpetakan jelas (bukan retry buta).
    let bad =
        ServerClient::new(fixture.base_url(), "ravaa_salah-token").expect("client token salah");
    assert!(matches!(bad.me().await, Err(ClientError::Unauthorized(_))));

    // ── Folder + upload ───────────────────────────────────────────────
    let folder = client
        .create_folder("Dokumen M0", None)
        .await
        .expect("buat folder");
    assert_eq!(folder.name, "Dokumen M0");
    assert!(!folder.id.is_empty());

    // Folder kosong kedua: harus tetap tampil di listing (folder adalah
    // entitas, bukan sekadar awalan path file).
    let empty_folder = client
        .create_folder("Kosong M0", None)
        .await
        .expect("buat folder kosong");

    let source = base_dir.join("halo.txt");
    let content = b"isi fixture M0\n";
    std::fs::write(&source, content).expect("tulis file sumber");
    let uploaded = client
        .upload_file(&source, Some(&folder.id), None)
        .await
        .expect("upload halo.txt");
    assert_eq!(uploaded.name, "halo.txt");
    assert_eq!(uploaded.file_size, content.len() as i64);
    assert_eq!(uploaded.folder_id.as_deref(), Some(folder.id.as_str()));
    assert_eq!(
        uploaded.mime_type.as_deref(),
        Some("text/plain"),
        "mime dari ekstensi .txt"
    );
    // Server meng-insert contentHash NULL untuk file baru — client harus
    // menerimanya sebagai "tidak diketahui", bukan gagal parse.
    assert_eq!(uploaded.content_hash, None);
    assert!(uploaded.updated_at.is_some(), "updatedAt harus terisi");

    // ── Listing rekursif ──────────────────────────────────────────────
    let tree = ravaa_drive_desktop::engine::scan::scan_remote(client, None)
        .await
        .expect("scan remote");
    assert!(
        tree.folders.iter().any(|f| f.id == folder.id),
        "folder Dokumen M0 harus ada di pohon"
    );
    assert!(
        tree.folders.iter().any(|f| f.id == empty_folder.id),
        "folder kosong Kosong M0 harus dipertahankan di pohon"
    );
    let found = tree
        .files
        .iter()
        .find(|f| f.id == uploaded.id)
        .expect("file hasil upload ada di listing rekursif");
    assert_eq!(found.file_size, content.len() as i64);
    assert!(found.updated_at.is_some() && !found.updated_at.as_deref().unwrap().is_empty());

    // ── Download raw streaming + resume Range ─────────────────────────
    let downloaded = base_dir.join("unduhan/halo.txt");
    let outcome = client
        .download_raw_to_file(&uploaded.id, &downloaded, 0)
        .await
        .expect("download raw");
    assert_eq!(outcome.http_status, 200);
    assert_eq!(outcome.bytes_written, content.len() as u64);
    assert_eq!(std::fs::read(&downloaded).expect("baca unduhan"), content);

    // Resume: tulis 3 byte pertama sebagai .part parsial, lanjutkan.
    let partial = base_dir.join("unduhan/halo.txt.part");
    std::fs::create_dir_all(partial.parent().expect("parent")).expect("mkdir unduhan");
    std::fs::write(&partial, &content[..3]).expect("tulis parsial");
    let resumed = client
        .download_raw_to_file(&uploaded.id, &partial, 3)
        .await
        .expect("download resume");
    assert_eq!(resumed.http_status, 206);
    assert_eq!(resumed.resumed_from, 3);
    assert_eq!(std::fs::read(&partial).expect("baca hasil resume"), content);

    // ── Pagination: >100 file DAN >100 subfolder dalam satu folder ───
    // Inilah kasus quirk cursor server: rantai nextCursor biasa akan
    // kehilangan subfolder sesudah halaman pertama (lihat client.rs).
    // Gerbang M0 menuntut keduanya lengkap.
    let parent = client
        .create_folder("Sarang M0", None)
        .await
        .expect("buat folder sarang");
    for i in 0..101_u32 {
        client
            .create_folder(&format!("sub-{i:03}"), Some(&parent.id))
            .await
            .unwrap_or_else(|e| panic!("buat subfolder {i}: {e}"));
    }
    for i in 0..101_u32 {
        let path = base_dir.join(format!("bulk-{i:03}.txt"));
        std::fs::write(&path, format!("file ke-{i}\n")).expect("tulis bulk");
        client
            .upload_file(&path, Some(&parent.id), None)
            .await
            .unwrap_or_else(|e| panic!("upload bulk {i}: {e}"));
    }
    let listing = client
        .list_folder_all(Some(&parent.id))
        .await
        .expect("listing sarang lengkap");
    assert_eq!(
        listing.files.len(),
        101,
        "semua file sarang harus terlisting"
    );
    assert_eq!(
        listing.folders.len(),
        101,
        "semua subfolder sarang harus terlisting (sapuan cursor)"
    );
}
