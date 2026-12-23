// Desktop services of fossai-portal (29.11.2026) - included by fossai-portal.c
// (uses its bus, `say`, `reply_*`, `dict_*`, `token_path`, `read_options`).
//
// Roman on 0.9.1154 (hw-log21): Chromium's «Показать в папке» opened a
// Chromium window of the folder (xdg-open of the Debian root is Chromium),
// <input type=file> and Rupor's paper clip opened nothing (no GTK, no file
// chooser portal), notifications came up in the middle of the screen (no
// notification service: Chromium drew its own popups as windows). Here:
//
// * org.freedesktop.FileManager1 (ShowItems, ShowFolders, ShowItemProperties)
//   -> «Файлы» of FossAi (`/bin/files PATH` opens the folder with the file
//   selected, `/bin/files --properties PATH`).
// * org.freedesktop.portal.OpenURI (OpenURI, OpenFile, OpenDirectory) ->
//   `/opt/chromium/bin/xdg-open`: web addresses to the browser, files to the
//   program FossAi opens them with (`/bin/files --open PATH`: the person's
//   choice in the settings store `filetypes/.ext/default`, then the system's
//   defaults), folders to «Файлы».
// * org.freedesktop.portal.FileChooser (OpenFile, SaveFile) -> the system
//   file window `/bin/filedlg` (request lines on its stdin, the answer line
//   on its stdout): title, folder, name, filters (globs and MIME types),
//   folders, several files.
// * org.freedesktop.Notifications (Notify, CloseNotification,
//   GetCapabilities, GetServerInformation; signals NotificationClosed,
//   ActionInvoked) -> the desktop's cards over the tray through
//   /dev/fossai-notify (kernel `ui/appnote.rs`), the picture from the
//   `image-data` hint or a PNG (`image-path`, `app_icon`; libpng of the
//   package through dlopen).
//
// Paths: the portal and Chromium see the Linux view (the Debian root over
// the system: `/tmp` is the system's `/var/tmp`, a path the Debian root has
// is under /opt/debian); native programs get system paths ([`to_system`])
// and their answers come back in the Linux view ([`to_linux`]).

#include <dlfcn.h>
#include <signal.h>
#include <sys/wait.h>

#define FILEMANAGER_NAME "org.freedesktop.FileManager1"
#define FILEMANAGER_PATH "/org/freedesktop/FileManager1"
#define NOTIFY_NAME "org.freedesktop.Notifications"
#define NOTIFY_PATH "/org/freedesktop/Notifications"
#define FILECHOOSER "org.freedesktop.portal.FileChooser"
#define OPENURI "org.freedesktop.portal.OpenURI"

#define FILES_PROGRAM "/bin/files"
#define FILEDLG_PROGRAM "/bin/filedlg"
#define XDG_OPEN "/opt/chromium/bin/xdg-open"
#define BASH "/opt/debian/bin/bash"
#define FILEDLG_ANSWER "\x1e" "filedlg-answer\t"

// ---- paths ----------------------------------------------------------------------

// A Linux path as the system sees it.
static void to_system(const char *linux_path, char *out, size_t len)
{
	if (strncmp(linux_path, "/tmp", 4) == 0 && (linux_path[4] == 0 || linux_path[4] == '/')) {
		snprintf(out, len, "/var/tmp%s", linux_path + 4);
		return;
	}
	if (strncmp(linux_path, "/opt/debian/", 12) == 0 || linux_path[0] != '/') {
		snprintf(out, len, "%s", linux_path);
		return;
	}
	char inside[4096];
	struct stat st;
	snprintf(inside, sizeof(inside), "/opt/debian%s", linux_path);
	if (strcmp(linux_path, "/") != 0 && stat(inside, &st) == 0)
		snprintf(out, len, "%s", inside);
	else
		snprintf(out, len, "%s", linux_path);
}

// A system path as Linux programs name it.
static void to_linux(const char *system_path, char *out, size_t len)
{
	if (strncmp(system_path, "/opt/debian/", 12) == 0) {
		snprintf(out, len, "%s", system_path + 11);
		return;
	}
	if (strncmp(system_path, "/var/tmp", 8) == 0 && (system_path[8] == 0 || system_path[8] == '/')) {
		snprintf(out, len, "/tmp%s", system_path + 8);
		return;
	}
	snprintf(out, len, "%s", system_path);
}

static int hex_digit(char c)
{
	if (c >= '0' && c <= '9')
		return c - '0';
	if (c >= 'a' && c <= 'f')
		return c - 'a' + 10;
	if (c >= 'A' && c <= 'F')
		return c - 'A' + 10;
	return -1;
}

// "file:///root/My%20file.txt" -> "/root/My file.txt"; a plain path stays.
// False - not a local file.
static bool uri_to_path(const char *uri, char *out, size_t len)
{
	const char *p = uri;
	if (strncmp(p, "file://", 7) == 0) {
		p += 7;
		if (*p != '/') { // file://host/path: the local host only
			const char *slash = strchr(p, '/');
			if (!slash || (strncmp(p, "localhost/", 10) != 0))
				return false;
			p = slash;
		}
	} else if (*p != '/') {
		return false;
	}
	size_t n = 0;
	while (*p && n + 1 < len) {
		int hi, lo;
		if (p[0] == '%' && (hi = hex_digit(p[1])) >= 0 && (lo = hex_digit(p[2])) >= 0) {
			out[n++] = (char)(hi * 16 + lo);
			p += 3;
		} else {
			out[n++] = *p++;
		}
	}
	out[n] = 0;
	return true;
}

static void path_to_uri(const char *path, char *out, size_t len)
{
	static const char keep[] = "/-_.~!$&'()*+,;=:@";
	size_t n = (size_t)snprintf(out, len, "file://");
	for (const unsigned char *p = (const unsigned char *)path; *p && n + 4 < len; p++) {
		if ((*p >= 'a' && *p <= 'z') || (*p >= 'A' && *p <= 'Z') || (*p >= '0' && *p <= '9') || strchr(keep, *p))
			out[n++] = (char)*p;
		else
			n += (size_t)snprintf(out + n, len - n, "%%%02X", *p);
	}
	out[n < len ? n : len - 1] = 0;
}

// ---- starting programs -------------------------------------------------------------

// Start `argv` (a native FossAi program or a script) and do not wait: SIGCHLD
// is ignored (desktop_init), the child is reaped by the kernel.
static pid_t spawn_io(char *const argv[], int in_fd, int out_fd)
{
	pid_t pid = fork();
	if (pid < 0) {
		say("fork for %s: %s", argv[0], strerror(errno));
		return -1;
	}
	if (pid == 0) {
		setsid();
		if (in_fd >= 0)
			dup2(in_fd, 0);
		if (out_fd >= 0)
			dup2(out_fd, 1);
		for (int fd = 3; fd < 256; fd++)
			close(fd);
		signal(SIGCHLD, SIG_DFL);
		execv(argv[0], argv);
		_exit(127);
	}
	return pid;
}

static void spawn(char *const argv[])
{
	pid_t pid = spawn_io(argv, -1, -1);
	if (pid > 0)
		say("started %s %s%s(pid %d)", argv[0], argv[1] ? argv[1] : "", argv[1] && argv[2] ? " ... " : " ", (int)pid);
}

// «Файлы» on a Linux path: the folder, or the folder of a file with it selected.
static void show_in_files(const char *linux_path, bool properties)
{
	char system_path[4096];
	to_system(linux_path, system_path, sizeof(system_path));
	if (properties) {
		char *argv[] = {FILES_PROGRAM, "--properties", system_path, NULL};
		spawn(argv);
	} else {
		char *argv[] = {FILES_PROGRAM, system_path, NULL};
		spawn(argv);
	}
}

// What FossAi opens this with: web addresses, files, folders (xdg-open of
// the package).
static void open_with_default(const char *what)
{
	char *argv[] = {BASH, XDG_OPEN, (char *)what, NULL};
	spawn(argv);
}

// ---- org.freedesktop.FileManager1 --------------------------------------------------

static const char FILEMANAGER_XML[] =
	"<!DOCTYPE node PUBLIC \"-//freedesktop//DTD D-BUS Object Introspection 1.0//EN\" "
	"\"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd\">\n"
	"<node>\n"
	" <interface name=\"org.freedesktop.FileManager1\">\n"
	"  <method name=\"ShowFolders\"><arg type=\"as\" direction=\"in\"/><arg type=\"s\" direction=\"in\"/></method>\n"
	"  <method name=\"ShowItems\"><arg type=\"as\" direction=\"in\"/><arg type=\"s\" direction=\"in\"/></method>\n"
	"  <method name=\"ShowItemProperties\"><arg type=\"as\" direction=\"in\"/><arg type=\"s\" direction=\"in\"/></method>\n"
	" </interface>\n"
	"</node>\n";

