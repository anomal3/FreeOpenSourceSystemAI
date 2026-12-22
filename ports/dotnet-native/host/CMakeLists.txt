# Хост родного CoreCLR (путь 2): одна статическая программа FossAi `dotnet`.
# Подключается из src/coreclr/CMakeLists.txt dotnet/runtime (патч порта) при
# CLR_CMAKE_TARGET_FOSSAI.
add_executable_clr(fossai-dotnet main.cpp)
target_compile_definitions(fossai-dotnet PRIVATE FOSSAI_DOTNET_VERSION="$ENV{DOTNET_VERSION}")
target_link_libraries(fossai-dotnet PRIVATE coreclr_static gcinfo System.Native-Static System.IO.Compression.Native-Static fossai-compat)
set_target_properties(fossai-dotnet PROPERTIES OUTPUT_NAME dotnet)
# Трасса памяти (compat/src/trace.c, dotnet --trace или FOSSAI_DOTNET_TRACE=1).
target_link_options(fossai-dotnet PRIVATE -Wl,--wrap=mmap -Wl,--wrap=mprotect -Wl,--wrap=munmap)
# Порт событий сокетов на poll (compat/src/sockport.c): «подожди» операции
# сокета снова вооружает её событие - фронт, как у EPOLLET; закрытый
# дескриптор уходит из порта.
target_link_options(fossai-dotnet PRIVATE
    -Wl,--wrap=read -Wl,--wrap=recv -Wl,--wrap=recvmsg -Wl,--wrap=recvfrom
    -Wl,--wrap=accept -Wl,--wrap=accept4
    -Wl,--wrap=write -Wl,--wrap=send -Wl,--wrap=sendmsg -Wl,--wrap=sendto
    -Wl,--wrap=connect -Wl,--wrap=close)
# TLS и криптография (22.12): System.Security.Cryptography.Native.OpenSsl на
# статическом OpenSSL порта (ports/dotnet-native/openssl.sh), если build.sh
# передал его пути (-DOPENSSL_SSL_LIBRARY=...).
if (OPENSSL_SSL_LIBRARY)
    target_link_libraries(fossai-dotnet PRIVATE System.Security.Cryptography.Native.OpenSsl-Static
        ${OPENSSL_SSL_LIBRARY} ${OPENSSL_CRYPTO_LIBRARY})
    target_compile_definitions(fossai-dotnet PRIVATE FOSSAI_DOTNET_OPENSSL=1)
endif ()
