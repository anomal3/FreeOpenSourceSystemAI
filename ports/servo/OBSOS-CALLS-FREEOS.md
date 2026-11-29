# Звонки, микрофон и показ экрана без GStreamer (obsos-media)

Цель: WebRTC-звонки (микрофон, динамики) и показ экрана в OBSOS — сначала
на Windows, затем под FossAi, где GStreamer нет. Ветка `feat/freeos-webrtc`.

## Архитектура

```
страница (RTCPeerConnection, getUserMedia, getDisplayMedia, <audio>/<video>)
   │  servo-script (+ правки xtask: getDisplayMedia, addTrack)
   ▼
servo-media Backend  ←── crates/obsos-media/src/backend.rs  (возможность `servo`)
   │   плеер файлов, Web Audio, canPlayType → запасной бэкенд (пустышка/GStreamer)
   ▼
ядро obsos-media (без Servo):
   hub.rs      дорожка: источник → подписчики (очереди с потерей при переполнении)
   capture.rs  микрофон → куски по 10 мс; экран → кадры с частотой N
   rtc.rs      соединение на str0m: свой UDP-поток, кодеры/декодеры на потоках
   turn.rs     клиент TURN (relay-кандидаты) поверх сокета соединения
   codec.rs    Opus (opus-rs, чистый Rust) · H.264 CB (OpenH264 из исходников)
   mixer.rs    один выход динамиков на все дорожки, запас от джиттера
   devices.rs  КОНТРАКТ ПЛАТФОРМЫ (ниже)
   ▲
   │  obsos_core::window::Platform::media_devices()
obsos-desktop/src/media.rs (cpal + xcap)    obsos-fossai/src/media.rs (SYS_SOUND, SYS_SCREENCAP)
```

### Почему так

* **Подмена бэкенда без правки Servo.** `servo::Servo` сам вызывает
  `ServoMedia::init::<…>()`, но экземпляр один (`OnceLock`, `get_or_init`):
  OBSOS до создания Servo ставит свой (`init_with_backend` + `get()`), и вызов
  Servo уже ничего не меняет (`obsos_media::install`, app.rs).
* **str0m, а не webrtc-rs.** Sans-IO и синхронный: ложится на модель
  servo-media (поток контроллера + свои потоки), не тянет tokio, а крипто —
  aws-lc-rs, который уже собран под FossAi для rustls (запасной путь —
  возможность `rust-crypto`, чистый Rust). TURN str0m не говорит — свой клиент (`turn.rs`, ниже).
* **Opus — opus-rs** (чистый Rust, заявлена побитовая совместимость с
  libopus): ни C, ни cmake под FossAi. 48 кГц, моно, 20 мс, 32 кбит/с, FEC.
* **Видео — H.264 Constrained Baseline через OpenH264** (C++ из исходников
  крейта): его понимают Chrome/Firefox/Safari; VP8 потребовал бы libvpx (на
  FossAi — порт из Debian, следующий шаг, если сайт навяжет VP8). В SDP —
  только H.264 42e01f/42001f с packetization-mode=1.
* **Модель описаний.** servo-media писался под webrtcbin (createOffer →
  setLocal → setRemote), str0m — `apply()/accept_offer()/accept_answer()`:
  createOffer = `apply()` (предложение помнится до ответа), setRemote(offer) =
  `accept_offer()` (ответ готов сразу, его отдаёт createAnswer),
  setRemote(answer) = `accept_answer()`, setLocal — только состояние и выдача
  кандидатов. Обратные вызовы идут через `InternalEvent` контроллера — порядок
  `ontrack` / разрешения промиса сохраняется.

### Контракт платформы (`obsos_media::devices::MediaDevices`)

| метод | смысл |
|---|---|
| `open_microphone(device, sink)` | звук моно 48 кГц f32 → `sink` с потока платформы; страж закрывает |
| `open_speaker(source)` | платформа тянет моно 48 кГц f32 из `source` |
| `open_screen(id)` → `ScreenGrabber::grab()` | снимок BGRA(X), строки сверху вниз, `stride` |
| `microphones/speakers/screens` | списки для `enumerateDevices` и выбора |

Пересчёт частоты/каналов — забота платформы (`dsp::Resampler`, `downmix`).

### Правки Servo (xtask, `patches/README.md`)

* servo-media-streams: `display::set_factory/create_display_stream` — точка,
  через которую servo-script просит у бэкенда дорожку экрана.
* script-bindings: `MediaDevices.getDisplayMedia(DisplayMediaStreamOptions)`
  (+ `Bindings.conf`: `realm`), `RTCPeerConnection.addTrack(track, stream)`.
