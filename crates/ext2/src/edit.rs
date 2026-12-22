//! Правка тома ext2 на месте: создание, дозапись, усечение, удаление.
//!
//! # Чем это отличается от форматирования
//!
//! Форматирование ([`crate::write`]) держит битовые карты в памяти и сбрасывает
//! их один раз в конце: том, которого ещё не существует, потерять невозможно —
//! прерванная разметка означает просто отсутствие файловой системы. Правка
//! живого тома так работать не может. Здесь **каждое выделение и освобождение
//! уходит на диск сразу**, и цена известна: чтение и запись сектора битовой
//! карты на блок. Взамен состояние карт на диске в любой момент совпадает с
//! тем, что занято на самом деле, — а это единственное, что защищает уже
//! записанные файлы от потери питания.
//!
//! Одно уточнение с фазы 65f: запись файла ([`Editor::write_at`]) взводит биты
//! своих блоков одной записью карты на вызов, а не на блок. Обещание при этом
//! то же по сути: бит на диске взведён раньше, чем на диске появится указатель
//! на блок, — так что занятый файлом блок никогда не значится свободным.
//! Пропажа питания посреди вызова оставляет самое большее занятые, но ничьи
//! блоки — то, что `e2fsck` и так чинит.
//!
//! В памяти остаются только **счётчики**: сколько свободных блоков и inode в
//! каждой группе. Они дублируют то, что можно пересчитать по картам, и живут в
//! суперблоке с дескрипторами групп; [`Editor::flush`] сбрасывает их туда. Если
//! питание пропадёт до сброса, счётчики разъедутся с картами — `e2fsck` это
//! чинит и именно так и пишет: «free blocks count wrong». Данные при этом целы.
//! Обещать большее без журнала нечестно, а журнал — это уже ext3 (см. заголовок
//! крейта).
//!
//! # Почему писатель один
//!
//! Раньше файлы и каталоги умел создавать только форматирующий писатель, и
//! умел он это ровно один раз — на свежем томе. Теперь то же самое делает
//! редактор, а форматирование сводится к «создать пустой том и отдать его
//! редактору». Выигрыш не в строчках: путь записи, которым установщик
//! раскладывает корневой раздел, стал тем же самым путём, которым пишет ядро.
//! Значит, его проверяет не только `cargo test`, но и каждая установка на
//! стенде.

use alloc::vec::Vec;

use disk::BlockDevice;

use crate::layout::*;
use crate::read::Ext2;
use crate::write::{InodeData, try_zeroed, write_entry};
use crate::{Error, Result, check_name};

/// Том, открытый на правку.
pub struct Editor {
    geometry: Geometry,
    /// Свободные блоки по группам — то, что лежит в дескрипторах групп.
    free_blocks_in_group: Vec<u32>,
    free_inodes_in_group: Vec<u32>,
    used_dirs_in_group: Vec<u16>,
    /// С какого блока искать свободный. Не «первый свободный», а подсказка:
    /// линейный поиск с начала тома на каждом выделении превратил бы запись
    /// файла в квадратичную операцию.
    block_hint: u32,
    inode_hint: u32,
    /// Последняя битовая карта, которую мы читали или писали, — вместе с
    /// номером её блока.
    ///
    /// Это кэш **чтения**, и только чтения: каждое изменение по-прежнему
    /// уходит на диск сразу, потому что на этом держится обещание из заголовка
    /// модуля. Сэкономлено ровно одно — перечитывание блока, который мы сами
    /// же секунду назад записали, а при последовательной записи файла это
    /// каждое второе обращение к диску: одна карта покрывает восемь тысяч
    /// блоков, то есть восемь мегабайт подряд.
    ///
    /// Измерено: запись полумегабайтного файла из сети шла 73 КиБ/с при
    /// 412 КиБ/с «в никуда».
    bitmap_cache: Option<(u32, Vec<u8>)>,
    /// Пакетная запись внутри одного [`Editor::write_at`] (фаза 65f).
    ///
    /// Пока она идёт, биты карты взводятся только в [`Editor::bitmap_cache`]
    /// (`bitmap_dirty`), указатели — только в [`Editor::table_cache`], а
    /// подряд идущие целые блоки данных копятся в `run`. На диск всё уходит в
    /// порядке, на котором держится обещание из заголовка модуля: **данные →
    /// карта → таблица → inode**. Бит на диске взведён раньше, чем где-нибудь
    /// на диске появится указатель на его блок, — то есть ни один блок не
    /// окажется у файла, оставаясь свободным по карте. Пропажа питания
    /// посреди пакета оставляет самое большее занятые, но ничьи блоки, —
    /// «free blocks count wrong» у `e2fsck`, как и раньше.
    ///
    /// Измерено до правки: полмегабайта в файл — 1137 мс при 80 мс «в
    /// никуда»; на каждый блок данных — ещё запись карты, чтение и запись
    /// таблицы.
    batching: bool,
    bitmap_dirty: bool,
    /// Таблица косвенности, которую правит пакет: номер блока, содержимое,
    /// изменена ли.
    table_cache: Option<(u32, Vec<u8>, bool)>,
    /// Накопленные целые блоки данных: первый блок тома, смещение в данных
    /// вызова и число блоков. Блоки подряд и данные подряд — значит, одна
    /// запись на носитель.
    run: Option<(u32, usize, usize)>,
    /// Штамп времени для создаваемых inode.
    time: u32,
    /// Что о состоянии тома сейчас написано **на диске**: `true` — «закрыт
    /// чисто». Держится в памяти, чтобы не читать суперблок ради ответа на
    /// вопрос, который редактор сам себе и задал: [`Editor::mark_dirty`]
    /// вызывается перед каждой правкой и обязан быть бесплатным, когда том уже
    /// помечен.
    clean_on_disk: bool,
}

impl Editor {
    /// Открыть существующий том на правку.
    pub fn open(dev: &mut dyn BlockDevice, first_lba: u64) -> Result<Self> {
        let fs = Ext2::mount(dev, first_lba)?;
        let geometry = fs.geometry();
        let time = Ext2::write_time(dev, first_lba)?;
        let groups = geometry.groups as usize;

        let mut editor = Self {
            geometry,
            free_blocks_in_group: crate::write::try_vec(groups, 0)?,
            free_inodes_in_group: crate::write::try_vec(groups, 0)?,
            used_dirs_in_group: crate::write::try_vec(groups, 0)?,
            block_hint: geometry.first_data_block,
            inode_hint: FIRST_INODE,
            bitmap_cache: None,
            batching: false,
            bitmap_dirty: false,
            table_cache: None,
            run: None,
            time,
            clean_on_disk: fs.was_clean(),
        };
        editor.load_group_descriptors(dev)?;
        // Том помечается используемым **сразу**, до первой правки, и это
        // единственный порядок, который что-то значит. Пометь мы его при первой
        // записи — между началом записи и пометкой оставалось бы окно, в
        // котором пропажа питания даёт том с устаревшими счётчиками и с
        // признаком «закрыт чисто» на диске: следующая загрузка поверила бы
        // счётчикам и выдала бы под новый файл уже занятый блок.
        editor.mark_dirty(dev)?;
        Ok(editor)
    }

    /// Собрать редактор поверх только что размеченного тома.
    ///
    /// Отличается от [`Editor::open`] лишь тем, что счётчики берутся не с
    /// диска: форматирование их только что посчитало, и перечитывать
    /// собственную запись незачем.
    pub(crate) fn adopt(
        geometry: Geometry,
        free_blocks_in_group: Vec<u32>,
        free_inodes_in_group: Vec<u32>,
        used_dirs_in_group: Vec<u16>,
        time: u32,
    ) -> Self {
        Self {
            geometry,
            free_blocks_in_group,
            free_inodes_in_group,
            used_dirs_in_group,
            block_hint: geometry.first_data_block,
            inode_hint: FIRST_INODE,
            bitmap_cache: None,
            batching: false,
            bitmap_dirty: false,
            table_cache: None,
            run: None,
            time,
            // Разметка только что записала суперблок с признаком «чистый»;
            // первая же правка через [`Editor::mark_dirty`] его снимет.
            clean_on_disk: true,
        }
    }

    #[must_use]
    pub const fn geometry(&self) -> Geometry {
        self.geometry
    }

    /// Сколько байт ещё можно записать.
    #[must_use]
    pub fn free_bytes(&self) -> u64 {
        let free: u32 = self.free_blocks_in_group.iter().sum();
        u64::from(free) * u64::from(self.geometry.block_size.bytes())
    }

    /// Каким временем помечать создаваемые файлы.
    ///
    /// Задаётся снаружи, потому что часов у этого крейта нет и быть не должно:
    /// в UEFI время лежит за runtime-сервисами, в ядре — за ACPI или RTC, и
    /// знание об этом не имеет отношения к формату файловой системы.
    pub fn set_time(&mut self, seconds: u32) {
        self.time = seconds;
    }

