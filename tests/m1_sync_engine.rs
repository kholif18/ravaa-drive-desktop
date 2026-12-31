//! Integration test Milestone 1: siklus sync manual dua arah penuh
//! melawan server fixture lokal (harness di `tests/common/`).
//!
//! Skenario gerbang M1 (ROADMAP.md), berurutan dalam satu state DB agar
//! transisi antar-fase persis seperti pemakaian nyata:
//! 1. download awal (server berisi → lokal terisi, folder kosong ikut);
//! 2. upload awal (lokal baru → server berisi);
//! 3. sunting satu sisi di kedua arah tersalin ke sisi seberang;
//! 4. rename lokal, rename server, pindah lokal, pindah server;
//! 5. hapus lokal → trash server; trash server → hapus lokal (file & folder);
//! 6. konflik ubah-dua-sisi: tidak ada yang ditimpa, kedua versi utuh;
//! 7. restart: operasi sudah ter-enqueue sebelum "proses mati" (state DB
//!    ditutup & dibuka ulang) tetap selesai tanpa hilang/duplikat.
//!
//! Setiap fase yang "bersih" ditutup dengan sync kedua yang harus
//! benar-benar kosong rencananya — bukti tidak ada loop operasi.

mod common;

use common::{skip_message, start_fixture};
use ravaa_drive_desktop::client::{ClientError, ServerClient};
use ravaa_drive_desktop::engine::scan::{remote_tree_to_paths, RemoteSnapshot};
use ravaa_drive_desktop::engine::sync::{plan_and_enqueue, run_sync, SyncError, SyncReport};
use ravaa_drive_desktop::state::StateDb;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

async fn remote_paths(client: &ServerClient) -> BTreeMap<String, RemoteSnapshot> {
    let tree = client.list_tree(None).await.expect("listing remote");
    remote_tree_to_paths(&tree).expect("peta path remote")
}

async fn run_clean(client: &ServerClient, state: &StateDb, root: &Path, label: &str) -> SyncReport {
    let report = run_sync(client, state, root)
        .await
        .unwrap_or_else(|e| panic!("run_sync {label}: {e}"));
    assert!(
        report.failures.is_empty(),
        "{label}: kegagalan tak terduga: {:?}",
        report.failures
    );
    assert_eq!(report.pending_queue, 0, "{label}: antrean harus kosong");
    assert!(
        report.conflicts.is_empty(),
        "{label}: konflik tak terduga: {:?}",
        report.conflicts
    );
    report
}

/// Sync kedua harus kosong total — gerbang anti-loop M1.
async fn assert_settled(client: &ServerClient, state: &StateDb, root: &Path, label: &str) {
    let report = run_clean(client, state, root, label).await;
    assert_eq!(
        report.planned_ops, 0,
        "{label}: sync kedua tidak boleh merencanakan apa pun: {report:?}"
    );
}

fn local_read(root: &Path, rel: &str) -> Vec<u8> {
    let path = rel
        .split('/')
        .fold(root.to_path_buf(), |acc, part| acc.join(part));
    std::fs::read(&path).unwrap_or_else(|e| panic!("baca lokal {rel}: {e}"))
}

fn local_write(root: &Path, rel: &str, content: &[u8]) {
    let path = rel
        .split('/')
        .fold(root.to_path_buf(), |acc, part| acc.join(part));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mkdir induk lokal");
    }
    std::fs::write(&path, content).unwrap_or_else(|e| panic!("tulis lokal {rel}: {e}"));
}

fn local_abs(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |acc, part| acc.join(part))
}

/// Tulis file sumber seed di dir fixture (nama leaf persis seperti di server).
fn seed_source(fixture_dir: &Path, leaf_name: &str, content: &[u8]) -> PathBuf {
    let path = fixture_dir.join("seed").join(leaf_name);
    std::fs::create_dir_all(path.parent().expect("parent seed")).expect("mkdir seed");
    std::fs::write(&path, content).expect("tulis seed");
    path
}

async fn server_content(client: &ServerClient, fixture_dir: &Path, rel: &str) -> Vec<u8> {
    let paths = remote_paths(client).await;
    let snapshot = paths.get(rel).unwrap_or_else(|| {
        panic!(
            "{rel} harus ada di server; isi server: {:?}",
            paths.keys().collect::<Vec<_>>()
        )
    });
    let leaf = rel.rsplit('/').next().unwrap_or(rel);
    let dest = fixture_dir.join("ambil").join(leaf);
    client
        .download_raw_to_file(&snapshot.server_id, &dest, 0)
        .await
        .expect("download isi server");
    std::fs::read(&dest).expect("baca isi server")
}

