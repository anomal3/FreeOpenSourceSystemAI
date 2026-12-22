# Хост родного CoreCLR (путь 2): одна статическая программа FossAi `dotnet`.
# Подключается из src/coreclr/CMakeLists.txt dotnet/runtime (патч порта) при
# CLR_CMAKE_TARGET_FOSSAI.
add_executable_clr(fossai-dotnet main.cpp)
target_compile_definitions(fossai-dotnet PRIVATE FOSSAI_DOTNET_VERSION="$ENV{DOTNET_VERSION}")
target_link_libraries(fossai-dotnet PRIVATE coreclr_static gcinfo System.Native-Static System.IO.Compression.Native-Static fossai-compat)
set_target_properties(fossai-dotnet PROPERTIES OUTPUT_NAME dotnet)
# Трасса памяти (compat/src/trace.c, dotnet --trace или FOSSAI_DOTNET_TRACE=1).
target_link_options(fossai-dotnet PRIVATE -Wl,--wrap=mmap -Wl,--wrap=mprotect -Wl,--wrap=munmap)