    // --- каталоги ----------------------------------------------------------

    /// Найти запись в каталоге: номер inode и тип из [`DIR_TYPE_REGULAR`] /
    /// [`DIR_TYPE_DIRECTORY`].
    pub fn lookup(
        &mut self,
        dev: &mut dyn BlockDevice,
        dir: u32,
        name: &str,
    ) -> Result<Option<(u32, u8)>> {
        let inode = self.read_inode(dev, dir)?;
        self.find_entry(dev, &inode, name)
    }

    /// Длина файла по номеру inode.
    ///
    /// Нужна тому, кто кладёт файл в готовый образ и хочет знать, тот ли файл
    /// там уже лежит. Одного имени для этого мало: имя переживает смену
    /// содержимого, и «уже положили» тогда означало бы «лежит что-то с таким
    /// же именем» — а стенд после этого ждал бы от гостя число, посчитанное по
    /// другому файлу.
    pub fn size_of(&mut self, dev: &mut dyn BlockDevice, number: u32) -> Result<u64> {
        Ok(self.read_inode(dev, number)?.size)
    }

    /// Создать каталог по пути вида `etc` или `home/roman`, создавая
    /// недостающие звенья.
    pub fn create_dir_path(
        &mut self,
        dev: &mut dyn BlockDevice,
        path: &str,
        mode: u16,
        uid: u32,
        gid: u32,
    ) -> Result<u32> {
        let mut dir = ROOT_INODE;
        for component in path.split('/').filter(|part| !part.is_empty()) {
            dir = self.ensure_dir(dev, dir, component, mode, uid, gid)?;
        }
        Ok(dir)
    }

    /// Найти подкаталог или создать его.
    pub fn ensure_dir(
        &mut self,
        dev: &mut dyn BlockDevice,
        parent: u32,
        name: &str,
        mode: u16,
        uid: u32,
        gid: u32,
    ) -> Result<u32> {
        check_name(name)?;
        if let Some((number, kind)) = self.lookup(dev, parent, name)? {
            if kind != DIR_TYPE_DIRECTORY {
                return Err(Error::NotADirectory);
            }
            return Ok(number);
        }
        self.mkdir(dev, parent, name, mode, uid, gid)
    }

    /// Создать подкаталог. Отказывает, если имя занято.
    pub fn mkdir(
        &mut self,
        dev: &mut dyn BlockDevice,
        parent: u32,
        name: &str,
        mode: u16,
        uid: u32,
        gid: u32,
    ) -> Result<u32> {
        check_name(name)?;
        if self.lookup(dev, parent, name)?.is_some() {
            return Err(Error::Exists);
        }

        let number = self.alloc_inode(dev)?;
        let block = self.alloc_block(dev, true)?;
        self.init_directory_block(dev, block, number, parent)?;

        let mut inode = InodeData::new(MODE_DIRECTORY | (mode & 0o7777), uid, gid, self.time);
        inode.size = u64::from(self.geometry.block_size.bytes());
        // Две ссылки: запись «.» внутри самого каталога и запись о нём в
        // родителе. Каждый вложенный каталог добавит третью — свою «..».
        inode.links = 2;
        inode.blocks[0] = block;
        inode.sectors = self.geometry.sectors_per_block();
        self.write_inode(dev, number, &inode)?;

        self.add_entry(dev, parent, name, number, DIR_TYPE_DIRECTORY)?;
        // Каждый подкаталог добавляет родителю ссылку — свою запись «..».
        // Забыть это значит получить том, который `e2fsck` чинит при первом же
        // запуске.
        self.bump_links(dev, parent, 1)?;

        let (group, _) = self.geometry.locate_inode(number)?;
        self.used_dirs_in_group[group as usize] += 1;
        Ok(number)
    }

    /// Удалить пустой каталог.
    ///
    /// Непустой не удаляется, и рекурсивного удаления здесь нет намеренно:
    /// обход дерева с освобождением — это то место, где ошибка стирает не то,
    /// что просили, и делать её вне поля зрения вызывающего не стоит.
    pub fn rmdir(&mut self, dev: &mut dyn BlockDevice, parent: u32, name: &str) -> Result<()> {
        check_name(name)?;
        let Some((number, kind)) = self.lookup(dev, parent, name)? else {
            return Err(Error::NotFound);
        };
        if kind != DIR_TYPE_DIRECTORY {
            return Err(Error::NotADirectory);
        }
        if !self.directory_is_empty(dev, number)? {
            return Err(Error::NotEmpty);
        }

        self.remove_entry(dev, parent, name)?;
        // Ссылка «..» удаляемого каталога исчезает вместе с ним.
        self.bump_links(dev, parent, -1)?;

        self.truncate(dev, number, 0)?;
        self.free_inode(dev, number, true)?;
        Ok(())
    }

    /// Переименовать: то же содержимое под другим именем.
    ///
    /// Содержимое при этом не читается и не копируется вовсе — переезжает
    /// **запись каталога**. Разница видна на файле в гигабайт, и она же
    /// объясняет, почему переименование не бывает наполовину выполненным: inode
    /// один и тот же до и после.
    ///
    /// # Порядок двух действий
    ///
    /// Сначала появляется новое имя, потом исчезает старое. Обратный порядок
    /// оставил бы после сбоя питания inode без единого имени — потерянный файл,
    /// который найдёт только `fsck`. При этом же порядке худшее, что бывает, —
    /// файл, видимый под двумя именами: обе записи целы, обе ведут на живой
    /// inode, и проверка тома чинит это, поправив счётчик ссылок.
    ///
    /// # Чего он не делает
    ///
    /// Не перезаписывает занятое имя: `rename` в POSIX молча заменяет приёмник,
    /// и это ровно то место, где программа теряет файл, о котором не знала.
    /// Здесь это отказ [`Error::Exists`], и решать, удалять ли, обязан тот, кто
    /// просил.
    ///
    /// Не переносит **каталог** в другого родителя: внутри каталога лежит «..»,
    /// и оставить его указывающим на прежнего родителя значило бы испортить
    /// дерево, а поправить — переписать заодно счётчики ссылок обоих каталогов.
    /// Переименование каталога на месте разрешено: там родитель не меняется.
    pub fn rename(
        &mut self,
        dev: &mut dyn BlockDevice,
        old_parent: u32,
        old_name: &str,
        new_parent: u32,
        new_name: &str,
    ) -> Result<()> {
        check_name(old_name)?;
        check_name(new_name)?;

        let Some((number, kind)) = self.lookup(dev, old_parent, old_name)? else {
            return Err(Error::NotFound);
        };
        if self.lookup(dev, new_parent, new_name)?.is_some() {
            return Err(Error::Exists);
        }
        // Каталог в другого родителя (фаза 74: .NET создаёт свои каталоги
        // `mkdtemp` + `rename` в соседний каталог). Нельзя только внутрь себя
        // самого: дерево стало бы петлёй, оторванной от корня.
        let moves_directory = kind == DIR_TYPE_DIRECTORY && old_parent != new_parent;
        if moves_directory && self.is_within(dev, new_parent, number)? {
            return Err(Error::Unsupported);
        }
        // Переименование в себя же — не работа, но и не ошибка: спрашивающий
        // получил ровно то, чего просил.
        if old_parent == new_parent && old_name == new_name {
            return Ok(());
        }

        self.mark_dirty(dev)?;
        self.add_entry(dev, new_parent, new_name, number, kind)?;
        self.remove_entry(dev, old_parent, old_name)?;
        // Счётчик ссылок самого inode не трогается: имя переехало, а не
        // удвоилось. У переехавшего каталога «..» теперь ведёт к новому
        // родителю, и ссылка этой «..» переходит от старого к новому.
        if moves_directory {
            self.set_dotdot(dev, number, new_parent)?;
            self.bump_links(dev, new_parent, 1)?;
            self.bump_links(dev, old_parent, -1)?;
        }
        Ok(())
    }

    /// Жёсткая ссылка (14.12): ещё одно имя `name` в каталоге `parent` для
    /// файла `number`, счётчик ссылок inode +1. Каталогу второе имя не
    /// положено ([`Error::IsADirectory`]); занятое имя — [`Error::Exists`].
    /// Последнее имя уносит файл в [`Editor::unlink`], как и раньше.
    pub fn link(&mut self, dev: &mut dyn BlockDevice, number: u32, parent: u32, name: &str) -> Result<()> {
        /// `EXT2_LINK_MAX` Linux.
        const LINK_MAX: u16 = 32000;
        check_name(name)?;
        let inode = self.read_inode(dev, number)?;
        if inode.mode & 0xF000 == MODE_DIRECTORY {
            return Err(Error::IsADirectory);
        }
        if inode.links == 0 {
            return Err(Error::NotFound);
        }
        if inode.links >= LINK_MAX {
            return Err(Error::NoSpace);
        }
        if self.lookup(dev, parent, name)?.is_some() {
            return Err(Error::Exists);
        }
        self.mark_dirty(dev)?;
        self.add_entry(dev, parent, name, number, DIR_TYPE_REGULAR)?;
        self.bump_links(dev, number, 1)
    }

