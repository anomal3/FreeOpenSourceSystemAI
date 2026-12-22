// SPDX-License-Identifier: GPL-2.0-only
// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
//
// linux-compat: scatterlists, a platform bus with multi-function devices, and
// the block bridge of the storage host (22.12, `ldhost-storage`):
//
//   SD host driver of Linux (sdhci-pci, rtsx_pci_sdmmc)
//     -> MMC core of Linux (drivers/mmc/core: detection, SD/MMC init)
//       -> the bridge below: a driver on the MMC bus that takes the card
//          (instead of mmc_block, which needs blk-mq) and reads/writes its
//          sectors with mmc_wait_for_req()
//         -> src/block.rs: the block ring of the kernel (SYS_NETDEV,
//            NETDEV_BLOCK_REGISTER) - the kernel mounts the card as a stick.
//
// See compat/include/ldhost/blk.h.

#include <ldhost/linux.h>
#include <ldhost/host.h>

/* ---- Scatterlists -------------------------------------------------------------------- */

int sg_alloc_table(struct sg_table *table, unsigned int nents, gfp_t gfp)
{
	table->sgl = kcalloc(nents ? nents : 1, sizeof(*table->sgl), gfp);
	if (!table->sgl)
		return -ENOMEM;
	sg_init_table(table->sgl, nents ? nents : 1);
	table->nents = table->orig_nents = nents;
	return 0;
}

void sg_free_table(struct sg_table *table)
{
	kfree(table->sgl);
	table->sgl = NULL;
	table->nents = table->orig_nents = 0;
}

static size_t sg_copy(struct scatterlist *sgl, unsigned int nents, void *buf, size_t buflen, bool to_sg)
{
	struct scatterlist *sg;
	unsigned int i;
	size_t done = 0;

	for_each_sg(sgl, sg, nents, i) {
		size_t n = min_t(size_t, sg->length, buflen - done);

		if (to_sg)
			memcpy(sg->ldh_buf, (u8 *)buf + done, n);
		else
			memcpy((u8 *)buf + done, sg->ldh_buf, n);
		done += n;
		if (done == buflen)
			break;
	}
	return done;
}

size_t sg_copy_from_buffer(struct scatterlist *sgl, unsigned int nents, const void *buf, size_t buflen)
{
	return sg_copy(sgl, nents, (void *)buf, buflen, true);
}

size_t sg_copy_to_buffer(struct scatterlist *sgl, unsigned int nents, void *buf, size_t buflen)
{
	return sg_copy(sgl, nents, buf, buflen, false);
}

/* The iterator gives each entry whole: the buffers of the layer are linear
 * (no highmem, no pages to map one at a time). */
void sg_miter_start(struct sg_mapping_iter *miter, struct scatterlist *sgl, unsigned int nents, unsigned int flags)
{
	(void)flags;
	memset(miter, 0, sizeof(*miter));
	miter->ldh_sg = sgl;
	miter->ldh_left = nents;
}

bool sg_miter_next(struct sg_mapping_iter *miter)
{
	struct scatterlist *sg;

	/* What is left of the current entry (the caller took less of it). */
	if (miter->ldh_started && miter->ldh_sg && miter->consumed < miter->length) {
		miter->ldh_offset += miter->consumed;
		miter->addr = (u8 *)miter->addr + miter->consumed;
		miter->length -= miter->consumed;
		miter->consumed = miter->length;
		return true;
	}
	if (miter->ldh_started && miter->ldh_sg) {
		miter->ldh_sg = sg_is_last(miter->ldh_sg) ? NULL : miter->ldh_sg + 1;
		miter->ldh_left--;
	}
	miter->ldh_started = true;
	sg = miter->ldh_sg;
	if (!sg || !miter->ldh_left) {
		miter->addr = NULL;
		miter->length = 0;
		return false;
	}
	miter->ldh_offset = 0;
	miter->addr = sg->ldh_buf;
	miter->length = sg->length;
	miter->consumed = sg->length;
	return true;
}

void sg_miter_stop(struct sg_mapping_iter *miter)
{
	miter->addr = NULL;
	miter->length = 0;
	miter->consumed = 0;
}

