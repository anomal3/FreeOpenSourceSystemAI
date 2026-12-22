/* Порт событий сокетов System.Native (`SocketAsyncEngine`) для родного
 * CoreCLR (путь 2, 22.12): у FossAi нет epoll/kqueue, есть `poll` по
 * дескрипторам ядра (сокеты, каналы). Ветку `__freeos__` в
 * `pal_networking.c` (патч порта) обслуживают четыре функции ниже.
 *
 * # Фронт вместо уровня (EPOLLET)
 *
 * .NET регистрирует сокет один раз (чтение | запись) с `EPOLLET` и ждёт
 * события только после того, как операция ответила `EAGAIN`. `poll` — по
 * уровню: готовый на запись сокет отвечал бы «готов» на каждом круге.
 * Поэтому: событие сообщено — его бит снят («разоружён»); вооружает его снова
 * только `EAGAIN`/`EINPROGRESS` той же операции на том же дескрипторе
 * (обёртки `--wrap` ниже: read, recv, recvmsg, accept4 — чтение; write, send,
 * sendmsg, connect — запись) или новая регистрация. Опоздать нельзя: бит
 * вооружается после отказа, а следующий `poll` смотрит на уровень.
 *
 * Ждёт порт в `poll` без срока; изменение регистрации и новое вооружение
 * будят его байтом в свой канал (номер читающего конца — номер порта).
 * В простое — один поток в `poll` ядра, ни одного пробуждения. */
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

/* Биты SocketEvents System.Native (pal_networking.h). */
enum { SA_READ = 0x01, SA_WRITE = 0x02, SA_READCLOSE = 0x04, SA_CLOSE = 0x08, SA_ERROR = 0x10 };

/* SocketEvent System.Native: данные, события, выравнивание. */
struct fossai_socket_event {
    uintptr_t data;
    int32_t events;
    int32_t padding;
};

struct entry {
    int fd;
    int want;
    int armed;
    uintptr_t data;
};

struct port {
    int used;
    int wake_read;
    int wake_write;
    int waiting;
    pthread_mutex_t lock;
    struct entry *entries;
    int count;
    int capacity;
};

enum { MAX_PORTS = 8 };
static struct port ports[MAX_PORTS];
static pthread_mutex_t ports_lock = PTHREAD_MUTEX_INITIALIZER;

ssize_t __real_read(int fd, void *buf, size_t len);
ssize_t __real_write(int fd, const void *buf, size_t len);
int __real_close(int fd);

static struct port *port_of(int id) {
    for (int i = 0; i < MAX_PORTS; i++) {
        if (__atomic_load_n(&ports[i].used, __ATOMIC_ACQUIRE) && ports[i].wake_read == id) {
            return &ports[i];
        }
    }
    return NULL;
}

/* Под замком порта. */
static void wake(struct port *p) {
    if (p->waiting) {
        char byte = 1;
        (void)__real_write(p->wake_write, &byte, 1);
    }
}

static struct entry *find(struct port *p, int fd) {
    for (int i = 0; i < p->count; i++) {
        if (p->entries[i].fd == fd) {
            return &p->entries[i];
        }
    }
    return NULL;
}

static void drop(struct port *p, struct entry *e) {
    *e = p->entries[--p->count];
}

int fossai_port_create(int32_t *id) {
    int fds[2];
    if (pipe2(fds, O_NONBLOCK) != 0) {
        return errno;
    }
    pthread_mutex_lock(&ports_lock);
    for (int i = 0; i < MAX_PORTS; i++) {
        if (!ports[i].used) {
            struct port *p = &ports[i];
            memset(p, 0, sizeof(*p));
            pthread_mutex_init(&p->lock, NULL);
            p->wake_read = fds[0];
            p->wake_write = fds[1];
            __atomic_store_n(&p->used, 1, __ATOMIC_RELEASE);
            pthread_mutex_unlock(&ports_lock);
            *id = fds[0];
            return 0;
        }
    }
    pthread_mutex_unlock(&ports_lock);
    __real_close(fds[0]);
    __real_close(fds[1]);
    return EMFILE;
}

int fossai_port_close(int32_t id) {
    pthread_mutex_lock(&ports_lock);
    struct port *p = port_of(id);
    if (p == NULL) {
        pthread_mutex_unlock(&ports_lock);
        return EBADF;
    }
    pthread_mutex_lock(&p->lock);
    __atomic_store_n(&p->used, 0, __ATOMIC_RELEASE);
    free(p->entries);
    p->entries = NULL;
    p->count = p->capacity = 0;
    __real_close(p->wake_write);
    __real_close(p->wake_read);
    pthread_mutex_unlock(&p->lock);
    pthread_mutex_unlock(&ports_lock);
    return 0;
}