static void reply_empty(DBusMessage *call)
{
	DBusMessage *reply = dbus_message_new_method_return(call);
	dbus_connection_send(g_bus, reply, NULL);
	dbus_message_unref(reply);
}

static void reply_string(DBusMessage *call, const char *text)
{
	DBusMessage *reply = dbus_message_new_method_return(call);
	dbus_message_append_args(reply, DBUS_TYPE_STRING, &text, DBUS_TYPE_INVALID);
	dbus_connection_send(g_bus, reply, NULL);
	dbus_message_unref(reply);
}

static void filemanager_call(DBusMessage *msg, const char *member)
{
	DBusMessageIter it, uris;
	if (!dbus_message_iter_init(msg, &it) || dbus_message_iter_get_arg_type(&it) != DBUS_TYPE_ARRAY) {
		reply_error(msg, DBUS_ERROR_INVALID_ARGS, "as expected");
		return;
	}
	bool folders = strcmp(member, "ShowFolders") == 0;
	bool properties = strcmp(member, "ShowItemProperties") == 0;
	if (!folders && !properties && strcmp(member, "ShowItems") != 0) {
		reply_error(msg, DBUS_ERROR_UNKNOWN_METHOD, member);
		return;
	}
	dbus_message_iter_recurse(&it, &uris);
	int shown = 0;
	// One window per item, as Nautilus; programs send one (Chromium) - at
	// most four, a list of hundreds must not flood the desktop.
	while (dbus_message_iter_get_arg_type(&uris) == DBUS_TYPE_STRING && shown < 4) {
		const char *uri = NULL;
		dbus_message_iter_get_basic(&uris, &uri);
		char path[4096];
		if (uri && uri_to_path(uri, path, sizeof(path))) {
			say("FileManager1.%s %s", member, path);
			show_in_files(path, properties);
			shown++;
		} else {
			say("FileManager1.%s: not a local file: %s", member, uri ? uri : "?");
		}
		dbus_message_iter_next(&uris);
	}
	reply_empty(msg);
}

// ---- org.freedesktop.portal.OpenURI ----------------------------------------------------

#define OPENURI_VERSION 4u
#define FILECHOOSER_VERSION 3u

static void respond_empty(const char *request, const char *sender, uint32_t code)
{
	respond(request, sender, code, NULL, NULL, NULL);
}

// The path behind a descriptor passed over the bus (OpenFile, OpenDirectory).
static bool fd_path(int fd, char *out, size_t len)
{
	char link[64];
	snprintf(link, sizeof(link), "/proc/self/fd/%d", fd);
	ssize_t n = readlink(link, out, len - 1);
	if (n <= 0)
		return false;
	out[n] = 0;
	return out[0] == '/';
}

static void openuri_call(DBusMessage *msg, const char *member, const char *sender)
{
	DBusMessageIter it;
	const char *parent = NULL, *uri = NULL;
	int fd = -1;
	struct options o;
	memset(&o, 0, sizeof(o));
	if (!dbus_message_iter_init(msg, &it) || dbus_message_iter_get_arg_type(&it) != DBUS_TYPE_STRING) {
		reply_error(msg, DBUS_ERROR_INVALID_ARGS, "parent window expected");
		return;
	}
	dbus_message_iter_get_basic(&it, &parent);
	dbus_message_iter_next(&it);
	int type = dbus_message_iter_get_arg_type(&it);
	if (strcmp(member, "OpenURI") == 0 && type == DBUS_TYPE_STRING)
		dbus_message_iter_get_basic(&it, &uri);
	else if ((strcmp(member, "OpenFile") == 0 || strcmp(member, "OpenDirectory") == 0) && type == DBUS_TYPE_UNIX_FD)
		dbus_message_iter_get_basic(&it, &fd);
	else {
		reply_error(msg, DBUS_ERROR_UNKNOWN_METHOD, member);
		return;
	}
	dbus_message_iter_next(&it);
	read_options(&it, &o);
	char request[256];
	token_path("request", sender, o.handle_token, request, sizeof(request));
	reply_path(msg, request);
	if (uri) {
		say("OpenURI %s", uri);
		char path[4096];
		if (uri_to_path(uri, path, sizeof(path)))
			open_with_default(path);
		else
			open_with_default(uri);
		respond_empty(request, sender, 0);
		return;
	}
	char path[4096];
	bool ok = fd >= 0 && fd_path(fd, path, sizeof(path));
	if (fd >= 0)
		close(fd);
	if (!ok) {
		say("OpenURI.%s: the descriptor names no file", member);
		respond_empty(request, sender, 2);
		return;
	}
	say("OpenURI.%s %s", member, path);
	if (strcmp(member, "OpenDirectory") == 0) {
		// The folder of the file, the file selected (xdg-desktop-portal does the same).
		show_in_files(path, false);
	} else {
		open_with_default(path);
	}
	respond_empty(request, sender, 0);
}

// ---- org.freedesktop.portal.FileChooser -------------------------------------------------

#define MAX_DIALOGS 4
#define MAX_FILTERS 24

struct dialog {
	bool used;
	pid_t pid;
	int out; // the window's stdout, non-blocking
	char request[256];
	char sender[64];
	char buffer[16384];
	size_t have;
	bool save;
	uint64_t started_ms;
};

static struct dialog g_dialogs[MAX_DIALOGS];

// Extensions of a MIME type Chromium passes from <input accept="image/*">.
static void mime_exts(const char *mime, char *out, size_t len)
{
	static const struct {
		const char *mime;
		const char *exts;
	} known[] = {
		{"image/*", "png;jpg;jpeg;gif;webp;bmp;svg;ico;avif"},
		{"image/png", "png"},
		{"image/jpeg", "jpg;jpeg"},
		{"image/gif", "gif"},
		{"image/webp", "webp"},
		{"image/bmp", "bmp"},
		{"image/svg+xml", "svg"},
		{"video/*", "mp4;webm;mkv;avi;mov;m4v;ogv"},
		{"video/mp4", "mp4;m4v"},
		{"video/webm", "webm"},
		{"audio/*", "mp3;ogg;opus;wav;flac;m4a;aac;weba"},
		{"audio/mpeg", "mp3"},
		{"audio/ogg", "ogg;opus"},
		{"audio/wav", "wav"},
		{"text/plain", "txt;text;log"},
		{"text/html", "html;htm"},
		{"text/csv", "csv"},
		{"application/pdf", "pdf"},
		{"application/zip", "zip"},
		{"application/json", "json"},
		{"application/msword", "doc"},
		{"application/vnd.openxmlformats-officedocument.wordprocessingml.document", "docx"},
		{"application/vnd.ms-excel", "xls"},
		{"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", "xlsx"},
	};
	for (size_t i = 0; i < sizeof(known) / sizeof(known[0]); i++) {
		if (strcmp(known[i].mime, mime) == 0) {
			size_t n = strlen(out);
			snprintf(out + n, len - n, "%s%s", n ? ";" : "", known[i].exts);
			return;
		}
	}
}

// One filter (sa(us)) as a request line: "filter\tlabel\text;ext".
static void filter_line(DBusMessageIter *filter, char *line, size_t len)
{
	DBusMessageIter fields, rules;
	const char *label = "";
	char exts[1024] = "";
	bool all = false;
	dbus_message_iter_recurse(filter, &fields);
	if (dbus_message_iter_get_arg_type(&fields) == DBUS_TYPE_STRING)
		dbus_message_iter_get_basic(&fields, &label);
	dbus_message_iter_next(&fields);
	if (dbus_message_iter_get_arg_type(&fields) == DBUS_TYPE_ARRAY) {
		dbus_message_iter_recurse(&fields, &rules);
		while (dbus_message_iter_get_arg_type(&rules) == DBUS_TYPE_STRUCT) {
			DBusMessageIter rule;
			uint32_t kind = 0;
			const char *pattern = "";
			dbus_message_iter_recurse(&rules, &rule);
			dbus_message_iter_get_basic(&rule, &kind);
			dbus_message_iter_next(&rule);
			if (dbus_message_iter_get_arg_type(&rule) == DBUS_TYPE_STRING)
				dbus_message_iter_get_basic(&rule, &pattern);
			if (kind == 0) {
				// A glob: "*.png", "*.[Pp][Nn][Gg]" (lower case of the first letters).
				if (strcmp(pattern, "*") == 0 || strcmp(pattern, "*.*") == 0) {
					all = true;
				} else if (strncmp(pattern, "*.", 2) == 0) {
					char ext[64];
					size_t n = 0;
					for (const char *p = pattern + 2; *p && n + 1 < sizeof(ext); p++) {
						if (*p == '[' && p[1] && p[2]) { // [Pp] -> p
							char c = p[1];
							ext[n++] = (char)(c >= 'A' && c <= 'Z' ? c + 32 : c);
							const char *close_br = strchr(p, ']');
							if (!close_br)
								break;
							p = close_br;
						} else {
							ext[n++] = *p;
						}
					}
					ext[n] = 0;
					size_t at = strlen(exts);
					snprintf(exts + at, sizeof(exts) - at, "%s%s", at ? ";" : "", ext);
				}
			} else {
				mime_exts(pattern, exts, sizeof(exts));
				if (!exts[0])
					all = true;
			}
			dbus_message_iter_next(&rules);
		}
	}
	snprintf(line, len, "filter\t%s\t%s\n", label[0] ? label : (all ? "Все файлы" : "Файлы"), all ? "" : exts);
}

