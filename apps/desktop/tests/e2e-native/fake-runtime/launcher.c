/*
 * Test-only stand-in for llama-server.exe in the native E2E fake-runtime layout
 * (tests/e2e-native/fake-runtime/layout.mjs). The app accepts the runtime copy next to it when
 * every pinned server file has its pinned size, and llama-server.exe is pinned at 10240 bytes,
 * so this launcher is built without the C runtime and padded to that size. It starts
 * msd-fake-llama-server.exe from its own folder with the same arguments, inside a kill-on-close
 * job (killing the launcher kills the fake server), passes the standard handles through and
 * exits with the fake server's exit code. Never shipped.
 *
 *   clang-cl /O1 /GS- launcher.c /link /NODEFAULTLIB /ENTRY:start /SUBSYSTEM:CONSOLE kernel32.lib
 *   cl       /O1 /GS- launcher.c /link /NODEFAULTLIB /ENTRY:start /SUBSYSTEM:CONSOLE kernel32.lib
 */
#include <windows.h>

/* No C runtime: the compiler may still emit memcpy/memset for loops and struct copies. The
 * volatile stores keep these bodies from being turned back into calls to themselves. */
#if defined(_MSC_VER) && !defined(__clang__)
#pragma function(memcpy, memset)
#endif
void *memcpy(void *dst, const void *src, size_t n) {
    volatile char *d = (volatile char *)dst;
    const char *s = (const char *)src;
    while (n--) *d++ = *s++;
    return dst;
}
void *memset(void *dst, int c, size_t n) {
    volatile char *d = (volatile char *)dst;
    while (n--) *d++ = (char)c;
    return dst;
}

#define PATH_CHARS 4096

static WCHAR self_path[PATH_CHARS];
static WCHAR target_path[PATH_CHARS];
static STARTUPINFOW startup;
static PROCESS_INFORMATION process;
static JOBOBJECT_EXTENDED_LIMIT_INFORMATION limits;

static const WCHAR TARGET_NAME[] = L"msd-fake-llama-server.exe";

/* The command line after argv[0], as CommandLineToArgvW would split it. */
static WCHAR *after_program_name(WCHAR *cmd) {
    if (*cmd == L'"') {
        cmd++;
        while (*cmd && *cmd != L'"') cmd++;
        if (*cmd) cmd++;
    } else {
        while (*cmd && *cmd != L' ' && *cmd != L'\t') cmd++;
    }
    while (*cmd == L' ' || *cmd == L'\t') cmd++;
    return cmd;
}

void __stdcall start(void) {
    DWORD n = GetModuleFileNameW(NULL, self_path, PATH_CHARS);
    if (n == 0 || n >= PATH_CHARS - 64) ExitProcess(126);
    DWORD dir = n;
    while (dir > 0 && self_path[dir - 1] != L'\\') dir--;
    DWORD i;
    for (i = 0; i < dir; i++) target_path[i] = self_path[i];
    for (DWORD j = 0; TARGET_NAME[j]; j++) target_path[i++] = TARGET_NAME[j];
    target_path[i] = 0;

    WCHAR *tail = after_program_name(GetCommandLineW());
    int tail_len = lstrlenW(tail);
    HANDLE heap = GetProcessHeap();
    WCHAR *line = (WCHAR *)HeapAlloc(heap, 0, (SIZE_T)(i + tail_len + 4) * sizeof(WCHAR));
    if (!line) ExitProcess(125);
    DWORD k = 0;
    line[k++] = L'"';
    for (DWORD j = 0; j < i; j++) line[k++] = target_path[j];
    line[k++] = L'"';
    line[k++] = L' ';
    for (int j = 0; j < tail_len; j++) line[k++] = tail[j];
    line[k] = 0;

    HANDLE job = CreateJobObjectW(NULL, NULL);
    if (job) {
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(job, JobObjectExtendedLimitInformation, &limits, sizeof(limits));
    }
    startup.cb = sizeof(startup);
    startup.dwFlags = STARTF_USESTDHANDLES;
    startup.hStdInput = GetStdHandle(STD_INPUT_HANDLE);
    startup.hStdOutput = GetStdHandle(STD_OUTPUT_HANDLE);
    startup.hStdError = GetStdHandle(STD_ERROR_HANDLE);
    if (!CreateProcessW(target_path, line, NULL, NULL, TRUE, CREATE_SUSPENDED, NULL, NULL, &startup, &process)) {
        ExitProcess(127);
    }
    if (job) AssignProcessToJobObject(job, process.hProcess);
    ResumeThread(process.hThread);
    WaitForSingleObject(process.hProcess, INFINITE);
    DWORD code = 1;
    GetExitCodeProcess(process.hProcess, &code);
    ExitProcess(code);
}