    /// Лежит ли каталог `dir` внутри `ancestor` (или это он сам) — по цепочке
    /// «..» до корня.
    fn is_within(&mut self, dev: &mut dyn BlockDevice, mut dir: u32, ancestor: u32) -> Result<bool> {
        // Глубже не бывает: цепочка длиннее — испорченный том с петлёй.
        for _ in 0..4096 {
            if dir == ancestor {
                return Ok(true);
            }
            if dir == ROOT_INODE {
                return Ok(false);
            }
            match self.lookup(dev, dir, "..")? {
                Some((parent, _)) if parent != dir => dir = parent,
                _ => return Ok(false),
            }
        }
        Err(Error::Corrupt)
    }

    /// Переписать запись «..» каталога `dir` на `parent`.
    fn set_dotdot(&mut self, dev: &mut dyn BlockDevice, dir: u32, parent: u32) -> Result<()> {
        let inode = self.read_inode(dev, dir)?;
        let block = self.directory_block(dev, &inode, 0)?;
        if block == 0 {
            return Err(Error::Corrupt);
        }
        let mut buf = self.read_block(dev, block)?;
        let mut at = 0usize;
        while at + 8 <= buf.len() {
            let rec_len = u16_at(&buf, at + 4) as usize;
            if rec_len < 8 || at + rec_len > buf.len() {
                return Err(Error::Corrupt);
            }
            let name_len = buf[at + 6] as usize;
            if u32_at(&buf, at) != 0 && name_len == 2 && buf.get(at + 8..at + 10) == Some(b"..") {
                put_u32(&mut buf, at, parent);
                return self.write_block(dev, block, &buf);
            }
            at += rec_len;
        }
        Err(Error::Corrupt)
    }

    /// Есть ли в каталоге что-нибудь, кроме «.» и «..».
    fn directory_is_empty(&mut self, dev: &mut dyn BlockDevice, dir: u32) -> Result<bool> {
        let inode = self.read_inode(dev, dir)?;
        let block_bytes = self.geometry.block_size.bytes() as usize;
        let blocks = (inode.size as usize).div_ceil(block_bytes);
        for index in 0..blocks {
            let block = self.directory_block(dev, &inode, index)?;
            if block == 0 {
                continue;
            }
            let buf = self.read_block(dev, block)?;
            let mut at = 0usize;
            while at + 8 <= buf.len() {
                let entry = u32_at(&buf, at);
                let rec_len = u16_at(&buf, at + 4) as usize;
                if rec_len < 8 || at + rec_len > buf.len() {
                    return Err(Error::Corrupt);
                }
                let name_len = buf[at + 6] as usize;
                let name = &buf[at + 8..(at + 8 + name_len).min(buf.len())];
                if entry != 0 && name != b"." && name != b".." {
                    return Ok(false);
                }
                at += rec_len;
            }
        }
        Ok(true)
    }

    // --- файлы -------------------------------------------------------------

    /// Создать пустой файл в каталоге `parent`.
    pub fn create(
        &mut self,
        dev: &mut dyn BlockDevice,
        parent: u32,
        name: &str,
        mode: u16,
        uid: u32,
        gid: u32,
    ) -> Result<u32> {
        check_name(name)?;
        if self.lookup(dev, parent, name)?.is_some() {
            return Err(Error::Exists);
        }

        let number = self.alloc_inode(dev)?;
        let mut inode = InodeData::new(MODE_REGULAR | (mode & 0o7777), uid, gid, self.time);
        inode.links = 1;
        self.write_inode(dev, number, &inode)?;
        self.add_entry(dev, parent, name, number, DIR_TYPE_REGULAR)?;
        Ok(number)
    }

    /// Создать файл с содержимым — то, чем пользуется установщик.
    pub fn create_file(
        &mut self,
        dev: &mut dyn BlockDevice,
        parent: u32,
        name: &str,
        data: &[u8],
        mode: u16,
        uid: u32,
        gid: u32,
    ) -> Result<u32> {
        let number = self.create(dev, parent, name, mode, uid, gid)?;
        if !data.is_empty() {
            self.write_at(dev, number, 0, data)?;
        }
        Ok(number)
    }

    /// Записать файл по пути вида `etc/passwd`, создавая каталоги пути.
    pub fn write_file_path(
        &mut self,
        dev: &mut dyn BlockDevice,
        path: &str,
        data: &[u8],
        mode: u16,
        uid: u32,
        gid: u32,
    ) -> Result<u32> {
        let (parent, name) = match path.rsplit_once('/') {
            // Промежуточным каталогам права даются исполняемыми: каталог без
            // бита `x` невозможно пройти насквозь, и файл внутри него стал бы
            // недоступен.
            Some((parent, name)) => (self.create_dir_path(dev, parent, 0o755, uid, gid)?, name),
            None => (ROOT_INODE, path),
        };
        self.create_file(dev, parent, name, data, mode, uid, gid)
    }

    /// Записать данные в файл по смещению, выделяя блоки по мере надобности.
    ///
    /// Смещение за концом файла допустимо: промежуток остаётся дырой, то есть
    /// невыделенными блоками, которые читаются нулями. Так же ведёт себя любая
    /// файловая система Unix, и подделывать нули записью на диск значило бы
    /// тратить место на то, чего не писали.
    pub fn write_at(
        &mut self,
        dev: &mut dyn BlockDevice,
        number: u32,
        offset: u64,
        data: &[u8],
    ) -> Result<usize> {
        if data.is_empty() {
            return Ok(0);
        }
        let mut inode = self.read_inode(dev, number)?;
        if inode.mode & 0xF000 != MODE_REGULAR {
            return Err(Error::NotADirectory);
        }

        self.batching = true;
        let written = self.write_blocks(dev, &mut inode, offset, data);
        // Пакет закрывается и при ошибке: что успело выделиться, уходит на диск
        // в том же порядке, а указатели на блоки, которых нет на карте, не
        // появятся.
        let closed = self.end_batch(dev, data);
        self.batching = false;
        let done = written?;
        closed?;

        let end = offset + data.len() as u64;
        if end > inode.size {
            inode.size = end;
        }
        inode.time = self.time;
        inode.mtime = self.time;
        self.write_inode(dev, number, &inode)?;
        Ok(done)
    }

    /// Блоки одного [`Editor::write_at`]: внутри пакета, см. [`Editor::batching`].
    fn write_blocks(
        &mut self,
        dev: &mut dyn BlockDevice,
        inode: &mut InodeData,
        offset: u64,
        data: &[u8],
    ) -> Result<usize> {
        let block_bytes = self.geometry.block_size.bytes() as usize;
        let mut done = 0usize;
        while done < data.len() {
            let position = offset + done as u64;
            let index = (position / block_bytes as u64) as usize;
            let within = (position % block_bytes as u64) as usize;
            let take = (block_bytes - within).min(data.len() - done);

            // Блок, который сейчас будет записан **целиком**, обнулять незачем:
            // старое содержимое исчезнет через строчку. Обнуление стоит ровно
            // одной лишней записи блока на каждый выделенный, то есть удваивает
            // цену последовательной записи файла, — и ничего не даёт.
            let whole = take == block_bytes;
            let block = self.block_for_write(dev, inode, index, !whole)?;
            if whole {
                self.queue_block(dev, block, done, data)?;
            } else {
                // Частичный блок читается перед записью: остальное в нём —
                // либо уже записанные данные файла, либо нули свежего блока, и
                // затирать их куском буфера нельзя.
                self.flush_run(dev, data)?;
                let mut buf = self.read_block(dev, block)?;
                buf[within..within + take].copy_from_slice(&data[done..done + take]);
                self.write_block(dev, block, &buf)?;
            }
            done += take;
        }
        Ok(done)
    }

    /// Поставить целый блок данных в очередь: к прогону, если он продолжает
    /// его и на томе, и в данных, иначе — новым прогоном.
    fn queue_block(
        &mut self,
        dev: &mut dyn BlockDevice,
        block: u32,
        at: usize,
        data: &[u8],
    ) -> Result<()> {
        let block_bytes = self.geometry.block_size.bytes() as usize;
        // Не больше 64 КиБ за запись: столько драйвер всё равно отдаёт
        // устройству одним запросом.
        let limit = (64 * 1024 / block_bytes).max(1);
        if let Some((first, start, count)) = self.run {
            if block == first + count as u32 && at == start + count * block_bytes && count < limit {
                self.run = Some((first, start, count + 1));
                return Ok(());
            }
            self.flush_run(dev, data)?;
        }
        self.run = Some((block, at, 1));
        Ok(())
    }