/* Регистрация: `events` ноль — снять. */
int fossai_port_change(int32_t id, int32_t fd, int32_t events, uintptr_t data) {
    struct port *p = port_of(id);
    if (p == NULL) {
        return EBADF;
    }
    pthread_mutex_lock(&p->lock);
    struct entry *e = find(p, fd);
    if (events == 0) {
        if (e != NULL) {
            drop(p, e);
        }
    } else {
        if (e == NULL) {
            if (p->count == p->capacity) {
                int capacity = p->capacity == 0 ? 16 : p->capacity * 2;
                struct entry *grown = realloc(p->entries, (size_t)capacity * sizeof(*grown));
                if (grown == NULL) {
                    pthread_mutex_unlock(&p->lock);
                    return ENOMEM;
                }
                p->entries = grown;
                p->capacity = capacity;
            }
            e = &p->entries[p->count++];
            e->fd = fd;
        }
        e->want = events;
        e->armed = events & (SA_READ | SA_WRITE);
        e->data = data;
    }
    wake(p);
    pthread_mutex_unlock(&p->lock);
    return 0;
}

/* Ждать событий. Ответ — их число (> 0) или `-errno`. */
int fossai_port_wait(int32_t id, struct fossai_socket_event *out, int32_t max) {
    struct port *p = port_of(id);
    if (p == NULL) {
        return -EBADF;
    }
    struct pollfd *fds = NULL;
    int room = 0;
    for (;;) {
        pthread_mutex_lock(&p->lock);
        if (room < p->count + 1) {
            room = p->count + 16;
            struct pollfd *grown = realloc(fds, (size_t)room * sizeof(*grown));
            if (grown == NULL) {
                pthread_mutex_unlock(&p->lock);
                free(fds);
                return -ENOMEM;
            }
            fds = grown;
        }
        fds[0].fd = p->wake_read;
        fds[0].events = POLLIN;
        fds[0].revents = 0;
        int n = 1;
        for (int i = 0; i < p->count; i++) {
            struct entry *e = &p->entries[i];
            if (e->armed == 0) {
                continue;
            }
            fds[n].fd = e->fd;
            fds[n].events = (short)(((e->armed & SA_READ) ? POLLIN : 0) | ((e->armed & SA_WRITE) ? POLLOUT : 0));
            fds[n].revents = 0;
            n++;
        }
        p->waiting = 1;
        pthread_mutex_unlock(&p->lock);

        int ready = poll(fds, (nfds_t)n, -1);
        int saved = errno;

        pthread_mutex_lock(&p->lock);
        p->waiting = 0;
        if (!p->used) {
            pthread_mutex_unlock(&p->lock);
            free(fds);
            return -EBADF;
        }
        if (ready < 0) {
            pthread_mutex_unlock(&p->lock);
            if (saved == EINTR) {
                continue;
            }
            free(fds);
            return -saved;
        }
        if (fds[0].revents & POLLIN) {
            char sink[64];
            while (__real_read(p->wake_read, sink, sizeof sink) > 0) {
            }
        }
        int got = 0;
        for (int i = 1; i < n && got < max; i++) {
            short r = fds[i].revents;
            if (r == 0) {
                continue;
            }
            struct entry *e = find(p, fds[i].fd);
            if (e == NULL) {
                continue;
            }
            if (r & POLLNVAL) {
                drop(p, e);
                continue;
            }
            int ev = 0;
            if (r & POLLIN) {
                ev |= SA_READ;
            }
            if (r & POLLOUT) {
                ev |= SA_WRITE;
            }
            /* Как HUP у epoll в System.Native: чтение и запись — разберётся
             * сама операция. */
            if (r & POLLHUP) {
                ev |= SA_READ | SA_WRITE;
            }
            if (r & POLLERR) {
                ev |= SA_READ | SA_WRITE | SA_ERROR;
            }
            ev &= e->want | SA_ERROR;
            if (ev == 0) {
                continue;
            }
            e->armed &= ~(ev & (SA_READ | SA_WRITE));
            out[got].data = e->data;
            out[got].events = ev;
            out[got].padding = 0;
            got++;
        }
        pthread_mutex_unlock(&p->lock);
        if (got > 0) {
            free(fds);
            return got;
        }
    }
}

/* Операция на `fd` ответила «подожди»: снова ждать событий `bits`. */
static void rearm(int fd, int bits) {
    for (int i = 0; i < MAX_PORTS; i++) {
        struct port *p = &ports[i];
        if (!__atomic_load_n(&p->used, __ATOMIC_ACQUIRE)) {
            continue;
        }
        pthread_mutex_lock(&p->lock);
        struct entry *e = p->used ? find(p, fd) : NULL;
        if (e != NULL && (e->armed & bits) != (e->want & bits)) {
            e->armed |= e->want & bits;
            wake(p);
        }
        pthread_mutex_unlock(&p->lock);
    }
}

