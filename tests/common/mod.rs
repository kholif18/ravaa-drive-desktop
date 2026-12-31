//! Fixture server lokal bersama untuk integration test desktop
//! (dipakai `m0_server_fixture.rs`, `m1_sync_engine.rs`, `m3_watch_offline.rs`).
//!
//! Menjalankan binary `ravaa-drive` sungguhan dengan DB SQLite temp,
//! direktori upload temp, dan port acak — lalu seed satu user admin dan
//! login lewat `mobile-login` untuk memperoleh token `ravaa_…`.
//!
//! Binary dicari dari `$RAVA_SERVER_BIN`, lalu fallback ke build debug
//! repo server di `~/Projects/ravaa-drive-rs`. Bila tidak ada,
//! [`start_fixture`] mengembalikan `None` dan test pemanggil skip dengan
//! pesan jelas. Server wajib dijalankan dengan cwd = root repo server
//! karena path migrasinya dicari relatif terhadap cwd.
//!
//! Server dimatikan lewat `Drop` (termasuk saat test panic) dan seluruh
//! direktori temp dibuang setelahnya — tidak ada test yang menyentuh
//! server sungguhan. [`Fixture::stop_server`] / [`Fixture::start_server`]
//! memungkinkan skenario offline/online (M3) pada DB & port yang sama.

use ravaa_drive_desktop::client::{ClientError, ServerClient};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Email user fixture yang dibuat `create-admin`.
pub const FIXTURE_EMAIL: &str = "desktop-fixture@example.test";
const FIXTURE_PASSWORD: &str = "fixture-pass-123";
/// Pengguna kedua (penerima share) untuk skenario Shared With Me.
pub const SECOND_EMAIL: &str = "teman-fixture@example.test";
const SECOND_PASSWORD: &str = "teman-pass-123";
const JWT_SECRET: &str = "fixture-desktop-secret-0123456789";

/// Server binary fixture; `None` ⇒ test skip.
fn server_binary() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("RAVA_SERVER_BIN") {
        let path = PathBuf::from(custom);
        if path.is_file() {
            return Some(path);
        }
    }
    let home = std::env::var("HOME").ok()?;
    let path = Path::new(&home).join("Projects/ravaa-drive-rs/target/debug/ravaa-drive");
    path.is_file().then_some(path)
}

fn server_root(binary: &Path) -> Option<PathBuf> {
    binary.ancestors().find_map(|dir| {
        let candidate = dir.join("crates/ravaa-server/migrations");
        candidate.is_dir().then(|| dir.to_path_buf())
    })
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind port bebas");
    listener.local_addr().expect("addr").port()
}

fn fixture_env(dir: &Path, port: u16) -> Vec<(String, String)> {
    vec![
        (
            "DATABASE_URL".to_string(),
            format!("file:{}", dir.join("fixture.db").display()),
        ),
        (
            "UPLOAD_DIR".to_string(),
            dir.join("uploads").display().to_string(),
        ),
        (
            "STATIC_DIR".to_string(),
            dir.join("dist").display().to_string(),
        ),
        ("PORT".to_string(), port.to_string()),
        ("JWT_SECRET".to_string(), JWT_SECRET.to_string()),
        ("APP_ENV".to_string(), "development".to_string()),
        ("RUST_LOG".to_string(), "warn".to_string()),
    ]
}

fn apply_env(command: &mut Command, env: &[(String, String)]) {
    for (key, value) in env {
        command.env(key, value);
    }
}

/// Child server yang selalu dimatikan saat drop.
struct ServerChild(Child);

impl Drop for ServerChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Parameter proses server (untuk stop/start; DB file yang sama dipakai
/// ulang sehingga data bertahan lintas restart proses server).
/// `dead_code`: field-nya hanya dipakai skenario M3 — di target M0/M1
/// item ini memang tidak terpakai dan itu disengaja.
#[allow(dead_code)]
struct ServerProc {
    binary: PathBuf,
    root: PathBuf,
    base_dir: PathBuf,
    env: Vec<(String, String)>,
}

/// Spawn satu proses server fixture; log ditulis (di-truncate) ke `log_path`.
fn spawn_server(proc: &ServerProc, log_path: &Path) -> ServerChild {
    let log_file = std::fs::File::create(log_path).expect("buat server.log");
    let log_for_err = log_file.try_clone().expect("clone log");
    let mut cmd = Command::new(&proc.binary);
    cmd.current_dir(&proc.root)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_for_err));
    apply_env(&mut cmd, &proc.env);
    ServerChild(cmd.spawn().expect("spawn server fixture"))
}

/// Tunggu server menjawab (token dummy harus 401 = router hidup).
async fn wait_until_ready(base_url: &str, child: &mut ServerChild, log_path: &Path) {
    let probe = ServerClient::new(base_url, "ravaa_belum-login").expect("client probe");
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(status) = child.0.try_wait().expect("try_wait server") {
            let log = std::fs::read_to_string(log_path).unwrap_or_default();
            panic!("server fixture mati lebih awal ({status}). Log:\n{log}");
        }
        match probe.me().await {
            Err(ClientError::Unauthorized(_)) => break,
            Err(ClientError::Transport(_)) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(other) => panic!("probe /api/auth/me jawaban tak terduga: {other}"),
            Ok(_) => panic!("probe token dummy tidak boleh berhasil"),
        }
        if Instant::now() >= deadline {
            let log = std::fs::read_to_string(log_path).unwrap_or_default();
            panic!("server fixture tidak siap dalam 20 detik. Log:\n{log}");
        }
    }
}