    /// Записать накопленный прогон одной записью.
    fn flush_run(&mut self, dev: &mut dyn BlockDevice, data: &[u8]) -> Result<()> {
        let Some((first, start, count)) = self.run.take() else {
            return Ok(());
        };
        let block_bytes = self.geometry.block_size.bytes() as usize;
        if first + count as u32 > self.geometry.blocks {
            return Err(Error::Corrupt);
        }
        dev.write(self.geometry.block_lba(first), &data[start..start + count * block_bytes])?;
        Ok(())
    }

    /// Взведённые биты карты — на диск. Зовётся перед каждой записью, несущей
    /// указатель (таблица, inode), — см. [`Editor::batching`].
    fn commit_bitmap(&mut self, dev: &mut dyn BlockDevice) -> Result<()> {
        if !self.bitmap_dirty {
            return Ok(());
        }
        if let Some((bitmap, buf)) = &self.bitmap_cache {
            self.write_block(dev, *bitmap, buf)?;
        }
        self.bitmap_dirty = false;
        Ok(())
    }

    /// Изменённую таблицу косвенности — на диск, после карты.
    fn flush_table(&mut self, dev: &mut dyn BlockDevice) -> Result<()> {
        if !matches!(self.table_cache, Some((_, _, true))) {
            return Ok(());
        }
        self.commit_bitmap(dev)?;
        if let Some((table, buf, _)) = self.table_cache.take() {
            let written = self.write_block(dev, table, &buf);
            // Не записалась — остаётся изменённой: следующая попытка повторит.
            self.table_cache = Some((table, buf, written.is_err()));
            written?;
        }
        Ok(())
    }

    /// Закрыть пакет: данные, карта, таблица — в этом порядке.
    fn end_batch(&mut self, dev: &mut dyn BlockDevice, data: &[u8]) -> Result<()> {
        let run = self.flush_run(dev, data);
        let bitmap = self.commit_bitmap(dev);
        let table = self.flush_table(dev);
        // Кэш таблицы живёт только внутри пакета: вне его таблицы правят
        // другие пути, и устаревшая копия здесь была бы вторым мнением.
        self.table_cache = None;
        run.and(bitmap).and(table)
    }

    /// Усечь или продлить файл.
    ///
    /// Продление не выделяет блоков: файл получает дыру, и она займёт место
    /// только тогда, когда в неё что-нибудь запишут.
    pub fn truncate(&mut self, dev: &mut dyn BlockDevice, number: u32, size: u64) -> Result<()> {
        let mut inode = self.read_inode(dev, number)?;
        let block_bytes = self.geometry.block_size.bytes() as u64;

        if size < inode.size {
            let keep = size.div_ceil(block_bytes) as usize;
            // По таблицам целиком, с картой в кэше (фаза 71h): прежний путь —
            // запись карты и таблицы на каждый блок — удалял файл в 200 МБ
            // дольше пяти минут.
            self.batching = true;
            let shrunk = self.shrink(dev, &mut inode, keep);
            let committed = self.commit_bitmap(dev);
            self.batching = false;
            shrunk?;
            committed?;
            // Хвост последнего блока обнуляется: если файл потом снова
            // вырастет, там иначе проступит прежнее содержимое — то самое,
            // которое усечением и убирали.
            let tail = (size % block_bytes) as usize;
            if tail != 0 {
                if let Some(block) = self.block_of(dev, &inode, keep - 1)? {
                    let mut buf = self.read_block(dev, block)?;
                    buf[tail..].fill(0);
                    self.write_block(dev, block, &buf)?;
                }
            }
        }

        inode.size = size;
        inode.time = self.time;
        inode.mtime = self.time;
        self.write_inode(dev, number, &inode)
    }

    /// Сменить права inode (младшие 12 бит `mode`); вид файла остаётся.
    pub fn set_mode(&mut self, dev: &mut dyn BlockDevice, number: u32, mode: u16) -> Result<()> {
        let mut inode = self.read_inode(dev, number)?;
        inode.mode = (inode.mode & !0o7777) | (mode & 0o7777);
        // Status change only: `chmod` is not a content change, and «Только
        // чтение» in «Свойствах» must not move the file's date (24.11).
        inode.time = self.time;
        self.write_inode(dev, number, &inode)
    }

    /// Сменить владельца и группу inode (23.12, `chown`: файлы удалённой
    /// учётной записи переходят администратору). Права не меняются.
    pub fn set_owner(&mut self, dev: &mut dyn BlockDevice, number: u32, uid: u32, gid: u32) -> Result<()> {
        let mut inode = self.read_inode(dev, number)?;
        inode.uid = uid;
        inode.gid = gid;
        inode.time = self.time;
        self.write_inode(dev, number, &inode)
    }

    /// Set the access and/or modification time of an inode (`utimensat`,
    /// 24.11); `None` keeps the value. The status-change time becomes «now».
    pub fn set_times(
        &mut self,
        dev: &mut dyn BlockDevice,
        number: u32,
        atime: Option<u32>,
        mtime: Option<u32>,
    ) -> Result<()> {
        let mut inode = self.read_inode(dev, number)?;
        if let Some(atime) = atime {
            inode.atime = atime;
        }
        if let Some(mtime) = mtime {
            inode.mtime = mtime;
        }
        inode.time = self.time;
        self.write_inode(dev, number, &inode)
    }

    /// Удалить файл из каталога.
    ///
    /// Каталог этим не удаляется — для него есть [`Editor::rmdir`], и разница
    /// не в удобстве: у каталога есть содержимое, о судьбе которого вызывающий
    /// должен знать.
    pub fn unlink(&mut self, dev: &mut dyn BlockDevice, parent: u32, name: &str) -> Result<()> {
        check_name(name)?;
        let Some((number, kind)) = self.lookup(dev, parent, name)? else {
            return Err(Error::NotFound);
        };
        if kind == DIR_TYPE_DIRECTORY {
            return Err(Error::IsADirectory);
        }

        self.remove_entry(dev, parent, name)?;

        let mut inode = self.read_inode(dev, number)?;
        inode.links = inode.links.saturating_sub(1);
        if inode.links > 0 {
            // Жёстких ссылок этот крейт не создаёт, но формат их допускает, и
            // освободить inode, на который ссылается чужая запись, значило бы
            // отдать чужой файл под перезапись.
            self.write_inode(dev, number, &inode)?;
            return Ok(());
        }

        self.truncate(dev, number, 0)?;
        self.free_inode(dev, number, false)
    }

    // --- состояние тома ----------------------------------------------------

    /// Пометить том используемым — до того, как что-нибудь на нём изменится.
    ///
    /// Дёшево, когда том уже помечен: признак хранится в памяти, и повторный
    /// вызов не трогает диск вовсе. Поэтому его можно ставить перед каждой
    /// правкой, не думая о цене.
    pub fn mark_dirty(&mut self, dev: &mut dyn BlockDevice) -> Result<()> {
        if !self.clean_on_disk {
            return Ok(());
        }
        self.write_state(dev, STATE_MOUNTED)?;
        self.clean_on_disk = false;
        Ok(())
    }

    /// Пометить том закрытым чисто.
    ///
    /// Вызывать **после** [`Editor::flush`] и только тогда, когда всё
    /// записанное действительно на носителе: этот признак — обещание
    /// следующей загрузке, что счётчикам можно верить.
    pub fn mark_clean(&mut self, dev: &mut dyn BlockDevice) -> Result<()> {
        if self.clean_on_disk {
            return Ok(());
        }
        self.write_state(dev, STATE_CLEAN)?;
        self.clean_on_disk = true;
        Ok(())
    }

    /// Записать `s_state` в **основной** суперблок.
    ///
    /// Резервные копии не трогаются намеренно. Их читают только тогда, когда
    /// основной суперблок уничтожен, и в этом случае состояние тома — далеко
    /// не первый вопрос; зато записывать их пришлось бы при каждом
    /// монтировании, по одной записи блока на группу.
    fn write_state(&mut self, dev: &mut dyn BlockDevice, state: u16) -> Result<()> {
        let geometry = self.geometry;
        let block = geometry.group_first_block(0);
        let within = if geometry.block_size == BlockSize::B1024 {
            0
        } else {
            SUPERBLOCK_OFFSET as usize
        };
        let mut buf = self.read_block(dev, block)?;
        put_u16(&mut buf, within + SUPERBLOCK_STATE, state);
        self.write_block(dev, block, &buf)?;
        // Признак обязан дойти до пластин, а не остаться в кеше записи диска:
        // весь его смысл в том, чтобы пережить пропажу питания.
        dev.flush()?;
        Ok(())
    }

    // --- сброс на диск -----------------------------------------------------

