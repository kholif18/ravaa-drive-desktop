---
name: api-client
description: Kontrak pemanggilan API server ravaa-drive-rs dari desktop client — Bearer token ravaa_…, listing cursor, upload multipart, download raw, dan bentuk respons {success,data}. Use saat menambah panggilan server baru, "401", "upload gagal", "download putus". Triggers pada "api client", "endpoint", "bearer", "multipart", "pagination".
---

# API Client (desktop → server)

Desktop adalah **klien API**, bukan klien WebDAV. Semua panggilan ke
`https://<server>` dengan `Authorization: Bearer ravaa_…`
(token per perangkat, scope `drive`, dibuat di panel admin server).

## Endpoint yang dipakai (jangan mengarang yang baru)

| Kebutuhan | Panggilan |
|---|---|
| Uji login | `GET /api/auth/me` |
| Listing folder | `GET /api/files?folderId=<id\|root>&limit=100&cursor=<id>` — ikuti `nextCursor` sampai habis |
| Metadata file | dari listing: `id, name, folderId, mimeType, fileSize (string!), contentHash (boleh null), createdAt, updatedAt, isTrashed` |
| Folder baru | `POST /api/folders` `{name, parentId}` |
| Upload | `POST /api/files/upload` multipart: field `file` (nama asli + content-type), `folderId`, `mode` |
| Download | `GET /api/files/{id}/raw` — dukung `Range`; tulis ke `.part` |
| Rename | `PATCH /api/files/{id}` `{name}` |
| Trash (hapus sinkron) | `PATCH /api/files/{id}` `{isTrashed:true}` atau `POST /api/files/bulk-delete` |
| Pindah/salin | `POST /api/files/bulk-move`, `POST /api/files/copy` |

Bentuk respons: `{success:true,data:…}` / `{success:false,error:…}`.
Angka besar (`fileSize`) tetap **string** — parse sebagai `i64` secara eksplisit.

## Aturan client

- **Jangan log token.** Header `Authorization` hanya hidup di memori client.
- **401 = token dicabut/kedaluwarsa/salah server.** Hentikan siklus, tampilkan
  "sesi berakhir — sambungkan ulang", jangan retry buta.
- **Timeout + retry di lapisan antrean**, bukan di dalam panggilan tunggal:
  kegagalan jaringan mengembalikan `Err` ke `queue.rs` untuk backoff.
- **`contentHash` boleh `null`** (server meng-`NULL`-kan saat overwrite):
  perlakukan sebagai "tidak diketahui"; jangan menyimpulkan "berbeda".
- **Upload besar**: multipart streaming dari disk (jangan muat seluruh file
  ke RAM) — pola sama seperti server melakukan spool ke temp.
- **Download terputus**: lanjutkan dengan `Range` bila `.part` masih ada dan
  size server belum berubah; bila berubah, mulai ulang dari awal.

## Token lifecycle

1. User membuat token di panel admin server (`Desktop <nama mesin>`, scope `drive`).
2. Desktop menyimpannya **hanya di keyring OS** (Credential Manager/DPAPI).
3. Cabut di server ⇒ desktop langsung 401 pada panggilan berikut — itu jalur
   revoke resmi, bukan bug. UI harus menjelaskannya dengan jelas.
