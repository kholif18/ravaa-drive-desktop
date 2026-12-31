//! Integration test Milestone 3: watcher daemon + offline queue +
//! scan berkala, melawan server fixture lokal sungguhan.
//!
//! Skenario gerbang M3 (ROADMAP.md), semuanya **tanpa campur tangan
//! manual** setelah daemon menyala (semua sync lewat `run_watch_loop`
//! di atas `SyncService` yang sama dengan CLI/UI):
//! 1. daemon menyinkronkan file awal sendiri (tick pertama + event);
//! 2. server dimatikan → ubah/tambah/hapus lokal → daemon tetap hidup
//!    melewati siklus-siklus gagal → server dihidupkan → semua
//!    perubahan offline itu tersinkron sendiri;
//! 3. antrean persisten: operasi yang gagal saat offline (attempts
//!    naik, retry terjadwal) ter-flush sendiri sesudah backoff lewat;
//! 4. rename massal satu direktori (ala `git checkout`) tetap ketemu
//!    dan tersinkron benar isinya.

mod common;

use common::{skip_message, start_fixture};
use ravaa_drive_desktop::client::ServerClient;
use ravaa_drive_desktop::config::{DevConfig, TokenSource};
use ravaa_drive_desktop::engine::scan::{remote_tree_to_paths, RemoteSnapshot};
use ravaa_drive_desktop::engine::service::SyncService;
use ravaa_drive_desktop::engine::sync::{execute_due_queue, plan_and_enqueue};
use ravaa_drive_desktop::engine::watch::{run_watch_loop, WatchConfig};
use ravaa_drive_desktop::state::StateDb;
use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

async fn remote_paths(client: &ServerClient) -> BTreeMap<String, RemoteSnapshot> {
    let tree = client.list_tree(None).await.expect("listing remote");
    remote_tree_to_paths(&tree).expect("peta path remote")
}