    /// Записать счётчики в **основной** суперблок и его дескрипторы групп.
    ///
    /// Обязателен после правок: до него на диске лежат счётчики от предыдущего
    /// сброса, и `e2fsck` объявит том требующим починки — данные при этом
    /// целы, но система, которую надо чинить после каждой записи файла, никуда
    /// не годится.
    ///
    /// Суперблок **правится**, а не собирается заново: метка, UUID, счётчик
    /// монтирований и всё прочее принадлежат тому, а не редактору, и
    /// пересобирать их из того, что редактор о томе знает, значило бы потерять
    /// остальное.
    ///
    /// # Почему резервные копии здесь не трогаются
    ///
    /// Потому что их цена — не абстрактная. Копий суперблока у гигабайтного
    /// тома девять, и у каждой своя копия таблицы дескрипторов; на блоке в
    /// килобайт это полсотни блочных операций **на каждый вызов `write`**.
    /// Измерено на живой системе: та же половина мегабайта по сети уходила
    /// «в никуда» со скоростью 412 КиБ/с и в файл — со скоростью 73 КиБ/с,
    /// и разница почти вся здесь. Семидесятисемимегабайтное обновление
    /// качалось из-за этого двадцать семь минут.
    ///
    /// Резервная копия существует ровно для одного случая: основной суперблок
    /// не читается, и человек говорит `e2fsck -b 8193`. Счётчики в ней при
    /// этом всё равно проверяются и чинятся — их устарелость не то, ради чего
    /// копия заводится. Держать их посекундно в согласии с основным — это
    /// платить постоянную цену за случай, в котором платить всё равно
    /// придётся другим.
    ///
    /// Полный сброс, со всеми копиями, делает [`Editor::flush_everywhere`], и
    /// он вызывается там, где том закрывают: при `sync`, при размонтировании и
    /// при сборке образа.
    pub fn flush(&mut self, dev: &mut dyn BlockDevice) -> Result<()> {
        self.write_counters(dev, false)
    }

    /// То же самое, но и во все резервные копии суперблока.
    pub fn flush_everywhere(&mut self, dev: &mut dyn BlockDevice) -> Result<()> {
        self.write_counters(dev, true)
    }

    fn write_counters(&mut self, dev: &mut dyn BlockDevice, backups: bool) -> Result<()> {
        let geometry = self.geometry;
        let block_bytes = geometry.block_size.bytes() as usize;
        let free_blocks: u32 = self.free_blocks_in_group.iter().sum();
        let free_inodes: u32 = self.free_inodes_in_group.iter().sum();

        let mut descriptors = try_zeroed(geometry.groups as usize * GROUP_DESC_SIZE)?;
        for group in 0..geometry.groups {
            let at = group as usize * GROUP_DESC_SIZE;
            put_u32(&mut descriptors, at, geometry.block_bitmap_block(group));
            put_u32(&mut descriptors, at + 4, geometry.inode_bitmap_block(group));
            put_u32(&mut descriptors, at + 8, geometry.inode_table_block(group));
            put_u16(&mut descriptors, at + 12, self.free_blocks_in_group[group as usize] as u16);
            put_u16(&mut descriptors, at + 14, self.free_inodes_in_group[group as usize] as u16);
            put_u16(&mut descriptors, at + 16, self.used_dirs_in_group[group as usize]);
        }

        for group in 0..geometry.groups {
            if !geometry.group_has_super(group) {
                continue;
            }
            if group != 0 && !backups {
                break;
            }
            let block = geometry.group_first_block(group);
            // Смещение суперблока внутри блока ненулевое ровно в одном случае:
            // у нулевой группы при блоке крупнее килобайта, потому что первый
            // килобайт тома отдан под загрузочный сектор.
            let within = if group == 0 && geometry.block_size != BlockSize::B1024 {
                SUPERBLOCK_OFFSET as usize
            } else {
                0
            };
            let mut buf = self.read_block(dev, block)?;
            put_u32(&mut buf, within + 12, free_blocks);
            put_u32(&mut buf, within + 16, free_inodes);
            put_u32(&mut buf, within + 48, self.time);
            self.write_block(dev, block, &buf)?;

            let table_start = block + 1;
            for (index, chunk) in descriptors.chunks(block_bytes).enumerate() {
                let mut buf = try_zeroed(block_bytes)?;
                buf[..chunk.len()].copy_from_slice(chunk);
                self.write_block(dev, table_start + index as u32, &buf)?;
            }
        }
        // Барьер записи ставится **только** при полном сбросе, то есть при
        // закрытии тома. Ставить его после каждой правки файла означало бы
        // требовать от носителя настоящей фиксации на диске десятки тысяч раз
        // за одну загрузку файла — а обещать этим нечего: журнала у ext2 нет,
        // и после пропажи питания том всё равно проверяется `fsck`, потому что
        // признак «используется» стоит с монтирования.
        if backups {
            dev.flush()?;
        }
        Ok(())
    }

    /// Прочитать счётчики групп с диска.
    fn load_group_descriptors(&mut self, dev: &mut dyn BlockDevice) -> Result<()> {
        let geometry = self.geometry;
        let block_bytes = geometry.block_size.bytes() as usize;
        let table_start = geometry.group_first_block(0) + 1;
        let bytes = geometry.groups as usize * GROUP_DESC_SIZE;

        let mut table = try_zeroed(bytes.next_multiple_of(block_bytes))?;
        for index in 0..(table.len() / block_bytes) {
            let buf = self.read_block(dev, table_start + index as u32)?;
            let at = index * block_bytes;
            table[at..at + block_bytes].copy_from_slice(&buf);
        }

        for group in 0..geometry.groups {
            let at = group as usize * GROUP_DESC_SIZE;
            self.free_blocks_in_group[group as usize] = u32::from(u16_at(&table, at + 12));
            self.free_inodes_in_group[group as usize] = u32::from(u16_at(&table, at + 14));
            self.used_dirs_in_group[group as usize] = u16_at(&table, at + 16);
        }
        Ok(())
    }

    // --- выделение ---------------------------------------------------------

    /// Занять свободный блок.
    ///
    /// Битовая карта пишется на каждом выделении, кроме пакета записи файла
    /// ([`Editor::batching`]): там взведённые биты уходят одной записью, но
    /// раньше любого указателя на эти блоки — см. заголовок модуля.
    fn alloc_block(&mut self, dev: &mut dyn BlockDevice, zero: bool) -> Result<u32> {
        let geometry = self.geometry;
        // Два прохода: от подсказки до конца тома и от начала до подсказки.
        // Второй нужен после удалений — освободившиеся блоки лежат позади, и
        // без него том «кончался» бы, имея половину свободного места.
        let start = self.block_hint.max(geometry.first_data_block);
        for block in (start..geometry.blocks).chain(geometry.first_data_block..start) {
            let (group, index) = self.locate_block(block);
            if self.take_bit(dev, geometry.block_bitmap_block(group), index)? {
                // A volume the kernel wrote may carry a group count of zero
                // with free bits (14.12, fpk-update): the bit decides.
                self.free_blocks_in_group[group as usize] = self.free_blocks_in_group[group as usize].saturating_sub(1);
                self.block_hint = block + 1;
                if zero {
                    self.zero_block(dev, block)?;
                }
                return Ok(block);
            }
        }
        Err(Error::NoSpace)
    }

    fn free_block(&mut self, dev: &mut dyn BlockDevice, block: u32) -> Result<()> {
        if block < self.geometry.first_data_block || block >= self.geometry.blocks {
            return Err(Error::Corrupt);
        }
        let (group, index) = self.locate_block(block);
        if self.clear_bit(dev, self.geometry.block_bitmap_block(group), index)? {
            self.free_blocks_in_group[group as usize] += 1;
        }
        // Подсказка отводится назад: следующий файл займёт то, что только что
        // освободилось, вместо того чтобы уходить в конец тома.
        self.block_hint = self.block_hint.min(block);
        Ok(())
    }

    fn alloc_inode(&mut self, dev: &mut dyn BlockDevice) -> Result<u32> {
        let total = self.geometry.inodes();
        let start = self.inode_hint.max(FIRST_INODE);
        for number in (start..=total).chain(FIRST_INODE..start) {
            let (group, index) = self.geometry.locate_inode(number)?;
            if self.take_bit(dev, self.geometry.inode_bitmap_block(group), index)? {
                // A volume the kernel wrote may carry a group count of zero
                // with free bits (14.12, fpk-update): the bit decides.
                self.free_inodes_in_group[group as usize] = self.free_inodes_in_group[group as usize].saturating_sub(1);
                self.inode_hint = number + 1;
                return Ok(number);
            }
        }
        Err(Error::NoInodes)
    }

    fn free_inode(&mut self, dev: &mut dyn BlockDevice, number: u32, is_dir: bool) -> Result<()> {
        let (group, index) = self.geometry.locate_inode(number)?;
        if self.clear_bit(dev, self.geometry.inode_bitmap_block(group), index)? {
            self.free_inodes_in_group[group as usize] += 1;
            if is_dir {
                self.used_dirs_in_group[group as usize] =
                    self.used_dirs_in_group[group as usize].saturating_sub(1);
            }
        }
        self.inode_hint = self.inode_hint.min(number);

        // Освобождённый inode обнуляется, кроме времени удаления: `e2fsck`
        // сверяет `dtime` с битовой картой и жалуется на «deleted inode
        // referenced» либо на нулевое `dtime` у свободного inode.
        let mut inode = InodeData::new(0, 0, 0, self.time);
        inode.deleted = self.time;
        self.write_inode(dev, number, &inode)
    }