#[tokio::test]
async fn m1_sync_dua_arah_konflik_dan_restart() {
    let Some(fixture) = start_fixture().await else {
        eprintln!("{}", skip_message());
        return;
    };
    let client = fixture.client();
    let fixture_dir = fixture.dir().to_path_buf();
    let root = fixture_dir.join("sync");
    std::fs::create_dir_all(&root).expect("mkdir root sync");
    let db_path = fixture_dir.join("state.db");
    let state = StateDb::open(&db_path).expect("buka state db");

    // ── Fase 1: download awal dari server ─────────────────────────────
    let dokumen = client
        .create_folder("Dokumen", None)
        .await
        .expect("folder Dokumen");
    let src = seed_source(&fixture_dir, "halo.txt", b"halo dari server\n");
    client
        .upload_file(&src, Some(&dokumen.id), None)
        .await
        .expect("seed halo.txt");
    let src = seed_source(&fixture_dir, "akar.txt", b"isi akar server\n");
    client
        .upload_file(&src, None, None)
        .await
        .expect("seed akar.txt");
    client
        .create_folder("Kosong", None)
        .await
        .expect("folder kosong");

    run_clean(client, &state, &root, "download awal").await;
    assert_eq!(local_read(&root, "Dokumen/halo.txt"), b"halo dari server\n");
    assert_eq!(local_read(&root, "akar.txt"), b"isi akar server\n");
    assert!(
        local_abs(&root, "Kosong").is_dir(),
        "folder kosong ikut terunduh"
    );
    assert_settled(client, &state, &root, "download awal (kedua)").await;

    // ── Fase 2: upload awal dari lokal ────────────────────────────────
    local_write(&root, "Lokal Baru/catatan.txt", b"catatan lokal\n");
    local_write(&root, "buah.txt", b"buah lokal\n");
    run_clean(client, &state, &root, "upload awal").await;
    assert_eq!(
        server_content(client, &fixture_dir, "Lokal Baru/catatan.txt").await,
        b"catatan lokal\n"
    );
    assert_eq!(
        server_content(client, &fixture_dir, "buah.txt").await,
        b"buah lokal\n"
    );
    assert_settled(client, &state, &root, "upload awal (kedua)").await;

    // ── Fase 3: sunting satu sisi, kedua arah ─────────────────────────
    local_write(
        &root,
        "akar.txt",
        b"isi akar hasil suntingan lokal yang lebih panjang\n",
    );
    run_clean(client, &state, &root, "sunting lokal").await;
    assert_eq!(
        server_content(client, &fixture_dir, "akar.txt").await,
        b"isi akar hasil suntingan lokal yang lebih panjang\n"
    );

    let src = seed_source(
        &fixture_dir,
        "halo.txt",
        b"halo hasil suntingan server yang juga lebih panjang\n",
    );
    client
        .upload_file(&src, Some(&dokumen.id), Some("overwrite"))
        .await
        .expect("overwrite halo di server");
    run_clean(client, &state, &root, "sunting server").await;
    assert_eq!(
        local_read(&root, "Dokumen/halo.txt"),
        b"halo hasil suntingan server yang juga lebih panjang\n"
    );
    assert_settled(client, &state, &root, "sunting satu sisi (kedua)").await;

    // ── Fase 4: rename & pindah, kedua arah ───────────────────────────
    // Rename lokal (nama saja).
    std::fs::rename(
        local_abs(&root, "akar.txt"),
        local_abs(&root, "akar-baru.txt"),
    )
    .expect("rename lokal");
    run_clean(client, &state, &root, "rename lokal").await;
    let remote = remote_paths(client).await;
    assert!(
        remote.contains_key("akar-baru.txt"),
        "server harus punya nama baru"
    );
    assert!(
        !remote.contains_key("akar.txt"),
        "nama lama harus hilang di server"
    );

    // Rename di server (nama saja).
    let halo_id = remote_paths(client)
        .await
        .get("Dokumen/halo.txt")
        .expect("halo sebelum rename server")
        .server_id
        .clone();
    client
        .rename_file(&halo_id, "halo-baru.txt")
        .await
        .expect("rename server");
    run_clean(client, &state, &root, "rename server").await;
    assert!(!local_abs(&root, "Dokumen/halo.txt").exists());
    assert_eq!(
        local_read(&root, "Dokumen/halo-baru.txt"),
        b"halo hasil suntingan server yang juga lebih panjang\n"
    );

    // Pindah lokal (ke subfolder yang sudah tersinkron).
    std::fs::rename(
        local_abs(&root, "akar-baru.txt"),
        local_abs(&root, "Dokumen/akar-baru.txt"),
    )
    .expect("pindah lokal");
    run_clean(client, &state, &root, "pindah lokal").await;
    let remote = remote_paths(client).await;
    assert!(remote.contains_key("Dokumen/akar-baru.txt"));
    assert!(!remote.contains_key("akar-baru.txt"));

    // Pindah di server (bulk-move ke Dokumen).
    let halo_id = remote_paths(client)
        .await
        .get("Dokumen/halo-baru.txt")
        .expect("halo sebelum pindah server")
        .server_id
        .clone();
    let dokumen_id = remote_paths(client)
        .await
        .get("Dokumen")
        .expect("folder Dokumen")
        .server_id
        .clone();
    // halo-baru saat ini di Dokumen? Tidak — ia di Dokumen dari awal.
    // Pindahkan ke root lewat server untuk menguji arah sebaliknya:
    let moved = client
        .bulk_move(std::slice::from_ref(&halo_id), None)
        .await
        .expect("bulk-move server");
    assert_eq!(moved.moved, 1);
    let _ = dokumen_id;
    run_clean(client, &state, &root, "pindah server").await;
    assert_eq!(
        local_read(&root, "halo-baru.txt"),
        b"halo hasil suntingan server yang juga lebih panjang\n"
    );
    assert!(!local_abs(&root, "Dokumen/halo-baru.txt").exists());
    assert_settled(client, &state, &root, "rename/pindah (kedua)").await;

    // ── Fase 5: hapus kedua arah (file & folder) ──────────────────────
    local_write(&root, "hapus-lokal.txt", b"segera dihapus lokal\n");
    run_clean(client, &state, &root, "siapkan hapus lokal").await;
    std::fs::remove_file(local_abs(&root, "hapus-lokal.txt")).expect("hapus lokal manual");
    run_clean(client, &state, &root, "hapus lokal").await;
    assert!(!remote_paths(client).await.contains_key("hapus-lokal.txt"));

    local_write(&root, "hapus-remote.txt", b"segera ditrash server\n");
    run_clean(client, &state, &root, "siapkan hapus remote").await;
    let victim = remote_paths(client)
        .await
        .get("hapus-remote.txt")
        .expect("victim trash")
        .server_id
        .clone();
    client.trash_file(&victim).await.expect("trash server");
    run_clean(client, &state, &root, "hapus remote").await;
    assert!(!local_abs(&root, "hapus-remote.txt").exists());

    std::fs::create_dir_all(local_abs(&root, "FolderHapusLokal")).expect("mkdir folder hapus");
    run_clean(client, &state, &root, "siapkan folder hapus lokal").await;
    std::fs::remove_dir(local_abs(&root, "FolderHapusLokal")).expect("hapus folder lokal");
    run_clean(client, &state, &root, "folder hapus lokal").await;
    assert!(!remote_paths(client).await.contains_key("FolderHapusLokal"));

    let remote_folder = client
        .create_folder("FolderHapusRemote", None)
        .await
        .expect("folder hapus remote");
    run_clean(client, &state, &root, "siapkan folder hapus remote").await;
    assert!(local_abs(&root, "FolderHapusRemote").is_dir());
    client
        .trash_folder(&remote_folder.id)
        .await
        .expect("trash folder server");
    run_clean(client, &state, &root, "folder hapus remote").await;
    assert!(!local_abs(&root, "FolderHapusRemote").exists());
    assert_settled(client, &state, &root, "hapus (kedua)").await;

    // ── Fase 6: konflik ubah-dua-sisi tidak menimpa apa pun ───────────
    local_write(&root, "konflik.txt", b"versi awal bersama\n");
    run_clean(client, &state, &root, "siapkan konflik").await;

    local_write(&root, "konflik.txt", b"versi lokal yang lebih panjang\n");
    let src = seed_source(&fixture_dir, "konflik.txt", b"versi server beda\n");
    client
        .upload_file(&src, None, Some("overwrite"))
        .await
        .expect("overwrite konflik di server");

    let report = run_sync(client, &state, &root).await.expect("sync konflik");
    assert!(report.failures.is_empty());
    assert!(
        report.conflicts.iter().any(|c| c.path == "konflik.txt"),
        "konflik harus tercatat: {:?}",
        report.conflicts
    );
    // Kedua versi utuh di tempatnya masing-masing.
    assert_eq!(
        local_read(&root, "konflik.txt"),
        b"versi lokal yang lebih panjang\n"
    );
    assert_eq!(
        server_content(client, &fixture_dir, "konflik.txt").await,
        b"versi server beda\n"
    );
    // Sync berikutnya tetap konflik (tidak memburuk diam-diam).
    let report2 = run_sync(client, &state, &root)
        .await
        .expect("sync konflik kedua");
    assert!(report2.conflicts.iter().any(|c| c.path == "konflik.txt"));
    assert_eq!(
        local_read(&root, "konflik.txt"),
        b"versi lokal yang lebih panjang\n"
    );

    // Resolusi manual (semantik M4): entri konflik dibekukan di state DB
    // sampai versi dipilih lewat service — menghapus file lokal saja
    // tidak lagi memicu unduh diam-diam. Pilih versi server di sini;
    // jalur lengkap tiga pilihan ada di tests/m4_conflicts.rs.
    let service = ravaa_drive_desktop::engine::service::SyncService::new(
        ravaa_drive_desktop::config::DevConfig {
            server_url: fixture.base_url().to_string(),
            sync_root: root.clone(),
            token: fixture.token().to_string(),
            token_source: ravaa_drive_desktop::config::TokenSource::Keyring,
            state_db_path: db_path.clone(),
        },
    )
    .expect("service resolusi");
    let exec = service
        .resolve_conflict(
            "konflik.txt",
            ravaa_drive_desktop::engine::service::ConflictChoice::Remote,
        )
        .await
        .expect("resolve konflik via service");
    assert!(exec.failures.is_empty(), "{exec:?}");
    assert_eq!(local_read(&root, "konflik.txt"), b"versi server beda\n");
    assert_settled(client, &state, &root, "konflik teratasi (kedua)").await;

    // ── Fase 7: restart di tengah antrean tidak hilang/duplikat ──────
    local_write(&root, "restart.txt", b"file dari antrean sebelum restart\n");
    let (plan, enqueued) = plan_and_enqueue(client, &state, &root)
        .await
        .expect("plan+enqueue restart");
    assert!(plan.ops.iter().any(|op| op.kind_name() == "upload"));
    assert!(enqueued >= 1, "operasi harus masuk antrean persisten");
    assert!(
        !state.list_queue().expect("queue").is_empty(),
        "antrean harus bertahan di DB sebelum eksekusi"
    );
    assert!(
        !remote_paths(client).await.contains_key("restart.txt"),
        "file belum boleh ada di server sebelum eksekusi"
    );

    // Simulasi mati proses: state DB ditutup, dibuka ulang dari file yang sama.
    drop(state);
    let state = StateDb::open(&db_path).expect("buka ulang state db");
    assert!(
        !state
            .list_queue()
            .expect("queue sesudah restart")
            .is_empty(),
        "antrean harus selamat dari restart"
    );

    run_clean(client, &state, &root, "sesudah restart").await;
    let remote = remote_paths(client).await;
    assert_eq!(
        remote.keys().filter(|p| *p == "restart.txt").count(),
        1,
        "file hasil restart tepat sekali di server"
    );
    assert_eq!(
        server_content(client, &fixture_dir, "restart.txt").await,
        b"file dari antrean sebelum restart\n"
    );
    assert_settled(client, &state, &root, "restart (kedua)").await;

    // Token buruk pada siklus penuh: 401 menghentikan siklus, antrean aman.
    let bad_client =
        ServerClient::new(fixture.base_url(), "ravaa_token-salah").expect("client salah");
    match run_sync(&bad_client, &state, &root).await {
        Err(SyncError::Client(ClientError::Unauthorized(_))) => {}
        other => panic!("token buruk harus berhenti di 401, dapat: {other:?}"),
    }
    assert!(state.list_queue().expect("queue").is_empty());
}
