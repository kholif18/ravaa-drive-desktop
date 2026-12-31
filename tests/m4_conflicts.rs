//! Integration test Milestone 4: konflik keep-both + resolusi manual +
//! hapus-vs-sunting + `.ravaaignore` + jeda per folder, melawan server
//! fixture lokal (harness di `tests/common/`).
//!
//! Gerbang M4: skenario ubah-dua-sisi dan hapus-vs-sunting tidak pernah
//! menimpa/menghapus apa pun diam-diam — versi lawan selalu disimpan
//! sebagai salinan `(konflik <waktu>)`, kedua entri ditandai konflik di
//! state dan dibekukan sampai resolusi manual memilih versi.

mod common;

use common::{skip_message, start_fixture};
use ravaa_drive_desktop::client::ServerClient;
use ravaa_drive_desktop::config::{DevConfig, TokenSource};
use ravaa_drive_desktop::engine::scan::{remote_tree_to_paths, RemoteSnapshot};
use ravaa_drive_desktop::engine::service::{ConflictChoice, SyncService};
use ravaa_drive_desktop::state::{EntryState, StateDb};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

async fn remote_paths(client: &ServerClient) -> BTreeMap<String, RemoteSnapshot> {
    let tree = client.list_tree(None).await.expect("listing remote");
    remote_tree_to_paths(&tree).expect("peta path remote")
}

fn local_abs(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |acc, part| acc.join(part))
}

fn write_local(root: &Path, rel: &str, content: &[u8]) {
    let path = local_abs(root, rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mkdir lokal");
    }
    std::fs::write(&path, content).unwrap_or_else(|e| panic!("tulis {rel}: {e}"));
}

fn read_local(root: &Path, rel: &str) -> Vec<u8> {
    std::fs::read(local_abs(root, rel)).unwrap_or_else(|e| panic!("baca {rel}: {e}"))
}

/// Leaf salinan konflik dari sebuah path, terurut (biasanya tepat satu).
fn conflict_copy_leaves(root: &Path, rel: &str) -> Vec<String> {
    let parent = local_abs(root, rel)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| root.to_path_buf());
    let mut out: Vec<String> = std::fs::read_dir(&parent)
        .expect("baca folder")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(" (conflict "))
        .collect();
    out.sort();
    out
}

async fn server_overwrite(
    client: &ServerClient,
    fixture_dir: &Path,
    leaf: &str,
    content: &[u8],
    folder_id: Option<&str>,
) {
    let src = fixture_dir.join("seed").join(leaf);
    std::fs::create_dir_all(src.parent().expect("parent seed")).expect("mkdir seed");
    std::fs::write(&src, content).expect("tulis seed");
    client
        .upload_file(&src, folder_id, Some("overwrite"))
        .await
        .unwrap_or_else(|e| panic!("overwrite server {leaf}: {e}"));
}

async fn server_bytes(client: &ServerClient, fixture_dir: &Path, rel: &str) -> Vec<u8> {
    let paths = remote_paths(client).await;
    let snapshot = paths
        .get(rel)
        .unwrap_or_else(|| panic!("{rel} harus ada di server"));
    let leaf = rel.rsplit('/').next().unwrap_or(rel);
    let dest = fixture_dir.join("ambil-m4").join(leaf);
    client
        .download_raw_to_file(&snapshot.server_id, &dest, 0)
        .await
        .expect("download isi server");
    std::fs::read(&dest).expect("baca isi server")
}