    /// Группа и номер бита внутри неё для блока тома.
    const fn locate_block(&self, block: u32) -> (u32, u32) {
        let relative = block - self.geometry.first_data_block;
        (
            relative / self.geometry.blocks_per_group,
            relative % self.geometry.blocks_per_group,
        )
    }

    /// Занять бит. `false` — он уже был занят.
    fn take_bit(&mut self, dev: &mut dyn BlockDevice, bitmap: u32, index: u32) -> Result<bool> {
        // Другая карта — значит, взведённое в этой уходит на диск сейчас: кэш
        // один, и держать в нём можно только одну.
        if self.bitmap_dirty && !matches!(self.bitmap_cache, Some((cached, _)) if cached == bitmap) {
            self.commit_bitmap(dev)?;
        }
        let mut buf = self.read_bitmap(dev, bitmap)?;
        let at = (index / 8) as usize;
        let mask = 1u8 << (index % 8);
        if buf[at] & mask != 0 {
            self.bitmap_cache = Some((bitmap, buf));
            return Ok(false);
        }
        buf[at] |= mask;
        if self.batching {
            self.bitmap_dirty = true;
        } else {
            self.write_block(dev, bitmap, &buf)?;
        }
        self.bitmap_cache = Some((bitmap, buf));
        Ok(true)
    }

    /// Битовая карта: из кэша, если это она же, иначе с диска.
    fn read_bitmap(&mut self, dev: &mut dyn BlockDevice, bitmap: u32) -> Result<Vec<u8>> {
        if let Some((cached, buf)) = &self.bitmap_cache {
            if *cached == bitmap {
                return crate::write::try_clone(buf);
            }
        }
        self.read_block(dev, bitmap)
    }

    /// Освободить бит. `false` — он уже был свободен, и счётчик трогать нельзя.
    fn clear_bit(&mut self, dev: &mut dyn BlockDevice, bitmap: u32, index: u32) -> Result<bool> {
        // Внутри пакета (усечение, фаза 71h) — как у `take_bit`: биты копятся
        // в кэше и уходят на диск при смене карты или в конце. Указатели на
        // освобождаемые блоки к этому времени уже стёрты на диске, так что
        // пропажа питания оставит самое большее занятые, но ничьи блоки.
        if self.batching && self.bitmap_dirty && !matches!(self.bitmap_cache, Some((cached, _)) if cached == bitmap) {
            self.commit_bitmap(dev)?;
        }
        if !self.batching {
            self.commit_bitmap(dev)?;
        }
        let mut buf = self.read_bitmap(dev, bitmap)?;
        let at = (index / 8) as usize;
        let mask = 1u8 << (index % 8);
        if buf[at] & mask == 0 {
            self.bitmap_cache = Some((bitmap, buf));
            return Ok(false);
        }
        buf[at] &= !mask;
        if self.batching {
            self.bitmap_dirty = true;
        } else {
            self.write_block(dev, bitmap, &buf)?;
        }
        self.bitmap_cache = Some((bitmap, buf));
        Ok(true)
    }

    /// Освободить хвост таблицы косвенности с места `from` (фаза 71h): таблица
    /// читается и пишется один раз, а не по разу на блок, — и пишется **до**
    /// того, как блоки уйдут на карту. Возвращает, опустела ли таблица и
    /// сколько блоков освобождено.
    fn free_table_tail(&mut self, dev: &mut dyn BlockDevice, table: u32, from: usize) -> Result<(bool, u32)> {
        let mut buf = self.read_block(dev, table)?;
        let pointers = buf.len() / 4;
        let mut freed: Vec<u32> = Vec::new();
        for slot in from..pointers {
            let block = u32_at(&buf, slot * 4);
            if block != 0 {
                freed.try_reserve(1).map_err(|_| Error::NoSpace)?;
                freed.push(block);
                put_u32(&mut buf, slot * 4, 0);
            }
        }
        let empty = buf.chunks(4).all(|word| word == [0, 0, 0, 0]);
        // Пишется и опустевшая: пока на неё указывает внешняя таблица, на
        // диске она не должна называть блоки, уже свободные по карте.
        if !freed.is_empty() {
            self.write_block(dev, table, &buf)?;
        }
        for block in &freed {
            self.free_block(dev, *block)?;
        }
        Ok((empty, freed.len() as u32))
    }

    /// Усечь блоки файла до `keep` первых — по таблицам целиком (фаза 71h).
    fn shrink(&mut self, dev: &mut dyn BlockDevice, inode: &mut InodeData, keep: usize) -> Result<()> {
        let pointers = self.geometry.block_size.pointers_per_block() as usize;
        let per_block = self.geometry.sectors_per_block();
        let single_limit = DIRECT_BLOCKS + pointers;
        // Двойная косвенность: листья, потом внешняя таблица.
        let outer = inode.blocks[DOUBLE_INDIRECT_INDEX];
        if outer != 0 {
            let first_leaf = keep.saturating_sub(single_limit) / pointers;
            let original = self.read_block(dev, outer)?;
            let mut outer_buf = crate::write::try_clone(&original)?;
            for leaf_slot in first_leaf..pointers {
                let leaf = u32_at(&original, leaf_slot * 4);
                if leaf == 0 {
                    continue;
                }
                let start = single_limit + leaf_slot * pointers;
                let from = keep.saturating_sub(start).min(pointers);
                let (empty, freed) = self.free_table_tail(dev, leaf, from)?;
                inode.sectors = inode.sectors.saturating_sub(freed * per_block);
                if empty {
                    put_u32(&mut outer_buf, leaf_slot * 4, 0);
                }
            }
            let outer_empty = outer_buf.chunks(4).all(|word| word == [0, 0, 0, 0]);
            if outer_buf != original {
                self.write_block(dev, outer, &outer_buf)?;
            }
            // Опустевшие листья — на карту, когда на них уже никто не указывает.
            for leaf_slot in first_leaf..pointers {
                let leaf = u32_at(&original, leaf_slot * 4);
                if leaf != 0 && u32_at(&outer_buf, leaf_slot * 4) == 0 {
                    self.free_block(dev, leaf)?;
                    inode.sectors = inode.sectors.saturating_sub(per_block);
                }
            }
            if outer_empty {
                inode.blocks[DOUBLE_INDIRECT_INDEX] = 0;
                self.free_block(dev, outer)?;
                inode.sectors = inode.sectors.saturating_sub(per_block);
            }
        }
        // Одинарная косвенность.
        let single = inode.blocks[INDIRECT_INDEX];
        if single != 0 && keep < single_limit {
            let (empty, freed) = self.free_table_tail(dev, single, keep.saturating_sub(DIRECT_BLOCKS))?;
            inode.sectors = inode.sectors.saturating_sub(freed * per_block);
            if empty {
                inode.blocks[INDIRECT_INDEX] = 0;
                self.free_block(dev, single)?;
                inode.sectors = inode.sectors.saturating_sub(per_block);
            }
        }
        // Прямые указатели.
        for index in keep.min(DIRECT_BLOCKS)..DIRECT_BLOCKS {
            let block = inode.blocks[index];
            if block != 0 {
                inode.blocks[index] = 0;
                self.free_block(dev, block)?;
                inode.sectors = inode.sectors.saturating_sub(per_block);
            }
        }
        Ok(())
    }

    // --- блоки файла -------------------------------------------------------

    /// Номер `index`-го блока файла, выделяя его и таблицы косвенности.
    /// Найти или выделить блок файла под запись.
    ///
    /// `zero` относится только к **блоку данных**: таблицы косвенности
    /// обнуляются всегда и безусловно. Незанулённая таблица — это указатели,
    /// собранные из чужих данных, то есть файл, читающий чужие блоки; блок
    /// данных, который вызывающий немедленно перезапишет целиком, ничем таким
    /// не грозит.
    fn block_for_write(
        &mut self,
        dev: &mut dyn BlockDevice,
        inode: &mut InodeData,
        index: usize,
        zero: bool,
    ) -> Result<u32> {
        let pointers = self.geometry.block_size.pointers_per_block() as usize;
        let single_limit = DIRECT_BLOCKS + pointers;
        let double_limit = single_limit + pointers * pointers;

        if index < DIRECT_BLOCKS {
            if inode.blocks[index] == 0 {
                inode.blocks[index] = self.alloc_data_block(dev, inode, zero)?;
            }
            return Ok(inode.blocks[index]);
        }
        if index < single_limit {
            let table = self.ensure_table(dev, inode, INDIRECT_INDEX)?;
            return self.ensure_pointer(dev, inode, table, index - DIRECT_BLOCKS, zero);
        }
        if index < double_limit {
            let offset = index - single_limit;
            let outer = self.ensure_table(dev, inode, DOUBLE_INDIRECT_INDEX)?;
            let leaf = self.ensure_leaf(dev, inode, outer, offset / pointers)?;
            return self.ensure_pointer(dev, inode, leaf, offset % pointers, zero);
        }
        // Тройная косвенность нужна файлам больше четырёх гигабайт при блоке
        // 4 КиБ. Такого потребителя нет, а ветка, которую нечем проверить, в
        // разборе указателей опаснее честного отказа.
        Err(Error::Unsupported)
    }

