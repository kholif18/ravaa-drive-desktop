; Hook uninstaller NSIS Ravaa Drive Desktop.
;
; Entry autostart (HKCU\...\Run\RavaaDriveDesktop) dibuat oleh aplikasi
; saat runtime ketika pengguna mengaktifkan autostart — bukan oleh
; installer. Tanpa hook ini entri tersebut tertinggal menunjuk ke
; exe yang sudah terhapus setelah uninstall. Jendela yang terpasang
; dari installer yang sama tidak terpengaruh.
;
; Folder sinkron pengguna (Documents\Ravaa Drive) SENGAJA tidak
; disentuh uninstaller: isinya file-file asli pengguna.

!macro NSIS_HOOK_PREUNINSTALL
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "RavaaDriveDesktop"
!macroend
