// Single reader on the Blood UI thread. Never block the window waiting for
// an incomplete frame. Stdout carries only one-byte, fixed fixture actions.
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdint.h>

int32_t prism_poll(uint8_t *dst, size_t capacity) {
    static uint32_t length, used;
    HANDLE input = GetStdHandle(STD_INPUT_HANDLE);
    DWORD available, n;
    if (!PeekNamedPipe(input, NULL, 0, NULL, &available, NULL)) return -1;
    if (!length) {
        if (available < sizeof length) return 0;
        if (!ReadFile(input, &length, sizeof length, &n, NULL) ||
            n != sizeof length || !length || length > capacity) return -1;
        available -= sizeof length;
    }
    if (length > capacity || used >= length) return -1;
    if (!available) return 0;
    DWORD want = length - used;
    if (!ReadFile(input, dst + used, min(want, available), &n, NULL) || !n) return -1;
    used += n;
    if (used < length) return 0;
    int32_t result = (int32_t)length;
    length = used = 0;
    return result;
}

bool prism_action(uint8_t action) {
    DWORD n;
    return WriteFile(GetStdHandle(STD_OUTPUT_HANDLE), &action, 1, &n, NULL) && n == 1;
}