    /// Выделить блок данных, учтя его в `i_blocks`.
    fn alloc_data_block(
        &mut self,
        dev: &mut dyn BlockDevice,
        inode: &mut InodeData,
        zero: bool,
    ) -> Result<u32> {
        let block = self.alloc_block(dev, zero)?;
        inode.sectors += self.geometry.sectors_per_block();
        Ok(block)
    }

    /// Таблица косвенности в самом inode: взять или создать.
    fn ensure_table(
        &mut self,
        dev: &mut dyn BlockDevice,
        inode: &mut InodeData,
        slot: usize,
    ) -> Result<u32> {
        if inode.blocks[slot] == 0 {
            // Блок косвенности тоже занимает место, и `i_blocks` обязан его
            // учитывать: `e2fsck` сверяет это поле с фактическим числом блоков.
            inode.blocks[slot] = self.alloc_data_block(dev, inode, true)?;
        }
        Ok(inode.blocks[slot])
    }

    /// Лист двойной косвенности: взять или создать.
    fn ensure_leaf(
        &mut self,
        dev: &mut dyn BlockDevice,
        inode: &mut InodeData,
        table: u32,
        slot: usize,
    ) -> Result<u32> {
        let mut buf = self.read_block(dev, table)?;
        let existing = u32_at(&buf, slot * 4);
        if existing != 0 {
            return Ok(existing);
        }
        let leaf = self.alloc_data_block(dev, inode, true)?;
        put_u32(&mut buf, slot * 4, leaf);
        // Указатель на лист — после его бита на карте.
        self.commit_bitmap(dev)?;
        self.write_block(dev, table, &buf)?;
        Ok(leaf)
    }

    /// Указатель на блок данных в таблице: взять или создать.
    fn ensure_pointer(
        &mut self,
        dev: &mut dyn BlockDevice,
        inode: &mut InodeData,
        table: u32,
        slot: usize,
        zero: bool,
    ) -> Result<u32> {
        if self.batching {
            return self.ensure_pointer_cached(dev, inode, table, slot, zero);
        }
        let mut buf = self.read_block(dev, table)?;
        let existing = u32_at(&buf, slot * 4);
        if existing != 0 {
            return Ok(existing);
        }
        let block = self.alloc_data_block(dev, inode, zero)?;
        put_u32(&mut buf, slot * 4, block);
        self.write_block(dev, table, &buf)?;
        Ok(block)
    }

    /// То же внутри пакета: таблица читается один раз и пишется в конце
    /// пакета или когда пакет переходит к другой таблице.
    fn ensure_pointer_cached(
        &mut self,
        dev: &mut dyn BlockDevice,
        inode: &mut InodeData,
        table: u32,
        slot: usize,
        zero: bool,
    ) -> Result<u32> {
        if !matches!(self.table_cache, Some((cached, _, _)) if cached == table) {
            self.flush_table(dev)?;
            let buf = self.read_block(dev, table)?;
            self.table_cache = Some((table, buf, false));
        }
        let existing = match &self.table_cache {
            Some((_, buf, _)) => u32_at(buf, slot * 4),
            None => 0,
        };
        if existing != 0 {
            return Ok(existing);
        }
        let block = self.alloc_data_block(dev, inode, zero)?;
        if let Some((_, buf, changed)) = &mut self.table_cache {
            put_u32(buf, slot * 4, block);
            *changed = true;
        }
        Ok(block)
    }

    /// Номер `index`-го блока файла без выделения. `None` — дыра.
    fn block_of(
        &mut self,
        dev: &mut dyn BlockDevice,
        inode: &InodeData,
        index: usize,
    ) -> Result<Option<u32>> {
        let pointers = self.geometry.block_size.pointers_per_block() as usize;
        let single_limit = DIRECT_BLOCKS + pointers;
        let double_limit = single_limit + pointers * pointers;

        let block = if index < DIRECT_BLOCKS {
            inode.blocks[index]
        } else if index < single_limit {
            self.pointer_at(dev, inode.blocks[INDIRECT_INDEX], index - DIRECT_BLOCKS)?
        } else if index < double_limit {
            let offset = index - single_limit;
            let leaf =
                self.pointer_at(dev, inode.blocks[DOUBLE_INDIRECT_INDEX], offset / pointers)?;
            self.pointer_at(dev, leaf, offset % pointers)?
        } else {
            return Err(Error::Unsupported);
        };
        Ok(if block == 0 { None } else { Some(block) })
    }

    fn pointer_at(&mut self, dev: &mut dyn BlockDevice, table: u32, slot: usize) -> Result<u32> {
        if table == 0 {
            return Ok(0);
        }
        let buf = self.read_block(dev, table)?;
        Ok(u32_at(&buf, slot * 4))
    }

    // --- inode -------------------------------------------------------------

    pub(crate) fn read_inode(
        &mut self,
        dev: &mut dyn BlockDevice,
        number: u32,
    ) -> Result<InodeData> {
        let (block, within) = self.inode_place(number)?;
        let buf = self.read_block(dev, block)?;
        Ok(InodeData::decode(&buf[within..within + INODE_SIZE]))
    }

    pub(crate) fn write_inode(
        &mut self,
        dev: &mut dyn BlockDevice,
        number: u32,
        inode: &InodeData,
    ) -> Result<()> {
        let (block, within) = self.inode_place(number)?;
        let mut buf = self.read_block(dev, block)?;
        inode.encode(&mut buf[within..within + INODE_SIZE]);
        self.write_block(dev, block, &buf)
    }

    /// Блок таблицы inode и смещение записи в нём.
    fn inode_place(&self, number: u32) -> Result<(u32, usize)> {
        let (group, index) = self.geometry.locate_inode(number)?;
        let block_bytes = self.geometry.block_size.bytes() as usize;
        let byte_offset = index as usize * INODE_SIZE;
        let block = self.geometry.inode_table_block(group) + (byte_offset / block_bytes) as u32;
        Ok((block, byte_offset % block_bytes))
    }

    /// Изменить счётчик ссылок каталога на `delta`.
    fn bump_links(&mut self, dev: &mut dyn BlockDevice, number: u32, delta: i32) -> Result<()> {
        let mut inode = self.read_inode(dev, number)?;
        inode.links = if delta < 0 {
            inode.links.saturating_sub(delta.unsigned_abs() as u16)
        } else {
            inode.links + delta as u16
        };
        self.write_inode(dev, number, &inode)
    }

    // --- записи каталога ---------------------------------------------------

    fn find_entry(
        &mut self,
        dev: &mut dyn BlockDevice,
        dir: &InodeData,
        name: &str,
    ) -> Result<Option<(u32, u8)>> {
        if dir.mode & 0xF000 != MODE_DIRECTORY {
            return Err(Error::NotADirectory);
        }
        let block_bytes = self.geometry.block_size.bytes() as usize;
        let blocks = (dir.size as usize).div_ceil(block_bytes);

        for index in 0..blocks {
            let block = self.directory_block(dev, dir, index)?;
            if block == 0 {
                continue;
            }
            let buf = self.read_block(dev, block)?;
            let mut at = 0usize;
            while at + 8 <= buf.len() {
                let entry = u32_at(&buf, at);
                let rec_len = u16_at(&buf, at + 4) as usize;
                if rec_len < 8 || at + rec_len > buf.len() {
                    return Err(Error::Corrupt);
                }
                let name_len = buf[at + 6] as usize;
                if entry != 0
                    && name_len == name.len()
                    && at + 8 + name_len <= buf.len()
                    && &buf[at + 8..at + 8 + name_len] == name.as_bytes()
                {
                    return Ok(Some((entry, buf[at + 7])));
                }
                at += rec_len;
            }
        }
        Ok(None)
    }

    /// Номер `index`-го блока каталога.
    ///
    /// Каталоги здесь короткие, но не обязаны помещаться в двенадцать прямых
    /// блоков: при блоке в 1024 байта это всего 12 КиБ, то есть несколько сотен
    /// имён.
    fn directory_block(
        &mut self,
        dev: &mut dyn BlockDevice,
        inode: &InodeData,
        index: usize,
    ) -> Result<u32> {
        if index < DIRECT_BLOCKS {
            return Ok(inode.blocks[index]);
        }
        let pointers = self.geometry.block_size.pointers_per_block() as usize;
        let slot = index - DIRECT_BLOCKS;
        if slot >= pointers {
            return Err(Error::Unsupported);
        }
        self.pointer_at(dev, inode.blocks[INDIRECT_INDEX], slot)
    }