// A{sv} of OpenFile/SaveFile into request lines for /bin/filedlg.
static void chooser_options(DBusMessageIter *array, char *text, size_t len, bool *multiple, bool *directory)
{
	if (dbus_message_iter_get_arg_type(array) != DBUS_TYPE_ARRAY)
		return;
	DBusMessageIter entries;
	dbus_message_iter_recurse(array, &entries);
	int filters = 0;
	char current[512] = "";
	while (dbus_message_iter_get_arg_type(&entries) == DBUS_TYPE_DICT_ENTRY) {
		DBusMessageIter entry, value;
		const char *key = NULL;
		dbus_message_iter_recurse(&entries, &entry);
		dbus_message_iter_get_basic(&entry, &key);
		dbus_message_iter_next(&entry);
		dbus_message_iter_recurse(&entry, &value);
		int type = dbus_message_iter_get_arg_type(&value);
		size_t at = strlen(text);
		if (type == DBUS_TYPE_BOOLEAN && (strcmp(key, "multiple") == 0 || strcmp(key, "directory") == 0)) {
			dbus_bool_t b = FALSE;
			dbus_message_iter_get_basic(&value, &b);
			*(strcmp(key, "multiple") == 0 ? multiple : directory) = b;
		} else if (type == DBUS_TYPE_STRING && strcmp(key, "current_name") == 0) {
			const char *name = NULL;
			dbus_message_iter_get_basic(&value, &name);
			snprintf(text + at, len - at, "name\t%s\n", name);
		} else if (type == DBUS_TYPE_STRING && strcmp(key, "accept_label") == 0) {
			// The window's own buttons («Открыть», «Сохранить») stay.
		} else if (type == DBUS_TYPE_ARRAY && (strcmp(key, "current_folder") == 0 || strcmp(key, "current_file") == 0)) {
			// ay, zero-terminated.
			DBusMessageIter bytes;
			dbus_message_iter_recurse(&value, &bytes);
			const char *data = NULL;
			int n = 0;
			if (dbus_message_iter_get_arg_type(&bytes) == DBUS_TYPE_BYTE)
				dbus_message_iter_get_fixed_array(&bytes, &data, &n);
			if (data && n > 1) {
				char linux_path[4096], system_path[4096];
				snprintf(linux_path, sizeof(linux_path), "%.*s", n, data);
				to_system(linux_path, system_path, sizeof(system_path));
				if (strcmp(key, "current_folder") == 0) {
					snprintf(text + at, len - at, "dir\t%s\n", system_path);
				} else {
					char *slash = strrchr(system_path, '/');
					if (slash) {
						*slash = 0;
						snprintf(text + at, len - at, "dir\t%s\nname\t%s\n", system_path[0] ? system_path : "/", slash + 1);
					}
				}
			}
		} else if (type == DBUS_TYPE_ARRAY && strcmp(key, "filters") == 0) {
			DBusMessageIter list;
			dbus_message_iter_recurse(&value, &list);
			while (dbus_message_iter_get_arg_type(&list) == DBUS_TYPE_STRUCT && filters < MAX_FILTERS) {
				char line[1200];
				filter_line(&list, line, sizeof(line));
				at = strlen(text);
				snprintf(text + at, len - at, "%s", line);
				filters++;
				dbus_message_iter_next(&list);
			}
		} else if (type == DBUS_TYPE_STRUCT && strcmp(key, "current_filter") == 0) {
			filter_line(&value, current, sizeof(current));
		}
		dbus_message_iter_next(&entries);
	}
	// The current filter first (the window starts on filter 0).
	if (current[0]) {
		char *same = strstr(text, current);
		if (same) {
			size_t n = strlen(current);
			memmove(same, same + n, strlen(same + n) + 1);
		}
		size_t total = strlen(text), n = strlen(current);
		char *first = strstr(text, "filter\t");
		if (total + n + 1 < len) {
			if (first) {
				memmove(first + n, first, strlen(first) + 1);
				memcpy(first, current, n);
			} else {
				memcpy(text + total, current, n + 1);
			}
		}
	}
}

static void chooser_call(DBusMessage *msg, const char *member, const char *sender)
{
	bool save = strcmp(member, "SaveFile") == 0;
	if (!save && strcmp(member, "OpenFile") != 0) {
		// SaveFiles (a folder for several downloads) is not offered: version 3 has it,
		// Chromium does not use it.
		reply_error(msg, DBUS_ERROR_UNKNOWN_METHOD, member);
		return;
	}
	DBusMessageIter it;
	const char *parent = "", *title = "";
	struct options o;
	memset(&o, 0, sizeof(o));
	if (!dbus_message_iter_init(msg, &it) || dbus_message_iter_get_arg_type(&it) != DBUS_TYPE_STRING) {
		reply_error(msg, DBUS_ERROR_INVALID_ARGS, "(ssa{sv}) expected");
		return;
	}
	dbus_message_iter_get_basic(&it, &parent);
	dbus_message_iter_next(&it);
	if (dbus_message_iter_get_arg_type(&it) == DBUS_TYPE_STRING)
		dbus_message_iter_get_basic(&it, &title);
	dbus_message_iter_next(&it);
	DBusMessageIter options = it;
	read_options(&it, &o);
	char request[256];
	token_path("request", sender, o.handle_token, request, sizeof(request));
	reply_path(msg, request);

	struct dialog *d = NULL;
	for (int i = 0; i < MAX_DIALOGS && !d; i++)
		if (!g_dialogs[i].used)
			d = &g_dialogs[i];
	if (!d) {
		say("FileChooser.%s: %d windows open already", member, MAX_DIALOGS);
		respond_empty(request, sender, 2);
		return;
	}
	static char text[32768];
	bool multiple = false, directory = false;
	text[0] = 0;
	char app[96] = "";
	app_name(sender, app, sizeof(app));
	chooser_options(&options, text, sizeof(text), &multiple, &directory);
	char head[512];
	snprintf(head, sizeof(head), "mode\t%s\nowner\t0\ntag\t%s\n%s%s%s%s", save ? "save" : (directory ? "folder" : "open"),
		 app[0] ? app : "portal", title[0] ? "title\t" : "", title, title[0] ? "\n" : "", multiple ? "multi\t1\n" : "");
	size_t head_len = strlen(head), text_len = strlen(text);
	if (head_len + text_len + 1 < sizeof(text)) {
		memmove(text + head_len, text, text_len + 1);
		memcpy(text, head, head_len);
	}

	int in[2], out[2];
	if (pipe2(in, O_CLOEXEC) != 0) {
		respond_empty(request, sender, 2);
		return;
	}
	if (pipe2(out, O_CLOEXEC) != 0) {
		close(in[0]);
		close(in[1]);
		respond_empty(request, sender, 2);
		return;
	}
	// --stdin (23.12): without it the window opened, took no request (title,
	// folder, filters) and gave no answer - every choice came back as cancelled.
	char *argv[] = {FILEDLG_PROGRAM, "--stdin", NULL};
	pid_t pid = spawn_io(argv, in[0], out[1]);
	close(in[0]);
	close(out[1]);
	if (pid < 0) {
		close(in[1]);
		close(out[0]);
		respond_empty(request, sender, 2);
		return;
	}
	// The request is small (a pipe holds it); the window reads it to the end.
	size_t left = strlen(text);
	const char *p = text;
	while (left > 0) {
		ssize_t n = write(in[1], p, left);
		if (n <= 0)
			break;
		p += n;
		left -= (size_t)n;
	}
	close(in[1]);
	fcntl(out[0], F_SETFL, fcntl(out[0], F_GETFL) | O_NONBLOCK);
	memset(d, 0, sizeof(*d));
	d->used = true;
	d->pid = pid;
	d->out = out[0];
	d->save = save;
	d->started_ms = now_ms();
	snprintf(d->request, sizeof(d->request), "%s", request);
	snprintf(d->sender, sizeof(d->sender), "%s", sender);
	say("FileChooser.%s from %s ('%s'%s%s): %s opened (pid %d)", member, sender, title, multiple ? ", several" : "",
	    directory ? ", folder" : "", FILEDLG_PROGRAM, (int)pid);
}