int dma_map_sg_attrs(struct device *dev, struct scatterlist *sgl, int nents, int dir, unsigned long attrs)
{
	struct scatterlist *sg;
	int i;

	for_each_sg(sgl, sg, nents, i) {
		sg->dma_address = dma_map_single_attrs(dev, sg->ldh_buf, sg->length, (enum dma_data_direction)dir, attrs);
		if (dma_mapping_error(dev, sg->dma_address)) {
			dma_unmap_sg_attrs(dev, sgl, i, dir, attrs);
			return 0;
		}
		sg->dma_length = sg->length;
	}
	return nents;
}

void dma_unmap_sg_attrs(struct device *dev, struct scatterlist *sgl, int nents, int dir, unsigned long attrs)
{
	struct scatterlist *sg;
	int i;

	for_each_sg(sgl, sg, nents, i)
		dma_unmap_single_attrs(dev, sg->dma_address, sg->dma_length, (enum dma_data_direction)dir, attrs);
}

void dma_sync_sg_for_cpu(struct device *dev, struct scatterlist *sgl, int nents, int dir)
{
	struct scatterlist *sg;
	int i;

	for_each_sg(sgl, sg, nents, i)
		dma_sync_single_for_cpu(dev, sg->dma_address, sg->dma_length, (enum dma_data_direction)dir);
}

void dma_sync_sg_for_device(struct device *dev, struct scatterlist *sgl, int nents, int dir)
{
	struct scatterlist *sg;
	int i;

	for_each_sg(sgl, sg, nents, i)
		dma_sync_single_for_device(dev, sg->dma_address, sg->dma_length, (enum dma_data_direction)dir);
}

/* ---- devres_alloc: a resource freed with the device (the host never frees one) --- */

struct ldh_devres_node {
	dr_release_t release;
	u64 data[];
};

void *devres_alloc(dr_release_t release, size_t size, gfp_t gfp)
{
	struct ldh_devres_node *node = kzalloc(sizeof(*node) + size, gfp);

	if (!node)
		return NULL;
	node->release = release;
	return node->data;
}

void devres_add(struct device *dev, void *res)
{
	(void)dev;
	(void)res;
}

void devres_free(void *res)
{
	if (res)
		kfree(container_of(res, struct ldh_devres_node, data));
}

/* ---- CQHCI (command queue of eMMC hosts): not carried - the host runs without --- */

struct cqhci_host;
struct mmc_host;

int cqhci_init(struct cqhci_host *cq_host, struct mmc_host *mmc, bool dma64)
{
	(void)cq_host;
	(void)mmc;
	(void)dma64;
	return -EOPNOTSUPP;
}

int cqhci_deactivate(struct mmc_host *mmc)
{
	(void)mmc;
	return 0;
}

irqreturn_t cqhci_irq(struct mmc_host *mmc, u32 intmask, int cmd_error, int data_error)
{
	(void)mmc;
	(void)intmask;
	(void)cmd_error;
	(void)data_error;
	return IRQ_NONE;
}

#ifdef LDH_STORAGE

#include <linux/mfd/core.h>
#include <linux/mmc/card.h>
#include <linux/mmc/core.h>
#include <linux/mmc/host.h>
#include <linux/mmc/mmc.h>
/* What mmc_block takes from the core besides the public headers: struct
 * mmc_driver and mmc_register_driver() (bus.h), mmc_claim_host() (core.h). */
#include "../../linux/drivers/mmc/core/core.h"
#include "../../linux/drivers/mmc/core/bus.h"
#include "../../linux/drivers/mmc/core/card.h"

/* ---- The platform bus: devices by name (rtsx_pci's cells) ---------------------------- */

static const struct platform_device_id *ldh_platform_match_id(const struct platform_driver *pdrv,
							     const struct platform_device *pdev)
{
	const struct platform_device_id *id;

	for (id = pdrv->id_table; id && id->name[0]; id++)
		if (!strcmp(id->name, pdev->name))
			return id;
	return NULL;
}

static int ldh_platform_match(struct device *dev, const struct device_driver *drv)
{
	struct platform_device *pdev = to_platform_device(dev);
	const struct platform_driver *pdrv = container_of(drv, struct platform_driver, driver);

	if (pdrv->id_table)
		return ldh_platform_match_id(pdrv, pdev) != NULL;
	return drv->name && !strcmp(drv->name, pdev->name);
}

static int ldh_platform_probe(struct device *dev)
{
	struct platform_driver *pdrv = container_of(dev->driver, struct platform_driver, driver);

	return pdrv->probe ? pdrv->probe(to_platform_device(dev)) : 0;
}

