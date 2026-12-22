/* dl_iterate_phdr для родного CoreCLR (путь 2). Программа FossAi статическая
 * и заголовков ELF в память не кладёт (сценарий компоновки freeos-cxx.ld
 * начинает образ с .text), поэтому сегменты описываются по символам
 * сценария: код+данные только для чтения — от __image_base до конца
 * .eh_frame, таблица поиска раскрутки — .eh_frame_hdr. Этого хватает
 * libunwind (поиск FDE по адресу), больше никому из CoreCLR не нужно. */
#include <link.h>
#include <stdint.h>

extern char __image_base[] __attribute__((visibility("hidden")));
extern char __eh_frame_hdr_start[] __attribute__((visibility("hidden")));
extern char __eh_frame_hdr_end[] __attribute__((visibility("hidden")));
extern char __eh_frame_end[] __attribute__((visibility("hidden")));

int dl_iterate_phdr(int (*callback)(struct dl_phdr_info *info, size_t size, void *data), void *data) {
    static Elf64_Phdr phdr[2];
    phdr[0].p_type = PT_LOAD;
    phdr[0].p_flags = PF_R | PF_X;
    phdr[0].p_vaddr = (uintptr_t)__image_base;
    phdr[0].p_memsz = phdr[0].p_filesz = (uintptr_t)__eh_frame_end - (uintptr_t)__image_base;
    phdr[0].p_align = 0x1000;
    phdr[1].p_type = PT_GNU_EH_FRAME;
    phdr[1].p_flags = PF_R;
    phdr[1].p_vaddr = (uintptr_t)__eh_frame_hdr_start;
    phdr[1].p_memsz = phdr[1].p_filesz = (uintptr_t)__eh_frame_hdr_end - (uintptr_t)__eh_frame_hdr_start;
    phdr[1].p_align = 4;
    struct dl_phdr_info info = {0};
    info.dlpi_addr = 0;
    info.dlpi_name = "";
    info.dlpi_phdr = phdr;
    info.dlpi_phnum = 2;
    info.dlpi_adds = 1;
    return callback(&info, sizeof info, data);
}

#include <dlfcn.h>
static const char *exe_path = "/opt/dotnet-native/dotnet";
void fossai_set_exe_path(const char *path) { exe_path = path; }
const char *fossai_get_exe_path(void) { return exe_path; }

int dladdr(const void *addr, Dl_info *info) {
    if ((uintptr_t)addr < (uintptr_t)__image_base) return 0;
    info->dli_fname = exe_path;
    info->dli_fbase = __image_base;
    info->dli_sname = NULL;
    info->dli_saddr = NULL;
    return 1;
}