// Request.Response with "uris" (`paths` - system paths separated by tabs).
static void respond_uris(const char *request, const char *sender, const char *paths)
{
	DBusMessage *signal = dbus_message_new_signal(request, REQUEST, "Response");
	dbus_message_set_destination(signal, sender);
	DBusMessageIter it, dict, entry, variant, list;
	uint32_t code = 0;
	const char *key = "uris";
	dbus_message_iter_init_append(signal, &it);
	dbus_message_iter_append_basic(&it, DBUS_TYPE_UINT32, &code);
	dbus_message_iter_open_container(&it, DBUS_TYPE_ARRAY, "{sv}", &dict);
	dbus_message_iter_open_container(&dict, DBUS_TYPE_DICT_ENTRY, NULL, &entry);
	dbus_message_iter_append_basic(&entry, DBUS_TYPE_STRING, &key);
	dbus_message_iter_open_container(&entry, DBUS_TYPE_VARIANT, "as", &variant);
	dbus_message_iter_open_container(&variant, DBUS_TYPE_ARRAY, "s", &list);
	char copy[16384];
	snprintf(copy, sizeof(copy), "%s", paths);
	char *save_ptr = NULL;
	for (char *one = strtok_r(copy, "\t", &save_ptr); one; one = strtok_r(NULL, "\t", &save_ptr)) {
		if (!one[0])
			continue;
		char linux_path[4096], uri[8192];
		to_linux(one, linux_path, sizeof(linux_path));
		path_to_uri(linux_path, uri, sizeof(uri));
		const char *u = uri;
		dbus_message_iter_append_basic(&list, DBUS_TYPE_STRING, &u);
		say("FileChooser: chosen %s", linux_path);
	}
	dbus_message_iter_close_container(&variant, &list);
	dbus_message_iter_close_container(&entry, &variant);
	dbus_message_iter_close_container(&dict, &entry);
	dbus_message_iter_close_container(&it, &dict);
	dbus_connection_send(g_bus, signal, NULL);
	dbus_message_unref(signal);
}

static void dialog_end(struct dialog *d)
{
	if (d->out >= 0)
		close(d->out);
	d->out = -1;
	d->used = false;
}

// Lines of the open windows: their log and the answer.
static void poll_dialogs(void)
{
	for (int i = 0; i < MAX_DIALOGS; i++) {
		struct dialog *d = &g_dialogs[i];
		if (!d->used)
			continue;
		bool ended = false;
		for (;;) {
			if (d->have + 1 >= sizeof(d->buffer))
				d->have = 0; // a runaway line: dropped
			ssize_t n = read(d->out, d->buffer + d->have, sizeof(d->buffer) - 1 - d->have);
			if (n > 0) {
				d->have += (size_t)n;
				continue;
			}
			if (n == 0 || (errno != EAGAIN && errno != EINTR))
				ended = true;
			break;
		}
		d->buffer[d->have] = 0;
		char *line = d->buffer, *nl;
		bool answered = false;
		while (!answered && (nl = strchr(line, '\n')) != NULL) {
			*nl = 0;
			if (strncmp(line, FILEDLG_ANSWER, strlen(FILEDLG_ANSWER)) == 0) {
				const char *rest = line + strlen(FILEDLG_ANSWER);
				if (strncmp(rest, "ok\t", 3) == 0) {
					respond_uris(d->request, d->sender, rest + 3);
				} else {
					say("FileChooser: cancelled");
					respond_empty(d->request, d->sender, 1);
				}
				answered = true;
			} else if (line[0]) {
				say("filedlg: %s", line);
			}
			line = nl + 1;
		}
		if (answered) {
			dialog_end(d);
			continue;
		}
		size_t rest = strlen(line);
		memmove(d->buffer, line, rest + 1);
		d->have = rest;
		if (ended) {
			say("FileChooser: %s ended without an answer", FILEDLG_PROGRAM);
			respond_empty(d->request, d->sender, 2);
			dialog_end(d);
		}
	}
}

// Request.Close of an open window: the window goes, no Response.
static bool dialog_close(const char *request, const char *sender)
{
	for (int i = 0; i < MAX_DIALOGS; i++) {
		struct dialog *d = &g_dialogs[i];
		if (d->used && strcmp(d->request, request) == 0 && strcmp(d->sender, sender) == 0) {
			say("FileChooser: the program closed its request - the window goes");
			kill(d->pid, SIGTERM);
			dialog_end(d);
			return true;
		}
	}
	return false;
}

static bool dialogs_open(void)
{
	for (int i = 0; i < MAX_DIALOGS; i++)
		if (g_dialogs[i].used)
			return true;
	return false;
}

// ---- org.freedesktop.Notifications ---------------------------------------------------

#define NOTE_DEVICE "/dev/fossai-notify"
#define NOTE_IOC(nr) _IOC(_IOC_READ | _IOC_WRITE, 'N', (nr), 0)
#define NOTE_POST NOTE_IOC(1)
#define NOTE_POLL NOTE_IOC(2)
#define NOTE_CLOSE NOTE_IOC(3)
#define NOTE_SIDE 128
#define MAX_NOTES 64

struct cap_note {
	uint32_t replaces, id, icon_len, flags;
	uint64_t icon;
	char app[64];
	char title[128];
	char body[512];
	char action[64];
};

struct cap_note_event {
	uint32_t id, kind, reason, pad;
};

struct note {
	uint32_t id;
	char action_key[64]; // what activation answers ("default" or the button's key)
};

static int g_note_fd = -1;
static struct note g_notes[MAX_NOTES];

// FIMG ("FIMG", u16 width, u16 height, RGBA) of an RGB(A) picture, scaled
// down to NOTE_SIDE by averaging. Returns the bytes (malloc) and their length.
static uint8_t *fimg_of(const uint8_t *data, int w, int h, int stride, int channels, size_t *len)
{
	if (w <= 0 || h <= 0 || channels < 3 || stride < w * channels)
		return NULL;
	int side = w > h ? w : h;
	int ow = w, oh = h;
	if (side > NOTE_SIDE) {
		ow = w * NOTE_SIDE / side;
		oh = h * NOTE_SIDE / side;
		if (ow < 1)
			ow = 1;
		if (oh < 1)
			oh = 1;
	}
	*len = 8 + (size_t)ow * (size_t)oh * 4;
	uint8_t *out = malloc(*len);
	if (!out)
		return NULL;
	memcpy(out, "FIMG", 4);
	out[4] = (uint8_t)ow;
	out[5] = (uint8_t)(ow >> 8);
	out[6] = (uint8_t)oh;
	out[7] = (uint8_t)(oh >> 8);
	uint8_t *px = out + 8;
	for (int y = 0; y < oh; y++) {
		int y0 = y * h / oh, y1 = (y + 1) * h / oh;
		if (y1 <= y0)
			y1 = y0 + 1;
		for (int x = 0; x < ow; x++) {
			int x0 = x * w / ow, x1 = (x + 1) * w / ow;
			if (x1 <= x0)
				x1 = x0 + 1;
			uint32_t sum[4] = {0, 0, 0, 0}, count = 0;
			for (int sy = y0; sy < y1; sy++)
				for (int sx = x0; sx < x1; sx++) {
					const uint8_t *s = data + (size_t)sy * (size_t)stride + (size_t)sx * (size_t)channels;
					sum[0] += s[0];
					sum[1] += s[1];
					sum[2] += s[2];
					sum[3] += channels >= 4 ? s[3] : 255;
					count++;
				}
			for (int c = 0; c < 4; c++)
				*px++ = (uint8_t)(sum[c] / count);
		}
	}
	return out;
}

// libpng's simplified API through dlopen (the package has libpng16 for Chromium).
struct png_image_s {
	void *opaque;
	uint32_t version, width, height, format, flags, colormap_entries, warning_or_error;
	char message[64];
};
#define PNG_IMAGE_VERSION 1
#define PNG_FORMAT_RGBA 3

