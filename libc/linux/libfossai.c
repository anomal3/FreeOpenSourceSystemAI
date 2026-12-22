/*
 * libfossai.so (21.12.2026): the native side of FossAi.Sdk for programs on
 * the real .NET (CoreCLR) and any other program that can call C.
 *
 * C# reaches it with P/Invoke (`[DllImport("fossai")]`, FossAi.Sdk 1.1.0,
 * tools/fossai-sdk-dotnet/FossAi.Sdk/Internal/NativeMethods.cs). The
 * functions are the API; how they reach the kernel is this file's business:
 *
 *  - under the Linux layer (CoreCLR linux-x64 of the `dotnet` package) a
 *    process cannot make a native FossAi call, so the library asks the SDK
 *    gate `/dev/fossai-sdk` (crates/kernel/src/linux/fossaisdk.rs) with the
 *    ioctl FOSSAI_SDK_CALL; the gate passes only the calls of FossAi.Sdk
 *    (user::syscall::sdk_gateway);
 *  - a native CoreCLR of FossAi will get its own libfossai with the same
 *    functions making the call directly - the C# side does not change.
 *
 * Numbers are those of crates/user-abi (SYS_NOTIFY 103, SYS_SYSTEXT 104).
 */

#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdint.h>
#include <string.h>
#include <sys/ioctl.h>
#include <unistd.h>

#define FOSSAI_EXPORT __attribute__((visibility("default")))

/* user_abi */
#define SYS_NOTIFY 103
#define SYS_SYSTEXT 104
#define NOTIFY_MAX 1024

struct fossai_sdk_call {
	uint64_t number;
	uint64_t args[3];
	int64_t result;
};

#define FOSSAI_SDK_CALL _IOWR('S', 1, struct fossai_sdk_call)
#define FOSSAI_SDK_VERSION _IO('S', 2)

/* The API of this library (fossai_api_version). */
#define API_VERSION 1

static int gate = -2; /* -2 not opened yet, -1 no gate */

static int gate_fd(void)
{
	int fd = __atomic_load_n(&gate, __ATOMIC_ACQUIRE);
	if (fd != -2)
		return fd;
	int opened = open("/dev/fossai-sdk", O_RDWR | O_CLOEXEC);
	if (opened < 0)
		opened = -1;
	int expected = -2;
	if (!__atomic_compare_exchange_n(&gate, &expected, opened, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) {
		if (opened >= 0)
			close(opened);
		return expected;
	}
	return opened;
}

/* 1 - the program runs in FossAi (the gate answers), 0 - elsewhere. */
FOSSAI_EXPORT int fossai_is_host(void)
{
	int fd = gate_fd();
	return fd >= 0 && ioctl(fd, FOSSAI_SDK_VERSION) > 0;
}

/* Version of this library's API. */
FOSSAI_EXPORT int fossai_api_version(void)
{
	return API_VERSION;
}

/* Version of the kernel's gate, 0 - no gate. */
FOSSAI_EXPORT int fossai_gate_version(void)
{
	int fd = gate_fd();
	if (fd < 0)
		return 0;
	int version = ioctl(fd, FOSSAI_SDK_VERSION);
	return version > 0 ? version : 0;
}

/*
 * A native FossAi call with three numbers. Returns the kernel's answer
 * (negative - user_abi::ERR_*); LLONG_MIN - no FossAi here; LLONG_MIN + 1 -
 * the gate does not let this call through.
 */
FOSSAI_EXPORT long long fossai_syscall(int number, long long a0, long long a1, long long a2)
{
	int fd = gate_fd();
	if (fd < 0 || number < 0)
		return LLONG_MIN;
	struct fossai_sdk_call call = {
		.number = (uint64_t)number,
		.args = { (uint64_t)a0, (uint64_t)a1, (uint64_t)a2 },
		.result = 0,
	};
	if (ioctl(fd, FOSSAI_SDK_CALL, &call) != 0)
		return errno == EPERM ? LLONG_MIN + 1 : LLONG_MIN;
	return call.result;
}

/*
 * A desktop card: `app` (who posts, may be NULL), title and text in UTF-8.
 * Returns the card number (> 0) or -1.
 */
FOSSAI_EXPORT int fossai_notify(const char *app, const char *title, const char *text)
{
	static __thread char wire[NOTIFY_MAX];
	size_t app_len = 0, used = 0;
	if (app) {
		for (const char *p = app; *p && app_len < 48; p++, app_len++)
			if (*p == '\n')
				break;
		memcpy(wire, app, app_len);
		used = app_len;
	}
	for (const char *p = title ? title : ""; *p && used < NOTIFY_MAX - 1; p++)
		wire[used++] = *p == '\n' ? ' ' : *p;
	wire[used++] = '\n';
	size_t text_len = text ? strlen(text) : 0;
	if (text_len > NOTIFY_MAX - used) {
		text_len = NOTIFY_MAX - used;
		/* Do not cut a UTF-8 sequence in two. */
		while (text_len > 0 && ((unsigned char)text[text_len] & 0xC0) == 0x80)
			text_len--;
	}
	memcpy(wire + used, text ? text : "", text_len);
	used += text_len;
	long long id = fossai_syscall(SYS_NOTIFY, (long long)(uintptr_t)wire, (long long)used, (long long)app_len);
	return id > 0 && id <= INT_MAX ? (int)id : -1;
}

/*
 * A line about the system (user_abi::SYSTEXT_*: 0 version, 1 architecture,
 * 2 computer name, 3 user, 4 directory) into `buffer` of `size` bytes, not
 * terminated. Returns the full length of the line (it may be longer than
 * `size`) or a negative number - no such line, no FossAi.
 */
FOSSAI_EXPORT int fossai_systext(int key, char *buffer, int size)
{
	if (key < 0 || size < 0)
		return -1;
	long long total = fossai_syscall(SYS_SYSTEXT, key, (long long)(uintptr_t)buffer, size);
	if (total < 0 || total > INT_MAX)
		return -1;
	return (int)total;
}
