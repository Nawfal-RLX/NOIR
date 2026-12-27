; NOIR installer: where the skin plugin and the artwork are.
;
; Tauri includes this file first thing in the installer script (the `installerHooks` key of
; tauri.windows.conf.json), which is why it is the place that knows about files outside the template. Both folders
; are produced by scripts/installer/ and live in target-win/installer/:
;
;   plugins/x86-unicode/noirskin.dll   scripts/installer/build-plugin.sh   (the skin plugin, built with mingw)
;   art/*.png, art/*.bmp               scripts/installer/make-art.py       (sidebar, header, the five showcase pictures)
;
; `__FILEDIR__` is the folder of this file, so the paths do not depend on where the build is started from.

!addplugindir /x86-unicode "${__FILEDIR__}\..\..\target-win\installer\plugins\x86-unicode"
!define NOIR_ART "${__FILEDIR__}\..\..\target-win\installer\art"

; Tauri's own hook macros (NSIS_HOOK_PREINSTALL, NSIS_HOOK_POSTINSTALL, NSIS_HOOK_PREUNINSTALL,
; NSIS_HOOK_POSTUNINSTALL) are optional and NOIR needs none of them.
