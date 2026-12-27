/*
 * A SYNTHETIC stand-in for a libmpv build that is not self-contained. The shared builds of mpv
 * import from companion DLLs that sit beside it in a real installation (FFmpeg's avcodec and
 * avformat, libass, GCC's runtime); this file imports one function from each of four such DLLs and
 * does nothing else. It plays no video and is never meant to. The loader-security test builds it
 * only to check how NOIR's loader treats a libmpv whose companions are missing, or planted where
 * Windows' default search would find them. Build: see loader-security-test.sh (it writes the four
 * import lists, makes import libraries with dlltool and links this file against them).
 */
#include <windows.h>

__declspec(dllimport) unsigned avcodec_version(void);
__declspec(dllimport) unsigned avformat_version(void);
__declspec(dllimport) unsigned ass_library_version(void);
__declspec(dllimport) void _Unwind_Resume(void *);

/* every import is really used (the pointer is volatile so the compiler cannot fold the comparison
 * away), which keeps it in the import table */
__declspec(dllexport) unsigned long mpv_client_api_version(void)
{
    void (*volatile unwind)(void *) = _Unwind_Resume;
    return (unsigned long)avcodec_version() + avformat_version() + ass_library_version()
           + (unwind != 0);
}

BOOL WINAPI DllMain(HINSTANCE self, DWORD reason, LPVOID reserved)
{
    (void)self;
    (void)reason;
    (void)reserved;
    return TRUE;
}