static uint8_t *fimg_of_png(const char *path, size_t *len)
{
	static void *lib;
	static int (*begin)(struct png_image_s *, const char *);
	static int (*finish)(struct png_image_s *, void *, void *, int32_t, void *);
	static void (*release)(struct png_image_s *);
	if (!lib) {
		lib = dlopen("libpng16.so.16", RTLD_NOW | RTLD_LOCAL);
		if (!lib) {
			say("no libpng16: %s", dlerror());
			return NULL;
		}
		begin = (int (*)(struct png_image_s *, const char *))dlsym(lib, "png_image_begin_read_from_file");
		finish = (int (*)(struct png_image_s *, void *, void *, int32_t, void *))dlsym(lib, "png_image_finish_read");
		release = (void (*)(struct png_image_s *))dlsym(lib, "png_image_free");
	}
	if (!begin || !finish || !release)
		return NULL;
	struct png_image_s image;
	memset(&image, 0, sizeof(image));
	image.version = PNG_IMAGE_VERSION;
	if (!begin(&image, path))
		return NULL;
	image.format = PNG_FORMAT_RGBA;
	if (image.width == 0 || image.height == 0 || image.width > 4096 || image.height > 4096) {
		release(&image);
		return NULL;
	}
	size_t size = (size_t)image.width * image.height * 4;
	uint8_t *rgba = malloc(size);
	if (!rgba) {
		release(&image);
		return NULL;
	}
	uint8_t *out = NULL;
	if (finish(&image, NULL, rgba, 0, NULL))
		out = fimg_of(rgba, (int)image.width, (int)image.height, (int)image.width * 4, 4, len);
	release(&image);
	free(rgba);
	return out;
}

// The picture of a notification: hints image-data / image_data / icon_data
// (iiibiiay), image-path / image_path, else app_icon when it is a file.
static uint8_t *note_picture(DBusMessageIter *hints, const char *app_icon, size_t *len)
{
	char path[4096] = "";
	if (dbus_message_iter_get_arg_type(hints) == DBUS_TYPE_ARRAY) {
		DBusMessageIter entries;
		dbus_message_iter_recurse(hints, &entries);
		while (dbus_message_iter_get_arg_type(&entries) == DBUS_TYPE_DICT_ENTRY) {
			DBusMessageIter entry, value;
			const char *key = NULL;
			dbus_message_iter_recurse(&entries, &entry);
			dbus_message_iter_get_basic(&entry, &key);
			dbus_message_iter_next(&entry);
			dbus_message_iter_recurse(&entry, &value);
			if ((strcmp(key, "image-data") == 0 || strcmp(key, "image_data") == 0 || strcmp(key, "icon_data") == 0) &&
			    dbus_message_iter_get_arg_type(&value) == DBUS_TYPE_STRUCT) {
				DBusMessageIter s, bytes;
				int32_t w = 0, h = 0, stride = 0, bits = 0, channels = 0;
				dbus_bool_t alpha = FALSE;
				dbus_message_iter_recurse(&value, &s);
				dbus_message_iter_get_basic(&s, &w);
				dbus_message_iter_next(&s);
				dbus_message_iter_get_basic(&s, &h);
				dbus_message_iter_next(&s);
				dbus_message_iter_get_basic(&s, &stride);
				dbus_message_iter_next(&s);
				dbus_message_iter_get_basic(&s, &alpha);
				dbus_message_iter_next(&s);
				dbus_message_iter_get_basic(&s, &bits);
				dbus_message_iter_next(&s);
				dbus_message_iter_get_basic(&s, &channels);
				dbus_message_iter_next(&s);
				if (dbus_message_iter_get_arg_type(&s) == DBUS_TYPE_ARRAY && bits == 8) {
					const uint8_t *data = NULL;
					int n = 0;
					dbus_message_iter_recurse(&s, &bytes);
					dbus_message_iter_get_fixed_array(&bytes, &data, &n);
					if (data && (int64_t)n >= (int64_t)stride * (h - 1) + (int64_t)w * channels)
						return fimg_of(data, w, h, stride, channels, len);
				}
			} else if ((strcmp(key, "image-path") == 0 || strcmp(key, "image_path") == 0) &&
				   dbus_message_iter_get_arg_type(&value) == DBUS_TYPE_STRING) {
				const char *p = NULL;
				dbus_message_iter_get_basic(&value, &p);
				if (p && !uri_to_path(p, path, sizeof(path)))
					path[0] = 0;
			}
			dbus_message_iter_next(&entries);
		}
	}
	if (!path[0] && app_icon && app_icon[0] && !uri_to_path(app_icon, path, sizeof(path)))
		path[0] = 0;
	if (path[0]) {
		size_t n = strlen(path);
		if (n > 4 && strcasecmp(path + n - 4, ".png") == 0)
			return fimg_of_png(path, len);
	}
	return NULL;
}

static void notify_call(DBusMessage *msg, const char *member)
{
	if (strcmp(member, "GetCapabilities") == 0) {
		DBusMessage *reply = dbus_message_new_method_return(msg);
		DBusMessageIter it, list;
		static const char *caps[] = {"body", "actions", "icon-static", "persistence"};
		dbus_message_iter_init_append(reply, &it);
		dbus_message_iter_open_container(&it, DBUS_TYPE_ARRAY, "s", &list);
		for (size_t i = 0; i < sizeof(caps) / sizeof(caps[0]); i++)
			dbus_message_iter_append_basic(&list, DBUS_TYPE_STRING, &caps[i]);
		dbus_message_iter_close_container(&it, &list);
		dbus_connection_send(g_bus, reply, NULL);
		dbus_message_unref(reply);
		return;
	}
	if (strcmp(member, "GetServerInformation") == 0) {
		const char *name = "FossAi", *vendor = "FossAi", *version = "1.0", *spec = "1.2";
		DBusMessage *reply = dbus_message_new_method_return(msg);
		dbus_message_append_args(reply, DBUS_TYPE_STRING, &name, DBUS_TYPE_STRING, &vendor, DBUS_TYPE_STRING, &version,
					 DBUS_TYPE_STRING, &spec, DBUS_TYPE_INVALID);
		dbus_connection_send(g_bus, reply, NULL);
		dbus_message_unref(reply);
		return;
	}
	if (strcmp(member, "CloseNotification") == 0) {
		uint32_t id = 0;
		if (dbus_message_get_args(msg, NULL, DBUS_TYPE_UINT32, &id, DBUS_TYPE_INVALID) && g_note_fd >= 0)
			ioctl(g_note_fd, NOTE_CLOSE, (unsigned long)id);
		reply_empty(msg);
		return;
	}
	if (strcmp(member, "Notify") != 0) {
		reply_error(msg, DBUS_ERROR_UNKNOWN_METHOD, member);
		return;
	}
	// Notify(s app_name, u replaces_id, s app_icon, s summary, s body, as actions, a{sv} hints, i expire_timeout)
	DBusMessageIter it;
	const char *app = "", *icon = "", *summary = "", *body = "";
	uint32_t replaces = 0;
	struct cap_note note;
	memset(&note, 0, sizeof(note));
	char action_key[64] = "", action_label[64] = "";
	bool has_default = false;
	size_t picture_len = 0;
	uint8_t *picture = NULL;
	if (dbus_message_iter_init(msg, &it)) {
		dbus_message_iter_get_basic(&it, &app);
		dbus_message_iter_next(&it);
		dbus_message_iter_get_basic(&it, &replaces);
		dbus_message_iter_next(&it);
		dbus_message_iter_get_basic(&it, &icon);
		dbus_message_iter_next(&it);
		dbus_message_iter_get_basic(&it, &summary);
		dbus_message_iter_next(&it);
		dbus_message_iter_get_basic(&it, &body);
		dbus_message_iter_next(&it);
		if (dbus_message_iter_get_arg_type(&it) == DBUS_TYPE_ARRAY) {
			DBusMessageIter actions;
			dbus_message_iter_recurse(&it, &actions);
			while (dbus_message_iter_get_arg_type(&actions) == DBUS_TYPE_STRING) {
				const char *key = NULL, *label = NULL;
				dbus_message_iter_get_basic(&actions, &key);
				if (!dbus_message_iter_next(&actions))
					break;
				dbus_message_iter_get_basic(&actions, &label);
				if (strcmp(key, "default") == 0)
					has_default = true;
				else if (!action_key[0] && strcmp(key, "settings") != 0) {
					snprintf(action_key, sizeof(action_key), "%s", key);
					snprintf(action_label, sizeof(action_label), "%s", label ? label : "");
				}
				dbus_message_iter_next(&actions);
			}
		}
		dbus_message_iter_next(&it);
		picture = note_picture(&it, icon, &picture_len);
	}
	snprintf(note.app, sizeof(note.app), "%s", app[0] ? app : "Chromium");
	snprintf(note.title, sizeof(note.title), "%s", summary);
	snprintf(note.body, sizeof(note.body), "%s", body);
	// The card's button: «Открыть» when the program takes activation,
	// else its first own action.
	if (!has_default && action_label[0])
		snprintf(note.action, sizeof(note.action), "%s", action_label);
	note.replaces = replaces;
	if (picture) {
		note.icon = (uint64_t)(uintptr_t)picture;
		note.icon_len = (uint32_t)picture_len;
	}
	uint32_t id = 0;
	if (g_note_fd >= 0 && ioctl(g_note_fd, NOTE_POST, &note) == 0)
		id = note.id;
	else
		say("Notify: %s: %s", NOTE_DEVICE, g_note_fd < 0 ? "not open" : strerror(errno));
	free(picture);
	if (id) {
		struct note *slot = NULL;
		for (int i = 0; i < MAX_NOTES && !slot; i++)
			if (g_notes[i].id == id)
				slot = &g_notes[i];
		for (int i = 0; i < MAX_NOTES && !slot; i++)
			if (!g_notes[i].id)
				slot = &g_notes[i];
		if (!slot)
			slot = &g_notes[id % MAX_NOTES];
		slot->id = id;
		snprintf(slot->action_key, sizeof(slot->action_key), "%s", has_default || !action_key[0] ? "default" : action_key);
	}
	say("Notify from '%s' #%u: '%s'%s", app, id, summary, picture_len ? " with a picture" : "");
	DBusMessage *reply = dbus_message_new_method_return(msg);
	dbus_message_append_args(reply, DBUS_TYPE_UINT32, &id, DBUS_TYPE_INVALID);
	dbus_connection_send(g_bus, reply, NULL);
	dbus_message_unref(reply);
}

