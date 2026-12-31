//! Integration test Milestone 5 (bagian selective sync): folder
//! terpilih saja yang disinkronkan; yang lain dibekukan apa adanya di
//! kedua sisi — tidak diunduh, tidak diunggah, dan dicabut dari pilihan
//! **tidak** menghapus apa pun.

mod common;

use common::{skip_message, start_fixture};
use ravaa_drive_desktop::client::ServerClient;
use ravaa_drive_desktop::engine::scan::{remote_tree_to_paths, RemoteSnapshot};
use ravaa_drive_desktop::engine::sync::{run_sync, set_selective_roots};
use ravaa_drive_desktop::state::StateDb;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

async fn remote_paths(client: &ServerClient) -> BTreeMap<String, RemoteSnapshot> {
    let tree = client.list_tree(None).await.expect("listing remote");
    remote_tree_to_paths(&tree).expect("peta path remote")
}

fn write_local(root: &Path, rel: &str, content: &[u8]) {
    let path = local_abs(root, rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mkdir lokal");
    }
    std::fs::write(&path, content).expect("tulis lokal");
}

fn local_abs(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |acc, part| acc.join(part))
}

async fn sync_clean(client: &ServerClient, state: &StateDb, root: &Path, label: &str) {
    let report = run_sync(client, state, root)
        .await
        .unwrap_or_else(|e| panic!("sync {label}: {e}"));
    assert!(report.failures.is_empty(), "{label}: {:?}", report.failures);
    assert_eq!(report.pending_queue, 0, "{label}");
}

#[tokio::test]
async fn m5_selective_sync_bekukan_folder_tak_terpilih() {
    let Some(fixture) = start_fixture().await else {
        eprintln!("{}", skip_message());
        return;
    };
    let fixture_dir = fixture.dir().to_path_buf();
    let root = fixture_dir.join("sync");
    std::fs::create_dir_all(&root).expect("mkdir root");
    let state = StateDb::open(&fixture_dir.join("state.db")).expect("state db");

    // Tiga ranah: A (akan dipilih), B (tidak), dan file di root.
    write_local(&root, "A/a.txt", b"isi A\n");
    write_local(&root, "B/b.txt", b"isi B\n");
    write_local(&root, "root.txt", b"isi root\n");

    // Seed satu file server-only di C untuk arah unduh selective.
    let c_folder = fixture
        .client()
        .create_folder("C", None)
        .await
        .expect("folder C di server");
    let src = fixture_dir.join("seed-c.txt");
    std::fs::write(&src, b"isi C dari server\n").expect("tulis seed C");
    fixture
        .client()
        .upload_file(&src, Some(&c_folder.id), None)
        .await
        .expect("upload C");

    // ── Selective hanya A ─────────────────────────────────────────────
    let stored = set_selective_roots(&state, Some(&["A".to_string()])).expect("set selective");
    assert_eq!(stored, Some(vec!["A".to_string()]));

    sync_clean(fixture.client(), &state, &root, "hanya A").await;
    let remote = remote_paths(fixture.client()).await;
    assert!(
        remote.contains_key("A/a.txt"),
        "A terupload: {:?}",
        remote.keys().collect::<Vec<_>>()
    );
    assert!(!remote.contains_key("B/b.txt"), "B tidak boleh terupload");
    assert!(
        !remote.contains_key("root.txt"),
        "file root tidak boleh terupload"
    );
    assert!(
        !local_abs(&root, "C/c-seed.txt").exists() && !local_abs(&root, "C").exists(),
        "folder C dari server tidak boleh terunduh saat tidak dipilih"
    );

    // Ubah B lokal + buat file root baru: tetap tidak tersentuh server.
    write_local(&root, "B/b.txt", b"isi B hasil edit lokal lebih panjang\n");
    write_local(&root, "root2.txt", b"root kedua\n");
    sync_clean(fixture.client(), &state, &root, "tetap hanya A").await;
    let remote = remote_paths(fixture.client()).await;
    assert!(!remote.contains_key("B/b.txt"));
    assert!(!remote.contains_key("root2.txt"));

    // ── Cabut selective: semua tersinkron ─────────────────────────────
    let cleared = set_selective_roots(&state, None).expect("clear selective");
    assert_eq!(cleared, None);
    sync_clean(fixture.client(), &state, &root, "semua folder").await;

    let remote = remote_paths(fixture.client()).await;
    for rel in ["B/b.txt", "root.txt", "root2.txt", "C/seed-c.txt"] {
        assert!(
            remote.contains_key(rel),
            "{rel} harus tersinkron sesudah clear"
        );
    }
    assert!(
        local_abs(&root, "C/seed-c.txt").is_file(),
        "C terunduh sesudah clear"
    );

    // ── Pilih lagi hanya A: B/C/root dibekukan, TIDAK dihapus ─────────
    set_selective_roots(&state, Some(&["A".to_string()])).expect("set selective lagi");
    let report = run_sync(fixture.client(), &state, &root)
        .await
        .expect("sync pilih A lagi");
    assert!(report.failures.is_empty());
    assert_eq!(
        report.planned_ops, 0,
        "tidak ada operasi untuk folder tak terpilih"
    );
    let remote = remote_paths(fixture.client()).await;
    assert!(
        remote.contains_key("B/b.txt"),
        "B di server tidak boleh ikut terhapus"
    );
    assert!(
        local_abs(&root, "B/b.txt").is_file(),
        "B lokal tidak boleh ikut terhapus"
    );
    assert!(local_abs(&root, "C/seed-c.txt").is_file());
}
