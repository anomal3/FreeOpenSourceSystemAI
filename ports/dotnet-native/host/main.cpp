// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.
//
// `dotnet` родного CoreCLR (путь 2, docs/DOTNET_NATIVE_PLAN.md): одна
// статическая программа FossAi — CoreCLR, RyuJIT, GC и System.Native внутри.
// Хост нарочно маленький, как corerun: найти каталог среды, собрать список
// доверенных сборок (TPA), поднять CoreCLR и исполнить сборку.
//
//   dotnet <программа.dll> [аргументы]
//   dotnet exec [--runtimeconfig F] [--depsfile F] <программа.dll> [аргументы]
//   dotnet --info
//
// Раскладка компонента:
//   <каталог dotnet>/dotnet
//   <каталог dotnet>/shared/Microsoft.NETCore.App/<версия>/*.dll
//
// P/Invoke: загрузчика .so у родных программ FossAi нет, поэтому DllImport
// разрешается таблицами, собранными в эту же программу (PINVOKE_OVERRIDE,
// как у singlefilehost dotnet/runtime): System.Native, OpenSSL, ICU
// (System.Globalization.Native), libfossai (FossAi.Sdk, Avalonia.FossAi),
// libc (P/Invoke из C#), e_sqlite3 (Microsoft.Data.Sqlite) - 22.12.
//
// Мост пути 1 (CoreCLR linux-x64 через слой Linux) этой программой заменён:
// пакет `dotnet` (/opt/dotnet) - она (docs/DOTNET_NATIVE_PLAN.md).

#include <dirent.h>
#include <stdint.h>
#include <pthread.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#include <string>
#include <vector>

#ifndef FOSSAI_DOTNET_VERSION
#define FOSSAI_DOTNET_VERSION "10.0.16"
#endif

extern "C" {
int coreclr_initialize(const char *exePath, const char *appDomainFriendlyName, int propertyCount,
                       const char **propertyKeys, const char **propertyValues, void **hostHandle,
                       unsigned int *domainId);
int coreclr_execute_assembly(void *hostHandle, unsigned int domainId, int argc, const char **argv,
                             const char *managedAssemblyPath, unsigned int *exitCode);
int coreclr_shutdown_2(void *hostHandle, unsigned int domainId, int *latchedExitCode);

// Таблица DllImport System.Native (src/native/libs/System.Native/entrypoints.c).
const void *SystemResolveDllImport(const char *name);
#ifdef FOSSAI_DOTNET_OPENSSL
// Таблица DllImport System.Security.Cryptography.Native.OpenSsl (entrypoints.c).
const void *CryptoResolveDllImport(const char *name);
#endif
#ifdef FOSSAI_DOTNET_ICU
// System.Globalization.Native на ICU порта (icu.sh), данные - файлом.
const void *GlobalizationResolveDllImport(const char *name);
int32_t GlobalizationNative_LoadICUData(const char *path);
#endif
#ifdef FOSSAI_DOTNET_SQLITE
// e_sqlite3 (SQLitePCLRaw, Microsoft.Data.Sqlite): SQLite порта, таблица - sqlite.sh.
const void *SqliteResolveDllImport(const char *name);
#endif
// libfossai и libc для P/Invoke из C# (compat/src/fossai.c).
const void *FossaiResolveDllImport(const char *name);
const void *LibcResolveDllImport(const char *name);
void fossai_set_exe_path(const char *path);
}

static bool verbose() {
    const char *v = getenv("FOSSAI_DOTNET_TRACE");
    return v != nullptr && v[0] == '1';
}