static bool notes_live(void)
{
	for (int i = 0; i < MAX_NOTES; i++)
		if (g_notes[i].id)
			return true;
	return false;
}

// Answers of the desktop: the signals.
static void poll_notes(void)
{
	if (g_note_fd < 0)
		return;
	struct cap_note_event event;
	while (memset(&event, 0, sizeof(event)), ioctl(g_note_fd, NOTE_POLL, &event) == 0) {
		struct note *n = NULL;
		for (int i = 0; i < MAX_NOTES && !n; i++)
			if (g_notes[i].id == event.id)
				n = &g_notes[i];
		if (event.kind == 1) {
			const char *key = n ? n->action_key : "default";
			DBusMessage *signal = dbus_message_new_signal(NOTIFY_PATH, NOTIFY_NAME, "ActionInvoked");
			dbus_message_append_args(signal, DBUS_TYPE_UINT32, &event.id, DBUS_TYPE_STRING, &key, DBUS_TYPE_INVALID);
			dbus_connection_send(g_bus, signal, NULL);
			dbus_message_unref(signal);
			say("notification #%u: ActionInvoked '%s'", event.id, key);
		} else {
			DBusMessage *signal = dbus_message_new_signal(NOTIFY_PATH, NOTIFY_NAME, "NotificationClosed");
			dbus_message_append_args(signal, DBUS_TYPE_UINT32, &event.id, DBUS_TYPE_UINT32, &event.reason, DBUS_TYPE_INVALID);
			dbus_connection_send(g_bus, signal, NULL);
			dbus_message_unref(signal);
			say("notification #%u: NotificationClosed (reason %u)", event.id, event.reason);
			if (n)
				n->id = 0;
		}
	}
}

// ---- wiring ---------------------------------------------------------------------------

static bool desktop_property(const char *iface, const char *name, uint32_t *value)
{
	if (strcmp(name, "version") != 0)
		return false;
	if (strcmp(iface, FILECHOOSER) == 0)
		*value = FILECHOOSER_VERSION;
	else if (strcmp(iface, OPENURI) == 0)
		*value = OPENURI_VERSION;
	else
		return false;
	return true;
}

// The interfaces of PORTAL_PATH this file answers (Introspect adds them).
static const char DESKTOP_PORTAL_XML[] =
	" <interface name=\"org.freedesktop.portal.FileChooser\">\n"
	"  <method name=\"OpenFile\"><arg type=\"s\" direction=\"in\"/><arg type=\"s\" direction=\"in\"/><arg type=\"a{sv}\" direction=\"in\"/><arg type=\"o\" direction=\"out\"/></method>\n"
	"  <method name=\"SaveFile\"><arg type=\"s\" direction=\"in\"/><arg type=\"s\" direction=\"in\"/><arg type=\"a{sv}\" direction=\"in\"/><arg type=\"o\" direction=\"out\"/></method>\n"
	"  <property name=\"version\" type=\"u\" access=\"read\"/>\n"
	" </interface>\n"
	" <interface name=\"org.freedesktop.portal.OpenURI\">\n"
	"  <method name=\"OpenURI\"><arg type=\"s\" direction=\"in\"/><arg type=\"s\" direction=\"in\"/><arg type=\"a{sv}\" direction=\"in\"/><arg type=\"o\" direction=\"out\"/></method>\n"
	"  <method name=\"OpenFile\"><arg type=\"s\" direction=\"in\"/><arg type=\"h\" direction=\"in\"/><arg type=\"a{sv}\" direction=\"in\"/><arg type=\"o\" direction=\"out\"/></method>\n"
	"  <method name=\"OpenDirectory\"><arg type=\"s\" direction=\"in\"/><arg type=\"h\" direction=\"in\"/><arg type=\"a{sv}\" direction=\"in\"/><arg type=\"o\" direction=\"out\"/></method>\n"
	"  <property name=\"version\" type=\"u\" access=\"read\"/>\n"
	" </interface>\n";

static void desktop_init(void)
{
	signal(SIGCHLD, SIG_IGN);
	signal(SIGPIPE, SIG_IGN);
	for (int i = 0; i < MAX_DIALOGS; i++)
		g_dialogs[i].out = -1;
	g_note_fd = open(NOTE_DEVICE, O_RDWR | O_CLOEXEC);
	if (g_note_fd < 0)
		say("%s: %s - notifications stay Chromium's own", NOTE_DEVICE, strerror(errno));
	const char *names[] = {FILEMANAGER_NAME, g_note_fd >= 0 ? NOTIFY_NAME : NULL};
	for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); i++) {
		if (!names[i])
			continue;
		DBusError err;
		dbus_error_init(&err);
		int got = dbus_bus_request_name(g_bus, names[i], DBUS_NAME_FLAG_DO_NOT_QUEUE, &err);
		if (got != DBUS_REQUEST_NAME_REPLY_PRIMARY_OWNER)
			say("%s is not ours (%d%s%s)", names[i], got, err.message ? ": " : "", err.message ? err.message : "");
		dbus_error_free(&err);
	}
}

// Calls for this file; false - not ours.
static bool desktop_message(DBusMessage *msg, const char *path, const char *iface, const char *member, const char *sender)
{
	if (strcmp(path, FILEMANAGER_PATH) == 0) {
		if (iface && strcmp(iface, "org.freedesktop.DBus.Introspectable") == 0)
			reply_string(msg, FILEMANAGER_XML);
		else
			filemanager_call(msg, member);
		return true;
	}
	if (strcmp(path, NOTIFY_PATH) == 0) {
		if (iface && strcmp(iface, "org.freedesktop.DBus.Introspectable") == 0)
			reply_string(msg, "<node><interface name=\"org.freedesktop.Notifications\"/></node>");
		else
			notify_call(msg, member);
		return true;
	}
	if (strcmp(path, PORTAL_PATH) == 0 && iface && strcmp(iface, FILECHOOSER) == 0) {
		chooser_call(msg, member, sender);
		return true;
	}
	if (strcmp(path, PORTAL_PATH) == 0 && iface && strcmp(iface, OPENURI) == 0) {
		openuri_call(msg, member, sender);
		return true;
	}
	return false;
}

// The main loop waits on the bus at most this long (ms; -1 - forever).
static int desktop_wait(void)
{
	return dialogs_open() || notes_live() ? 100 : -1;
}

static void desktop_poll(void)
{
	poll_dialogs();
	poll_notes();
}

// ---- test client (scenario chromium-desktop) -------------------------------------------
//
// `fossai-portal --test show PATH | open PATH | notify TITLE BODY | choose DIR |
// entry FILE NAME ICON EXEC...` calls the services of the running portal over
// the session bus as a program would, and prints `portal-test: ...` lines.

static void test_say(const char *fmt, ...)
{
	va_list ap;
	va_start(ap, fmt);
	printf("portal-test: ");
	vprintf(fmt, ap);
	printf("\n");
	fflush(stdout);
	va_end(ap);
}

static DBusMessage *test_call(DBusConnection *bus, DBusMessage *call)
{
	DBusError err;
	dbus_error_init(&err);
	DBusMessage *reply = dbus_connection_send_with_reply_and_block(bus, call, 10000, &err);
	dbus_message_unref(call);
	if (!reply) {
		test_say("call failed: %s", err.message ? err.message : "?");
		dbus_error_free(&err);
	}
	return reply;
}

// Wait up to `ms` for a signal of `iface`.`member`; prints and answers it.
static DBusMessage *test_wait(DBusConnection *bus, const char *iface, const char *member, int ms)
{
	uint64_t until = now_ms() + (uint64_t)ms;
	while (now_ms() < until) {
		dbus_connection_read_write(bus, 200);
		DBusMessage *msg;
		while ((msg = dbus_connection_pop_message(bus)) != NULL) {
			if (dbus_message_is_signal(msg, iface, member))
				return msg;
			dbus_message_unref(msg);
		}
	}
	return NULL;
}

