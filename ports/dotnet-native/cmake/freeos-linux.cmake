# CMake-набор для родного CoreCLR (путь 2): цель — «Linux с libc FossAi»
# (как linux-musl у dotnet/runtime: та же ОС в смысле сборки CoreCLR, своя libc).
# Компилятор — freeos-cc (picolibc + libc/freeos, статическая компоновка,
# снятый __linux__), заголовки-заглушки Linux — ports/dotnet-native/compat.
set(CMAKE_SYSTEM_NAME Linux)
set(CMAKE_SYSTEM_PROCESSOR x86_64)
set(FOSSAI TRUE)
set(CMAKE_C_COMPILER $ENV{DOTNET_NATIVE_DIR}/bin/fossai-clang)
set(CMAKE_CXX_COMPILER $ENV{DOTNET_NATIVE_DIR}/bin/fossai-clang++)
set(CMAKE_ASM_COMPILER $ENV{DOTNET_NATIVE_DIR}/bin/fossai-clang)
set(CMAKE_AR /usr/lib/llvm-22/bin/llvm-ar)
set(CMAKE_RANLIB /usr/lib/llvm-22/bin/llvm-ranlib)
set(CMAKE_NM /usr/lib/llvm-22/bin/llvm-nm)
set(CMAKE_OBJCOPY /usr/lib/llvm-22/bin/llvm-objcopy)
set(CMAKE_OBJDUMP /usr/lib/llvm-22/bin/llvm-objdump)
set(CMAKE_FIND_ROOT_PATH $ENV{SYSROOT})
set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)
set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_PACKAGE ONLY)
# Пробные программы configure компонуются (так check_function_exists видит
# настоящую libc), но не запускаются: ответы try_run — tryrun-freeos.cmake.
set(CMAKE_CROSSCOMPILING TRUE)
set(_compat "$ENV{DOTNET_NATIVE_DIR}/compat")
set(CMAKE_C_FLAGS_INIT "-isystem ${_compat}/include -include ${_compat}/include/fossai-coreclr.h")
set(CMAKE_CXX_FLAGS_INIT "-isystem ${_compat}/include -include ${_compat}/include/fossai-coreclr.h")
# librt/libdl/libgcc_s Linux: у FossAi всё в libc.a; пустые архивы — в /src/compat-lib
# (build.sh), чтобы -lrt -ldl в чужих CMakeLists находились.
set(CMAKE_EXE_LINKER_FLAGS_INIT "-L/src/compat-lib")
set(CMAKE_C_STANDARD_LIBRARIES "-lfossai-compat")
set(CMAKE_CXX_STANDARD_LIBRARIES "-lfossai-compat")
