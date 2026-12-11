#!/usr/bin/env python3
# Copyright (C) 2026 Виталий Фролов, Роман Мещеряков
# Этот файл является частью FreeOpenSourceSystemAI.
# Программа распространяется на условиях: GNU General Public License v3.
"""Offline check of the "no driver" section and the origin of drivers in server.py
(11.12): an old report (ThinkPad P52 of /bugs/r/2: no names, no origin) and a new
one (the client sends names, subsystem, class code, origin and the input devices).

    python3 -I tools/bugtracker/test_devices.py
"""

import os
import sys
import tempfile
import shutil

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import server  # noqa: E402


def check(ok, what):
    if not ok:
        print("FAILED:", what)
        sys.exit(1)


# What an old client (before 11.12) sent: vendor:device, class words, driver, state.
OLD = {
    "pci": [
        {"address": "0000:00:00.0", "id": "8086:3e10", "class": "host bridge", "driver": "-", "state": "not-needed"},
        {"address": "0000:00:1c.0", "id": "8086:a338", "class": "pci bridge", "driver": "-", "state": "not-needed"},
        {"address": "0000:00:14.3", "id": "8086:a370", "class": "network controller", "driver": "-", "state": "none"},
        {"address": "0000:02:00.0", "id": "10de:1cba", "class": "vga display", "driver": "nvidia (read-only)", "state": "active"},
        {"address": "0000:00:1f.6", "id": "8086:15bb", "class": "ethernet controller", "driver": "e1000e", "state": "active"},
        {"address": "0000:00:1f.2", "id": "8086:a321", "class": "memory controller", "driver": "-", "state": "none"},
    ],
    "usb": [{"id": "8087:0aaa", "kind": "hub", "driver": "xhci"}],
}

NEW = {
    "pci": [
        {"address": "0000:00:14.3", "id": "8086:a370", "class": "network controller", "driver": "-", "state": "none",
         "origin": "-", "subsystem": "8086:0034", "class_code": "02:80:00",
         "name": "Intel Wireless-AC 9560 (CNVi, Cannon Point) — Wi-Fi", "model": "Intel Wireless-AC 9560 (CNVi, Cannon Point)",
         "vendor_name": "Intel", "device_kind": "Wi-Fi"},
        {"address": "0000:3c:00.0", "id": "10ec:525a", "class": "other device", "driver": "-", "state": "none",
         "origin": "-", "subsystem": "17aa:2253", "class_code": "ff:00:00", "name": "Realtek RTS525A — кардридер",
         "model": "Realtek RTS525A", "device_kind": "кардридер"},
        {"address": "0000:00:1f.6", "id": "8086:15bb", "class": "ethernet controller", "driver": "e1000e", "state": "active",
         "origin": "linux-port", "subsystem": "17aa:2253", "class_code": "02:00:00", "name": "Intel I219-LM — Ethernet"},
        {"address": "0000:00:00.0", "id": "8086:3e10", "class": "host bridge", "driver": "-", "state": "not-needed",
         "origin": "-", "class_code": "06:00:00"},
    ],
    "input": [
        {"place": "ps/2 port 2", "id": "ps2:00", "what": "PS/2 тачпад Elantech", "driver": "i8042 mouse", "state": "idle",
         "origin": "native", "note": "работает как обычная мышь"},
        {"place": "acpi", "id": "ELAN0678", "what": "Elan: устройство ввода на I2C/SPI", "driver": "-", "state": "none",
         "origin": "-", "note": "в ядре нет драйвера I2C-HID"},
        {"place": "ps/2 port 1", "id": "-", "what": "PS/2 клавиатура", "driver": "i8042 keyboard", "state": "active", "origin": "native"},
    ],
    "usb": [{"id": "046d:c52b", "kind": "keyboard", "driver": "xhci", "origin": "native"}],
}