static void ldh_platform_remove(struct device *dev)
{
	struct platform_driver *pdrv = container_of(dev->driver, struct platform_driver, driver);

	if (pdrv->remove_new)
		pdrv->remove_new(to_platform_device(dev));
	else if (pdrv->remove)
		pdrv->remove(to_platform_device(dev));
}

static const struct bus_type ldh_platform_bus = {
	.name = "platform",
	.match = ldh_platform_match,
	.probe = ldh_platform_probe,
	.remove = ldh_platform_remove,
};

int platform_driver_register(struct platform_driver *drv)
{
	drv->driver.bus = &ldh_platform_bus;
	return driver_register(&drv->driver);
}

void platform_driver_unregister(struct platform_driver *drv)
{
	driver_unregister(&drv->driver);
}

/* ---- Multi-function devices: each cell a platform device of the parent ------------- */

#define LDH_MFD_CHILDREN 8
static struct platform_device *ldh_mfd_children[LDH_MFD_CHILDREN];

int mfd_add_devices(struct device *parent, int id, const struct mfd_cell *cells, int n_devs,
		    struct resource *mem_base, int irq_base, struct irq_domain *irq_domain)
{
	int i, slot;

	(void)mem_base;
	(void)irq_base;
	(void)irq_domain;
	for (i = 0; i < n_devs; i++) {
		struct platform_device *pdev;

		for (slot = 0; slot < LDH_MFD_CHILDREN && ldh_mfd_children[slot]; slot++)
			;
		if (slot == LDH_MFD_CHILDREN)
			return -ENOSPC;
		pdev = kzalloc(sizeof(*pdev), GFP_KERNEL);
		if (!pdev)
			return -ENOMEM;
		pdev->name = cells[i].name;
		pdev->id = id;
		pdev->mfd_cell = &cells[i];
		device_initialize(&pdev->dev);
		pdev->dev.parent = parent;
		pdev->dev.bus = &ldh_platform_bus;
		pdev->dev.dma_mask = parent->dma_mask;
		pdev->dev.coherent_dma_mask = parent->coherent_dma_mask;
		pdev->dev.ldh_dma_mask = parent->ldh_dma_mask;
		if (id >= 0)
			snprintf(pdev->dev.ldh_name, sizeof(pdev->dev.ldh_name), "%s.%d", pdev->name, id);
		else
			snprintf(pdev->dev.ldh_name, sizeof(pdev->dev.ldh_name), "%s", pdev->name);
		if (cells[i].platform_data && cells[i].pdata_size) {
			pdev->dev.platform_data = kmemdup(cells[i].platform_data, cells[i].pdata_size, GFP_KERNEL);
			if (!pdev->dev.platform_data) {
				kfree(pdev);
				return -ENOMEM;
			}
		}
		ldh_mfd_children[slot] = pdev;
		device_add(&pdev->dev);
		pr_info("mfd: cell %s of %s\n", dev_name(&pdev->dev), dev_name(parent));
	}
	return 0;
}

void mfd_remove_devices(struct device *parent)
{
	int slot;

	for (slot = LDH_MFD_CHILDREN - 1; slot >= 0; slot--) {
		struct platform_device *pdev = ldh_mfd_children[slot];

		if (!pdev || pdev->dev.parent != parent)
			continue;
		device_del(&pdev->dev);
		ldh_mfd_children[slot] = NULL;
		kfree(pdev->dev.platform_data);
		kfree(pdev);
	}
}

/* ---- The block bridge: one card of one reader ---------------------------------------- */

#define LDH_MMC_STATE_READONLY MMC_STATE_READONLY

static struct mmc_card *ldh_card;
static u32 ldh_generation;
static bool ldh_registered;

static u64 ldh_card_sectors(struct mmc_card *card)
{
	/* As mmc_block does: eMMC above 2 GiB counts in EXT_CSD, the rest in CSD. */
	if (!mmc_card_sd(card) && mmc_card_is_blockaddr(card))
		return card->ext_csd.sectors;
	return (u64)card->csd.capacity << (card->csd.read_blkbits - 9);
}

/* What block.c of Linux calls the card. */
static const char *ldh_card_kind(struct mmc_card *card, u64 sectors)
{
	if (mmc_card_mmc(card))
		return "MMC";
	if (!mmc_card_is_blockaddr(card))
		return "SD";
	return sectors > 64ULL * 1024 * 1024 ? "SDXC" : "SDHC";
}

