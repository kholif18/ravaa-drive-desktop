//! Integration test "Dibagikan ke saya" melawan server fixture lokal:
//! admin membagikan satu berkas dan satu folder ke pengguna kedua;
//! service pengguna kedua harus bisa mendaftar keduanya (dengan
//! metadata pemilik/izin) dan mengunduh salinannya ke folder unduhan
//! lokal — tanpa mengubah server maupun ikut tersinkron balik.

mod common;

use common::{skip_message, start_fixture, FIXTURE_EMAIL, SECOND_EMAIL};
use ravaa_drive_desktop::client::ServerClient;
use ravaa_drive_desktop::config::{DevConfig, TokenSource};
use ravaa_drive_desktop::engine::scan::{remote_tree_to_paths, RemoteSnapshot};
use ravaa_drive_desktop::engine::service::SyncService;
use std::collections::BTreeMap;
use std::path::Path;

async fn remote_paths(client: &ServerClient) -> BTreeMap<String, RemoteSnapshot> {
    let tree = client.list_tree(None).await.expect("listing remote");
    remote_tree_to_paths(&tree).expect("peta path remote")
}

#[tokio::test]
async fn m7_shared_with_me_list_dan_unduh() {
    let Some(fixture) = start_fixture().await else {
        eprintln!("{}", skip_message());
        return;
    };
    let fixture_dir = fixture.dir().to_path_buf();
    // Unduhan salinan diarahkan ke tempdir test (bukan Downloads asli).
    let downloads = fixture_dir.join("unduhan-test");
    std::env::set_var("RAVA_DOWNLOADS_DIR", &downloads);

    let admin = fixture.client();

    // Admin membuat berkas + folder berisi satu berkas, lalu membagikannya.
    let src = fixture_dir.join("seed/laporan.txt");
    std::fs::create_dir_all(src.parent().expect("parent seed")).expect("mkdir seed");
    std::fs::write(&src, b"isi laporan bersama\n").expect("tulis seed");
    let uploaded = admin
        .upload_file(&src, None, None)
        .await
        .expect("upload berkas admin");
    admin
        .bulk_share(std::slice::from_ref(&uploaded.id), SECOND_EMAIL, "view")
        .await
        .expect("share berkas ke teman");

    let folder = admin.create_folder("Tim", None).await.expect("folder Tim");
    let src2 = fixture_dir.join("seed/catatan.txt");
    std::fs::write(&src2, b"isi catatan tim\n").expect("tulis seed catatan");
    let in_folder = admin
        .upload_file(&src2, Some(&folder.id), None)
        .await
        .expect("upload ke folder Tim");
    admin
        .bulk_share(std::slice::from_ref(&folder.id), SECOND_EMAIL, "edit")
        .await
        .expect("share folder ke teman");

    // Service sebagai pengguna kedua (penerima).
    let root = fixture_dir.join("sync-teman");
    std::fs::create_dir_all(&root).expect("mkdir root teman");
    let teman_token = {
        let login = ServerClient::mobile_login(
            fixture.base_url(),
            SECOND_EMAIL,
            "teman-pass-123",
            "Desktop Fixture Kedua",
        )
        .await
        .expect("login teman");
        login.token
    };
    let service = SyncService::new(DevConfig {
        server_url: fixture.base_url().to_string(),
        sync_root: root.clone(),
        token: teman_token,
        token_source: TokenSource::Keyring,
        state_db_path: fixture_dir.join("state-teman.db"),
    })
    .expect("service teman");

    let shared = service
        .list_shared_with_me()
        .await
        .expect("daftar shared with me");
    assert_eq!(
        shared.files.len(),
        1,
        "berkas langsung harus terdaftar: {shared:?}"
    );
    assert_eq!(shared.files[0].file.name, "laporan.txt");
    assert_eq!(shared.files[0].file.id, uploaded.id);
    let share = shared.files[0].share.as_ref().expect("metadata share ada");
    assert_eq!(share.permission.as_deref(), Some("view"));
    assert_eq!(
        share.shared_by.as_ref().and_then(|b| b.email.as_deref()),
        Some(FIXTURE_EMAIL),
        "sharedBy harus admin pen-share"
    );

    assert_eq!(shared.folders.len(), 1);
    assert_eq!(shared.folders[0].name, "Tim");
    assert_eq!(shared.folders[0].count.as_ref().map(|c| c.files), Some(1));
    assert_eq!(
        shared.folders[0]
            .share
            .as_ref()
            .and_then(|s| s.permission.as_deref()),
        Some("edit")
    );

    // Berkas di dalam folder-share TIDAK dobel di daftar berkas langsung.
    assert!(
        shared.files.iter().all(|f| f.file.id != in_folder.id),
        "isi folder-share tidak boleh dobel: {shared:?}"
    );

    // Unduh salinan berkas: isi sama, tersimpan di Downloads/Ravaa test.
    let dest = service
        .download_shared_file(&uploaded.id, "laporan.txt")
        .await
        .expect("unduh salinan shared");
    assert!(dest.starts_with(&downloads.display().to_string()), "{dest}");
    assert_eq!(
        std::fs::read(Path::new(&dest)).expect("baca salinan"),
        b"isi laporan bersama\n"
    );

    // Unduh rekursif folder shared.
    let folder_dest = service
        .download_shared_folder(&folder.id, "Tim")
        .await
        .expect("unduh folder shared");
    let nested = Path::new(&folder_dest).join("catatan.txt");
    assert_eq!(
        std::fs::read(&nested).expect("baca catatan tim"),
        b"isi catatan tim\n"
    );

    // Salinan tidak ikut disinkronkan balik: root teman tetap kosong
    // dari berkas-berkas ini (tidak ada di state entrinya).
    let report = service.sync_now().await.expect("sync teman");
    assert!(report.failures.is_empty(), "{report:?}");
    let remote_of_teman = remote_paths(fixture.second_client()).await;
    assert!(
        remote_of_teman
            .keys()
            .all(|p| p == "Tim" || p.starts_with("Tim/") || p == "laporan.txt"),
        "sync penerima tidak boleh mengunggah salinan: {:?}",
        remote_of_teman.keys().collect::<Vec<_>>()
    );
}
