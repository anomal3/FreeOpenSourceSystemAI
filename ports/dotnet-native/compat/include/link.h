/* <link.h> для родного CoreCLR (путь 2): `dl_iterate_phdr`. Программы FossAi
 * компонуются статически — модуль один, сама программа; реализация —
 * compat/src/dl.c (сегменты по заголовку ELF программы). */
#ifndef FOSSAI_COMPAT_LINK_H
#define FOSSAI_COMPAT_LINK_H
#include <elf.h>
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#endif
#define ElfW(type) Elf64_##type
struct dl_phdr_info {
    Elf64_Addr dlpi_addr;
    const char *dlpi_name;
    const Elf64_Phdr *dlpi_phdr;
    Elf64_Half dlpi_phnum;
    unsigned long long dlpi_adds;
    unsigned long long dlpi_subs;
    size_t dlpi_tls_modid;
    void *dlpi_tls_data;
};
struct link_map {
    Elf64_Addr l_addr;
    char *l_name;
    Elf64_Dyn *l_ld;
    struct link_map *l_next, *l_prev;
};
int dl_iterate_phdr(int (*callback)(struct dl_phdr_info *info, size_t size, void *data), void *data);
#ifdef __cplusplus
}
#endif
#endif