static int ldh_blk_probe(struct mmc_card *card)
{
	u64 sectors;
	const char *kind;

	if (!mmc_card_sd(card) && !mmc_card_mmc(card) && !mmc_card_sd_combo(card))
		return -ENODEV;
	sectors = ldh_card_sectors(card);
	if (!sectors)
		return -ENODEV;
	kind = ldh_card_kind(card, sectors);
	ldh_card = card;
	ldh_generation++;
	pr_info("block: %s card %s %s, %llu sectors of 512 B (%llu MiB)%s\n", mmc_hostname(card->host), kind,
		card->cid.prod_name, (unsigned long long)sectors, (unsigned long long)(sectors >> 11),
		(card->state & LDH_MMC_STATE_READONLY) ? ", write-protected" : "");
	return 0;
}

static void ldh_blk_remove(struct mmc_card *card)
{
	if (ldh_card != card)
		return;
	ldh_card = NULL;
	ldh_generation++;
	pr_info("block: %s card removed\n", mmc_hostname(card->host));
}

static struct mmc_driver ldh_blk_driver = {
	.drv = { .name = "ldhost-block" },
	.probe = ldh_blk_probe,
	.remove = ldh_blk_remove,
};

static void ldh_blk_register(void)
{
	if (ldh_registered)
		return;
	ldh_registered = true;
	if (mmc_register_driver(&ldh_blk_driver))
		pr_err("block: the MMC driver of the bridge did not register\n");
}

int ldh_blk_host(void)
{
	return 1;
}

int ldh_blk_present(void)
{
	ldh_blk_register();
	return ldh_card != NULL;
}

int ldh_blk_state(struct ldh_blk_info *info)
{
	struct mmc_card *card = ldh_card;
	u64 sectors;

	ldh_blk_register();
	memset(info, 0, sizeof(*info));
	info->generation = ldh_generation;
	if (!card)
		return 0;
	sectors = ldh_card_sectors(card);
	info->present = 1;
	info->read_only = !!(card->state & LDH_MMC_STATE_READONLY);
	info->sector_size = 512;
	info->sectors = sectors;
	if (sectors >= (1ULL << 21))
		snprintf(info->name, sizeof(info->name), "%s %s %llu.%llu GiB", ldh_card_kind(card, sectors), card->cid.prod_name,
			 (unsigned long long)(sectors >> 21), (unsigned long long)(((sectors & ((1 << 21) - 1)) * 10) >> 21));
	else
		snprintf(info->name, sizeof(info->name), "%s %s %llu MiB", ldh_card_kind(card, sectors), card->cid.prod_name,
			 (unsigned long long)(sectors >> 11));
	return 1;
}

/* The bridge's buffer: DMA memory of the layer (dma_map_sg gives its bus address,
 * no bounce copy), LDH_BLK_BUFFER bytes. */
#define LDH_BLK_BUFFER (64 * 1024)
static void *ldh_blk_buffer;
static dma_addr_t ldh_blk_buffer_bus;

unsigned int ldh_blk_max_sectors(void)
{
	struct mmc_card *card = ldh_card;
	unsigned int most = LDH_BLK_BUFFER / 512;

	if (!card)
		return most;
	most = min_t(unsigned int, most, card->host->max_blk_count);
	most = min_t(unsigned int, most, card->host->max_req_size / 512);
	most = min_t(unsigned int, most, card->host->max_seg_size / 512);
	return most ? most : 1;
}

/* Wait until the card is back in the transfer state after a write (CMD13), as
 * mmc_block's card_busy_detect() does. */
static int ldh_blk_wait_ready(struct mmc_card *card)
{
	unsigned long end = jiffies + msecs_to_jiffies(10000);

	for (;;) {
		struct mmc_command cmd = { 0 };
		int err;

		cmd.opcode = MMC_SEND_STATUS;
		cmd.arg = card->rca << 16;
		cmd.flags = MMC_RSP_SPI_R2 | MMC_RSP_R1 | MMC_CMD_AC;
		err = mmc_wait_for_cmd(card->host, &cmd, 3);
		if (err)
			return err;
		if ((cmd.resp[0] & R1_READY_FOR_DATA) && R1_CURRENT_STATE(cmd.resp[0]) != R1_STATE_PRG)
			return 0;
		if (time_after(jiffies, end))
			return -ETIMEDOUT;
		usleep_range(100, 200);
	}
}