    /// Заполнить свежий блок каталога записями «.» и «..».
    fn init_directory_block(
        &mut self,
        dev: &mut dyn BlockDevice,
        block: u32,
        self_inode: u32,
        parent: u32,
    ) -> Result<()> {
        let block_bytes = self.geometry.block_size.bytes() as usize;
        let mut buf = try_zeroed(block_bytes)?;

        // «.» занимает 12 байт: 8 заголовка плюс имя, выровненное до четырёх.
        put_u32(&mut buf, 0, self_inode);
        put_u16(&mut buf, 4, 12);
        buf[6] = 1;
        buf[7] = DIR_TYPE_DIRECTORY;
        buf[8] = b'.';

        // «..» забирает весь остаток блока: последняя запись обязана
        // дотягиваться до его конца, иначе разбор упрётся в мусор.
        put_u32(&mut buf, 12, parent);
        put_u16(&mut buf, 16, (block_bytes - 12) as u16);
        buf[18] = 2;
        buf[19] = DIR_TYPE_DIRECTORY;
        buf[20] = b'.';
        buf[21] = b'.';

        self.write_block(dev, block, &buf)
    }

    /// Добавить запись в каталог, при необходимости выделив ему ещё блок.
    fn add_entry(
        &mut self,
        dev: &mut dyn BlockDevice,
        dir: u32,
        name: &str,
        target: u32,
        file_type: u8,
    ) -> Result<()> {
        let mut inode = self.read_inode(dev, dir)?;
        let block_bytes = self.geometry.block_size.bytes() as usize;
        let blocks = (inode.size as usize).div_ceil(block_bytes);
        // Запись выравнивается по четыре байта: `rec_len` кратен четырём во
        // всех существующих реализациях, и невыровненная запись ломает разбор
        // у тех, кто на это рассчитывает.
        let needed = (8 + name.len()).next_multiple_of(4);

        for index in 0..blocks {
            let block = self.directory_block(dev, &inode, index)?;
            if block == 0 {
                continue;
            }
            let mut buf = self.read_block(dev, block)?;
            let mut at = 0usize;
            while at + 8 <= buf.len() {
                let entry = u32_at(&buf, at);
                let rec_len = u16_at(&buf, at + 4) as usize;
                if rec_len < 8 || at + rec_len > buf.len() {
                    return Err(Error::Corrupt);
                }
                let name_len = buf[at + 6] as usize;
                // Фактически занятое записью место: остальное — «хвост»,
                // который она держит про запас. Именно в него и вставляются
                // новые записи; свободного места между записями не бывает.
                let used = if entry == 0 { 0 } else { (8 + name_len).next_multiple_of(4) };
                if rec_len - used >= needed {
                    if used == 0 {
                        write_entry(&mut buf, at, target, rec_len, name, file_type);
                    } else {
                        put_u16(&mut buf, at + 4, used as u16);
                        write_entry(&mut buf, at + used, target, rec_len - used, name, file_type);
                    }
                    self.write_block(dev, block, &buf)?;
                    return Ok(());
                }
                at += rec_len;
            }
        }

        // Места не нашлось — каталогу нужен ещё блок.
        if blocks >= DIRECT_BLOCKS + self.geometry.block_size.pointers_per_block() as usize {
            return Err(Error::Unsupported);
        }
        // Новый блок каталога тут же переписывается целиком, поэтому обнулять
        // его при выделении незачем.
        let block = self.block_for_write(dev, &mut inode, blocks, false)?;
        let mut buf = try_zeroed(block_bytes)?;
        write_entry(&mut buf, 0, target, block_bytes, name, file_type);
        self.write_block(dev, block, &buf)?;
        inode.size += block_bytes as u64;
        self.write_inode(dev, dir, &inode)
    }

    /// Взять под своё крыло inode, который уже существует, но потерял имя.
    ///
    /// Нужно ровно одному вызывающему — проверке тома ([`crate::check`]),
    /// которая переносит найденное в `/lost+found`. Обычная запись файла сюда
    /// не ходит: там inode создаётся вместе с записью каталога, и разделять
    /// эти два действия незачем.
    ///
    /// Число ссылок ставится в единицу (для каталога — в два, считая «.»), а не
    /// увеличивается: посчитанное проверкой значение и есть правда о томе, а
    /// то, что лежало в inode, уже признано неверным. Родительский каталог
    /// получает свою ссылку от «..», если приёмыш — каталог.
    pub fn adopt_orphan(
        &mut self,
        dev: &mut dyn BlockDevice,
        parent: u32,
        name: &str,
        number: u32,
        is_dir: bool,
    ) -> Result<()> {
        check_name(name)?;
        let kind = if is_dir { DIR_TYPE_DIRECTORY } else { DIR_TYPE_REGULAR };
        self.add_entry(dev, parent, name, number, kind)?;

        let mut inode = self.read_inode(dev, number)?;
        inode.links = if is_dir { 2 } else { 1 };
        self.write_inode(dev, number, &inode)?;
        if is_dir {
            // У каталога-приёмыша «..» теперь указывает не туда, куда раньше;
            // счётчик ссылок нового родителя это учитывает, а саму запись «..»
            // чинить нечем — она может быть испорчена ровно так же, как всё
            // остальное в потерянном каталоге, и её починка потребовала бы
            // решения, которого у проверки нет.
            self.bump_links(dev, parent, 1)?;
        }
        Ok(())
    }

    /// Убрать запись из каталога.
    ///
    /// Запись не стирается, а поглощается предыдущей: её `rec_len` растёт на
    /// длину удаляемой. Так это делает и Linux, и причина в формате — записи
    /// идут подряд без промежутков, и «дыра» в середине блока выражается
    /// только через удлинение соседа. У первой записи блока соседа нет, и ей
    /// обнуляется номер inode.
    fn remove_entry(&mut self, dev: &mut dyn BlockDevice, dir: u32, name: &str) -> Result<()> {
        let inode = self.read_inode(dev, dir)?;
        let block_bytes = self.geometry.block_size.bytes() as usize;
        let blocks = (inode.size as usize).div_ceil(block_bytes);

        for index in 0..blocks {
            let block = self.directory_block(dev, &inode, index)?;
            if block == 0 {
                continue;
            }
            let mut buf = self.read_block(dev, block)?;
            let mut at = 0usize;
            let mut previous: Option<usize> = None;
            while at + 8 <= buf.len() {
                let entry = u32_at(&buf, at);
                let rec_len = u16_at(&buf, at + 4) as usize;
                if rec_len < 8 || at + rec_len > buf.len() {
                    return Err(Error::Corrupt);
                }
                let name_len = buf[at + 6] as usize;
                if entry != 0
                    && name_len == name.len()
                    && at + 8 + name_len <= buf.len()
                    && &buf[at + 8..at + 8 + name_len] == name.as_bytes()
                {
                    match previous {
                        Some(before) => {
                            let grown = u16_at(&buf, before + 4) as usize + rec_len;
                            put_u16(&mut buf, before + 4, grown as u16);
                        }
                        None => put_u32(&mut buf, at, 0),
                    }
                    self.write_block(dev, block, &buf)?;
                    return Ok(());
                }
                previous = Some(at);
                at += rec_len;
            }
        }
        Err(Error::NotFound)
    }

    // --- носитель ----------------------------------------------------------

    fn read_block(&self, dev: &mut dyn BlockDevice, block: u32) -> Result<Vec<u8>> {
        if block >= self.geometry.blocks {
            return Err(Error::Corrupt);
        }
        let mut buf = try_zeroed(self.geometry.block_size.bytes() as usize)?;
        dev.read(self.geometry.block_lba(block), &mut buf)?;
        Ok(buf)
    }

    fn write_block(&self, dev: &mut dyn BlockDevice, block: u32, data: &[u8]) -> Result<()> {
        if block >= self.geometry.blocks {
            return Err(Error::Corrupt);
        }
        debug_assert_eq!(data.len(), self.geometry.block_size.bytes() as usize);
        dev.write(self.geometry.block_lba(block), data)?;
        Ok(())
    }

    /// Обнулить свежевыделенный блок.
    ///
    /// Обязательно, а не для порядка: в блоке лежит то, что было до него, и
    /// хвост файла за его размером иначе показал бы чужие данные — в том числе
    /// удалённого файла другого пользователя.
    fn zero_block(&self, dev: &mut dyn BlockDevice, block: u32) -> Result<()> {
        let zeros = try_zeroed(self.geometry.block_size.bytes() as usize)?;
        self.write_block(dev, block, &zeros)
    }
}
