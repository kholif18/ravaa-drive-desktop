import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { getVersion } from "@tauri-apps/api/app";
import { check } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";
import logoUrl from "./assets/logo.png";

// UI Milestone 5+: glassmorphism gelap + sidebar navigasi.
//
// UI hanya memanggil perintah Tauri (commands.rs) yang meneruskan ke
// SyncService library — tidak ada logika sync di sini, dan token hanya
// transit sesaat dari form ke keyring OS. Tidak ada perintah yang
// mengembalikan token ke frontend.

const glassPanel =
  "glass-panel rounded-2xl p-4";
const btnPrimary =
  "btn-accent rounded-xl px-3.5 py-1.5 text-sm font-semibold shadow-lg shadow-black/30 transition disabled:cursor-not-allowed disabled:opacity-40 disabled:shadow-none";
const btnGlass =
  "btn-glass rounded-xl px-3.5 py-1.5 text-sm font-medium transition disabled:cursor-not-allowed disabled:opacity-40";
const inputCls =
  "input-glass w-full rounded-xl px-3 py-2 text-sm transition";
const labelCls = "mb-1.5 block text-sm font-medium";
const subText = "text-xs muted-text";

function formatRetry(epochSecs) {
  if (epochSecs == null) return "segera";
  return new Date(epochSecs * 1000).toLocaleString("id-ID");
}

