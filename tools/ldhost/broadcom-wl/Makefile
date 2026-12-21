# SPDX-License-Identifier: GPL-2.0-only
# The open part of Broadcom's hybrid driver wl (broadcom-sta 6.30.223.271,
# ISC: README.md) as modules of the driver host (21.12) - not the Kbuild file
# of the tarball: the cfg80211 API only (USE_CFG80211 from MODULES, no wext
# wl_iw.o), and the closed lib/wlc_hybrid.o_shipped is not linked - wlblob
# (ldh_wl.c) loads it at run time from the user's machine.
ccflags-y := -I $(src)/src/include -I $(src)/src/common/include -I $(src)/src/wl/sys -I $(src)/src/wl/phy -I $(src)/src/wl/ppr/include -I $(src)/src/shared/bcmwifi/include
wlblob-y := ldh_wl.o
wl-y := src/shared/linux_osl.o src/wl/sys/wl_linux.o src/wl/sys/wl_cfg80211_hybrid.o