static void dict_bytes(DBusMessageIter *dict, const char *key, const char *text)
{
	DBusMessageIter entry, variant, bytes;
	dbus_message_iter_open_container(dict, DBUS_TYPE_DICT_ENTRY, NULL, &entry);
	dbus_message_iter_append_basic(&entry, DBUS_TYPE_STRING, &key);
	dbus_message_iter_open_container(&entry, DBUS_TYPE_VARIANT, "ay", &variant);
	dbus_message_iter_open_container(&variant, DBUS_TYPE_ARRAY, "y", &bytes);
	const char *data = text;
	dbus_message_iter_append_fixed_array(&bytes, DBUS_TYPE_BYTE, &data, (int)strlen(text) + 1);
	dbus_message_iter_close_container(&variant, &bytes);
	dbus_message_iter_close_container(&entry, &variant);
	dbus_message_iter_close_container(dict, &entry);
}

static void dict_bool(DBusMessageIter *dict, const char *key, bool value)
{
	DBusMessageIter entry, variant;
	dbus_bool_t b = value;
	dbus_message_iter_open_container(dict, DBUS_TYPE_DICT_ENTRY, NULL, &entry);
	dbus_message_iter_append_basic(&entry, DBUS_TYPE_STRING, &key);
	dbus_message_iter_open_container(&entry, DBUS_TYPE_VARIANT, "b", &variant);
	dbus_message_iter_append_basic(&variant, DBUS_TYPE_BOOLEAN, &b);
	dbus_message_iter_close_container(&entry, &variant);
	dbus_message_iter_close_container(dict, &entry);
}

// Chromium's renderer swap file (29.11, hw-log21 «Likely file corruption»):
// open + unlink in DIR, the descriptor handed to another process over a unix
// socket (SCM_RIGHTS), the sender closes its copy; the receiver writes 3 MiB
// at growing offsets and reads every piece back.
static int test_orphan(const char *dir)
{
	char path[512];
	snprintf(path, sizeof(path), "%s/.org.fossai.orphan-test", dir);
	int fd = open(path, O_RDWR | O_CREAT | O_TRUNC | O_CLOEXEC, 0600);
	if (fd < 0) {
		test_say("orphan: %s: %s", path, strerror(errno));
		return 1;
	}
	if (unlink(path) != 0) {
		test_say("orphan: unlink: %s", strerror(errno));
		return 1;
	}
	struct stat st;
	if (stat(path, &st) == 0) {
		test_say("orphan: FAILED - the name is still there");
		return 1;
	}
	int pair[2];
	if (socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, pair) != 0)
		return 1;
	pid_t pid = fork();
	if (pid == 0) {
		close(pair[0]);
		char byte;
		char control[CMSG_SPACE(sizeof(int))];
		struct iovec iov = {&byte, 1};
		struct msghdr msg = {.msg_iov = &iov, .msg_iovlen = 1, .msg_control = control, .msg_controllen = sizeof(control)};
		if (recvmsg(pair[1], &msg, 0) != 1) {
			test_say("orphan: recvmsg: %s", strerror(errno));
			_exit(1);
		}
		struct cmsghdr *c = CMSG_FIRSTHDR(&msg);
		int got;
		memcpy(&got, CMSG_DATA(c), sizeof(int));
		static uint8_t chunk[65536], back[65536];
		size_t total = 0;
		for (int i = 0; i < 48; i++) {
			memset(chunk, 'a' + i % 26, sizeof(chunk));
			if (pwrite(got, chunk, sizeof(chunk), (off_t)i * (off_t)sizeof(chunk)) != (ssize_t)sizeof(chunk)) {
				test_say("orphan: FAILED pwrite %d: %s", i, strerror(errno));
				_exit(1);
			}
		}
		for (int i = 0; i < 48; i++) {
			memset(chunk, 'a' + i % 26, sizeof(chunk));
			ssize_t n = pread(got, back, sizeof(back), (off_t)i * (off_t)sizeof(back));
			if (n != (ssize_t)sizeof(back) || memcmp(chunk, back, sizeof(back)) != 0) {
				test_say("orphan: FAILED pread %d: %zd (%s)", i, n, n < 0 ? strerror(errno) : "short or wrong data");
				_exit(1);
			}
			total += (size_t)n;
		}
		test_say("orphan ok: %zu bytes written and read back through a deleted file", total);
		close(got);
		_exit(0);
	}
	close(pair[1]);
	char byte = 'f';
	char control[CMSG_SPACE(sizeof(int))];
	memset(control, 0, sizeof(control));
	struct iovec iov = {&byte, 1};
	struct msghdr msg = {.msg_iov = &iov, .msg_iovlen = 1, .msg_control = control, .msg_controllen = sizeof(control)};
	struct cmsghdr *c = CMSG_FIRSTHDR(&msg);
	c->cmsg_level = SOL_SOCKET;
	c->cmsg_type = SCM_RIGHTS;
	c->cmsg_len = CMSG_LEN(sizeof(int));
	memcpy(CMSG_DATA(c), &fd, sizeof(int));
	if (sendmsg(pair[0], &msg, 0) != 1)
		test_say("orphan: sendmsg: %s", strerror(errno));
	close(fd);
	int status = 0;
	signal(SIGCHLD, SIG_DFL);
	waitpid(pid, &status, 0);
	return WIFEXITED(status) ? WEXITSTATUS(status) : 1;
}