static int ldh_blk_xfer(struct mmc_card *card, int write, u64 lba, u32 count, void *buf)
{
	struct mmc_request mrq = { 0 };
	struct mmc_command cmd = { 0 };
	struct mmc_command stop = { 0 };
	struct mmc_data data = { 0 };
	struct scatterlist sg;

	if (count > 1)
		cmd.opcode = write ? MMC_WRITE_MULTIPLE_BLOCK : MMC_READ_MULTIPLE_BLOCK;
	else
		cmd.opcode = write ? MMC_WRITE_BLOCK : MMC_READ_SINGLE_BLOCK;
	cmd.arg = mmc_card_is_blockaddr(card) ? (u32)lba : (u32)(lba << 9);
	cmd.flags = MMC_RSP_SPI_R1 | MMC_RSP_R1 | MMC_CMD_ADTC;
	data.blksz = 512;
	data.blocks = count;
	data.flags = write ? MMC_DATA_WRITE : MMC_DATA_READ;
	sg_init_one(&sg, buf, count * 512);
	data.sg = &sg;
	data.sg_len = 1;
	mmc_set_data_timeout(&data, card);
	mrq.cmd = &cmd;
	mrq.data = &data;
	if (count > 1) {
		stop.opcode = MMC_STOP_TRANSMISSION;
		stop.flags = write ? (MMC_RSP_SPI_R1B | MMC_RSP_R1B | MMC_CMD_AC) : (MMC_RSP_SPI_R1 | MMC_RSP_R1 | MMC_CMD_AC);
		mrq.stop = &stop;
	}
	mmc_wait_for_req(card->host, &mrq);
	if (cmd.error)
		return cmd.error;
	if (data.error)
		return data.error;
	if (stop.error)
		return stop.error;
	if (data.bytes_xfered != count * 512)
		return -EIO;
	return write ? ldh_blk_wait_ready(card) : 0;
}

/* Read or write `count` sectors at `lba` with `buf` (the host's copy of the
 * ring's data): split by what the host controller takes at once. 0 or -errno. */
int ldh_blk_rw(int write, u64 lba, u32 count, void *buf)
{
	struct mmc_card *card = ldh_card;
	int err = 0;

	if (!card)
		return -ENOMEDIUM;
	if (write && (card->state & LDH_MMC_STATE_READONLY))
		return -EROFS;
	if (lba + count > ldh_card_sectors(card))
		return -EINVAL;
	if (!ldh_blk_buffer) {
		ldh_blk_buffer = dma_alloc_coherent(mmc_dev(card->host), LDH_BLK_BUFFER, &ldh_blk_buffer_bus, GFP_KERNEL);
		if (!ldh_blk_buffer)
			return -ENOMEM;
	}
	mmc_claim_host(card->host);
	while (count && !err) {
		u32 now = min_t(u32, count, ldh_blk_max_sectors());
		int tries;

		if (write)
			memcpy(ldh_blk_buffer, buf, now * 512);
		/* A transfer that failed is tried again (a CRC error on a loose
		 * contact), as mmc_block retries a request. */
		for (tries = 0; tries < 3; tries++) {
			err = ldh_blk_xfer(card, write, lba, now, ldh_blk_buffer);
			if (!err || ldh_card != card)
				break;
		}
		if (err) {
			pr_warn("block: %s of %u sectors at %llu failed: %d\n", write ? "write" : "read", now,
				(unsigned long long)lba, err);
			break;
		}
		if (!write)
			memcpy(buf, ldh_blk_buffer, now * 512);
		buf = (u8 *)buf + now * 512;
		lba += now;
		count -= now;
	}
	mmc_release_host(card->host);
	return err;
}

#else /* !LDH_STORAGE: the other hosts carry no MMC core */

int ldh_blk_host(void)
{
	return 0;
}

int ldh_blk_present(void)
{
	return 0;
}

int ldh_blk_state(struct ldh_blk_info *info)
{
	memset(info, 0, sizeof(*info));
	return 0;
}

int ldh_blk_rw(int write, u64 lba, u32 count, void *buf)
{
	(void)write;
	(void)lba;
	(void)count;
	(void)buf;
	return -ENODEV;
}

unsigned int ldh_blk_max_sectors(void)
{
	return 0;
}

#endif /* LDH_STORAGE */