def main():
    # The machine running the test may have pci.ids; the first part is about the built-in tables.
    server.PCI_IDS_FILES = ()
    # --- an old report: nothing is lost, the names are worked out here -----------
    miss = server.no_driver_list(OLD)
    ids = [d["id"] for d in miss]
    check(ids == ["8086:a370", "8086:a321"], f"old report: no driver for the Wi-Fi and the PMC, not for bridges ({ids})")
    check((miss[0]["name"], miss[0]["kind"]) == ("Intel", "Wi-Fi или сетевой адаптер"), f"old report: vendor and kind ({miss[0]})")
    summary = server.origin_summary(OLD)
    check(summary.get("linux-port") == ["e1000e"] and "xhci" in summary.get("native", []), f"old report: origin by the driver name ({summary})")
    check(server.linux_count(OLD) == 1, "old report: one driver through Linux")

    # --- a new report ------------------------------------------------------------
    miss = server.no_driver_list(NEW)
    names = [d["name"] for d in miss]
    check(names == ["Intel Wireless-AC 9560 (CNVi, Cannon Point)", "Realtek RTS525A", "Elan: устройство ввода на I2C/SPI"],
          f"new report: the list ({names})")
    check([d["kind"] for d in miss[:2]] == ["Wi-Fi", "кардридер"], "new report: the kind comes from the client's table")
    check(miss[0]["subsystem"] == "8086:0034", "new report: the subsystem travels with the device")
    check([p["id"] for p in server.partial_list(NEW)] == ["ps2:00"], "the Elantech touchpad works, but not fully")
    check(server.driver_origin(NEW["pci"][2]) == "linux-port" and server.driver_origin(NEW["pci"][0]) == "", "origin of a driver / of nothing")
    check(server.driver_origin({"driver": "brandnew"}) == "unknown", "a driver nobody listed is `unknown`, not `native`")

    # --- pci.ids on the server: the model of a card the client table does not know -----
    d = tempfile.mkdtemp()
    try:
        path = os.path.join(d, "pci.ids")
        with open(path, "w", encoding="utf-8") as f:
            f.write("# comment\n8086  Intel Corporation\n\ta370  Cannon Lake PCH CNVi WiFi\n\t\t8086 0034  Wireless-AC 9560\n"
                    "10ec  Realtek Semiconductor Co., Ltd.\n\t525a  RTS525A PCI Express Card Reader\n"
                    "\t8168  RTL8111/8168/8411 PCI Express Gigabit Ethernet\nC 02  Network controller\n")
        name, exact = server.device_name({"id": "8086:a370", "class": "network controller"}, files=(path,))
        check(exact and name == "Intel Cannon Lake PCH CNVi WiFi — Wi-Fi", f"pci.ids: {name}")
        name, kind, exact = server.describe_device({"id": "10ec:525a", "class": "other device"}, files=(path,))
        check(exact and (name, kind) == ("Realtek RTS525A PCI Express Card Reader", "кардридер"), f"pci.ids: the name tells the kind ({name}, {kind})")
        name, exact = server.device_name({"id": "8086:ffff", "class": "network controller"}, files=(path,))
        check(not exact and name == "Intel — Wi-Fi или сетевой адаптер", f"unknown device: vendor and kind ({name})")
    finally:
        shutil.rmtree(d, ignore_errors=True)

    # --- rendering ---------------------------------------------------------------------
    html = server.render_nodriver(NEW)
    for word in ("Нет драйвера", "Realtek RTS525A", "8086:0034", "10ec:525a", "Работают не полностью", "Через Linux",
                 "e1000e", "I2C-HID"):
        check(word in html, f"render: «{word}»")
    check(server.render_nodriver({"cpu": {}}) == "", "render: a report without a bus census has no section")
    check("Устройств без драйвера в отчёте нет" in server.render_nodriver({"pci": OLD["pci"][:2]}), "render: nothing missing")

    # --- the whole report page and the summary page ------------------------------------------
    data = tempfile.mkdtemp()
    try:
        store = server.Store(data)
        for hw, title in ((OLD, "old"), (NEW, "new")):
            rid, *_ = store.add({"kind": "hardware", "title": title, "hardware": hw, "os": {}, "machine": None,
                                 "install": title * 8, "hash": None, "components": None, "text": "", "log": None, "dump": None})
        page = server.render_report(store.report(rid), None, "../")
        check("Нет драйвера" in page and "Происхождение" in page and "Устройства ввода" in page, "report page: the new sections")
        check("перенос из Linux" in page, "report page: origin in words")
        old_page = server.render_report(store.report(rid - 1), None, "../")
        check("Wi-Fi или сетевой адаптер" in old_page and "8086:a370" in old_page and "нет драйвера" in old_page,
              "old report page still opens and is named")
        summary_page = server.render_drivers(store)
        check("Realtek RTS525A" in summary_page and "e1000e" in summary_page and "Нет драйвера" in summary_page, "/drivers page")
        card = server.render_card(dict(store.reports()[0], group_count=1), "./")
        check("Без драйвера" in card, "card: how many devices have no driver")
    finally:
        shutil.rmtree(data, ignore_errors=True)
    print("devices checks passed")


if __name__ == "__main__":
    main()
