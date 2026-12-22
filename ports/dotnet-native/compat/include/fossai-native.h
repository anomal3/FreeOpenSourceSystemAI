/* Подключается в каждый файл System.Native (-include, путь 2): числа и
 * объявления Linux, которых нет в заголовках libc FossAi. Значения — как у
 * Linux x86-64: ядро FossAi отвечает на них отказом (неизвестный вариант
 * сокета — ENOPROTOOPT), и .NET видит это как обычный PlatformNotSupported
 * или SocketException, а не как неверное число. */
#ifndef FOSSAI_NATIVE_H
#define FOSSAI_NATIVE_H
#include <sys/types.h>
#include <sys/socket.h>
#include <netinet/in.h>
#include <netdb.h>
#include <net/if.h>
#include <sys/wait.h>
#include <signal.h>
#include <limits.h>
#include <stdint.h>

#ifndef NGROUPS_MAX
#define NGROUPS_MAX 65536
#endif
#ifndef NI_NAMEREQD
#define NI_NAMEREQD 8
#endif
#ifndef NO_ADDRESS
#define NO_ADDRESS 4
#endif
#ifndef IP_OPTIONS
#define IP_OPTIONS 4
#endif
#ifndef IP_HDRINCL
#define IP_HDRINCL 3
#endif
/* System.Native без struct in_pktinfo сам объявляет её и IP_PKTINFO через
 * IP_RECVDSTADDR (ветка FreeBSD); число — IP_PKTINFO Linux. */
#ifndef IP_RECVDSTADDR
#define IP_RECVDSTADDR 8
#endif
#ifndef IPV6_HOPLIMIT
#define IPV6_HOPLIMIT 52
#endif
#ifndef IPV6_RECVPKTINFO
#define IPV6_RECVPKTINFO 49
#endif
#ifndef IPV6_PKTINFO
#define IPV6_PKTINFO 50
struct in6_pktinfo {
    struct in6_addr ipi6_addr;
    unsigned int ipi6_ifindex;
};
#endif
#ifndef TCP_FASTOPEN
#define TCP_FASTOPEN 23
#endif
#ifndef IFF_ALLMULTI
#define IFF_ALLMULTI 0x200
#endif
#ifndef SIOCGIFMTU
#define SIOCGIFMTU 0x8921
#define SIOCGIFHWADDR 0x8927
struct ifreq {
    char ifr_name[16];
    union {
        struct sockaddr ifru_addr;
        struct sockaddr ifru_hwaddr;
        short ifru_flags;
        int ifru_ivalue;
        int ifru_mtu;
        char ifru_slave[16];
        void *ifru_data;
    } ifr_ifru;
};
#define ifr_addr ifr_ifru.ifru_addr
#define ifr_hwaddr ifr_ifru.ifru_hwaddr
#define ifr_flags ifr_ifru.ifru_flags
#define ifr_mtu ifr_ifru.ifru_mtu
#define ifr_data ifr_ifru.ifru_data
#endif
#ifndef AF_PACKET
#define AF_PACKET 17
#endif

/* waitid: процессов-потомков с ожиданием по идентификатору у FossAi нет. */
#ifndef P_ALL
typedef enum { P_ALL = 0, P_PID = 1, P_PGID = 2 } idtype_t;
#endif
#ifndef WEXITED
#define WEXITED 4
#endif
#ifndef WNOWAIT
#define WNOWAIT 0x01000000
#endif
#ifndef WSTOPPED
#define WSTOPPED 2
#endif
#ifndef WCONTINUED
#define WCONTINUED 8
#endif
#ifdef __cplusplus
extern "C" {
#endif
struct __siginfo;
int waitid(idtype_t idtype, id_t id, siginfo_t *info, int options);
/* Process.Start и Kill (22.12, compat/src/fossai.c): fork/execve в системе
 * нет - SYS_LAUNCH с каналами и SYS_KILL. */
int32_t fossai_fork_and_exec(const char *filename, char *const argv[], char *const envp[], const char *cwd,
                             int32_t redirect_stdin, int32_t redirect_stdout, int32_t redirect_stderr,
                             int32_t *child_pid, int32_t *stdin_fd, int32_t *stdout_fd, int32_t *stderr_fd);
int32_t fossai_kill(int32_t pid, int32_t sig);
/* waitpid детей, запущенных fossai_fork_and_exec (их код держит своя таблица). */
pid_t fossai_waitpid(pid_t pid, int *status, int options);
#define waitpid fossai_waitpid
int fossai_waitid(int idtype, int id, siginfo_t *info, int options);
#define waitid(idtype, id, info, options) fossai_waitid((int)(idtype), (int)(id), (info), (options))
#ifdef __cplusplus
}
#endif
#endif