static int any_port(void) {
    for (int i = 0; i < MAX_PORTS; i++) {
        if (__atomic_load_n(&ports[i].used, __ATOMIC_RELAXED)) {
            return 1;
        }
    }
    return 0;
}

static void after(int fd, long result, int bits) {
    if (result < 0 && (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINPROGRESS) && any_port()) {
        int saved = errno;
        rearm(fd, bits);
        errno = saved;
    }
}

/* ── Обёртки (-Wl,--wrap, host/CMakeLists.txt) ──────────────────────────── */

ssize_t __real_recv(int fd, void *buf, size_t len, int flags);
ssize_t __real_recvmsg(int fd, struct msghdr *message, int flags);
ssize_t __real_recvfrom(int fd, void *buf, size_t len, int flags, struct sockaddr *from, socklen_t *length);
ssize_t __real_send(int fd, const void *buf, size_t len, int flags);
ssize_t __real_sendmsg(int fd, const struct msghdr *message, int flags);
ssize_t __real_sendto(int fd, const void *buf, size_t len, int flags, const struct sockaddr *to, socklen_t length);
int __real_accept4(int fd, struct sockaddr *address, socklen_t *length, int flags);
int __real_accept(int fd, struct sockaddr *address, socklen_t *length);
int __real_connect(int fd, const struct sockaddr *address, socklen_t length);

/* inotify поверх SYS_FSWATCH (fossai.c): ждущее чтение очереди. */
int fossai_inotify_read(int fd, void *buf, size_t len, ssize_t *result);
void fossai_inotify_close(int fd);

ssize_t __wrap_read(int fd, void *buf, size_t len) {
    ssize_t handled;
    if (fossai_inotify_read(fd, buf, len, &handled)) {
        return handled;
    }
    ssize_t r = __real_read(fd, buf, len);
    after(fd, r, SA_READ);
    return r;
}

ssize_t __wrap_recv(int fd, void *buf, size_t len, int flags) {
    ssize_t r = __real_recv(fd, buf, len, flags);
    after(fd, r, SA_READ);
    return r;
}

ssize_t __wrap_recvmsg(int fd, struct msghdr *message, int flags) {
    ssize_t r = __real_recvmsg(fd, message, flags);
    after(fd, r, SA_READ);
    return r;
}

ssize_t __wrap_recvfrom(int fd, void *buf, size_t len, int flags, struct sockaddr *from, socklen_t *length) {
    ssize_t r = __real_recvfrom(fd, buf, len, flags, from, length);
    after(fd, r, SA_READ);
    return r;
}

int __wrap_accept4(int fd, struct sockaddr *address, socklen_t *length, int flags) {
    int r = __real_accept4(fd, address, length, flags);
    after(fd, r, SA_READ);
    return r;
}

int __wrap_accept(int fd, struct sockaddr *address, socklen_t *length) {
    int r = __real_accept(fd, address, length);
    after(fd, r, SA_READ);
    return r;
}

ssize_t __wrap_write(int fd, const void *buf, size_t len) {
    ssize_t r = __real_write(fd, buf, len);
    after(fd, r, SA_WRITE);
    return r;
}

ssize_t __wrap_send(int fd, const void *buf, size_t len, int flags) {
    ssize_t r = __real_send(fd, buf, len, flags);
    after(fd, r, SA_WRITE);
    return r;
}

ssize_t __wrap_sendmsg(int fd, const struct msghdr *message, int flags) {
    ssize_t r = __real_sendmsg(fd, message, flags);
    after(fd, r, SA_WRITE);
    return r;
}

ssize_t __wrap_sendto(int fd, const void *buf, size_t len, int flags, const struct sockaddr *to, socklen_t length) {
    ssize_t r = __real_sendto(fd, buf, len, flags, to, length);
    after(fd, r, SA_WRITE);
    return r;
}

int __wrap_connect(int fd, const struct sockaddr *address, socklen_t length) {
    int r = __real_connect(fd, address, length);
    after(fd, r, SA_WRITE);
    return r;
}

/* Закрытый дескриптор уходит из портов (как из epoll): номер достанется
 * другому файлу, и события старой записи ему не принадлежат. */
int __wrap_close(int fd) {
    fossai_inotify_close(fd);
    if (any_port()) {
        for (int i = 0; i < MAX_PORTS; i++) {
            struct port *p = &ports[i];
            if (!__atomic_load_n(&p->used, __ATOMIC_ACQUIRE) || p->wake_read == fd || p->wake_write == fd) {
                continue;
            }
            pthread_mutex_lock(&p->lock);
            struct entry *e = p->used ? find(p, fd) : NULL;
            if (e != NULL) {
                drop(p, e);
                wake(p);
            }
            pthread_mutex_unlock(&p->lock);
        }
    }
    return __real_close(fd);
}