function formatBytes(n) {
  if (n == null) return "—";
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MB`;
  if (n < 1024 * 1024 * 1024 * 1024) return `${(n / (1024 * 1024 * 1024)).toFixed(1)} GB`;
  return `${(n / (1024 * 1024 * 1024 * 1024)).toFixed(1)} TB`;
}

function formatDateTime(iso) {
  if (!iso) return "—";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "—";
  return d.toLocaleString("id-ID", {
    day: "2-digit",
    month: "short",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function permLabel(p) {
  if (p === "edit") return "Bisa diedit";
  if (p === "view") return "Hanya lihat";
  return p || "";
}

function sharedByLabel(share) {
  const b = share?.sharedBy;
  return b?.fullName || b?.email || "pengguna lain";
}

function formatSyncTime(epochSecs) {
  if (!epochSecs) return null;
  return new Date(epochSecs * 1000).toLocaleString("id-ID", {
    day: "2-digit",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function SunIcon() {
  return (
    <svg
      width="16"
      height="16"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <circle cx="12" cy="12" r="4" />
      <path d="M12 2v2" />
      <path d="M12 20v2" />
      <path d="m4.93 4.93 1.41 1.41" />
      <path d="m17.66 17.66 1.41 1.41" />
      <path d="M2 12h2" />
      <path d="M20 12h2" />
      <path d="m6.34 17.66-1.41 1.41" />
      <path d="m19.78 6.34-1.41 1.41" />
    </svg>
  );
}

function MoonIcon() {
  return (
    <svg
      width="16"
      height="16"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M12 3a6.364 6.364 0 0 0 9 9 9 9 0 1 1-9-9Z" />
    </svg>
  );
}

function EyeIcon() {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0" />
      <circle cx="12" cy="12" r="3" />
    </svg>
  );
}

function EyeOffIcon() {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M10.733 5.076a10.744 10.744 0 0 1 11.205 6.575 1 1 0 0 1 0 .696 10.747 10.747 0 0 1-1.444 2.49" />
      <path d="M14.084 14.158a3 3 0 0 1-4.242-4.242" />
      <path d="M17.479 17.499a10.75 10.75 0 0 1-15.417-5.151 1 1 0 0 1 0-.696 10.75 10.75 0 0 1 4.446-5.143" />
      <path d="m2 2 20 20" />
    </svg>
  );
}

/// Input password dengan tombol mata show/hide password.
function PasswordInput({
  id,
  value,
  onChange,
  placeholder,
  autoComplete,
  onKeyDown,
  visible,
  onToggle,
}) {
  return (
    <div className="relative">
      <input
        id={id}
        type={visible ? "text" : "password"}
        className={`${inputCls} pr-11`}
        value={value}
        onChange={onChange}
        placeholder={placeholder}
        autoComplete={autoComplete}
        onKeyDown={onKeyDown}
      />
      <button
        type="button"
        onClick={onToggle}
        aria-label={visible ? "Sembunyikan password" : "Tampilkan password"}
        title={visible ? "Sembunyikan password" : "Tampilkan password"}
        className="absolute right-2 top-1/2 -translate-y-1/2 rounded-lg p-1.5 muted-text transition hover:scale-110 hover:bg-white/10 hover:text-[var(--fg)] active:scale-90"
      >
        {visible ? <EyeOffIcon /> : <EyeIcon />}
      </button>
    </div>
  );
}

const NAV = [
  { id: "status", label: "Status" },
  { id: "konflik", label: "Konflik" },
  { id: "riwayat", label: "Riwayat" },
  { id: "dibagikan", label: "Dibagikan" },
  { id: "pengaturan", label: "Pengaturan" },
];

export default function App() {
  const [view, setView] = useState("status");
  const [status, setStatus] = useState(null);
  const [pubConfig, setPubConfig] = useState(null);
  const [me, setMe] = useState(null);
  const [meError, setMeError] = useState("");
  const [autostart, setAutostart] = useState(null);
  const [busy, setBusy] = useState("");
  const [resolving, setResolving] = useState("");
  const [notice, setNotice] = useState(null);
  const [form, setForm] = useState({ serverUrl: "", syncRoot: "", token: "" });
  const [loginForm, setLoginForm] = useState({ email: "", password: "" });
  const [searchQuery, setSearchQuery] = useState("");
  const [versionsTarget, setVersionsTarget] = useState("");
  const [versionsData, setVersionsData] = useState(null);
  const [restoreBusyId, setRestoreBusyId] = useState("");
  const [sharedData, setSharedData] = useState(null);
  const [sharedBusyId, setSharedBusyId] = useState("");
  const [showLoginPassword, setShowLoginPassword] = useState(false);
  const [showToken, setShowToken] = useState(false);
  const [theme, setTheme] = useState(() => {
    try {
      return localStorage.getItem("ravaa-theme") || "dark";
    } catch {
      return "dark";
    }
  });
  const [appVersion, setAppVersion] = useState("");
  const [storageStats, setStorageStats] = useState(null);
  const [updateNote, setUpdateNote] = useState("");
  const [pendingUpdateVersion, setPendingUpdateVersion] = useState("");
  const [updateProgress, setUpdateProgress] = useState(null);
  const pendingUpdateRef = useRef(null);
  const [sidebarWidth, setSidebarWidth] = useState(() => {
    try {
      const saved = parseInt(localStorage.getItem("ravaa-sidebar-width") || "", 10);
      return Number.isFinite(saved) ? Math.min(320, Math.max(160, saved)) : 208;
    } catch {
      return 208;
    }
  });
  const [selectiveText, setSelectiveText] = useState("");

  const loadAll = useCallback(async () => {
    try {
      const [s, cfg] = await Promise.all([
        invoke("get_status"),
        invoke("get_public_config"),
      ]);
      setStatus(s);
      setPubConfig(cfg);
      setForm((prev) => ({
        serverUrl: cfg.server_url || prev.serverUrl,
        syncRoot: cfg.sync_root || prev.syncRoot,
        token: "",
      }));
      setSelectiveText((s.selective_roots ?? []).join("\n"));
    } catch (e) {
      setNotice({ type: "error", text: `Gagal membaca status: ${e}` });
    }
    try {
      setAutostart(await invoke("get_autostart"));
    } catch {
      setAutostart(null);
    }
  }, []);

  const refreshStorage = useCallback(async () => {
    try {
      setStorageStats(await invoke("get_storage_stats"));
    } catch {
      setStorageStats(null);
    }
  }, []);

  const testConnection = useCallback(async () => {
    try {
      const user = await invoke("get_me");
      setMe(user);
      setMeError("");
      refreshStorage();
      return user;
    } catch (e) {
      setMe(null);
      setMeError(String(e));
      return null;
    }
  }, []);

  useEffect(() => {
    loadAll();
    testConnection();
  }, [loadAll, testConnection]);

  // Tema gelap/terang ala Ravaa Drive web: disimpan lokal, diterapkan
  // sebagai data-theme di <html> (variabel CSS di index.css).
  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    try {
      localStorage.setItem("ravaa-theme", theme);
    } catch {
      // penyimpanan lokal tidak tersedia — tema tetap jalan sesi ini
    }
  }, [theme]);

  useEffect(() => {
    try {
      localStorage.setItem("ravaa-sidebar-width", String(sidebarWidth));
    } catch {
      // penyimpanan lokal tidak tersedia — lebar tetap jalan sesi ini
    }
  }, [sidebarWidth]);

  useEffect(() => {
    getVersion()
      .then(setAppVersion)
      .catch(() => setAppVersion("0.1.5"));
  }, []);

  // Catatan hasil cek pembaruhan di sebelah tombol hilang sendiri.
  useEffect(() => {
    if (!updateNote) return undefined;
    const timer = setTimeout(() => setUpdateNote(""), 4000);
    return () => clearTimeout(timer);
  }, [updateNote]);
  // (pendingUpdateVersion sengaja tidak ikut dibersihkan timer:
  // tawaran inline tetap tampil sampai pengguna memilih.)

  // Segarkan kartu status & koneksi secara berkala — daemon watcher
  // di background (backend) bisa mengubah antrean/entri tanpa
  // pengguna menekan apa pun. Hanya status+me yang diperbarui di sini;
  // field form tidak pernah ditimpa polling.
  useEffect(() => {
    const id = setInterval(async () => {
      refreshStorage();
      try {
        setStatus(await invoke("get_status"));
      } catch {
        // abaikan: loadAll berikutnya akan menampilkan errornya
      }
      try {
        setMe(await invoke("get_me"));
        setMeError("");
      } catch (e) {
        setMe(null);
        setMeError(String(e));
      }
    }, 15000);
    return () => clearInterval(id);
  }, [refreshStorage]);

  // Notifikasi banner hilang sendiri: sukses 4 dtk, error 7 dtk
  // (error lebih lama karena perlu dibaca). Tombol × juga menutupnya.
  useEffect(() => {
    if (!notice) return undefined;
    const timer = setTimeout(
      () => setNotice(null),
      notice.type === "error" ? 7000 : 4000
    );
    return () => clearTimeout(timer);
  }, [notice]);

  async function handleSync() {
    setBusy("sync");
    setNotice(null);
    try {
      const report = await invoke("sync_now");
      const parts = [
        `${report.completed} operasi tuntas`,
        `${report.pending_queue} sisa antrean`,
      ];
      if (report.failures?.length) {
        parts.push(
          `${report.failures.length} gagal (tetap di antrean untuk retry otomatis)`
        );
      }
      if (report.conflicts?.length) {
        parts.push(
          `${report.conflicts.length} konflik dipertahankan apa adanya (tidak ditimpa)`
        );
      }
      setNotice({ type: "ok", text: `Sinkronisasi selesai: ${parts.join(" · ")}.` });
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
    } finally {
      setBusy("");
      loadAll();
      testConnection();
    }
  }

  async function handleTogglePause() {
    if (!status) return;
    setBusy("pause");
    try {
      await invoke("set_paused", { paused: !status.paused });
      setNotice({
        type: "ok",
        text: status.paused
          ? "Sinkronisasi dilanjutkan."
          : "Sinkronisasi dijeda. Perubahan lokal tetap aman di disk dan antrean.",
      });
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
    } finally {
      setBusy("");
      loadAll();
    }
  }

  async function handleTest() {
    setBusy("test");
    setNotice(null);
    const user = await testConnection();
    setNotice(
      user
        ? { type: "ok", text: `Terhubung sebagai ${user.email}.` }
        : { type: "error", text: meError || "Koneksi/token belum bisa dipakai." }
    );
    setBusy("");
  }

  async function handleLogin() {
    setBusy("login");
    setNotice(null);
    try {
      const user = await invoke("login", {
        serverUrl: form.serverUrl.trim(),
        email: loginForm.email.trim(),
        password: loginForm.password,
        syncRoot: form.syncRoot.trim(),
      });
      setLoginForm({ email: "", password: "" });
      setNotice({
        type: "ok",
        text: `Masuk sebagai ${user.email} — token perangkat tersimpan di keyring OS.`,
      });
      await loadAll();
      await testConnection();
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
    } finally {
      setBusy("");
    }
  }

  async function handlePickFolder() {
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        title: "Pilih folder sinkron Ravaa Drive",
        defaultPath: form.syncRoot || undefined,
      });
      if (typeof selected === "string" && selected) {
        setForm((prev) => ({ ...prev, syncRoot: selected }));
      }
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
    }
  }

  async function handlePinSidebar() {
    setBusy("pin");
    try {
      const pinned = await invoke("pin_to_sidebar");
      setNotice({
        type: "ok",
        text: pinned
          ? "Folder sinkron disematkan ke sidebar file manager."
          : "Penyematan sidebar belum didukung di OS ini — folder default tetap mudah dicari dari profil pengguna.",
      });
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
    } finally {
      setBusy("");
    }
  }

  async function handleSave(e) {
    e.preventDefault();
    setBusy("save");
    setNotice(null);
    try {
      const cfg = await invoke("save_settings", {
        serverUrl: form.serverUrl.trim(),
        token: form.token.trim() ? form.token.trim() : null,
        syncRoot: form.syncRoot.trim(),
      });
      setPubConfig(cfg);
      setForm((prev) => ({ ...prev, token: "" }));
      setNotice({
        type: "ok",
        text: "Pengaturan tersimpan. Token (bila diisi) hanya ada di keyring OS.",
      });
      await loadAll();
      await testConnection();
    } catch (err) {
      setNotice({ type: "error", text: String(err) });
    } finally {
      setBusy("");
    }
  }

  async function handleSaveSelective() {
    const roots = selectiveText
      .split("\n")
      .map((line) => line.trim())
      .filter(Boolean);
    setBusy("selective");
    setNotice(null);
    try {
      const stored = await invoke("set_selective_roots", { roots });
      setSelectiveText(stored ? stored.join("\n") : "");
      setNotice({
        type: "ok",
        text: stored
          ? `Hanya folder berikut yang disinkronkan: ${stored.join(", ")}. Folder lain dibekukan apa adanya (tidak dihapus).`
          : "Selective sync dicabut — semua folder disinkronkan lagi.",
      });
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
    } finally {
      setBusy("");
      loadAll();
    }
  }

  async function handleAutostartChange(e) {
    const enabled = e.target.checked;
    setBusy("autostart");
    try {
      const result = await invoke("set_autostart", { enabled });
      setAutostart(result);
      setNotice({
        type: "ok",
        text: enabled
          ? "Autostart aktif — aplikasi menyala sendiri tiap login."
          : "Autostart nonaktif.",
      });
    } catch (err) {
      setNotice({ type: "error", text: String(err) });
      await loadAll();
    } finally {
      setBusy("");
    }
  }

  async function handleResolve(path, choice) {
    setResolving(`${path}|${choice}`);
    setNotice(null);
    try {
      const report = await invoke("resolve_conflict", { path, choice });
      if (report.failures?.length) {
        setNotice({
          type: "error",
          text: `Resolusi ${path} belum tuntas: ${report.failures.length} operasi gagal dan tetap di antrean (akan dicoba lagi otomatis).`,
        });
      } else {
        setNotice({ type: "ok", text: `Konflik ${path} selesai dipilih.` });
      }
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
    } finally {
      setResolving("");
      loadAll();
      testConnection();
    }
  }

  function updateErrorHint(e, verb) {
    const msg = String(e);
    const hint404 = msg.includes("404")
      ? " — aset tidak ditemukan (404), rilis terbaru mungkin belum selesai terbit; coba lagi nanti"
      : "";
    return `Gagal ${verb} pembaruhan: ${msg}${hint404} (butuh koneksi internet; pembaruhan resmi hanya dari GitHub Release repo ini)`;
  }

  async function handleCheckUpdate() {
    setBusy("update-check");
    setNotice(null);
    setUpdateNote("");
    try {
      const update = await check();
      if (!update) {
        // Hasil "sudah terbaru" tampil di sebelah tombolnya sendiri
        // lalu hilang otomatis — bukan banner besar di atas.
        setUpdateNote(`✓ Sudah versi terbaru (v${appVersion || "…"})`);
        return;
      }
      // Ada pembaruhan: tawarkan inline di sebelah tombol (tanpa
      // dialog native) — pengguna memilih Unduh & pasang atau Nanti.
      pendingUpdateRef.current = update;
      setPendingUpdateVersion(update.version);
    } catch (e) {
      setNotice({ type: "error", text: updateErrorHint(e, "memeriksa") });
    } finally {
      setBusy("");
    }
  }

  function clearPendingUpdate() {
    pendingUpdateRef.current = null;
    setPendingUpdateVersion("");
  }

  async function handleInstallUpdate() {
    const update = pendingUpdateRef.current;
    if (!update) return;
    setBusy("update-install");
    setUpdateProgress(0);
    setNotice(null);
    try {
      let downloaded = 0;
      let total = 0;
      await update.downloadAndInstall((event) => {
        if (event.event === "Started") {
          total = event.data.contentLength ?? 0;
        } else if (event.event === "Progress") {
          downloaded += event.data.chunkLength;
          if (total > 0) {
            setUpdateProgress(Math.round((downloaded / total) * 100));
          }
        }
      });
      setNotice({ type: "ok", text: "Pembaruhan terpasang — memulai ulang aplikasi…" });
      clearPendingUpdate();
      await relaunch();
    } catch (e) {
      setNotice({ type: "error", text: updateErrorHint(e, "memasang") });
    } finally {
      setBusy("");
      setUpdateProgress(null);
    }
  }

  async function handleLoadVersions(path) {
    setVersionsTarget(path);
    setVersionsData(null);
    setBusy("versions");
    setNotice(null);
    try {
      setVersionsData(await invoke("get_file_versions", { path }));
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
      setVersionsTarget("");
    } finally {
      setBusy("");
    }
  }

  async function handleRestoreVersion(versionId) {
    if (!versionsTarget) return;
    setRestoreBusyId(versionId);
    setNotice(null);
    try {
      const report = await invoke("restore_file_version", {
        path: versionsTarget,
        versionId,
      });
      if (report.failures?.length) {
        setNotice({
          type: "error",
          text: `Pemulihan belum tuntas: ${report.failures.length} operasi gagal dan tetap di antrean (akan dicoba lagi otomatis).`,
        });
      } else {
        setNotice({
          type: "ok",
          text: "Versi dipulihkan — isi file lokal sudah diganti ke versi tersebut.",
        });
      }
      await handleLoadVersions(versionsTarget);
      loadAll();
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
    } finally {
      setRestoreBusyId("");
    }
  }

  async function handleDownloadVersion(versionId) {
    if (!versionsTarget) return;
    setBusy("download-version");
    setNotice(null);
    try {
      const dest = await invoke("download_file_version", {
        path: versionsTarget,
        versionId,
      });
      setNotice({
        type: "ok",
        text: `Salinan versi tersimpan sebagai ${dest}`,
      });
      loadAll();
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
    } finally {
      setBusy("");
    }
  }

  // Seret pegangan di tepi kanan sidebar untuk mengubah lebarnya
  // (160–320px). Klik dua kali pada pegangan mengembalikan default.
  function handleSidebarResizeStart(e) {
    e.preventDefault();
    const startX = e.clientX;
    const startWidth = sidebarWidth;
    const onMove = (ev) => {
      const next = Math.min(320, Math.max(160, startWidth + (ev.clientX - startX)));
      setSidebarWidth(next);
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
      document.body.style.cursor = "";
      document.body.style.userSelect = "";
    };
    document.body.style.cursor = "col-resize";
    document.body.style.userSelect = "none";
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  }

  async function handleLoadShared() {
    setBusy("shared");
    setNotice(null);
    try {
      setSharedData(await invoke("get_shared_with_me"));
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
    } finally {
      setBusy("");
    }
  }

  async function handleDownloadSharedFile(file) {
    setSharedBusyId(file.id);
    setNotice(null);
    try {
      const dest = await invoke("download_shared_file", {
        fileId: file.id,
        filename: file.name,
      });
      setNotice({ type: "ok", text: `Salinan tersimpan di ${dest}` });
      loadAll();
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
    } finally {
      setSharedBusyId("");
    }
  }

  async function handleDownloadSharedFolder(folder) {
    setSharedBusyId(folder.id);
    setNotice(null);
    try {
      const dest = await invoke("download_shared_folder", {
        folderId: folder.id,
        name: folder.name,
      });
      setNotice({ type: "ok", text: `Folder terunduh ke ${dest}` });
      loadAll();
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
    } finally {
      setSharedBusyId("");
    }
  }

  async function handleOpenFolder() {
    try {
      await invoke("open_sync_root");
    } catch (e) {
      setNotice({ type: "error", text: String(e) });
    }
  }

  const paused = status?.paused ?? false;
  const queue = status?.queue ?? [];
  const conflicts = status?.conflicts ?? [];
  const syncedFiles = status?.files ?? [];
  const visibleFiles = syncedFiles.filter((f) =>
    f.path.toLowerCase().includes(searchQuery.trim().toLowerCase())
  );
  const connected = !!me;
  const connDot = connected
    ? "bg-emerald-400 shadow-[0_0_10px_rgba(52,211,153,0.9)]"
    : meError
      ? "bg-red-400 shadow-[0_0_10px_rgba(248,113,113,0.9)]"
      : "bg-zinc-500";

  return (
    <div className="flex h-screen overflow-hidden">
      {/* ── Sidebar kiri ─────────────────────────────────────────── */}
      <aside
        style={{ width: sidebarWidth }}
        className="sticky top-0 flex h-screen shrink-0 flex-col gap-4 glass-strong border-r p-4"
      >
        <div className="flex items-center gap-3">
          <img
            src={logoUrl}
            alt=""
            className="h-9 w-9 shrink-0 drop-shadow-lg"
          />
          <div className="min-w-0">
            <div className="truncate font-bold">Ravaa Drive</div>
            <div className="truncate text-xs muted-text">
              {pubConfig?.server_url ?? "…"}
            </div>
          </div>
        </div>

        <nav className="space-y-1.5">
          {NAV.map((item) => {
            const active = view === item.id;
            return (
              <button
                key={item.id}
                aria-current={active ? "page" : undefined}
                onClick={() => {
                  setView(item.id);
                  if (item.id === "dibagikan" && !sharedData) {
                    handleLoadShared();
                  }
                }}
                className={`flex w-full items-center justify-between rounded-xl px-3.5 py-2.5 text-left text-sm font-medium transition ${
                  active
                    ? "nav-item nav-item-active"
                    : "nav-item"
                }`}
              >
                {item.label}
                {item.id === "konflik" && conflicts.length > 0 && (
                  <span className="rounded-full bg-amber-400/90 px-2 py-0.5 text-xs font-bold text-amber-950">
                    {conflicts.length}
                  </span>
                )}
              </button>
            );
          })}
        </nav>

        <div className="glass-panel mt-auto rounded-2xl p-3.5">
          <div className="flex items-center gap-2 text-sm font-medium">
            <span className={`h-2.5 w-2.5 rounded-full ${connDot}`} />
            {connected ? "Terhubung" : meError ? "Offline / token ditolak" : "Memeriksa…"}
          </div>
          <div className="mt-1 truncate text-xs muted-text">
            {me ? me.email : meError || "belum dicek"}
          </div>
          <div className="mt-1 text-xs muted-text">
            token: {pubConfig?.token_source ?? "…"}
          </div>
          {status?.last_sync_at && (
            <div className="mt-1 text-xs muted-text">
              terakhir sync {formatSyncTime(status.last_sync_at)}
            </div>
          )}
          {storageStats && (
            <div className="mt-2.5">
              <div className="flex items-center justify-between text-xs muted-text">
                <span>Penyimpanan</span>
                <span>
                  {formatBytes(storageStats.used)} dari{" "}
                  {formatBytes(storageStats.limit)}
                </span>
              </div>
              {storageStats.limit > 0 && (
                <div className="mt-1.5 h-2 overflow-hidden rounded-full bg-[var(--card-border)]">
                  <div
                    className="h-full rounded-full bg-[var(--accent)] transition-all"
                    style={{
                      width: `${Math.min(
                        100,
                        Math.max(0, (storageStats.used / storageStats.limit) * 100)
                      )}%`,
                    }}
                  />
                </div>
              )}
            </div>
          )}
          <div
            className="mt-2 flex items-center justify-between border-t pt-2"
            style={{ borderColor: "var(--card-border)" }}
          >
            <span className="text-xs muted-text">v{appVersion || "…"}</span>
            <button
              type="button"
              onClick={() => setTheme((t) => (t === "dark" ? "light" : "dark"))}
              aria-label={theme === "dark" ? "Tema terang" : "Tema gelap"}
              title={theme === "dark" ? "Tema terang" : "Tema gelap"}
              className="btn-glass rounded-lg p-1.5"
            >
              {theme === "dark" ? <SunIcon /> : <MoonIcon />}
            </button>
          </div>
        </div>
      </aside>

      {/* Pegangan resize sidebar: seret untuk mengubah lebar, klik dua kali untuk reset */}
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label="Ubah lebar sidebar"
        title="Seret untuk mengubah lebar sidebar (klik dua kali untuk default)"
        onMouseDown={handleSidebarResizeStart}
        onDoubleClick={() => setSidebarWidth(208)}
        className="group relative z-10 w-1.5 shrink-0 cursor-col-resize active:cursor-grabbing"
      >
        <div className="absolute inset-y-0 left-1/2 w-px -translate-x-1/2 bg-white/10 transition group-hover:bg-sky-400/60 group-active:bg-sky-400" />
      </div>

      {/* ── Konten utama: solid gelap (transparansi hanya sidebar) ── */}
      <div className="flex min-h-0 flex-1 flex-col min-w-0">
      <main className="mx-auto flex w-full min-w-0 max-w-3xl flex-1 flex-col space-y-4 overflow-y-auto p-5">
        {notice && (
          <div
            className={`flex items-start justify-between gap-3 ${
              notice.type === "error"
                ? "rounded-2xl border border-red-300/30 bg-red-400/15 px-4 py-3 text-sm  backdrop-blur-xl"
                : "rounded-2xl border border-emerald-300/30 bg-emerald-400/15 px-4 py-3 text-sm  backdrop-blur-xl"
            }`}
          >
            <span>{notice.text}</span>
            <button
              type="button"
              aria-label="Tutup notifikasi"
              className="shrink-0 rounded-lg px-1.5 leading-none opacity-70 transition hover:scale-110 hover:bg-white/10 hover:opacity-100 active:scale-90"
              onClick={() => setNotice(null)}
            >
              ×
            </button>
          </div>
        )}

        {view === "status" && (
          <>
            <header>
              <h1 className="text-2xl font-bold tracking-tight">Status sinkronisasi</h1>
              <p className="mt-1 text-sm text-[var(--fg)]">
                {pubConfig
                  ? `${pubConfig.server_url} · token: ${pubConfig.token_source}`
                  : "Memuat konfigurasi…"}
              </p>
            </header>

            <section className="grid grid-cols-2 gap-3 sm:grid-cols-4">
              <div className={glassPanel}>
                <div className="text-xs font-semibold uppercase tracking-wider muted-text">
                  Koneksi
                </div>
                <div className="mt-1 font-semibold">
                  {me ? "Terhubung" : meError ? "Offline / token ditolak" : "…"}
                </div>
                <div className={`mt-1 truncate ${subText}`}>
                  {me ? me.email : meError || "belum dicek"}
                </div>
              </div>
              <div className={glassPanel}>
                <div className="text-xs font-semibold uppercase tracking-wider muted-text">
                  Status
                </div>
                <div className="mt-1 font-semibold">
                  {status?.syncing || busy === "sync"
                    ? "Menyinkronkan"
                    : paused
                      ? "Dijeda"
                      : "Aktif"}
                </div>
                <div className={`mt-1 ${subText}`}>
                  {status?.syncing || busy === "sync"
                    ? "sinkronisasi latar berjalan…"
                    : status?.last_sync_at
                      ? `terakhir ${formatSyncTime(status.last_sync_at)}`
                      : "folder lokal biasa (offline-friendly)"}
                </div>
              </div>
              <div className={glassPanel}>
                <div className="text-xs font-semibold uppercase tracking-wider muted-text">
                  Tersinkron
                </div>
                <div className="mt-1 text-[15px] font-semibold">
                  {status ? `${status.files_synced ?? status.entries} file` : "…"}
                </div>
                <div className={`mt-1 ${subText}`}>
                  {status
                    ? `${status.entries} entri · ${
                        queue.length > 0
                          ? `${queue.length} operasi menunggu`
                          : "semua tersinkron"
                      }`
                    : "memuat…"}
                </div>
              </div>
              <div className={glassPanel}>
                <div className="text-xs font-semibold uppercase tracking-wider muted-text">
                  Konflik
                </div>
                <div className="mt-1 font-semibold">{conflicts.length} konflik</div>
                <div className={`mt-1 ${subText}`}>
                  {conflicts.length ? "kedua versi dipertahankan" : "tidak ada"}
                </div>
              </div>
            </section>

            <section className="flex flex-wrap gap-2">
              <button
                className={btnPrimary}
                onClick={handleSync}
                disabled={!!busy || paused || !pubConfig?.token_present}
                title={
                  paused
                    ? "Sinkronisasi sedang dijeda"
                    : !pubConfig?.token_present
                      ? "Atur token di Pengaturan dulu"
                      : "Jalankan satu siklus sync sekarang"
                }
              >
                {busy === "sync" ? "Menyinkronkan…" : "Sync now"}
              </button>
              <button className={btnGlass} onClick={handleTogglePause} disabled={!!busy}>
                {paused ? "Lanjutkan" : "Jeda"}
              </button>
              <button className={btnGlass} onClick={handleTest} disabled={!!busy}>
                Uji koneksi
              </button>
              <button className={btnGlass} onClick={handleOpenFolder} disabled={!!busy}>
                Buka folder
              </button>
              <button
                className={btnGlass}
                onClick={() => {
                  loadAll();
                  testConnection();
                }}
                disabled={!!busy}
              >
                Muat ulang
              </button>
            </section>

            {status?.paused_prefixes?.length > 0 && (
              <section className="rounded-2xl border glass-panel p-4 text-sm">
                <span className="font-medium text-white">Folder dijeda sinkron:</span>{" "}
                {status.paused_prefixes.map((p) => (p === "" ? "(root)" : p)).join(", ")}.
                Cabut penanda <code>.ravaapause</code> di folder itu untuk melanjutkan.
              </section>
            )}

            <section className={glassPanel}>
              <h2 className="font-semibold">Antrean tertunda</h2>
              {queue.length === 0 ? (
                <p className={`mt-2 text-sm ${subText}`}>
                  Kosong — semua operasi sudah terkonfirmasi server.
                </p>
              ) : (
                <ul className="mt-2 space-y-2 text-sm">
                  {queue.map((item) => (
                    <li
                      key={item.id}
                      className="border-b border-white/10 pb-2 last:border-0"
                    >
                      <span className="font-medium">#{item.id}</span> {item.label}
                      <span className={`block ${subText}`}>
                        gagal {item.attempts}× · retry berikutnya{" "}
                        {formatRetry(item.next_retry_at)}
                        {item.last_error ? ` · terakhir: ${item.last_error}` : ""}
                      </span>
                    </li>
                  ))}
                </ul>
              )}
            </section>

            <section className={glassPanel}>
              <h2 className="font-semibold">Aktivitas terakhir</h2>
              {(status?.recent_activity ?? []).length === 0 ? (
                <p className={`mt-2 text-sm ${subText}`}>
                  Belum ada aktivitas sync yang tercatat.
                </p>
              ) : (
                <ul className="mt-2 space-y-2 text-sm">
                  {(status?.recent_activity ?? []).map((item) => (
                    <li
                      key={item.id}
                      className="border-b border-white/[0.06] pb-2 last:border-0"
                    >
                      {item.detail}
                      <span className={`block ${subText}`}>
                        {formatSyncTime(item.ts)}
                      </span>
                    </li>
                  ))}
                </ul>
              )}
            </section>

            <footer className="text-xs muted-text">
              Saat offline, perubahan lokal tetap aman di disk dan antrean. Jendela ini hanya
              pengendali — engine sync yang sama dengan CLI{" "}
              <code className="text-[var(--fg)]">ravaa-drive-desktop sync</code>.
            </footer>
          </>
        )}

        {view === "konflik" && (
          <>
            <header>
              <h1 className="text-2xl font-bold tracking-tight">Konflik</h1>
              <p className="mt-1 text-sm text-[var(--fg)]">
                Kedua versi dipertahankan apa adanya sampai kamu memilih — tidak ada yang
                ditimpa diam-diam.
              </p>
            </header>

            {conflicts.length === 0 ? (
              <section className={glassPanel}>
                <div className="text-sm text-[var(--fg)]">
                  Tidak ada konflik — semua versi di kedua sisi selaras.
                </div>
              </section>
            ) : (
              <section className="space-y-3">
                {conflicts.map((conflict) => (
                  <div
                    key={conflict.path}
                    className="rounded-3xl border border-amber-200/25 bg-amber-400/10 p-5 shadow-[0_8px_40px_rgba(0,0,0,0.35)] backdrop-blur-xl"
                  >
                    <div className="font-semibold text-[var(--fg)]">{conflict.path}</div>
                    {conflict.copy_path && (
                      <div className="mt-1 text-xs muted-text">
                        Salinan versi lawan: {conflict.copy_path}
                      </div>
                    )}
                    <div className="mt-3 flex flex-wrap gap-2">
                      <button
                        className={btnGlass}
                        disabled={!!resolving}
                        onClick={() => handleResolve(conflict.path, "local")}
                      >
                        {resolving === `${conflict.path}|local`
                          ? "Memakai lokal…"
                          : "Pakai versi lokal"}
                      </button>
                      <button
                        className={btnGlass}
                        disabled={!!resolving}
                        onClick={() => handleResolve(conflict.path, "remote")}
                        title="Timpa file lokal dengan versi server"
                      >
                        {resolving === `${conflict.path}|remote`
                          ? "Memakai server…"
                          : "Pakai versi server"}
                      </button>
                      <button
                        className={btnGlass}
                        disabled={!!resolving || !conflict.copy_path}
                        onClick={() => handleResolve(conflict.path, "keep_both")}
                        title={
                          conflict.copy_path
                            ? "Salinan ikut tersinkron sebagai file tersendiri"
                            : "Tidak ada salinan konflik untuk file ini"
                        }
                      >
                        {resolving === `${conflict.path}|keep_both`
                          ? "Menyimpan keduanya…"
                          : "Simpan keduanya"}
                      </button>
                    </div>
                  </div>
                ))}
              </section>
            )}
          </>
        )}

        {view === "riwayat" && (
          <>
            <header>
              <h1 className="text-2xl font-bold tracking-tight">Riwayat versi</h1>
              <p className="mt-1 text-sm text-zinc-300">
                Versi lama berkasmu di server — pulihkan isinya ke folder sinkron, atau
                unduh sebagai salinan. Pemulihan membuat versi baru dari isi saat ini,
                jadi selalu bisa dibatalkan.
              </p>
            </header>

            <section className={`${glassPanel} flex min-h-0 flex-1 flex-col`}>
              <input
                className={inputCls}
                value={searchQuery}
                onChange={(e) => setSearchQuery(e.target.value)}
                placeholder="Cari berkas tersinkron…"
                aria-label="Cari berkas tersinkron"
              />
              {syncedFiles.length === 0 ? (
                <p className={`mt-3 text-sm ${subText}`}>
                  Belum ada berkas tersinkron.
                </p>
              ) : visibleFiles.length === 0 ? (
                <p className={`mt-3 text-sm ${subText}`}>
                  Tidak ada berkas yang cocok dengan pencarian.
                </p>
              ) : (
                <ul className="mt-3 min-h-0 flex-1 space-y-1.5 overflow-y-auto pr-1">
                  {visibleFiles.map((f) => (
                    <li
                      key={f.path}
                      className="flex items-center justify-between gap-3 rounded-2xl border border-[var(--card-border)] bg-[var(--card-bg)] px-4 py-2.5 backdrop-blur-md"
                    >
                      <span className="min-w-0">
                        <span className="block truncate text-sm">{f.path}</span>
                        <span className={`block ${subText}`}>
                          {formatBytes(f.size)}
                          {f.updated_at_remote
                            ? ` · diubah ${formatDateTime(f.updated_at_remote)}`
                            : ""}
                        </span>
                      </span>
                      <button
                        type="button"
                        className={btnGlass}
                        onClick={() => handleLoadVersions(f.path)}
                        disabled={!!busy || !!restoreBusyId}
                      >
                        {versionsTarget === f.path && busy === "versions"
                          ? "Memuat…"
                          : "Riwayat"}
                      </button>
                    </li>
                  ))}
                </ul>
              )}
            </section>

            {versionsTarget && versionsData && (
              <section className={glassPanel}>
                <h2 className="font-semibold break-all">Riwayat — {versionsTarget}</h2>
                <p className={`mt-1 ${subText}`}>
                  Saat ini: {formatBytes(versionsData.current.fileSize)}
                  {versionsData.current.updatedAt
                    ? ` · diubah ${formatDateTime(versionsData.current.updatedAt)}`
                    : ""}
                </p>
                {versionsData.versions.length === 0 ? (
                  <p className={`mt-2 text-sm ${subText}`}>
                    Belum ada versi lama — versi baru tersimpan di sini setiap berkas
                    diunggah menimpa (server menyimpan maks. 10 versi).
                  </p>
                ) : (
                  <ul className="mt-3 max-h-80 space-y-2 overflow-y-auto pr-1">
                    {versionsData.versions.map((v) => (
                      <li
                        key={v.id}
                        className="flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-[var(--card-border)] bg-[var(--card-bg)] px-4 py-3 backdrop-blur-md"
                      >
                        <span>
                          <span className="block text-sm font-medium">
                            {formatDateTime(v.createdAt)}
                          </span>
                          <span className={`block ${subText}`}>
                            {formatBytes(v.fileSize)}
                            {v.mimeType ? ` · ${v.mimeType}` : ""}
                          </span>
                        </span>
                        <span className="flex shrink-0 gap-2">
                          <button
                            type="button"
                            className={btnGlass}
                            onClick={() => handleRestoreVersion(v.id)}
                            disabled={!!busy || !!restoreBusyId}
                          >
                            {restoreBusyId === v.id ? "Memulihkan…" : "Pulihkan"}
                          </button>
                          <button
                            type="button"
                            className={btnGlass}
                            onClick={() => handleDownloadVersion(v.id)}
                            disabled={!!busy || !!restoreBusyId}
                          >
                            {busy === "download-version"
                              ? "Mengunduh…"
                              : "Unduh salinan"}
                          </button>
                        </span>
                      </li>
                    ))}
                  </ul>
                )}
              </section>
            )}
          </>
        )}

        {view === "dibagikan" && (
          <>
            <header className="flex flex-wrap items-start justify-between gap-3">
              <div>
                <h1 className="text-2xl font-bold tracking-tight">Dibagikan ke saya</h1>
                <p className="mt-1 text-sm text-zinc-300">
                  Berkas & folder yang dibagikan pengguna lain kepadamu. Unduh salinannya
                  ke folder Downloads — salinan tidak ikut ter-upload ke drive-mu.
                </p>
              </div>
              <button
                type="button"
                className={btnGlass}
                onClick={handleLoadShared}
                disabled={!!busy}
              >
                {busy === "shared" ? "Memuat…" : "Muat ulang"}
              </button>
            </header>

            <section className={glassPanel}>
              {!sharedData ? (
                <p className={`text-sm ${subText}`}>
                  {busy === "shared"
                    ? "Memuat daftar…"
                    : "Klik Muat ulang untuk memuat daftar."}
                </p>
              ) : sharedData.files.length === 0 &&
                sharedData.folders.length === 0 ? (
                <p className={`text-sm ${subText}`}>
                  Belum ada yang dibagikan kepadamu.
                </p>
              ) : (
                <>
                  {sharedData.folders.length > 0 && (
                    <>
                      <h3 className="text-sm font-semibold">Folder</h3>
                      <ul className="mt-2 space-y-1.5">
                        {sharedData.folders.map((folder) => (
                          <li
                            key={folder.id}
                            className="flex items-center justify-between gap-3 rounded-2xl border border-[var(--card-border)] bg-[var(--card-bg)] px-4 py-2.5 backdrop-blur-md"
                          >
                            <span className="min-w-0">
                              <span className="block truncate text-sm font-medium">
                                {folder.name}
                              </span>
                              <span className={`block ${subText}`}>
                                {folder._count?.files ?? 0} berkas · dari{" "}
                                {sharedByLabel(folder.share)} ·{" "}
                                {permLabel(folder.share?.permission)}
                              </span>
                            </span>
                            <button
                              type="button"
                              className={`${btnGlass} shrink-0`}
                              onClick={() => handleDownloadSharedFolder(folder)}
                              disabled={!!busy || !!sharedBusyId}
                            >
                              {sharedBusyId === folder.id
                                ? "Mengunduh…"
                                : "Unduh folder"}
                            </button>
                          </li>
                        ))}
                      </ul>
                    </>
                  )}
                  {sharedData.files.length > 0 && (
                    <>
                      <h3 className="mt-4 text-sm font-semibold">Berkas</h3>
                      <ul className="mt-2 space-y-1.5">
                        {sharedData.files.map((file) => (
                          <li
                            key={file.id}
                            className="flex items-center justify-between gap-3 rounded-2xl border border-[var(--card-border)] bg-[var(--card-bg)] px-4 py-2.5 backdrop-blur-md"
                          >
                            <span className="min-w-0">
                              <span className="block truncate text-sm font-medium">
                                {file.name}
                              </span>
                              <span className={`block ${subText}`}>
                                {formatBytes(file.fileSize)} · dari{" "}
                                {sharedByLabel(file.share)} ·{" "}
                                {permLabel(file.share?.permission)}
                              </span>
                            </span>
                            <button
                              type="button"
                              className={`${btnGlass} shrink-0`}
                              onClick={() => handleDownloadSharedFile(file)}
                              disabled={!!busy || !!sharedBusyId}
                            >
                              {sharedBusyId === file.id
                                ? "Mengunduh…"
                                : "Unduh salinan"}
                            </button>
                          </li>
                        ))}
                      </ul>
                    </>
                  )}
                </>
              )}
            </section>
          </>
        )}

        {view === "pengaturan" && (
          <>
            <header>
              <h1 className="text-2xl font-bold tracking-tight">Pengaturan</h1>
              <p className="mt-1 text-sm text-[var(--fg)]">
                Masuk dengan akunmu — token perangkat dibuat otomatis dan hanya disimpan di
                keyring OS.
              </p>
            </header>

            <section className={glassPanel}>
              <h2 className="font-semibold">Server</h2>
              <div className="mt-3">
                <label className={labelCls} htmlFor="serverUrl">
                  URL server Ravaa Drive
                </label>
                <input
                  id="serverUrl"
                  className={inputCls}
                  value={form.serverUrl}
                  onChange={(e) => setForm({ ...form, serverUrl: e.target.value })}
                  placeholder="https://drive.contoh.id"
                />
                <p className={`mt-1 ${subText}`}>
                  Alamat server Ravaa yang sudah kamu deploy. `http://localhost:2713` hanya
                  benar bila server berjalan di komputer ini — kalau tidak ada server di
                  alamat itu, login akan gagal terhubung.
                </p>
              </div>
            </section>

            <section className={glassPanel}>
              <h2 className="font-semibold">Masuk ke server</h2>
              <div className="mt-3 space-y-3">
                <div>
                  <label className={labelCls} htmlFor="loginEmail">
                    Email
                  </label>
                  <input
                    id="loginEmail"
                    type="email"
                    className={inputCls}
                    value={loginForm.email}
                    onChange={(e) => setLoginForm({ ...loginForm, email: e.target.value })}
                    placeholder="nama@contoh.id"
                    autoComplete="username"
                  />
                </div>
                <div>
                  <label className={labelCls} htmlFor="loginPassword">
                    Password
                  </label>
                  <PasswordInput
                    id="loginPassword"
                    value={loginForm.password}
                    onChange={(e) =>
                      setLoginForm({ ...loginForm, password: e.target.value })
                    }
                    placeholder="Password akun Ravaa Drive"
                    autoComplete="current-password"
                    visible={showLoginPassword}
                    onToggle={() => setShowLoginPassword((v) => !v)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        handleLogin();
                      }
                    }}
                  />
                </div>
                <button
                  type="button"
                  className={btnPrimary}
                  onClick={handleLogin}
                  disabled={!!busy || !form.serverUrl.trim() || !loginForm.email.trim()}
                  title={
                    !form.serverUrl.trim()
                      ? "Isi URL server di kartu Server di atas dulu"
                      : !loginForm.email.trim()
                        ? "Isi email dulu"
                        : "Masuk dan simpan token perangkat ke keyring OS"
                  }
                >
                  {busy === "login" ? "Masuk…" : "Masuk & simpan token"}
                </button>
                <p className={subText}>
                  Tidak perlu menambahkan token manual: server membuat token perangkat
                  baru untuk mesin ini saat masuk, dan token itu hanya disimpan di keyring
                  OS (tidak pernah ke file biasa). Cabut tokennya kapan saja dari panel
                  admin server. Field token manual di bawah hanya untuk perangkat yang
                  tokennya dibuatkan admin.
                </p>
              </div>
            </section>

            <section className={glassPanel}>
              <h2 className="font-semibold">Token manual & folder</h2>
              <form onSubmit={handleSave} className="mt-3 space-y-3">
                <div>
                  <label className={labelCls} htmlFor="token">
                    Token perangkat (ravaa_…) — manual
                  </label>
                  <PasswordInput
                    id="token"
                    value={form.token}
                    onChange={(e) => setForm({ ...form, token: e.target.value })}
                    placeholder={
                      pubConfig?.token_present
                        ? "Sudah tersimpan di keyring OS — isi hanya bila mengganti"
                        : "Tempel token dari panel admin server (scope drive), atau masuk di atas"
                    }
                    autoComplete="off"
                    visible={showToken}
                    onToggle={() => setShowToken((v) => !v)}
                  />
                  <p className={`mt-1 ${subText}`}>
                    Sumber token sekarang: {pubConfig?.token_source ?? "…"}. Bila kamu sudah
                    masuk dengan email/password di atas, kosongkan field ini — tokennya
                    sudah tersimpan otomatis. Token tidak pernah ditulis ke file
                    biasa/config — hanya keyring OS.
                  </p>
                </div>
                <div>
                  <label className={labelCls} htmlFor="syncRoot">
                    Folder lokal sinkron
                  </label>
                  <div className="flex flex-wrap items-stretch gap-2">
                    <input
                      id="syncRoot"
                      className={`${inputCls} flex-1`}
                      value={form.syncRoot}
                      onChange={(e) => setForm({ ...form, syncRoot: e.target.value })}
                      required
                    />
                    <button
                      type="button"
                      className={btnGlass}
                      onClick={handlePickFolder}
                      title="Pilih folder dengan dialog file manager OS"
                    >
                      Pilih…
                    </button>
                    <button
                      type="button"
                      className={btnGlass}
                      onClick={() =>
                        pubConfig?.default_sync_root &&
                        setForm((prev) => ({ ...prev, syncRoot: pubConfig.default_sync_root }))
                      }
                      title="Kembalikan ke folder default"
                    >
                      Default
                    </button>
                    <button
                      type="button"
                      className={btnGlass}
                      onClick={handlePinSidebar}
                      disabled={!!busy}
                      title="Sematkan folder ini ke sidebar file manager (Places/Bookmarks)"
                    >
                      Sematkan ke sidebar
                    </button>
                  </div>
                  <p className={`mt-1 ${subText}`}>
                    Default: {pubConfig?.default_sync_root ?? "…"} — dibuat otomatis oleh
                    aplikasi bila belum ada, dan tampil di sidebar file manager setelah
                    disematkan. Sesudah masuk, isi folder langsung disinkronkan dari server.
                  </p>
                </div>
                <label className="flex items-center gap-2 text-sm text-slate-200">
                  <input
                    type="checkbox"
                    className="h-4 w-4 accent-[var(--accent)]"
                    checked={autostart ?? false}
                    onChange={handleAutostartChange}
                    disabled={busy === "autostart"}
                  />
                  Jalankan otomatis tiap login (autostart)
                </label>
                <div>
                  <label className={labelCls} htmlFor="selectiveRoots">
                    Folder terpilih (selective sync, satu per baris)
                  </label>
                  <textarea
                    id="selectiveRoots"
                    className={inputCls}
                    rows={3}
                    value={selectiveText}
                    onChange={(e) => setSelectiveText(e.target.value)}
                    placeholder={"Kosong = semua folder disinkronkan\nDokumen\nFoto/Keluarga"}
                  />
                  <p className={`mt-1 ${subText}`}>
                    Folder yang tidak terdaftar dibekukan apa adanya di kedua sisi — tidak
                    diunduh, tidak diunggah, tidak dihapus.
                  </p>
                  <button
                    type="button"
                    className={`${btnGlass} mt-2`}
                    onClick={handleSaveSelective}
                    disabled={!!busy}
                  >
                    {busy === "selective" ? "Menyimpan…" : "Simpan folder terpilih"}
                  </button>
                </div>
                <button type="submit" className={btnPrimary} disabled={!!busy}>
                  {busy === "save" ? "Menyimpan…" : "Simpan pengaturan"}
                </button>
              </form>
            </section>

            <section className={glassPanel}>
              <h2 className="font-semibold">Pembaruhan</h2>
              <p className={`mt-1 ${subText}`}>
                Versi terpasang: v{appVersion || "…"}
              </p>
              <div className="mt-3 flex flex-wrap items-center gap-3">
                {pendingUpdateVersion ? (
                  <>
                    <span className="text-sm text-[var(--fg)]">
                      Versi {pendingUpdateVersion} tersedia
                    </span>
                    <button
                      type="button"
                      className={btnPrimary}
                      onClick={handleInstallUpdate}
                      disabled={!!busy}
                    >
                      {busy === "update-install"
                        ? updateProgress
                          ? `Mengunduh… ${updateProgress}%`
                          : "Memasang…"
                        : "Unduh & pasang"}
                    </button>
                    <button
                      type="button"
                      className={btnGlass}
                      onClick={clearPendingUpdate}
                      disabled={!!busy}
                    >
                      Nanti
                    </button>
                  </>
                ) : (
                  <>
                    <button
                      type="button"
                      className={btnGlass}
                      onClick={handleCheckUpdate}
                      disabled={!!busy}
                    >
                      {busy === "update-check"
                        ? "Memeriksa pembaruhan…"
                        : "Periksa pembaruhan"}
                    </button>
                    {updateNote && (
                      <span className="text-sm font-medium text-emerald-400">
                        {updateNote}
                      </span>
                    )}
                  </>
                )}
              </div>
              <p className={`mt-2 ${subText}`}>
                Windows & Linux AppImage bisa memperbarui diri langsung dari sini. Paket
                Linux .deb/.rpm tidak bisa memperbarui diri sendiri — unduh paket terbaru
                dari halaman Release bila ada versi baru.
              </p>
            </section>
          </>
        )}
      </main>
      </div>
    </div>
  );
}