static long long now_ms() {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (long long)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

// Имя библиотеки DllImport без каталога, приставки lib и окончаний .so/.dll/.dylib.
static std::string bare_library(const char *library) {
    std::string name(library);
    size_t slash = name.find_last_of('/');
    if (slash != std::string::npos) name = name.substr(slash + 1);
    for (const char *suffix : {".so", ".dll", ".dylib"}) {
        size_t n = strlen(suffix);
        if (name.size() > n && name.compare(name.size() - n, n, suffix) == 0) {
            name.resize(name.size() - n);
            break;
        }
    }
    if (name.compare(0, 3, "lib") == 0) name = name.substr(3);
    return name;
}

static const void *pinvoke_override(const char *library, const char *entry) {
    std::string name = bare_library(library);
    const void *found = nullptr;
    if (name == "System.Native") {
        found = SystemResolveDllImport(entry);
    }
#ifdef FOSSAI_DOTNET_OPENSSL
    if (name == "System.Security.Cryptography.Native.OpenSsl") {
        found = CryptoResolveDllImport(entry);
    }
#endif
#ifdef FOSSAI_DOTNET_ICU
    if (name == "System.Globalization.Native") {
        found = GlobalizationResolveDllImport(entry);
    }
#endif
#ifdef FOSSAI_DOTNET_SQLITE
    if (name == "e_sqlite3" || name == "sqlite3") {
        found = SqliteResolveDllImport(entry);
    }
#endif
    if (name == "fossai") {
        found = FossaiResolveDllImport(entry);
    }
    // "libc", "libc.so.6", "c": libc программы (её же функции).
    if (name == "c" || name == "c.so.6") {
        found = LibcResolveDllImport(entry);
    }
    if (verbose()) {
        fprintf(stderr, "dotnet: pinvoke %s!%s -> %p\n", library, entry, found);
    }
    return found;
}

static std::string directory_of(const std::string &path) {
    size_t slash = path.find_last_of('/');
    if (slash == std::string::npos) return ".";
    if (slash == 0) return "/";
    return path.substr(0, slash);
}

static std::string absolute(const std::string &path) {
    if (!path.empty() && path[0] == '/') return path;
    char cwd[PATH_MAX];
    if (getcwd(cwd, sizeof cwd) == nullptr) return path;
    std::string base(cwd);
    if (base.empty() || base.back() != '/') base += '/';
    return base + path;
}

static bool is_file(const std::string &path) {
    struct stat st;
    return stat(path.c_str(), &st) == 0 && S_ISREG(st.st_mode);
}

static void add_dlls(const std::string &dir, std::string &tpa) {
    DIR *d = opendir(dir.c_str());
    if (d == nullptr) return;
    while (struct dirent *e = readdir(d)) {
        size_t n = strlen(e->d_name);
        if (n > 4 && strcmp(e->d_name + n - 4, ".dll") == 0) {
            if (!tpa.empty()) tpa += ':';
            tpa += dir + "/" + e->d_name;
        }
    }
    closedir(d);
}

static std::string own_path(const char *argv0) {
    if (const char *forced = getenv("FOSSAI_DOTNET_ROOT")) {
        return std::string(forced) + "/dotnet";
    }
    std::string a(argv0 != nullptr ? argv0 : "");
    if (a.find('/') != std::string::npos) return absolute(a);
    return "/opt/dotnet/dotnet";
}

// Файл данных ICU (icudt72l.dat): FOSSAI_ICU_DATA, рядом с программой
// (<root>/icu) или пакет dotnet-icu (/opt/dotnet-icu). Пусто - нет.
static std::string icu_data_file(const std::string &root) {
    if (const char *forced = getenv("FOSSAI_ICU_DATA")) {
        return forced;
    }
    for (const std::string &candidate : {root + "/icu/icudt72l.dat", std::string("/opt/dotnet-icu/icudt72l.dat")}) {
        struct stat st;
        if (stat(candidate.c_str(), &st) == 0 && S_ISREG(st.st_mode)) return candidate;
    }
    return std::string();
}


// `dotnet --probe`: что libc и ядро FossAi отвечают на вызовы, на которые
// опирается CoreCLR (разбор отказов coreclr_initialize без отладчика).
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <sys/mman.h>
#include <ucontext.h>
static volatile int probe_faulted = 0;
static void probe_segv(int, siginfo_t *info, void *ctx) {
    probe_faulted = 1;
    // Пропустить инструкцию нельзя без разбора длины - уходим на другую страницу.
    ucontext_t *uc = (ucontext_t *)ctx;
    (void)info;
    uc->uc_mcontext.gregs[REG_RIP] += 3; // movb $0, (%rax) / mov %al,(%rdx): длина 3 у probe_store
}
__attribute__((noinline)) static void probe_store(volatile char *p) {
    __asm__ volatile("movb $1, (%0)\n\tnop\n\tnop\n\tnop" : : "a"(p) : "memory");
}
static int probe() {
    for (int fd = 0; fd < 3; fd++) {
        int a = fcntl(fd, F_DUPFD_CLOEXEC, 0);
        int ea = errno;
        int b = dup(fd);
        int eb = errno;
        struct stat st;
        int c = fstat(fd, &st);
        printf("probe: fd %d: fcntl(F_DUPFD_CLOEXEC)=%d errno %d, dup=%d errno %d, fstat=%d\n", fd, a, ea, b, eb, c);
    }
    void *r = mmap(nullptr, 1 << 20, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    printf("probe: mmap PROT_NONE 1 MiB = %p errno %d\n", r, errno);
    int m = mprotect(r, 4096, PROT_READ | PROT_WRITE);
    printf("probe: mprotect RW = %d errno %d\n", m, errno);
    ((volatile char *)r)[0] = 1;
    m = mprotect((char *)r + 4096, 4096, PROT_READ | PROT_WRITE | PROT_EXEC);
    printf("probe: mprotect RWX = %d errno %d\n", m, errno);
    void *f = mmap(r, 8192, PROT_NONE, MAP_FIXED | MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    printf("probe: mmap MAP_FIXED over own = %p (want %p) errno %d\n", f, r, errno);
    void *x = mmap(nullptr, 65536, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    printf("probe: mmap RWX = %p errno %d\n", x, errno);
    struct sigaction sa = {};
    sa.sa_sigaction = probe_segv;
    sa.sa_flags = SA_SIGINFO;
    int s = sigaction(SIGSEGV, &sa, nullptr);
    probe_store((volatile char *)8);
    printf("probe: sigaction=%d, SIGSEGV handled=%d\n", s, probe_faulted);
    struct timespec ts;
    printf("probe: clock_gettime THREAD_CPUTIME=%d MONOTONIC=%d\n", clock_gettime(CLOCK_THREAD_CPUTIME_ID, &ts), clock_gettime(CLOCK_MONOTONIC, &ts));
    printf("probe: sysconf NPROCESSORS_ONLN=%ld PAGESIZE=%ld PHYS_PAGES=%ld\n", sysconf(_SC_NPROCESSORS_ONLN), sysconf(_SC_PAGESIZE), sysconf(_SC_PHYS_PAGES));
    return 0;
}

// Текст файла целиком (runtimeconfig.json - килобайт); нет файла - пусто.
static std::string read_text(const std::string &path) {
    std::string text;
    FILE *in = fopen(path.c_str(), "rb");
    if (in == nullptr) return text;
    char buf[4096];
    size_t n;
    while ((n = fread(buf, 1, sizeof buf, in)) > 0) text.append(buf, n);
    fclose(in);
    return text;
}

// "configProperties" из runtimeconfig.json приложения (как у hostfxr):
// пары имя - значение первого уровня (строки, true/false, числа).
static std::vector<std::pair<std::string, std::string>> config_properties(const std::string &json) {
    std::vector<std::pair<std::string, std::string>> out;
    size_t at = json.find("\"configProperties\"");
    if (at == std::string::npos) return out;
    at = json.find('{', at);
    if (at == std::string::npos) return out;
    size_t i = at + 1;
    auto skip = [&]() { while (i < json.size() && (json[i] == ' ' || json[i] == '\n' || json[i] == '\r' || json[i] == '\t' || json[i] == ',')) i++; };
    auto string_at = [&](std::string &value) -> bool {
        if (i >= json.size() || json[i] != '"') return false;
        i++;
        while (i < json.size() && json[i] != '"') {
            if (json[i] == '\\' && i + 1 < json.size()) i++;
            value += json[i++];
        }
        i++;
        return true;
    };
    for (;;) {
        skip();
        if (i >= json.size() || json[i] == '}') break;
        std::string key, value;
        if (!string_at(key)) break;
        skip();
        if (i >= json.size() || json[i] != ':') break;
        i++;
        skip();
        if (i < json.size() && json[i] == '"') {
            string_at(value);
        } else if (i < json.size() && (json[i] == '{' || json[i] == '[')) {
            // Вложенное - пропустить целиком.
            int depth = 0;
            do {
                if (json[i] == '{' || json[i] == '[') depth++;
                if (json[i] == '}' || json[i] == ']') depth--;
                i++;
            } while (i < json.size() && depth > 0);
            continue;
        } else {
            while (i < json.size() && json[i] != ',' && json[i] != '}' && json[i] != '\n') value += json[i++];
            while (!value.empty() && (value.back() == ' ' || value.back() == '\r')) value.pop_back();
        }
        out.emplace_back(key, value);
    }
    return out;
}

static long long mtime_of(const std::string &path) {
    struct stat st;
    return stat(path.c_str(), &st) == 0 ? (long long)st.st_mtime : -1;
}

static bool copy_into(FILE *out, const std::string &path) {
    FILE *in = fopen(path.c_str(), "rb");
    if (in == nullptr) return false;
    char buf[16384];
    size_t n;
    bool ok = true;
    while ((n = fread(buf, 1, sizeof buf, in)) > 0) {
        if (fwrite(buf, 1, n, out) != n) ok = false;
    }
    fclose(in);
    return ok;
}

// Корни TLS для OpenSSL (22.12): корни Mozilla из пакета (<root>/ssl/cert.pem)
// и следом свои корни машины - /etc/ca.pem, как в файле корней, который ядро
// отдаёт программам Linux. Есть /etc/ca.pem - общий файл собирается во
// временный каталог и пересобирается, только если источник новее. Заданный
// человеком SSL_CERT_FILE не трогаем.
static void set_trust_roots(const std::string &root) {
    if (getenv("SSL_CERT_FILE") != nullptr) return;
    std::string mozilla = root + "/ssl/cert.pem";
    if (!is_file(mozilla)) return;
    const std::string machine = "/etc/ca.pem";
    long long own = mtime_of(machine);
    if (own < 0) {
        setenv("SSL_CERT_FILE", mozilla.c_str(), 1);
        return;
    }
    const char *tmp = getenv("TMPDIR");
    std::string bundle = std::string(tmp != nullptr && tmp[0] != 0 ? tmp : "/tmp") + "/dotnet-native-roots-" +
                         std::to_string((unsigned)getuid()) + ".pem";
    long long have = mtime_of(bundle);
    if (have < 0 || have < own || have < mtime_of(mozilla)) {
        std::string part = bundle + ".part";
        FILE *out = fopen(part.c_str(), "wb");
        bool ok = out != nullptr && copy_into(out, mozilla) && fputs("\n# /etc/ca.pem of this machine\n", out) >= 0 &&
                  copy_into(out, machine);
        if (out != nullptr) fclose(out);
        if (!ok || rename(part.c_str(), bundle.c_str()) != 0) {
            setenv("SSL_CERT_FILE", mozilla.c_str(), 1);
            return;
        }
    }
    setenv("SSL_CERT_FILE", bundle.c_str(), 1);
}

static int run(int argc, char **argv) {
    long long started = now_ms();
    // `dotnet --trace app.dll`: то же, что FOSSAI_DOTNET_TRACE=1 (печать P/Invoke,
    // отказов mmap/mprotect, времени старта) - оболочке FossAi не нужен env.
    // `dotnet --env NAME=VALUE ... app.dll`: переменные среды для CoreCLR
    // (DOTNET_*) без env оболочки.
    for (;;) {
        if (argc > 1 && strcmp(argv[1], "--trace") == 0) {
            setenv("FOSSAI_DOTNET_TRACE", "1", 1);
            argv[1] = argv[0];
            argv += 1;
            argc -= 1;
        } else if (argc > 2 && strcmp(argv[1], "--env") == 0 && strchr(argv[2], '=') != nullptr) {
            std::string pair(argv[2]);
            size_t eq = pair.find('=');
            setenv(pair.substr(0, eq).c_str(), pair.substr(eq + 1).c_str(), 1);
            argv[2] = argv[0];
            argv += 2;
            argc -= 2;
        } else {
            break;
        }
    }
    std::string exe = own_path(argv[0]);
    fossai_set_exe_path(exe.c_str());
    std::string root = directory_of(exe);
    std::string framework = root + "/shared/Microsoft.NETCore.App/" FOSSAI_DOTNET_VERSION;

    if (argc < 2 || strcmp(argv[1], "--help") == 0 || strcmp(argv[1], "-h") == 0) {
        fprintf(stderr, "usage: dotnet <app.dll> [args...] | dotnet exec <app.dll> [args...] | dotnet --info\n");
        return argc < 2 ? 1 : 0;
    }
    if (strcmp(argv[1], "--probe") == 0) {
        return probe();
    }
    if (strcmp(argv[1], "--info") == 0 || strcmp(argv[1], "--list-runtimes") == 0) {
        printf("Microsoft.NETCore.App " FOSSAI_DOTNET_VERSION " [%s] (FossAi native CoreCLR)\n",
               (root + "/shared/Microsoft.NETCore.App").c_str());
        if (is_file(root + "/shared/Microsoft.AspNetCore.App/" FOSSAI_DOTNET_VERSION "/Microsoft.AspNetCore.dll")) {
            printf("Microsoft.AspNetCore.App " FOSSAI_DOTNET_VERSION " [%s] (FossAi native CoreCLR)\n",
                   (root + "/shared/Microsoft.AspNetCore.App").c_str());
        }
        if (is_file(root + "/shared/Microsoft.WindowsDesktop.App/" FOSSAI_DOTNET_VERSION "/System.Windows.Forms.dll")) {
            printf("Microsoft.WindowsDesktop.App " FOSSAI_DOTNET_VERSION " [%s] (FossAi WinForms)\n",
                   (root + "/shared/Microsoft.WindowsDesktop.App").c_str());
        }
        return 0;
    }

    // `dotnet exec [--runtimeconfig F] [--depsfile F] [--additionalprobingpath P] app.dll`
    // (так программы запускает SDK): ключи с файлами здесь не нужны -
    // runtimeconfig лежит рядом с app.dll.
    if (strcmp(argv[1], "exec") == 0) {
        int at = 2;
        while (at + 1 < argc && (strcmp(argv[at], "--runtimeconfig") == 0 || strcmp(argv[at], "--depsfile") == 0 ||
                                 strcmp(argv[at], "--additionalprobingpath") == 0 || strcmp(argv[at], "--fx-version") == 0 ||
                                 strcmp(argv[at], "--roll-forward") == 0)) {
            at += 2;
        }
        if (at >= argc) {
            fprintf(stderr, "dotnet: exec: no assembly\n");
            return 2;
        }
        argv[at - 1] = argv[0];
        argv += at - 1;
        argc -= at - 1;
    }
    std::string app = absolute(argv[1]);
    if (!is_file(app)) {
        fprintf(stderr, "dotnet: no such file: %s\n", app.c_str());
        return 2;
    }
    if (!is_file(framework + "/System.Private.CoreLib.dll")) {
        fprintf(stderr, "dotnet: runtime not found: %s/System.Private.CoreLib.dll\n", framework.c_str());
        return 2;
    }
    std::string app_dir = directory_of(app);
    set_trust_roots(root);
    // inotify у родных программ нет (FileSystemWatcher - IOException): файлы
    // конфигурации (appsettings.json ASP.NET, reloadOnChange) Microsoft.Extensions
    // следит опросом. Свой выбор человека не трогаем.
    setenv("DOTNET_USE_POLLING_FILE_WATCHER", "true", 0);

    std::string tpa;
    add_dlls(framework, tpa);

    char override_text[32];
    snprintf(override_text, sizeof override_text, "%p", (void *)&pinvoke_override);

    std::vector<const char *> keys;
    std::vector<const char *> values;
    std::string app_base = app_dir + "/";
    // Одно имя - одно значение: настройки хоста идут первыми и не
    // перекрываются configProperties приложения.
    auto put = [&](const char *k, const char *v) {
        for (const char *have : keys) {
            if (strcmp(have, k) == 0) return;
        }
        keys.push_back(k);
        values.push_back(v);
    };
    std::string native_dirs = app_dir + ":" + framework;
    // Каркасы из <app>.runtimeconfig.json (22.12): ASP.NET Core - сборки
    // Microsoft.AspNetCore.App того же выпуска в TPA (как у hostfxr).
    std::string config_path = app;
    if (config_path.size() > 4 && config_path.compare(config_path.size() - 4, 4, ".dll") == 0) {
        config_path.resize(config_path.size() - 4);
    }
    std::string config = read_text(config_path + ".runtimeconfig.json");
    if (config.find("\"Microsoft.AspNetCore.App\"") != std::string::npos) {
        std::string asp = root + "/shared/Microsoft.AspNetCore.App/" FOSSAI_DOTNET_VERSION;
        if (!is_file(asp + "/Microsoft.AspNetCore.dll")) {
            fprintf(stderr, "dotnet: %s needs Microsoft.AspNetCore.App " FOSSAI_DOTNET_VERSION ", not found in %s\n",
                    app.c_str(), asp.c_str());
            return 2;
        }
        add_dlls(asp, tpa);
        native_dirs += ":" + asp;
    }
    // WinForms FossAi (22.12): подменный каркас Microsoft.WindowsDesktop.App
    // (tools/dotnet-winforms, пакет dotnet) - для программ net10.0-windows.
    if (config.find("\"Microsoft.WindowsDesktop.App\"") != std::string::npos) {
        std::string desktop = root + "/shared/Microsoft.WindowsDesktop.App/" FOSSAI_DOTNET_VERSION;
        if (!is_file(desktop + "/System.Windows.Forms.dll")) {
            fprintf(stderr, "dotnet: %s needs Microsoft.WindowsDesktop.App " FOSSAI_DOTNET_VERSION ", not found in %s\n",
                    app.c_str(), desktop.c_str());
            return 2;
        }
        add_dlls(desktop, tpa);
    }
    put("TRUSTED_PLATFORM_ASSEMBLIES", tpa.c_str());
    put("APP_PATHS", app_dir.c_str());
    put("NATIVE_DLL_SEARCH_DIRECTORIES", native_dirs.c_str());
    put("APP_CONTEXT_BASE_DIRECTORY", app_base.c_str());
    put("PINVOKE_OVERRIDE", override_text);
    // configProperties приложения (InvariantGlobalization, сервер GC...).
    std::vector<std::pair<std::string, std::string>> app_properties = config_properties(config);
    bool invariant_asked = false;
    for (auto &pair : app_properties) {
        if (pair.first == "System.Globalization.Invariant" && pair.second == "true") invariant_asked = true;
    }
    if (const char *env = getenv("DOTNET_SYSTEM_GLOBALIZATION_INVARIANT")) {
        if (strcmp(env, "1") == 0 || strcmp(env, "true") == 0) invariant_asked = true;
    }
    // Глобализация (22.12): ICU порта в программе, данные - файл пакета
    // dotnet-icu; нет файла (или приложение просит инвариантную) - инвариантная.
    bool icu = false;
#ifdef FOSSAI_DOTNET_ICU
    if (!invariant_asked) {
        std::string data = icu_data_file(root);
        icu = !data.empty() && GlobalizationNative_LoadICUData(data.c_str()) == 1;
        if (verbose()) fprintf(stderr, "dotnet: icu data %s: %s\n", data.empty() ? "(none)" : data.c_str(), icu ? "loaded" : "not loaded");
    }
#endif
    if (!icu) {
        put("System.Globalization.Invariant", "true");
    }
    put("System.Runtime.TieredPGO", "false");
    // EventSource у CoreLib для Linux ходит в XplatEventLogger (QCall
    // EventSource_GetClrConfig из FEATURE_EVENTSOURCE_XPLAT - LTTng), а этой
    // части в родной сборке нет: без этого первый же ArrayPool прыгает в ноль.
    put("System.Diagnostics.Tracing.EventSource.IsSupported", "false");
    put("RUNTIME_IDENTIFIER", "linux-x64");
    // Адреса под кучу GC: по умолчанию CoreCLR берёт max(2 x память, 256 ГиБ)
    // одним резервом, а у программы FossAi вторая половина окна (~250 ГиБ) -
    // уже за кучей libc. Берём 4 x память, от 8 до 128 ГиБ: резерв ленивый,
    // памяти он не стоит.
    long pages = sysconf(_SC_PHYS_PAGES);
    unsigned long long physical = pages > 0 ? (unsigned long long)pages * 4096ULL : (2ULL << 30);
    unsigned long long range = physical * 4;
    if (range < (8ULL << 30)) range = 8ULL << 30;
    if (range > (128ULL << 30)) range = 128ULL << 30;
    char range_text[32];
    snprintf(range_text, sizeof range_text, "%llu", range);
    put("System.GC.RegionRange", range_text);
    // configProperties приложения - после своих (свои не перекрываются).
    for (auto &pair : app_properties) {
        if (pair.first == "System.Globalization.Invariant") continue;
        put(pair.first.c_str(), pair.second.c_str());
    }

    void *host = nullptr;
    unsigned int domain = 0;
    int hr = coreclr_initialize(exe.c_str(), "dotnet", (int)keys.size(), keys.data(), values.data(), &host, &domain);
    if (hr < 0) {
        fprintf(stderr, "dotnet: coreclr_initialize failed: 0x%08x\n", (unsigned)hr);
        return 3;
    }
    if (verbose()) fprintf(stderr, "dotnet: runtime up in %lld ms\n", now_ms() - started);

    unsigned int exit_code = 0;
    hr = coreclr_execute_assembly(host, domain, argc - 2, (const char **)argv + 2, app.c_str(), &exit_code);
    if (hr < 0) {
        fprintf(stderr, "dotnet: coreclr_execute_assembly failed: 0x%08x\n", (unsigned)hr);
        return 4;
    }
    int latched = 0;
    coreclr_shutdown_2(host, domain, &latched);
    if (verbose()) fprintf(stderr, "dotnet: exit %u after %lld ms\n", exit_code, now_ms() - started);
    return (int)exit_code;
}

// CoreCLR ждёт от главного потока 1,5 МиБ стека и сразу их трогает
// (ENSURE_PRIMARY_STACK_SIZE, как у musl), а у главного потока программы
// FossAi стек меньше и не растёт. Поэтому всё исполняется в своём потоке с
// большим стеком; главный только ждёт его.
namespace {
struct Start {
    int argc;
    char **argv;
    int code;
};
constexpr size_t kStack = 8u * 1024 * 1024; // предел libc FossAi (MAX_STACK)
}

static void *thread_main(void *arg) {
    Start *start = static_cast<Start *>(arg);
    start->code = run(start->argc, start->argv);
    return nullptr;
}

int main(int argc, char **argv) {
    Start start{argc, argv, 0};
    pthread_attr_t attr;
    pthread_attr_init(&attr);
    pthread_attr_setstacksize(&attr, kStack);
    pthread_t thread;
    if (pthread_create(&thread, &attr, thread_main, &start) != 0) {
        fprintf(stderr, "dotnet: cannot start the main thread, running on the primary stack\n");
        return run(argc, argv);
    }
    pthread_join(thread, nullptr);
    return start.code;
}
