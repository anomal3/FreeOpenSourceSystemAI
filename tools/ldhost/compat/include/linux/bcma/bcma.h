/* SPDX-License-Identifier: GPL-2.0-only */
/* linux-compat (21.12, brcmfmac): of the Broadcom AMBA bus (bcma) only the
 * numbers brcmfmac reads - the core ids of the chip's enumeration ROM and the
 * bits of chipcommon (the values of include/linux/bcma/bcma.h and
 * bcma_driver_chipcommon.h of v6.12); the registers of the core wrapper are
 * <linux/bcma/bcma_regs.h> of the tag. The host has no bcma bus driver:
 * brcmfmac walks the cores itself (chip.c). */
#include <ldhost/linux.h>
#include <linux/bcma/bcma_regs.h>

#define BCMA_CORE_CHIPCOMMON		0x800
#define BCMA_CORE_INTERNAL_MEM		0x80E
#define BCMA_CORE_80211			0x812
#define BCMA_CORE_PMU			0x827
#define BCMA_CORE_SDIO_DEV		0x829
#define BCMA_CORE_ARM_CM3		0x82A
#define BCMA_CORE_PCIE2			0x83C
#define BCMA_CORE_ARM_CR4		0x83E
#define BCMA_CORE_GCI			0x840
#define BCMA_CORE_ARM_CA7		0x847
#define BCMA_CORE_SYS_MEM		0x849

#define BCMA_CC_CAP_EXT_AOB_PRESENT	0x00000040
#define BCMA_CC_SROM_CONTROL_OTPSEL	0x00000010
#define BCMA_CC_SROM_CONTROL_OTP_PRESENT	0x00000020
#define BCMA_CC_PMU_CTL_RES_SHIFT	13
#define BCMA_CC_PMU_CTL_RES_RELOAD	0x2
