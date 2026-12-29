/*
 * A DECOY library for NOIR's loader-security test. It stands in for what an attacker would plant:
 * a DLL with a name NOIR (or libmpv) loads, put in a folder that Windows' default search reads
 * (the current folder, a PATH folder). If it is ever loaded, its initialiser writes
 * "decoy-loaded.txt" next to it. The test passes only when that file does not appear.
 * Harmless by design: it does nothing else.
 */
#include <windows.h>

static void mark(HINSTANCE self)
{
    WCHAR path[MAX_PATH + 32];
    DWORD n = GetModuleFileNameW(self, path, MAX_PATH);
    if (n == 0 || n >= MAX_PATH)
        return;
    while (n > 0 && path[n - 1] != L'\\')
        n--;
    const WCHAR name[] = L"decoy-loaded.txt";
    for (unsigned i = 0; i < sizeof(name) / sizeof(name[0]); i++)
        path[n + i] = name[i];
    HANDLE f = CreateFileW(path, GENERIC_WRITE, 0, NULL, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
    if (f != INVALID_HANDLE_VALUE) {
        DWORD written = 0;
        WriteFile(f, "loaded\r\n", 8, &written, NULL);
        CloseHandle(f);
    }
}

BOOL WINAPI DllMain(HINSTANCE self, DWORD reason, LPVOID reserved)
{
    (void)reserved;
    if (reason == DLL_PROCESS_ATTACH)
        mark(self);
    return TRUE;
}