/// Polling sampai kondisi terpenuhi atau timeout (batas atas tegas).
async fn wait_until<F, Fut>(label: &str, timeout: Duration, mut f: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = Instant::now() + timeout;
    loop {
        if f().await {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timeout {timeout:?} menunggu: {label}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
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

async fn server_bytes(client: &ServerClient, fixture_dir: &Path, rel: &str) -> Vec<u8> {
    let paths = remote_paths(client).await;
    let snapshot = paths
        .get(rel)
        .unwrap_or_else(|| panic!("{rel} harus ada di server"));
    let leaf = rel.rsplit('/').next().unwrap_or(rel);
    let dest = fixture_dir.join("ambil-m3").join(leaf);
    client
        .download_raw_to_file(&snapshot.server_id, &dest, 0)
        .await
        .expect("download isi server");
    std::fs::read(&dest).expect("baca isi server")
}

#[tokio::test]
async fn m3_watcher_offline_dan_scan_berkala() {
    let Some(mut fixture) = start_fixture().await else {
        eprintln!("{}", skip_message());
        return;
    };
    let fixture_dir = fixture.dir().to_path_buf();
    let root = fixture_dir.join("sync");
    std::fs::create_dir_all(&root).expect("mkdir root sync");
    let db_path = fixture_dir.join("state.db");

    let config = DevConfig {
        server_url: fixture.base_url().to_string(),
        sync_root: root.clone(),
        token: fixture.token().to_string(),
        token_source: TokenSource::Keyring,
        state_db_path: db_path.clone(),
    };
    let service = Arc::new(SyncService::new(config).expect("service engine"));

    // ── Fase 1: daemon menyinkronkan sendiri ──────────────────────────
    write_local(&root, "A.txt", b"versi A1 cukup panjang\n");
    write_local(&root, "C.txt", b"isi C awal\n");

    let shutdown = Arc::new(AtomicBool::new(false));
    let daemon = tokio::spawn(run_watch_loop(
        service.clone(),
        WatchConfig {
            debounce: Duration::from_millis(300),
            periodic_interval: Duration::from_secs(1),
        },
        shutdown.clone(),
        None,
    ));

    wait_until(
        "daemon mengupload A.txt dan C.txt",
        Duration::from_secs(20),
        || async {
            let paths = remote_paths(fixture.client()).await;
            paths.contains_key("A.txt") && paths.contains_key("C.txt")
        },
    )
    .await;

    // ── Fase 2: offline total → perubahan lokal → online lagi ─────────
    fixture.stop_server();
    const A2: &[u8] = b"versi A2 hasil edit saat offline jauh lebih panjang\n";
    write_local(&root, "A.txt", A2);
    write_local(&root, "B.txt", b"file baru saat offline\n");
    std::fs::remove_file(local_abs(&root, "C.txt")).expect("hapus C saat offline");

    // Beri daemon beberapa siklus gagal; ia tidak boleh mati.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(
        !daemon.is_finished(),
        "daemon harus tetap hidup melewati kegagalan offline"
    );

    fixture.start_server().await;
    wait_until(
        "perubahan offline tersinkron sendiri",
        Duration::from_secs(25),
        || async {
            let paths = remote_paths(fixture.client()).await;
            let a_ok = paths
                .get("A.txt")
                .map(|s| s.size == Some(A2.len() as i64))
                .unwrap_or(false);
            a_ok && paths.contains_key("B.txt") && !paths.contains_key("C.txt")
        },
    )
    .await;
    assert_eq!(
        server_bytes(fixture.client(), &fixture_dir, "A.txt").await,
        A2
    );
    assert_eq!(
        server_bytes(fixture.client(), &fixture_dir, "B.txt").await,
        b"file baru saat offline\n"
    );

    // ── Fase 3: operasi antrean gagal offline → flush sesudah backoff ─
    service.set_paused(true);
    write_local(&root, "D.txt", b"data D dari antrean persisten\n");
    {
        // Handle DB kedua pada file yang sama (service memegang koneksi
        // lain; WAL + busy_timeout membuatnya aman untuk akses singkat ini).
        let db2 = StateDb::open(&db_path).expect("buka db kedua");
        let (_plan, enqueued) = plan_and_enqueue(fixture.client(), &db2, &root)
            .await
            .expect("plan+enqueue D");
        assert!(enqueued >= 1, "operasi D harus masuk antrean");
        assert!(!db2.list_queue().expect("queue").is_empty());
        assert!(
            !remote_paths(fixture.client()).await.contains_key("D.txt"),
            "D belum boleh di server sebelum eksekusi"
        );

        // Offline: eksekusi gagal, attempts naik, operasi TETAP di antrean.
        fixture.stop_server();
        let dead = ServerClient::new("http://127.0.0.1:1", fixture.token()).expect("client mati");
        let exec = execute_due_queue(&dead, &db2, &root)
            .await
            .expect("execute offline tidak boleh panic");
        assert_eq!(exec.completed, 0);
        assert!(!exec.failures.is_empty(), "kegagalan harus tercatat");
        let queue = db2.list_queue().expect("queue sesudah gagal");
        assert!(
            queue
                .iter()
                .any(|r| r.attempts >= 1 && r.last_error.is_some()),
            "operasi gagal harus tetap di antrean dengan attempts: {queue:?}"
        );

        fixture.start_server().await;
    }
    service.set_paused(false);
    // Backoff pertama 5 dtk: daemon (tick 1 dtk) men-flush sendiri sesudahnya.
    wait_until(
        "antrean D ter-flush sesudah backoff",
        Duration::from_secs(30),
        || async { remote_paths(fixture.client()).await.contains_key("D.txt") },
    )
    .await;
    assert_eq!(
        server_bytes(fixture.client(), &fixture_dir, "D.txt").await,
        b"data D dari antrean persisten\n"
    );

    // ── Fase 4: rename massal ala git checkout ────────────────────────
    write_local(&root, "Mass/m1.txt", b"satu\n");
    write_local(&root, "Mass/m2.txt", b"dua versi awal\n");
    write_local(&root, "Mass/m3.txt", b"tiga\n");
    wait_until("Mass awal tersinkron", Duration::from_secs(20), || async {
        remote_paths(fixture.client())
            .await
            .contains_key("Mass/m3.txt")
    })
    .await;

    std::fs::rename(local_abs(&root, "Mass"), local_abs(&root, "MassBaru"))
        .expect("rename massal direktori");
    write_local(
        &root,
        "MassBaru/m2.txt",
        b"dua hasil edit sesudah checkout massal lebih panjang\n",
    );

    wait_until(
        "rename massal tersinkron",
        Duration::from_secs(25),
        || async {
            let paths = remote_paths(fixture.client()).await;
            paths.contains_key("MassBaru/m1.txt")
                && paths.contains_key("MassBaru/m2.txt")
                && paths.contains_key("MassBaru/m3.txt")
                && !paths.contains_key("Mass/m1.txt")
        },
    )
    .await;
    assert_eq!(
        server_bytes(fixture.client(), &fixture_dir, "MassBaru/m2.txt").await,
        b"dua hasil edit sesudah checkout massal lebih panjang\n"
    );
    assert_eq!(read_local(&root, "MassBaru/m1.txt"), b"satu\n");

    // ── Berhenti rapi + keadaan akhir benar-benar settled ─────────────
    shutdown.store(true, Ordering::SeqCst);
    let summary = tokio::time::timeout(Duration::from_secs(10), daemon)
        .await
        .expect("daemon harus berhenti rapi saat shutdown")
        .expect("daemon selesai tanpa error")
        .expect("watch summary");
    assert!(summary.cycles > 0, "daemon harus sudah menjalankan siklus");
    assert!(
        summary.succeeded > 0,
        "harus ada siklus sukses: {summary:?}"
    );

    let report = service.sync_now().await.expect("sync final");
    assert_eq!(
        report.planned_ops, 0,
        "keadaan akhir harus settled: {report:?}"
    );
    assert!(report.conflicts.is_empty());
    assert_eq!(report.pending_queue, 0);
}