* servo-script: `GetDisplayMedia` (разрешение — как у камеры: своего имени в
  Servo нет), `AddTrack` (как `addStream`, без `RTCRtpSender`).

## Состояние (28.11.2026, этап 2)

### Windows (`obsos.exe --features native-media`, без GStreamer)

* `cargo run -p obsos-media --example loopback --release` — два соединения в
  одном процессе: ICE (host), DTLS, SCTP-канал (ping/pong), Opus в обе
  стороны (rms 0.212 у синуса 0.3), H.264 640×360.
* `tools\webrtc-test\run.cmd auto` — страница с двумя RTCPeerConnection
  внутри OBSOS: `WEBRTC OK`, показ экрана 1920×1080 в `<video>`, с
  `OBSOS_MEDIA_TEST_TONE=440` пик на динамиках 0.305.
* **TURN** (этап 2): тот же loopback только через relay-кандидаты локального
  coturn в Docker с `use-auth-secret` (как у Rupor на 88.214.54.202) —
  `LOOPBACK OK`, через TURN ~600/350 пакетов за 5 с;
  `powershell -File tools\webrtc-test\run-relay.ps1` — страница в OBSOS с
  `iceServers: [{urls: "turn:…", username, credential}]` и
  `iceTransportPolicy: "relay"`: `WEBRTC OK`, кандидаты только `typ relay`,
  экран 1920×1080, звук 0.305. Секрет coturn создаётся на запуск и нигде не
  остаётся (контейнер удаляется, файл команд с паролем стирается).

### FossAi (QEMU, сценарий харнесса `obsos-webrtc`)

Бинарник — эта ветка, собранная fossai-builder в
`E:\BlueGit\FreeOpenSourseSystemAI\build\obsos-webrtc-out` (снимок дерева в
`build\obsos-src-webrtc`, общий `build\linux` не трогается). Пакет для теста
берёт его переменная xtask FossAi `FOSSAI_OBSOS_DIR` (без неё — как всегда,
`build/linux/servo-browser-<арх>`):

```
set "FOSSAI_OBSOS_DIR=E:\BlueGit\FreeOpenSourseSystemAI\build\obsos-webrtc-out"
xt.ps1 <лог> test -r -a x86_64 -s install,obsos-webrtc -j 1
```

(`install` обязателен после пересборки: Installed-сценарии берут пакет с
диска, записанного при установке.) Страница `/webrtc.html` харнесса
скачивается в гостя (`/bin/fetch`) и открывается как `file://` —
`MediaDevices` в Servo `[SecureContext]`, а `http://10.0.2.2` таким не
считается (`127.0.0.1` и https — считаются, у Rupor проблемы нет). Переменные
для проверок — ключом `--env OBSOS_…=…` (ядро FossAi окружения программам не
передаёт).

Результат 28.11: ICE Completed, DTLS/SRTP подняты, канал данных ping/pong,
Opus в обе стороны (~50 пакетов/с каждой стороной), экран 1280×720 через
H.264 декодирован в `<video>` (~7 к/с: OpenH264 без ассемблера, программно),
тон 440 Гц доходит до `SYS_SOUND` (пик 0.305, тон в WAV QEMU), `RESULT OK`.

Что пришлось исправить по дороге (rtc.rs): на FossAi таймаут чтения UDP не
действует — `recv_from` ждёт пакета бесконечно, а цикл соединения на пакетах
будильника делал `continue` и ни разу не передавал str0m время, ICE стоял в
New без единой проверки. Теперь сокет читает свой поток (`obsos-rtc-rx`),
поток соединения ждёт на канале (`recv_timeout`), время — каждый оборот;
кандидаты, пришедшие раньше удалённого описания, копятся до него.

### Микрофон FossAi (этап 3, 28.11)

Ядро FossAi (коммит «SOUND_MIC_*» в FossAi): у `SYS_SOUND` действия
`SOUND_MIC_OPEN` (ответ — номер открытия), `SOUND_MIC_READ` (аргумент —
`SoundMic {buf, len, handle}`, кадры S16 LE стерео 48 кГц, ждёт первый кадр
до ~20 мс), `SOUND_MIC_CLOSE(handle)`, `SOUND_MIC_INFO` (имя входа: «Mic in,
rear pink jack»). Это тот же вход HDA, что `hw:0,1` в Linux-слое; у каждого
открытия свой курсор (две вкладки одного OBSOS не отнимают кадры друг у
друга), открытия программы закрываются вместе с ней.