static int desktop_test(int argc, char **argv)
{
	if (argc < 4) {
		fprintf(stderr, "usage: fossai-portal --test show PATH | open PATH | notify TITLE BODY | choose DIR | entry FILE NAME ICON EXEC...\n");
		return 2;
	}
	const char *what = argv[2];
	if (strcmp(what, "entry") == 0 && argc >= 7) {
		FILE *f = fopen(argv[3], "w");
		if (!f) {
			test_say("entry %s: %s", argv[3], strerror(errno));
			return 1;
		}
		fprintf(f, "[Desktop Entry]\nVersion=1.0\nType=Application\nName=%s\nIcon=%s\nExec=", argv[4], argv[5]);
		for (int i = 6; i < argc; i++)
			fprintf(f, "%s%s", i > 6 ? " " : "", argv[i]);
		fprintf(f, "\nTerminal=false\n");
		fclose(f);
		test_say("entry %s written", argv[3]);
		return 0;
	}
	if (strcmp(what, "orphan") == 0)
		return test_orphan(argv[3]);
	DBusError err;
	dbus_error_init(&err);
	DBusConnection *bus = dbus_bus_get(DBUS_BUS_SESSION, &err);
	if (!bus) {
		test_say("no session bus: %s", err.message);
		return 1;
	}
	char uri[8192];
	if (strcmp(what, "show") == 0 || strcmp(what, "open") == 0) {
		path_to_uri(argv[3], uri, sizeof(uri));
		const char *u = uri, *empty = "";
		DBusMessage *call;
		DBusMessageIter it, list, dict;
		if (strcmp(what, "show") == 0) {
			call = dbus_message_new_method_call(FILEMANAGER_NAME, FILEMANAGER_PATH, FILEMANAGER_NAME, "ShowItems");
			dbus_message_iter_init_append(call, &it);
			dbus_message_iter_open_container(&it, DBUS_TYPE_ARRAY, "s", &list);
			dbus_message_iter_append_basic(&list, DBUS_TYPE_STRING, &u);
			dbus_message_iter_close_container(&it, &list);
			dbus_message_iter_append_basic(&it, DBUS_TYPE_STRING, &empty);
		} else {
			call = dbus_message_new_method_call(PORTAL_NAME, PORTAL_PATH, OPENURI, "OpenURI");
			dbus_message_iter_init_append(call, &it);
			dbus_message_iter_append_basic(&it, DBUS_TYPE_STRING, &empty);
			dbus_message_iter_append_basic(&it, DBUS_TYPE_STRING, &u);
			dbus_message_iter_open_container(&it, DBUS_TYPE_ARRAY, "{sv}", &dict);
			dbus_message_iter_close_container(&it, &dict);
		}
		DBusMessage *reply = test_call(bus, call);
		if (!reply)
			return 1;
		dbus_message_unref(reply);
		test_say("%s %s answered", what, uri);
		return 0;
	}
	if (strcmp(what, "notify") == 0 && argc >= 5) {
		dbus_bus_add_match(bus, "type='signal',interface='" NOTIFY_NAME "'", NULL);
		DBusMessage *call = dbus_message_new_method_call(NOTIFY_NAME, NOTIFY_PATH, NOTIFY_NAME, "Notify");
		DBusMessageIter it, list, hints, entry, variant, s, bytes;
		const char *app = "Тест уведомлений", *icon = "", *title = argv[3], *body = argv[4];
		const char *actions[] = {"default", "Открыть"};
		uint32_t replaces = 0;
		int32_t timeout = -1;
		dbus_message_iter_init_append(call, &it);
		dbus_message_iter_append_basic(&it, DBUS_TYPE_STRING, &app);
		dbus_message_iter_append_basic(&it, DBUS_TYPE_UINT32, &replaces);
		dbus_message_iter_append_basic(&it, DBUS_TYPE_STRING, &icon);
		dbus_message_iter_append_basic(&it, DBUS_TYPE_STRING, &title);
		dbus_message_iter_append_basic(&it, DBUS_TYPE_STRING, &body);
		dbus_message_iter_open_container(&it, DBUS_TYPE_ARRAY, "s", &list);
		for (int i = 0; i < 2; i++)
			dbus_message_iter_append_basic(&list, DBUS_TYPE_STRING, &actions[i]);
		dbus_message_iter_close_container(&it, &list);
		// image-data: a 48x48 picture, orange with a blue square.
		static uint8_t pixels[48 * 48 * 4];
		for (int y = 0; y < 48; y++)
			for (int x = 0; x < 48; x++) {
				uint8_t *p = pixels + (y * 48 + x) * 4;
				bool inner = x > 12 && x < 36 && y > 12 && y < 36;
				p[0] = inner ? 0x20 : 0xff;
				p[1] = inner ? 0x60 : 0x8c;
				p[2] = inner ? 0xff : 0x00;
				p[3] = 0xff;
			}
		int32_t w = 48, h = 48, stride = 48 * 4, bits = 8, channels = 4;
		dbus_bool_t alpha = TRUE;
		const char *key = "image-data";
		const uint8_t *data = pixels;
		dbus_message_iter_open_container(&it, DBUS_TYPE_ARRAY, "{sv}", &hints);
		dbus_message_iter_open_container(&hints, DBUS_TYPE_DICT_ENTRY, NULL, &entry);
		dbus_message_iter_append_basic(&entry, DBUS_TYPE_STRING, &key);
		dbus_message_iter_open_container(&entry, DBUS_TYPE_VARIANT, "(iiibiiay)", &variant);
		dbus_message_iter_open_container(&variant, DBUS_TYPE_STRUCT, NULL, &s);
		dbus_message_iter_append_basic(&s, DBUS_TYPE_INT32, &w);
		dbus_message_iter_append_basic(&s, DBUS_TYPE_INT32, &h);
		dbus_message_iter_append_basic(&s, DBUS_TYPE_INT32, &stride);
		dbus_message_iter_append_basic(&s, DBUS_TYPE_BOOLEAN, &alpha);
		dbus_message_iter_append_basic(&s, DBUS_TYPE_INT32, &bits);
		dbus_message_iter_append_basic(&s, DBUS_TYPE_INT32, &channels);
		dbus_message_iter_open_container(&s, DBUS_TYPE_ARRAY, "y", &bytes);
		dbus_message_iter_append_fixed_array(&bytes, DBUS_TYPE_BYTE, &data, (int)sizeof(pixels));
		dbus_message_iter_close_container(&s, &bytes);
		dbus_message_iter_close_container(&variant, &s);
		dbus_message_iter_close_container(&entry, &variant);
		dbus_message_iter_close_container(&hints, &entry);
		dbus_message_iter_close_container(&it, &hints);
		dbus_message_iter_append_basic(&it, DBUS_TYPE_INT32, &timeout);
		DBusMessage *reply = test_call(bus, call);
		if (!reply)
			return 1;
		uint32_t id = 0;
		dbus_message_get_args(reply, NULL, DBUS_TYPE_UINT32, &id, DBUS_TYPE_INVALID);
		dbus_message_unref(reply);
		test_say("notify id %u", id);
		DBusMessage *closed = test_wait(bus, NOTIFY_NAME, "NotificationClosed", 60000);
		if (!closed) {
			test_say("notify: no NotificationClosed in 60 s");
			return 1;
		}
		uint32_t cid = 0, reason = 0;
		dbus_message_get_args(closed, NULL, DBUS_TYPE_UINT32, &cid, DBUS_TYPE_UINT32, &reason, DBUS_TYPE_INVALID);
		dbus_message_unref(closed);
		test_say("notify closed %u reason %u", cid, reason);
		return 0;
	}
	if (strcmp(what, "choose") == 0) {
		dbus_bus_add_match(bus, "type='signal',interface='" REQUEST "',member='Response'", NULL);
		DBusMessage *call = dbus_message_new_method_call(PORTAL_NAME, PORTAL_PATH, FILECHOOSER, "OpenFile");
		DBusMessageIter it, dict, entry, variant, filters, filter, rules, rule;
		const char *parent = "", *title = "Выбор файла (тест)", *token = "fossaitest";
		dbus_message_iter_init_append(call, &it);
		dbus_message_iter_append_basic(&it, DBUS_TYPE_STRING, &parent);
		dbus_message_iter_append_basic(&it, DBUS_TYPE_STRING, &title);
		dbus_message_iter_open_container(&it, DBUS_TYPE_ARRAY, "{sv}", &dict);
		dict_string(&dict, "handle_token", token);
		dict_bool(&dict, "multiple", true);
		dict_bytes(&dict, "current_folder", argv[3]);
		const char *key = "filters", *label = "Текст", *glob = "*.txt", *label2 = "Картинки", *mime = "image/*";
		uint32_t kind0 = 0, kind1 = 1;
		dbus_message_iter_open_container(&dict, DBUS_TYPE_DICT_ENTRY, NULL, &entry);
		dbus_message_iter_append_basic(&entry, DBUS_TYPE_STRING, &key);
		dbus_message_iter_open_container(&entry, DBUS_TYPE_VARIANT, "a(sa(us))", &variant);
		dbus_message_iter_open_container(&variant, DBUS_TYPE_ARRAY, "(sa(us))", &filters);
		for (int i = 0; i < 2; i++) {
			dbus_message_iter_open_container(&filters, DBUS_TYPE_STRUCT, NULL, &filter);
			dbus_message_iter_append_basic(&filter, DBUS_TYPE_STRING, i ? &label2 : &label);
			dbus_message_iter_open_container(&filter, DBUS_TYPE_ARRAY, "(us)", &rules);
			dbus_message_iter_open_container(&rules, DBUS_TYPE_STRUCT, NULL, &rule);
			dbus_message_iter_append_basic(&rule, DBUS_TYPE_UINT32, i ? &kind1 : &kind0);
			dbus_message_iter_append_basic(&rule, DBUS_TYPE_STRING, i ? &mime : &glob);
			dbus_message_iter_close_container(&rules, &rule);
			dbus_message_iter_close_container(&filter, &rules);
			dbus_message_iter_close_container(&filters, &filter);
		}
		dbus_message_iter_close_container(&variant, &filters);
		dbus_message_iter_close_container(&entry, &variant);
		dbus_message_iter_close_container(&dict, &entry);
		dbus_message_iter_close_container(&it, &dict);
		DBusMessage *reply = test_call(bus, call);
		if (!reply)
			return 1;
		dbus_message_unref(reply);
		test_say("choose: the window is asked");
		DBusMessage *response = test_wait(bus, REQUEST, "Response", 180000);
		if (!response) {
			test_say("choose: no Response in 180 s");
			return 1;
		}
		DBusMessageIter rit, rdict;
		uint32_t code = 9;
		dbus_message_iter_init(response, &rit);
		dbus_message_iter_get_basic(&rit, &code);
		dbus_message_iter_next(&rit);
		dbus_message_iter_recurse(&rit, &rdict);
		while (dbus_message_iter_get_arg_type(&rdict) == DBUS_TYPE_DICT_ENTRY) {
			DBusMessageIter e, v, l;
			const char *k = NULL;
			dbus_message_iter_recurse(&rdict, &e);
			dbus_message_iter_get_basic(&e, &k);
			dbus_message_iter_next(&e);
			dbus_message_iter_recurse(&e, &v);
			if (strcmp(k, "uris") == 0 && dbus_message_iter_get_arg_type(&v) == DBUS_TYPE_ARRAY) {
				dbus_message_iter_recurse(&v, &l);
				while (dbus_message_iter_get_arg_type(&l) == DBUS_TYPE_STRING) {
					const char *one = NULL;
					dbus_message_iter_get_basic(&l, &one);
					test_say("choose: uri %s", one);
					dbus_message_iter_next(&l);
				}
			}
			dbus_message_iter_next(&rdict);
		}
		dbus_message_unref(response);
		test_say("choose: response %u", code);
		return 0;
	}
	test_say("unknown test %s", what);
	return 2;
}
