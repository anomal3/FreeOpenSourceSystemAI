// SPDX-License-Identifier: GPL-2.0-only
/*
 * @NAME@ - a PCI driver for the FossAi driver host (DDK template "empty-pci").
 *
 * Written against the Linux v6.12 driver API, as the layer linux-compat of the
 * host gives it (/opt/ddk/host/include/compat). The host calls module_init,
 * matches the card by the pci_device_id table below and calls probe() with
 * the card the kernel gave it. Everything printed with dev_info()/pr_info()
 * lands in the kernel log as "ldhost: ..." (ddk log).
 *
 * Start here: probe() maps BAR 0 and prints the first registers. Then do what
 * the hardware needs (its datasheet or the Linux driver of a related card).
 */
#include <linux/module.h>
#include <linux/pci.h>
#include <linux/io.h>

struct @NAME@_dev {
	struct pci_dev *pdev;
	void __iomem *regs;
};

static int @NAME@_probe(struct pci_dev *pdev, const struct pci_device_id *id)
{
	struct @NAME@_dev *dev;
	int err;

	err = pci_enable_device(pdev);
	if (err)
		return err;
	err = pci_request_regions(pdev, "@NAME@");
	if (err)
		goto disable;
	pci_set_master(pdev);

	dev = kzalloc(sizeof(*dev), GFP_KERNEL);
	if (!dev) {
		err = -ENOMEM;
		goto release;
	}
	dev->pdev = pdev;
	dev->regs = pci_iomap(pdev, 0, 0);
	if (!dev->regs) {
		dev_err(&pdev->dev, "BAR 0 is not memory the host can map\n");
		err = -ENODEV;
		goto free;
	}
	pci_set_drvdata(pdev, dev);

	dev_info(&pdev->dev, "@NAME@: card %04x:%04x, BAR 0 is %llu bytes, register 0 = 0x%08x\n",
		 pdev->vendor, pdev->device,
		 (unsigned long long)pci_resource_len(pdev, 0), ioread32(dev->regs));
	/* TODO: reset the card, read its identity, set up DMA and interrupts. */
	return 0;

free:
	kfree(dev);
release:
	pci_release_regions(pdev);
disable:
	pci_disable_device(pdev);
	return err;
}

static void @NAME@_remove(struct pci_dev *pdev)
{
	struct @NAME@_dev *dev = pci_get_drvdata(pdev);

	pci_iounmap(pdev, dev->regs);
	kfree(dev);
	pci_release_regions(pdev);
	pci_disable_device(pdev);
}

static const struct pci_device_id @NAME@_ids[] = {
	{ PCI_DEVICE(@VENDOR@, @DEVICE@) },
	{ }
};
MODULE_DEVICE_TABLE(pci, @NAME@_ids);

static struct pci_driver @NAME@_driver = {
	.name = "@NAME@",
	.id_table = @NAME@_ids,
	.probe = @NAME@_probe,
	.remove = @NAME@_remove,
};
module_pci_driver(@NAME@_driver);

MODULE_DESCRIPTION("@NAME@ (FossAi DDK)");
MODULE_LICENSE("GPL");
