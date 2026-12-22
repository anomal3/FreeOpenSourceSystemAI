#!/bin/sh
# SQLite для родного CoreCLR (путь 2, 22.12): то, что у пути 1 давала
# libe_sqlite3.so из пакета NuGet SQLitePCLRaw.lib.e_sqlite3
# (runtimes/linux-x64/native) - у родной программы .so не грузятся, поэтому
# SQLite вкомпонован в `dotnet`, а DllImport("e_sqlite3") разрешает таблица
# его функций (sqlite_exports.c, порождается здесь из символов объекта).
#
#   sh /work/ports/dotnet-native/sqlite.sh   # -> /src/sqlite/libe_sqlite3.a
#
# Флаги - как у e_sqlite3 SQLitePCLRaw (FTS4/FTS5, RTREE, метаданные
# столбцов), но без загрузки расширений (загрузчика нет) и без mmap-ввода
# (файлы на запись не отображаются).
set -e
export DOTNET_NATIVE_DIR=/work/ports/dotnet-native
. $DOTNET_NATIVE_DIR/env.sh
V=3500400
YEAR=2025
SHA256=1d3049dd0f830a025a53105fc79fd2ab9431aea99e137809d064d8ee8356b032
D=/src/sqlite
mkdir -p $D
cd $D
f=sqlite-amalgamation-$V.zip
[ -f $f ] || curl -fL --retry 5 -o $f https://www.sqlite.org/$YEAR/$f
got=$(sha256sum $f | cut -d' ' -f1)
if [ "$got" != "$SHA256" ]; then
    echo "sqlite: $f: SHA-256 $got, ждали $SHA256" >&2
    exit 1
fi
rm -rf sqlite-amalgamation-$V
unzip -q -o $f
$DOTNET_NATIVE_DIR/bin/fossai-clang -O2 -c sqlite-amalgamation-$V/sqlite3.c -o sqlite3.o \
    -DSQLITE_THREADSAFE=1 -DSQLITE_DEFAULT_FOREIGN_KEYS=1 -DSQLITE_ENABLE_COLUMN_METADATA \
    -DSQLITE_ENABLE_FTS3_PARENTHESIS -DSQLITE_ENABLE_FTS4 -DSQLITE_ENABLE_FTS5 -DSQLITE_ENABLE_JSON1 \
    -DSQLITE_ENABLE_RTREE -DSQLITE_ENABLE_SNAPSHOT -DSQLITE_ENABLE_MATH_FUNCTIONS -DSQLITE_DQS=0 \
    -DSQLITE_OMIT_LOAD_EXTENSION -DSQLITE_MAX_MMAP_SIZE=0 -DSQLITE_OS_UNIX=1 \
    -DHAVE_USLEEP=1 -DHAVE_FDATASYNC=0 -DHAVE_STRCHRNUL=0 -DHAVE_LOCALTIME_R=1 -DHAVE_GMTIME_R=1
# Таблица DllImport: все внешние функции sqlite3_* объекта.
{
    echo '/* Порождено ports/dotnet-native/sqlite.sh: функции SQLite для DllImport("e_sqlite3"). */'
    echo '#include <string.h>'
    names=$(llvm-nm --defined-only -g sqlite3.o | awk '$2=="T" && $3 ~ /^sqlite3_/ {print $3}' | sort -u)
    for n in $names; do echo "extern char $n[];"; done
    echo 'static const struct { const char *name; const void *address; } table[] = {'
    for n in $names; do echo "    {\"$n\", $n},"; done
    echo '    {0, 0},'
    echo '};'
    echo 'const void *SqliteResolveDllImport(const char *name) {'
    echo '    for (int i = 0; table[i].name; i++) if (strcmp(table[i].name, name) == 0) return table[i].address;'
    echo '    return 0;'
    echo '}'
} > sqlite_exports.c
$DOTNET_NATIVE_DIR/bin/fossai-clang -O2 -c sqlite_exports.c -o sqlite_exports.o
rm -f libe_sqlite3.a
llvm-ar rcs libe_sqlite3.a sqlite3.o sqlite_exports.o
echo "sqlite: $V, $(grep -c '^    {"' sqlite_exports.c) функций, $(stat -c %s libe_sqlite3.a) байт"
