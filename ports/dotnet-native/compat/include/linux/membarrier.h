/* <linux/membarrier.h>: команды membarrier. Вызова у FossAi нет (syscall
 * отвечает ENOSYS) — CoreCLR сбрасывает буферы записи запасным способом. */
#ifndef FOSSAI_COMPAT_LINUX_MEMBARRIER_H
#define FOSSAI_COMPAT_LINUX_MEMBARRIER_H
enum membarrier_cmd {
    MEMBARRIER_CMD_QUERY = 0,
    MEMBARRIER_CMD_GLOBAL = 1,
    MEMBARRIER_CMD_PRIVATE_EXPEDITED = 8,
    MEMBARRIER_CMD_REGISTER_PRIVATE_EXPEDITED = 16,
};
#endif