`obsos-fossai/src/media.rs`: `microphones()` — один вход с именем из
`SOUND_MIC_INFO`; `open_microphone` открывает вход, поток `obsos-mic` читает
по 20 мс, i16 стерео → `downmix` → f32 моно → `sink`, страж закрывает
открытие. Журнал: `browser: microphone <имя>: SYS_SOUND handle N`,
`browser: microphone: first N frames read`, `browser: microphone closed after
N frames`. `OBSOS_MEDIA_TEST_TONE` по-прежнему подменяет микрофон синусом.

QEMU (сценарий `obsos-webrtc`, кодек `hda-micro` на `-audiodev none` — вход
молчит): оба собеседника открыли вход (handle 0 и 1, «capture started: Mic
in»), кадры читаются, `obsos-media: microphone peak 0.000` раз в 5 с, Opus
~45 пакетов/с в обе стороны, экран 1280×720, `RESULT OK`.

На железе проверить: настоящий микрофон (Realtek ALC897/ALC1220 и т. п.) —
пик в `OBSOS_MEDIA_STATS=1` больше нуля, голос слышен у собеседника (Rupor).

## TURN (crates/obsos-media/src/turn.rs)

str0m (крейт `is`) понимает relay-кандидаты (`Candidate::relayed`, `Transmit`
с источником = адрес на сервере, `Receive` с назначением = он же), но сам
TURN не говорит. Свой клиент поверх того же UDP-сокета:

* Allocate с долговременными учётными данными: 401 → REALM/NONCE → ключ
  MD5(логин:realm:пароль) → MESSAGE-INTEGRITY (HMAC-SHA1); 438 — новый NONCE и
  повтор; REQUESTED-TRANSPORT UDP, LIFETIME 600.
* На каждого собеседника ChannelBind (заодно ставит разрешение), пакеты до
  ответа ждут в очереди, потом ChannelData; Data- и Send-индикации понимаются.
* Refresh за 80 % срока, каналы — раз в 4 минуты, повторы запросов (500 мс,
  удвоение, 7 попыток), Refresh(0) при закрытии.
* Сбор кандидатов ждёт сервер до 5 с; адрес на сервере → relay-кандидат,
  внешний адрес из ответа → srflx (если не `relay`).
* Логин и пароль приходят со страницы (`iceServers` → правка servo-script →
  `turn://логин:пароль@host:port`) и живут только в памяти: ни они, ни ключ в
  журнал не пишутся (`Debug` у `TurnServer` — только адрес).
* SHA-1/HMAC/MD5 — свои (без новых крейтов, одинаково под Windows и FossAi),
  тесты: векторы RFC 2202/5769, обмен с «сервером» в памяти.
* Нет: `turns:` (TLS) и TURN по TCP; проверка MESSAGE-INTEGRITY ответов
  сервера (ответы сопоставляются по номеру транзакции).

## Чего нет / план

1. **Rupor через TURN на FossAi вживую** — следующий шаг: OBSOS на FossAi в
   web.pynop.online, звонок с ПК; на Windows проверить звонок Rupor ↔ Chrome
   с настоящим coturn (секрет — только на сервере, страница получает
   временную учётку).
2. ~~Микрофон FossAi~~ — сделано 28.11 (`SOUND_MIC_*`, см. выше); проверить на железе.
3. Видео на FossAi: nasm в fossai-builder (FossAi cd1328b) — OpenH264 с
   ассемблером, видео-RTP 6,8 → 10 пакетов/с при 1280×720 в QEMU. Дальше —
   меньший размер/частота показа экрана и перекладка BGRA без попиксельного
   цикла в `obsos-fossai/src/media.rs`. Таймаут чтения сокетов (`SO_RCVTIMEO`)
   ядро FossAi теперь соблюдает (4b85167); поток чтения в `rtc.rs` остаётся —
   он не мешает. В образ флешки: FossAi `ports\servo\snapshot-obsos.ps1 -Rev
   feat/freeos-webrtc` (ae14b5a) и обычная сборка OBSOS.
4. `turns:`/TCP для сетей, где UDP закрыт.
5. Камера (`create_videoinput_stream` → None), `deviceId`/`setSinkId`,
   `getStats`, эхоподавление, `replaceTrack`, выбор монитора и окно выбора
   экрана в оболочке.
6. С `video` (GStreamer) вместе: запасным бэкендом GStreamer, чтобы
   `<video src>` файлов играл (сейчас при native-media — пустышка Servo).
7. mDNS-кандидаты Chrome (`*.local`) пропускаются — с Chrome в одной сети
   нужен srflx/relay.
