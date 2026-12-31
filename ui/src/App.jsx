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
  "btn-accent rounded-xl px-3.5 py-1.5 text-sm font-semibold transition disabled:cursor-not-allowed disabled:opacity-40";
const btnGlass =
  "btn-glass rounded-xl px-3.5 py-1.5 text-sm font-medium transition disabled:cursor-not-allowed disabled:opacity-40";
const inputCls =
  "input-glass w-full rounded-md px-3 py-2 text-sm transition";
const labelCls = "mb-1.5 block text-sm font-medium";
const subText = "text-xs muted-text";

function formatRetry(epochSecs) {
  if (epochSecs == null) return "segera";
  return new Date(epochSecs * 1000).toLocaleString("en-US");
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
  return d.toLocaleString("en-US", {
    day: "2-digit",
    month: "short",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function permLabel(p) {
  if (p === "edit") return "Can edit";
  if (p === "view") return "View only";
  return p || "";
}

function sharedByLabel(share) {
  const b = share?.sharedBy;
  return b?.fullName || b?.email || "another user";
}

function formatSyncTime(epochSecs) {
  if (!epochSecs) return null;
  return new Date(epochSecs * 1000).toLocaleString("en-US", {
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
        aria-label={visible ? "Hide password" : "Show password"}
        title={visible ? "Hide password" : "Show password"}
        className="absolute right-2 top-1/2 -translate-y-1/2 rounded-lg p-1.5 muted-text transition hover:bg-[var(--btn-bg-hover)] hover:text-[var(--fg)] active:bg-[var(--btn-bg-active)]"
      >
        {visible ? <EyeOffIcon /> : <EyeIcon />}
      </button>
    </div>
  );
}

const NAV = [
  { id: "status", label: "Status" },
  { id: "konflik", label: "Conflicts" },
  { id: "riwayat", label: "History" },
  { id: "dibagikan", label: "Shared with me" },
  { id: "pengaturan", label: "Settings" },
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
      setNotice({ type: "error", text: `Failed to read status: ${e}` });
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
        `${report.completed} operations completed`,
        `${report.pending_queue} remaining in queue`,
      ];
      if (report.failures?.length) {
        parts.push(
          `${report.failures.length} failed (kept in queue for automatic retry)`
        );
      }
      if (report.conflicts?.length) {
        parts.push(
          `${report.conflicts.length} conflicts kept as-is (not overwritten)`
        );
      }
      setNotice({ type: "ok", text: `Sync complete: ${parts.join(" · ")}.` });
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
          ? "Sync resumed."
          : "Sync paused. Local changes stay safe on disk and in the queue.",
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
        ? { type: "ok", text: `Connected as ${user.email}.` }
        : { type: "error", text: meError || "Connection/token isn't working yet." }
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
        text: `Signed in as ${user.email} — device token stored in the OS keyring.`,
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
        title: "Choose Ravaa Drive sync folder",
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
          ? "Sync folder pinned to the file manager sidebar."
          : "Pinning to the sidebar isn't supported on this OS — the default folder is still easy to find from your user profile.",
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
        text: "Settings saved. Token (if provided) is stored only in the OS keyring.",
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
          ? `Only these folders are synced: ${stored.join(", ")}. Other folders are frozen as-is (not deleted).`
          : "Selective sync cleared — all folders are synced again.",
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
          ? "Autostart enabled — the app starts automatically at each login."
          : "Autostart disabled.",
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
          text: `Resolution of ${path} is incomplete: ${report.failures.length} operations failed and remain in the queue (will retry automatically).`,
        });
      } else {
        setNotice({ type: "ok", text: `Conflict ${path} resolved.` });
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
      ? " — asset not found (404), the latest release may not be published yet; try again later"
      : "";
    return `Failed while ${verb} the update: ${msg}${hint404} (requires an internet connection; official updates only come from this repo's GitHub Releases)`;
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
        setUpdateNote(`✓ You're up to date (v${appVersion || "…"})`);
        return;
      }
      // Ada pembaruhan: tawarkan inline di sebelah tombol (tanpa
      // dialog native) — pengguna memilih Unduh & pasang atau Nanti.
      pendingUpdateRef.current = update;
      setPendingUpdateVersion(update.version);
    } catch (e) {
      setNotice({ type: "error", text: updateErrorHint(e, "checking") });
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
      setNotice({ type: "ok", text: "Update installed — restarting app…" });
      clearPendingUpdate();
      await relaunch();
    } catch (e) {
      setNotice({ type: "error", text: updateErrorHint(e, "installing") });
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
          text: `Restore is incomplete: ${report.failures.length} operations failed and remain in the queue (will retry automatically).`,
        });
      } else {
        setNotice({
          type: "ok",
          text: "Version restored — local file content replaced with that version.",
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
        text: `Version copy saved as ${dest}`,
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
      setNotice({ type: "ok", text: `Copy saved to ${dest}` });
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
      setNotice({ type: "ok", text: `Folder downloaded to ${dest}` });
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
            className="h-9 w-9 shrink-0"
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
            {connected ? "Connected" : meError ? "Offline / token rejected" : "Checking…"}
          </div>
          <div className="mt-1 truncate text-xs muted-text">
            {me ? me.email : meError || "not checked yet"}
          </div>
          <div className="mt-1 text-xs muted-text">
            token: {pubConfig?.token_source ?? "…"}
          </div>
          {status?.last_sync_at && (
            <div className="mt-1 text-xs muted-text">
              last sync {formatSyncTime(status.last_sync_at)}
            </div>
          )}
          {storageStats && (
            <div className="mt-2.5">
              <div className="flex items-center justify-between text-xs muted-text">
                <span>Storage</span>
                <span>
                  {formatBytes(storageStats.used)} of{" "}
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
              aria-label={theme === "dark" ? "Light theme" : "Dark theme"}
              title={theme === "dark" ? "Light theme" : "Dark theme"}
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
        aria-label="Resize sidebar"
        title="Drag to resize the sidebar (double-click for default)"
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
              aria-label="Dismiss notification"
              className="shrink-0 rounded-lg px-1.5 leading-none opacity-70 transition hover:bg-[var(--btn-bg-hover)] hover:opacity-100 active:bg-[var(--btn-bg-active)]"
              onClick={() => setNotice(null)}
            >
              ×
            </button>
          </div>
        )}

        {view === "status" && (
          <>
            <header>
              <h1 className="text-2xl font-bold tracking-tight">Sync status</h1>
              <p className="mt-1 text-sm text-[var(--fg)]">
                {pubConfig
                  ? `${pubConfig.server_url} · token: ${pubConfig.token_source}`
                  : "Loading configuration…"}
              </p>
            </header>

            <section className="grid grid-cols-2 gap-3 sm:grid-cols-4">
              <div className={glassPanel}>
                <div className="text-xs font-semibold uppercase tracking-wider muted-text">
                  Connection
                </div>
                <div className="mt-1 font-semibold">
                  {me ? "Connected" : meError ? "Offline / token rejected" : "…"}
                </div>
                <div className={`mt-1 truncate ${subText}`}>
                  {me ? me.email : meError || "not checked yet"}
                </div>
              </div>
              <div className={glassPanel}>
                <div className="text-xs font-semibold uppercase tracking-wider muted-text">
                  Status
                </div>
                <div className="mt-1 font-semibold">
                  {status?.syncing || busy === "sync"
                    ? "Syncing"
                    : paused
                      ? "Paused"
                      : "Active"}
                </div>
                <div className={`mt-1 ${subText}`}>
                  {status?.syncing || busy === "sync"
                    ? "background sync running…"
                    : status?.last_sync_at
                      ? `last ${formatSyncTime(status.last_sync_at)}`
                      : "regular local folder (offline-friendly)"}
                </div>
              </div>
              <div className={glassPanel}>
                <div className="text-xs font-semibold uppercase tracking-wider muted-text">
                  Synced
                </div>
                <div className="mt-1 text-[15px] font-semibold">
                  {status ? `${status.files_synced ?? status.entries} files` : "…"}
                </div>
                <div className={`mt-1 ${subText}`}>
                  {status
                    ? `${status.entries} entries · ${
                        queue.length > 0
                          ? `${queue.length} operations pending`
                          : "all synced"
                      }`
                    : "loading…"}
                </div>
              </div>
              <div className={glassPanel}>
                <div className="text-xs font-semibold uppercase tracking-wider muted-text">
                  Conflicts
                </div>
                <div className="mt-1 font-semibold">{conflicts.length} conflicts</div>
                <div className={`mt-1 ${subText}`}>
                  {conflicts.length ? "both versions kept" : "none"}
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
                    ? "Sync is paused"
                    : !pubConfig?.token_present
                      ? "Set up the token in Settings first"
                      : "Run one sync cycle now"
                }
              >
                {busy === "sync" ? "Syncing…" : "Sync now"}
              </button>
              <button className={btnGlass} onClick={handleTogglePause} disabled={!!busy}>
                {paused ? "Resume" : "Pause"}
              </button>
              <button className={btnGlass} onClick={handleTest} disabled={!!busy}>
                Test connection
              </button>
              <button className={btnGlass} onClick={handleOpenFolder} disabled={!!busy}>
                Open folder
              </button>
              <button
                className={btnGlass}
                onClick={() => {
                  loadAll();
                  testConnection();
                }}
                disabled={!!busy}
              >
                Refresh
              </button>
            </section>

            {status?.paused_prefixes?.length > 0 && (
              <section className="rounded-2xl border glass-panel p-4 text-sm">
                <span className="font-medium text-white">Sync paused folders:</span>{" "}
                {status.paused_prefixes.map((p) => (p === "" ? "(root)" : p)).join(", ")}.
                Remove the <code>.ravaapause</code> marker in that folder to resume.
              </section>
            )}

            <section className={glassPanel}>
              <h2 className="font-semibold">Pending queue</h2>
              {queue.length === 0 ? (
                <p className={`mt-2 text-sm ${subText}`}>
                  Empty — every operation is confirmed by the server.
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
                        failed {item.attempts}× · next retry{" "}
                        {formatRetry(item.next_retry_at)}
                        {item.last_error ? ` · last: ${item.last_error}` : ""}
                      </span>
                    </li>
                  ))}
                </ul>
              )}
            </section>

            <section className={glassPanel}>
              <h2 className="font-semibold">Recent activity</h2>
              {(status?.recent_activity ?? []).length === 0 ? (
                <p className={`mt-2 text-sm ${subText}`}>
                  No sync activity recorded yet.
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
              While offline, local changes stay safe on disk and in the queue. This window is only
              a controller — the same sync engine as the CLI{" "}
              <code className="text-[var(--fg)]">ravaa-drive-desktop sync</code>.
            </footer>
          </>
        )}

        {view === "konflik" && (
          <>
            <header>
              <h1 className="text-2xl font-bold tracking-tight">Conflicts</h1>
              <p className="mt-1 text-sm text-[var(--fg)]">
                Both versions are kept as-is until you choose — nothing is
                silently overwritten.
              </p>
            </header>

            {conflicts.length === 0 ? (
              <section className={glassPanel}>
                <div className="text-sm text-[var(--fg)]">
                  No conflicts — all versions on both sides agree.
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
                        Other version's copy: {conflict.copy_path}
                      </div>
                    )}
                    <div className="mt-3 flex flex-wrap gap-2">
                      <button
                        className={btnGlass}
                        disabled={!!resolving}
                        onClick={() => handleResolve(conflict.path, "local")}
                      >
                        {resolving === `${conflict.path}|local`
                          ? "Using local…"
                          : "Use local version"}
                      </button>
                      <button
                        className={btnGlass}
                        disabled={!!resolving}
                        onClick={() => handleResolve(conflict.path, "remote")}
                        title="Overwrite local file with server version"
                      >
                        {resolving === `${conflict.path}|remote`
                          ? "Using server…"
                          : "Use server version"}
                      </button>
                      <button
                        className={btnGlass}
                        disabled={!!resolving || !conflict.copy_path}
                        onClick={() => handleResolve(conflict.path, "keep_both")}
                        title={
                          conflict.copy_path
                            ? "Copy syncs as its own file"
                            : "No conflict copy for this file"
                        }
                      >
                        {resolving === `${conflict.path}|keep_both`
                          ? "Keeping both…"
                          : "Keep both"}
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
              <h1 className="text-2xl font-bold tracking-tight">Version history</h1>
              <p className="mt-1 text-sm text-zinc-300">
                Your older file versions on the server — restore one's contents into the sync folder, or
                download it as a copy. Restoring creates a new version from the current contents,
                so it's always reversible.
              </p>
            </header>

            <section className={`${glassPanel} flex min-h-0 flex-1 flex-col`}>
              <input
                className={inputCls}
                value={searchQuery}
                onChange={(e) => setSearchQuery(e.target.value)}
                placeholder="Search synced files…"
                aria-label="Search synced files"
              />
              {syncedFiles.length === 0 ? (
                <p className={`mt-3 text-sm ${subText}`}>
                  No synced files yet.
                </p>
              ) : visibleFiles.length === 0 ? (
                <p className={`mt-3 text-sm ${subText}`}>
                  No files match your search.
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
                            ? ` · updated ${formatDateTime(f.updated_at_remote)}`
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
                          ? "Loading…"
                          : "History"}
                      </button>
                    </li>
                  ))}
                </ul>
              )}
            </section>

            {versionsTarget && versionsData && (
              <section className={glassPanel}>
                <h2 className="font-semibold break-all">History — {versionsTarget}</h2>
                <p className={`mt-1 ${subText}`}>
                  Current: {formatBytes(versionsData.current.fileSize)}
                  {versionsData.current.updatedAt
                    ? ` · updated ${formatDateTime(versionsData.current.updatedAt)}`
                    : ""}
                </p>
                {versionsData.versions.length === 0 ? (
                  <p className={`mt-2 text-sm ${subText}`}>
                    No older versions yet — a new version is saved here every time a file is
                    uploaded over (server keeps max. 10 versions).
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
                            {restoreBusyId === v.id ? "Restoring…" : "Restore"}
                          </button>
                          <button
                            type="button"
                            className={btnGlass}
                            onClick={() => handleDownloadVersion(v.id)}
                            disabled={!!busy || !!restoreBusyId}
                          >
                            {busy === "download-version"
                              ? "Downloading…"
                              : "Download copy"}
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
                <h1 className="text-2xl font-bold tracking-tight">Shared with me</h1>
                <p className="mt-1 text-sm text-zinc-300">
                  Files & folders other users have shared with you. Download a copy
                  to your Downloads folder — copies are not uploaded to your drive.
                </p>
              </div>
              <button
                type="button"
                className={btnGlass}
                onClick={handleLoadShared}
                disabled={!!busy}
              >
                {busy === "shared" ? "Loading…" : "Refresh"}
              </button>
            </header>

            <section className={glassPanel}>
              {!sharedData ? (
                <p className={`text-sm ${subText}`}>
                  {busy === "shared"
                    ? "Loading list…"
                    : "Click Refresh to load the list."}
                </p>
              ) : sharedData.files.length === 0 &&
                sharedData.folders.length === 0 ? (
                <p className={`text-sm ${subText}`}>
                  Nothing has been shared with you yet.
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
                                {folder._count?.files ?? 0} files · from{" "}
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
                                ? "Downloading…"
                                : "Download folder"}
                            </button>
                          </li>
                        ))}
                      </ul>
                    </>
                  )}
                  {sharedData.files.length > 0 && (
                    <>
                      <h3 className="mt-4 text-sm font-semibold">Files</h3>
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
                                {formatBytes(file.fileSize)} · from{" "}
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
                                ? "Downloading…"
                                : "Download copy"}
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
              <h1 className="text-2xl font-bold tracking-tight">Settings</h1>
              <p className="mt-1 text-sm text-[var(--fg)]">
                Sign in with your account — a device token is created automatically and stored only in
                the OS keyring.
              </p>
            </header>

            <section className={glassPanel}>
              <h2 className="font-semibold">Server</h2>
              <div className="mt-3">
                <label className={labelCls} htmlFor="serverUrl">
                  Ravaa Drive server URL
                </label>
                <input
                  id="serverUrl"
                  className={inputCls}
                  value={form.serverUrl}
                  onChange={(e) => setForm({ ...form, serverUrl: e.target.value })}
                  placeholder="https://drive.example.com"
                />
                <p className={`mt-1 ${subText}`}>
                  The address of the Ravaa server you deployed. `http://localhost:2713` is only
                  correct if the server runs on this computer — if nothing serves
                  that address, login will fail to connect.
                </p>
              </div>
            </section>

            <section className={glassPanel}>
              <h2 className="font-semibold">Sign in to server</h2>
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
                    placeholder="name@example.com"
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
                    placeholder="Your Ravaa Drive account password"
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
                      ? "Enter the server URL in the Server card above first"
                      : !loginForm.email.trim()
                        ? "Enter your email first"
                        : "Sign in and store the device token in the OS keyring"
                  }
                >
                  {busy === "login" ? "Signing in…" : "Sign in & save token"}
                </button>
                <p className={subText}>
                  No need to add a token manually: the server creates a device token
                  for this machine at sign-in, and that token is stored only in the OS keyring
                  (never in a plain file). Revoke the token anytime from the server
                  admin panel. The manual token field below is only for devices whose
                  token was created by an admin.
                </p>
              </div>
            </section>

            <section className={glassPanel}>
              <h2 className="font-semibold">Manual token & folder</h2>
              <form onSubmit={handleSave} className="mt-3 space-y-3">
                <div>
                  <label className={labelCls} htmlFor="token">
                    Device token (ravaa_…) — manual
                  </label>
                  <PasswordInput
                    id="token"
                    value={form.token}
                    onChange={(e) => setForm({ ...form, token: e.target.value })}
                    placeholder={
                      pubConfig?.token_present
                        ? "Already stored in the OS keyring — fill only to replace it"
                        : "Paste a token from the server admin panel (drive scope), or sign in above"
                    }
                    autoComplete="off"
                    visible={showToken}
                    onToggle={() => setShowToken((v) => !v)}
                  />
                  <p className={`mt-1 ${subText}`}>
                    Current token source: {pubConfig?.token_source ?? "…"}. If you already
                    sign in with email/password above, leave this field empty — its token
                    is already stored automatically. The token is never written to a plain file/
                    config — OS keyring only.
                  </p>
                </div>
                <div>
                  <label className={labelCls} htmlFor="syncRoot">
                    Local sync folder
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
                      title="Choose a folder with the OS file manager dialog"
                    >
                      Choose…
                    </button>
                    <button
                      type="button"
                      className={btnGlass}
                      onClick={() =>
                        pubConfig?.default_sync_root &&
                        setForm((prev) => ({ ...prev, syncRoot: pubConfig.default_sync_root }))
                      }
                      title="Restore default folder"
                    >
                      Default
                    </button>
                    <button
                      type="button"
                      className={btnGlass}
                      onClick={handlePinSidebar}
                      disabled={!!busy}
                      title="Pin this folder to the file manager sidebar (Places/Bookmarks)"
                    >
                      Pin to sidebar
                    </button>
                  </div>
                  <p className={`mt-1 ${subText}`}>
                    Default: {pubConfig?.default_sync_root ?? "…"} — created automatically by
                    the app if it doesn't exist yet, and shown in the file manager sidebar once
                    pinned. After signing in, folder contents are synced from the server right away.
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
                  Start automatically at each login (autostart)
                </label>
                <div>
                  <label className={labelCls} htmlFor="selectiveRoots">
                    Selected folders (selective sync, one per line)
                  </label>
                  <textarea
                    id="selectiveRoots"
                    className={inputCls}
                    rows={3}
                    value={selectiveText}
                    onChange={(e) => setSelectiveText(e.target.value)}
                    placeholder={"Empty = all folders synced\nDocuments\nPhotos/Family"}
                  />
                  <p className={`mt-1 ${subText}`}>
                    Folders not listed are frozen as-is on both sides — not
                    downloaded, not uploaded, not deleted.
                  </p>
                  <button
                    type="button"
                    className={`${btnGlass} mt-2`}
                    onClick={handleSaveSelective}
                    disabled={!!busy}
                  >
                    {busy === "selective" ? "Saving…" : "Save selected folders"}
                  </button>
                </div>
                <button type="submit" className={btnPrimary} disabled={!!busy}>
                  {busy === "save" ? "Saving…" : "Save settings"}
                </button>
              </form>
            </section>

            <section className={glassPanel}>
              <h2 className="font-semibold">Updates</h2>
              <p className={`mt-1 ${subText}`}>
                Installed version: v{appVersion || "…"}
              </p>
              <div className="mt-3 flex flex-wrap items-center gap-3">
                {pendingUpdateVersion ? (
                  <>
                    <span className="text-sm text-[var(--fg)]">
                      Version {pendingUpdateVersion} available
                    </span>
                    <button
                      type="button"
                      className={btnPrimary}
                      onClick={handleInstallUpdate}
                      disabled={!!busy}
                    >
                      {busy === "update-install"
                        ? updateProgress
                          ? `Downloading… ${updateProgress}%`
                          : "Installing…"
                        : "Download & install"}
                    </button>
                    <button
                      type="button"
                      className={btnGlass}
                      onClick={clearPendingUpdate}
                      disabled={!!busy}
                    >
                      Later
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
                        ? "Checking for updates…"
                        : "Check for updates"}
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
                Windows & Linux AppImage can update themselves right from here.
                Linux .deb/.rpm packages can't update themselves — download the latest package
                from the Releases page when a new version is out.
              </p>
            </section>
          </>
        )}
      </main>
      </div>
    </div>
  );
}
