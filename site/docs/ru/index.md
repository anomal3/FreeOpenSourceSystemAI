---
title: FossAi
hide:
  - toc
---

<div class="hero" markdown>

# FossAi

<p class="lead">Своя операционная система на Rust, написанная с нуля: своё ядро и драйверы, рабочий стол в стиле Windows 11, программы Linux, Windows и .NET.</p>

[Скачать](#skachat){ .md-button .md-button--primary }
[Установка](install.md){ .md-button }
[SDK для разработчиков](sdk/README.md){ .md-button }

</div>

## О FossAi

FossAi — операционная система, написанная с пустой папки на Rust: свои ядро и драйверы, свой рабочий стол и слой Linux, на котором запускаются программы Debian, игры и программы Windows (Proton, Wine, DXVK) и приложения .NET. Архитектуры — x86-64 и aarch64, загрузка только через UEFI. Код пишет ИИ вместе с одним человеком; каждый шаг проверяется в QEMU и на железе.

<div class="grid cards shots" markdown>

-   **Рабочий стол в стиле Windows 11**

    «Пуск», панель задач, трей, уведомления, привязка окон (Snap), тёмная и светлая темы, классический вид.

    ![Меню «Пуск»](../assets/screens/start-menu.jpg)

-   **Файлы и «Параметры»**

    Вкладки, перетаскивание, корзина; Параметры, Диспетчер задач и устройств, «Сетевые подключения».

    ![Файлы](../assets/screens/files.jpg)

-   **Установщик и первая настройка**

    Мастер установки с выбором компонентов, первая настройка (OOBE), вход по паролю и ПИН-коду.

    ![Установщик](../assets/screens/installer.jpg)

-   **Один ISO: Live или установка**

    При загрузке окно выбора: запустить FossAi без установки или установить на диск.

    ![Окно выбора ISO](../assets/screens/iso-choice.jpg)

-   **Подписанные обновления с откатом**

    Обновления по сети в духе Windows Update, A/B-слоты, проверка здоровья новой версии и автоматический откат.

    ![Обновление системы](../assets/screens/settings-update.jpg)

-   **Сеть и Wi-Fi**

    Свой сетевой стек, TLS 1.3, WPA2/WPA3, драйверы Realtek, Intel, Broadcom и других; SMB, SSH/SFTP, RDP-сервер.

    ![Параметры - Wi-Fi](../assets/screens/settings-wifi.jpg)

-   **Программы Linux без пересборки**

    Слой Linux запускает программы Debian: Chromium, OBS Studio, VLC, Node.js и другие.

    ![Chromium](../assets/screens/chromium.jpg)

-   **Windows-программы и игры**

    Wine, Proton и DXVK; Freedoom и другие игры.

    ![Freedoom](../assets/screens/freedoom.jpg)

-   **OBS Studio**

    Запись экрана и звука; на видеокарте OBS пока не работает, кодирование идёт на процессоре.

    ![OBS Studio](../assets/screens/obs-studio.jpg)

-   **Браузер OBSOS (BETA)**

    Свой браузер на движке Servo: вкладки, закладки, пароли, WebGL и звонки WebRTC.

    ![OBSOS](../assets/screens/obsos.jpg)

-   **C# и WinForms**

    Свой .NET-рантайм и Mono; SDK для C# с шаблонами для Visual Studio и Rider.

    ![Программа на C# в FossAi](../assets/screens/sdk-cs.jpg)

</div>

## Скачать {#skachat}

| Что | Где |
|---|---|
| **Операционная система** (x86-64, UEFI) | [Выпуски на GitHub](https://github.com/anomal3/FreeOpenSourceSystemAI/releases) — актуальный предрелиз [v0.9.1168](https://github.com/anomal3/FreeOpenSourceSystemAI/releases/tag/v0.9.1168) |
| **SDK для C#** (установщик, шаблоны, документация) | [sdk-v1.0.0](https://github.com/anomal3/FreeOpenSourceSystemAI/releases/tag/sdk-v1.0.0) |

Образ v0.9.1168 — `.img.7z` (пишется на флешку Rufus в режиме DD или balenaEtcher). Со следующего выпуска будет **один ISO** с окном выбора «Live / установка». Подробно — на странице [Установка](install.md).

## Статус

!!! warning "Предрелиз 0.9.x"
    Система ставится и работает на реальном железе, но версия 1.0 ещё не вышла. Для настоящего компьютера делайте копию данных и пробуйте сначала Live-режим или виртуальную машину.

- Проверено: установка, обновление и откат в QEMU, рабочий стол, Файлы, Параметры, сеть по проводу, USB, NVIDIA (вывод и Vulkan через NVK), первая настройка. Единый ISO проверяется на ноутбуке ThinkPad P52.
- Не проверено на железе: Wi-Fi и новые LAN-драйверы, обновление «как Windows Update».
- Известные проблемы: OBS на видеокарте не работает, VLC падает при воспроизведении, Wi-Fi 6 ГГц — только поиск сетей, образы aarch64 сейчас не собираются, интерфейс только на русском.

Что дальше — на странице [О проекте](about.md#plany-k-10).