/// Fixture server yang hidup selama test.
#[allow(dead_code)] // field khusus M3 (token/proc/child) tak terpakai di target M0/M1
pub struct Fixture {
    dir: tempfile::TempDir,
    base_url: String,
    client: ServerClient,
    second_client: ServerClient,
    token: String,
    proc: ServerProc,
    child: Option<ServerChild>,
}

impl Fixture {
    /// Direktori temp fixture (DB server, uploads, dan ruang kerja test).
    pub fn dir(&self) -> &Path {
        self.dir.path()
    }

    /// URL dasar server fixture (`http://127.0.0.1:<port-acak>`).
    #[allow(dead_code)] // tak dipakai semua target test (m5 memakai client langsung)
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Client terotentikasi token fixture (hasil mobile-login).
    #[allow(dead_code)] // tak dipakai semua target test (m6 memakai token service)
    pub fn client(&self) -> &ServerClient {
        &self.client
    }

    /// Client pengguna kedua (penerima share pada skenario M7).
    #[allow(dead_code)] // hanya dipakai target m7
    pub fn second_client(&self) -> &ServerClient {
        &self.second_client
    }

    /// Token fixture mentah (untuk membangun SyncService/client kedua).
    #[allow(dead_code)]
    pub fn token(&self) -> &str {
        &self.token
    }

    /// Matikan server (simulasi offline total). Data di DB file temp bertahan.
    #[allow(dead_code)]
    pub fn stop_server(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.0.kill();
            let _ = child.0.wait();
        }
    }

    /// Hidupkan lagi server pada port & DB yang sama, tunggu siap.
    #[allow(dead_code)]
    pub async fn start_server(&mut self) {
        if self.child.is_none() {
            let log_path = self.proc.base_dir.join("server.log");
            let mut child = spawn_server(&self.proc, &log_path);
            let base_url = self.base_url.clone();
            wait_until_ready(&base_url, &mut child, &log_path).await;
            self.child = Some(child);
        }
    }
}

/// Jalankan server fixture dan login. `None` bila binary server tak ada.
pub async fn start_fixture() -> Option<Fixture> {
    let binary = server_binary()?;
    let root = server_root(&binary).expect("root repo server dari path binary");

    let dir = tempfile::tempdir().expect("tempdir fixture");
    let base_dir = dir.path().to_path_buf();
    std::fs::create_dir_all(base_dir.join("uploads")).expect("buat uploads");
    std::fs::create_dir_all(base_dir.join("dist")).expect("buat dist");
    let log_path = base_dir.join("server.log");
    let port = free_port();
    let base_url = format!("http://127.0.0.1:{port}");
    let env = fixture_env(&base_dir, port);

    // Seed user lewat subcommand resmi server (memang tidak ada register publik).
    let mut create = Command::new(&binary);
    create
        .arg("create-admin")
        .arg(FIXTURE_EMAIL)
        .arg(FIXTURE_PASSWORD)
        .arg("Desktop Fixture")
        .current_dir(&root);
    apply_env(&mut create, &env);
    let created = create.output().expect("jalankan create-admin");
    assert!(
        created.status.success(),
        "create-admin gagal: {}\n{}",
        String::from_utf8_lossy(&created.stdout),
        String::from_utf8_lossy(&created.stderr)
    );

    // Pengguna kedua sebagai penerima share (skenario Shared With Me).
    let mut create2 = Command::new(&binary);
    create2
        .arg("create-user")
        .arg(SECOND_EMAIL)
        .arg(SECOND_PASSWORD)
        .arg("Teman Uji")
        .current_dir(&root);
    apply_env(&mut create2, &env);
    let created2 = create2.output().expect("jalankan create-user kedua");
    assert!(
        created2.status.success(),
        "create-user kedua gagal: {}\n{}",
        String::from_utf8_lossy(&created2.stdout),
        String::from_utf8_lossy(&created2.stderr)
    );

    let proc = ServerProc {
        binary: binary.clone(),
        root: root.clone(),
        base_dir: base_dir.clone(),
        env: env.clone(),
    };
    let mut child = spawn_server(&proc, &log_path);
    wait_until_ready(&base_url, &mut child, &log_path).await;

    let login = ServerClient::mobile_login(
        &base_url,
        FIXTURE_EMAIL,
        FIXTURE_PASSWORD,
        "Desktop Fixture",
    )
    .await
    .expect("mobile-login fixture");
    assert!(
        login.token.starts_with("ravaa_"),
        "token harus berprefix ravaa_"
    );
    let token = login.token.clone();
    let client = ServerClient::new(&base_url, &login.token).expect("client fixture");
    let second_login = ServerClient::mobile_login(
        &base_url,
        SECOND_EMAIL,
        SECOND_PASSWORD,
        "Desktop Fixture Kedua",
    )
    .await
    .expect("mobile-login pengguna kedua");
    let second_client = ServerClient::new(&base_url, &second_login.token).expect("client kedua");

    Some(Fixture {
        dir,
        base_url,
        client,
        second_client,
        token,
        proc,
        child: Some(child),
    })
}

/// Pesan skip seragam bila binary server fixture tidak tersedia.
pub fn skip_message() -> String {
    "SKIP: binary server fixture tidak ditemukan \
     (set RAVAA_SERVER_BIN atau build ravaa-drive-rs dulu)"
        .to_string()
}