#[tokio::test]
async fn m4_konflik_keep_both_resolusi_dan_ignore() {
    let Some(fixture) = start_fixture().await else {
        eprintln!("{}", skip_message());
        return;
    };
    let fixture_dir = fixture.dir().to_path_buf();
    let root = fixture_dir.join("sync");
    std::fs::create_dir_all(&root).expect("mkdir root sync");
    let db_path = fixture_dir.join("state.db");
    let db = StateDb::open(&db_path).expect("buka state db untuk asersi");

    let service = SyncService::new(DevConfig {
        server_url: fixture.base_url().to_string(),
        sync_root: root.clone(),
        token: fixture.token().to_string(),
        token_source: TokenSource::Keyring,
        state_db_path: db_path.clone(),
    })
    .expect("service engine");

    // Tulis file, sinkronkan, pastikan bersih (tanpa kegagalan).
    async fn seed_synced(service: &SyncService, root: &Path, rel: &str, content: &[u8]) {
        write_local(root, rel, content);
        let report = service.sync_now().await.expect("sync seed");
        assert!(
            report.failures.is_empty(),
            "seed {rel}: {:?}",
            report.failures
        );
        assert_eq!(report.pending_queue, 0);
    }

    // ── Fase A: ubah-dua-sisi → keep both → resolusi Remote ───────────
    seed_synced(&service, &root, "konflik-a.txt", b"awal bersama A\n").await;
    write_local(
        &root,
        "konflik-a.txt",
        b"lokal A yang disunting lebih panjang\n",
    );
    server_overwrite(
        fixture.client(),
        &fixture_dir,
        "konflik-a.txt",
        b"server A beda isi\n",
        None,
    )
    .await;

    let report = service.sync_now().await.expect("sync konflik A");
    assert!(report.failures.is_empty());
    assert!(
        report.conflicts.iter().any(|c| c.path == "konflik-a.txt"),
        "konflik A harus dilaporkan: {:?}",
        report.conflicts
    );
    // Lokal asli tetap versi lokal; salinan persis versi server.
    assert_eq!(
        read_local(&root, "konflik-a.txt"),
        b"lokal A yang disunting lebih panjang\n"
    );
    let copies = conflict_copy_leaves(&root, "konflik-a.txt");
    assert_eq!(copies.len(), 1, "harus ada tepat satu salinan: {copies:?}");
    assert!(
        copies[0].starts_with("konflik-a (conflict "),
        "pola nama spec §4: {}",
        copies[0]
    );
    assert!(copies[0].ends_with(".txt"));
    let copy_rel = copies[0].clone();
    assert_eq!(read_local(&root, &copy_rel), b"server A beda isi\n");
    // Server orisinal juga tetap versi server (tidak tertimpa lokal).
    assert_eq!(
        server_bytes(fixture.client(), &fixture_dir, "konflik-a.txt").await,
        b"server A beda isi\n"
    );
    // State: orisinal + salinan sama-sama konflik; salinan tanpa server_id.
    let orig = db.get_entry("konflik-a.txt").expect("get").expect("ada");
    assert_eq!(orig.state, EntryState::Conflict);
    let copy_entry = db
        .get_entry(&copy_rel)
        .expect("get copy")
        .expect("copy tercatat");
    assert_eq!(copy_entry.state, EntryState::Conflict);
    assert_eq!(copy_entry.server_id, None);

    // Siklus berikutnya: tetap konflik, tanpa salinan baru, isi utuh.
    let report = service.sync_now().await.expect("sync konflik A kedua");
    assert!(report.conflicts.iter().any(|c| c.path == "konflik-a.txt"));
    assert_eq!(conflict_copy_leaves(&root, "konflik-a.txt").len(), 1);
    assert_eq!(
        read_local(&root, "konflik-a.txt"),
        b"lokal A yang disunting lebih panjang\n"
    );

    // Resolusi: pakai versi server.
    let exec = service
        .resolve_conflict("konflik-a.txt", ConflictChoice::Remote)
        .await
        .expect("resolve remote A");
    assert!(exec.failures.is_empty(), "{exec:?}");
    assert_eq!(read_local(&root, "konflik-a.txt"), b"server A beda isi\n");
    assert!(
        !local_abs(&root, &copy_rel).exists(),
        "salinan dibuang sesudah resolusi"
    );
    assert_eq!(
        db.get_entry("konflik-a.txt")
            .expect("get")
            .expect("ada")
            .state,
        EntryState::Synced
    );
    let settled = service.sync_now().await.expect("sync A settled");
    assert_eq!(settled.planned_ops, 0);
    assert!(settled.conflicts.is_empty());

    // ── Fase B: ubah-dua-sisi → resolusi Local ────────────────────────
    seed_synced(&service, &root, "konflik-b.txt", b"awal bersama B\n").await;
    write_local(
        &root,
        "konflik-b.txt",
        b"lokal B versi pemenang yang panjang\n",
    );
    server_overwrite(
        fixture.client(),
        &fixture_dir,
        "konflik-b.txt",
        b"server B kalah\n",
        None,
    )
    .await;
    let report = service.sync_now().await.expect("sync konflik B");
    assert!(report.conflicts.iter().any(|c| c.path == "konflik-b.txt"));
    assert_eq!(conflict_copy_leaves(&root, "konflik-b.txt").len(), 1);

    let exec = service
        .resolve_conflict("konflik-b.txt", ConflictChoice::Local)
        .await
        .expect("resolve local B");
    assert!(exec.failures.is_empty(), "{exec:?}");
    assert_eq!(
        server_bytes(fixture.client(), &fixture_dir, "konflik-b.txt").await,
        b"lokal B versi pemenang yang panjang\n"
    );
    assert_eq!(
        read_local(&root, "konflik-b.txt"),
        b"lokal B versi pemenang yang panjang\n"
    );
    assert!(conflict_copy_leaves(&root, "konflik-b.txt").is_empty());
    let settled = service.sync_now().await.expect("sync B settled");
    assert_eq!(settled.planned_ops, 0);

    // ── Fase C: ubah-dua-sisi → KeepBoth ──────────────────────────────
    seed_synced(&service, &root, "konflik-c.txt", b"awal bersama C\n").await;
    write_local(&root, "konflik-c.txt", b"lokal C yang tetap di path asli\n");
    server_overwrite(
        fixture.client(),
        &fixture_dir,
        "konflik-c.txt",
        b"server C jadi file tersendiri\n",
        None,
    )
    .await;
    let report = service.sync_now().await.expect("sync konflik C");
    assert!(report.conflicts.iter().any(|c| c.path == "konflik-c.txt"));
    let copies = conflict_copy_leaves(&root, "konflik-c.txt");
    assert_eq!(copies.len(), 1);
    let copy_rel_c = copies[0].clone();

    let exec = service
        .resolve_conflict("konflik-c.txt", ConflictChoice::KeepBoth)
        .await
        .expect("resolve keep both C");
    assert!(exec.failures.is_empty(), "{exec:?}");
    // Orisinal = versi lokal di kedua sisi; salinan = versi server
    // sebagai file tersendiri yang ikut tersinkron.
    assert_eq!(
        server_bytes(fixture.client(), &fixture_dir, "konflik-c.txt").await,
        b"lokal C yang tetap di path asli\n"
    );
    assert_eq!(
        server_bytes(fixture.client(), &fixture_dir, &copy_rel_c).await,
        b"server C jadi file tersendiri\n"
    );
    assert_eq!(
        read_local(&root, &copy_rel_c),
        b"server C jadi file tersendiri\n"
    );
    let copy_entry = db.get_entry(&copy_rel_c).expect("get copy C").expect("ada");
    assert!(
        copy_entry.server_id.is_some(),
        "salinan kini file server tersendiri"
    );
    assert_eq!(copy_entry.state, EntryState::Synced);
    let settled = service.sync_now().await.expect("sync C settled");
    assert_eq!(
        settled.planned_ops, 0,
        "keep both harus settled: {settled:?}"
    );
    assert!(settled.conflicts.is_empty());

    // ── Fase D: hapus-vs-sunting, lokal disunting (lokal menang) ──────
    seed_synced(&service, &root, "tetap-lokal.txt", b"awal tetap lokal\n").await;
    let victim_id = remote_paths(fixture.client())
        .await
        .get("tetap-lokal.txt")
        .expect("ada di server")
        .server_id
        .clone();
    fixture
        .client()
        .trash_file(&victim_id)
        .await
        .expect("trash server");
    write_local(
        &root,
        "tetap-lokal.txt",
        b"suntingan lokal sesudah server menghapusnya\n",
    );

    let report = service
        .sync_now()
        .await
        .expect("sync hapus-vs-sunting lokal");
    assert!(
        report.conflicts.iter().any(|c| c.path == "tetap-lokal.txt"),
        "{:?}",
        report.conflicts
    );
    assert_eq!(
        read_local(&root, "tetap-lokal.txt"),
        b"suntingan lokal sesudah server menghapusnya\n"
    );
    assert_eq!(
        db.get_entry("tetap-lokal.txt")
            .expect("get")
            .expect("ada")
            .state,
        EntryState::Conflict
    );
    // Siklus berikut tetap konflik dan lokal tidak hilang.
    let report2 = service.sync_now().await.expect("sync D kedua");
    assert!(report2
        .conflicts
        .iter()
        .any(|c| c.path == "tetap-lokal.txt"));
    assert!(local_abs(&root, "tetap-lokal.txt").exists());

    let exec = service
        .resolve_conflict("tetap-lokal.txt", ConflictChoice::Local)
        .await
        .expect("resolve lokal D");
    assert!(exec.failures.is_empty(), "{exec:?}");
    assert_eq!(
        server_bytes(fixture.client(), &fixture_dir, "tetap-lokal.txt").await,
        b"suntingan lokal sesudah server menghapusnya\n"
    );
    let settled = service.sync_now().await.expect("sync D settled");
    assert_eq!(settled.planned_ops, 0);
    assert!(settled.conflicts.is_empty());

    // ── Fase E: hapus-vs-sunting, server disunting (server menang) ────
    seed_synced(&service, &root, "tetap-remote.txt", b"awal tetap remote\n").await;
    std::fs::remove_file(local_abs(&root, "tetap-remote.txt")).expect("hapus lokal manual");
    server_overwrite(
        fixture.client(),
        &fixture_dir,
        "tetap-remote.txt",
        b"suntingan server sesudah lokal menghapusnya jauh lebih panjang\n",
        None,
    )
    .await;

    let report = service
        .sync_now()
        .await
        .expect("sync hapus-vs-sunting remote");
    assert!(
        report
            .conflicts
            .iter()
            .any(|c| c.path == "tetap-remote.txt"),
        "{:?}",
        report.conflicts
    );
    // Suntingan server terunduh kembali (menang), entri ditandai konflik.
    assert_eq!(
        read_local(&root, "tetap-remote.txt"),
        b"suntingan server sesudah lokal menghapusnya jauh lebih panjang\n"
    );
    assert_eq!(
        db.get_entry("tetap-remote.txt")
            .expect("get")
            .expect("ada")
            .state,
        EntryState::Conflict
    );

    let exec = service
        .resolve_conflict("tetap-remote.txt", ConflictChoice::Remote)
        .await
        .expect("resolve remote E");
    assert!(exec.failures.is_empty(), "{exec:?}");
    assert_eq!(
        db.get_entry("tetap-remote.txt")
            .expect("get")
            .expect("ada")
            .state,
        EntryState::Synced
    );
    let settled = service.sync_now().await.expect("sync E settled");
    assert_eq!(settled.planned_ops, 0);

    // ── Fase F: .ravaaignore ──────────────────────────────────────────
    write_local(&root, ".ravaaignore", b"*.log\nbuild/\n");
    write_local(&root, "abaikan.log", b"log sampah\n");
    write_local(&root, "build/artefak.txt", b"artefak build\n");
    write_local(&root, "dipertahankan.txt", b"tetap disinkron\n");
    let report = service.sync_now().await.expect("sync ignore");
    assert!(report.failures.is_empty());
    let remote = remote_paths(fixture.client()).await;
    assert!(remote.contains_key("dipertahankan.txt"));
    assert!(!remote.contains_key("abaikan.log"), "*.log harus diabaikan");
    assert!(
        !remote.contains_key("build/artefak.txt"),
        "build/ harus diabaikan"
    );
    assert!(
        !remote.contains_key(".ravaaignore"),
        "file pola tidak disinkronkan"
    );
    // File yang diabaikan tidak ikut terhapus di lokal — hanya dilewati.
    assert!(local_abs(&root, "abaikan.log").exists());
    assert!(local_abs(&root, "build/artefak.txt").exists());

    // ── Fase G: jeda per folder (.ravaapause) ─────────────────────────
    seed_synced(&service, &root, "Dijeda/p.txt", b"awal di folder jeda\n").await;
    write_local(&root, "Dijeda/.ravaapause", b"");
    write_local(
        &root,
        "Dijeda/p.txt",
        b"suntingan lokal selama jeda lebih panjang\n",
    );
    write_local(&root, "Dijeda/baru.txt", b"baru selama jeda\n");
    let folder_id = remote_paths(fixture.client())
        .await
        .get("Dijeda")
        .expect("folder Dijeda di server")
        .server_id
        .clone();
    server_overwrite(
        fixture.client(),
        &fixture_dir,
        "p.txt",
        b"suntingan server selama jeda\n",
        Some(&folder_id),
    )
    .await;

    let report = service.sync_now().await.expect("sync selama jeda");
    assert!(report.failures.is_empty());
    assert!(
        report.conflicts.is_empty(),
        "selama jeda tidak ada laporan/operasi: {:?}",
        report.conflicts
    );
    // Server tidak berubah; lokal tidak berubah. Beku dua arah.
    assert_eq!(
        server_bytes(fixture.client(), &fixture_dir, "Dijeda/p.txt").await,
        b"suntingan server selama jeda\n"
    );
    assert_eq!(
        read_local(&root, "Dijeda/p.txt"),
        b"suntingan lokal selama jeda lebih panjang\n"
    );
    let remote = remote_paths(fixture.client()).await;
    assert!(!remote.contains_key("Dijeda/baru.txt"));
    assert!(!remote.contains_key("Dijeda/.ravaapause"));

    // Cabut jeda: konflik yang mengendap muncul sebagai keep-both biasa.
    std::fs::remove_file(local_abs(&root, "Dijeda/.ravaapause")).expect("cabut jeda");
    let report = service.sync_now().await.expect("sync sesudah jeda dicabut");
    assert!(
        report.conflicts.iter().any(|c| c.path == "Dijeda/p.txt"),
        "konflik mengendap harus muncul: {:?}",
        report.conflicts
    );
    let copies = conflict_copy_leaves(&root, "Dijeda/p.txt");
    assert_eq!(copies.len(), 1);
    let copy_rel_g = format!("Dijeda/{}", copies[0]);
    assert_eq!(
        read_local(&root, &copy_rel_g),
        b"suntingan server selama jeda\n"
    );

    let exec = service
        .resolve_conflict("Dijeda/p.txt", ConflictChoice::Remote)
        .await
        .expect("resolve G");
    assert!(exec.failures.is_empty(), "{exec:?}");
    assert_eq!(
        read_local(&root, "Dijeda/p.txt"),
        b"suntingan server selama jeda\n"
    );
    let settled = service.sync_now().await.expect("sync G settled");
    assert_eq!(settled.planned_ops, 0);
    assert!(settled.conflicts.is_empty());

    // Status service: tidak ada konflik tersisa di daftar UI.
    let status = service.status().await.expect("status akhir");
    assert!(status.conflicts.is_empty(), "{:?}", status.conflicts);
    assert!(status.paused_prefixes.is_empty());
}
