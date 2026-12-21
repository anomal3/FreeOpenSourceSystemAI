// SPDX-License-Identifier: GPL-2.0-only
/*
 * @NAME@ - a network card driver for the FossAi driver host (DDK template
 * "net-pci").
 *
 * The shape of a Linux v6.12 Ethernet driver: probe() maps the registers,
 * reads the MAC address, registers a net_device; ndo_open() brings the link
 * up, ndo_start_xmit() hands frames to the card, the interrupt handler (or
 * NAPI poll) gives received frames to netif_receive_skb(). The host turns the
 * registered net_device into an interface of the system ("@NAME@ (linux)"),
 * DHCP and the rest come from the kernel of FossAi.
 *
 * As written it is a skeleton: it registers the interface, says the link is
 * up and drops what it is asked to send. Fill in the TODOs from the
 * datasheet or the Linux driver of a related card. For a card that already
 * has a driver in Linux, do not start here: `ddk new --from` its sources.
 */
#include <linux/module.h>
#include <linux/pci.h>
#include <linux/netdevice.h>
#include <linux/etherdevice.h>

struct @NAME@_priv {
	struct pci_dev *pdev;
	struct net_device *netdev;
	void __iomem *regs;
};

static int @NAME@_open(struct net_device *netdev)
{
	/* TODO: allocate the rings (dma_alloc_coherent), request_irq(), start
	 * the receiver and the transmitter. */
	netif_carrier_on(netdev);
	netif_start_queue(netdev);
	netdev_info(netdev, "@NAME@: open\n");
	return 0;
}

static int @NAME@_stop(struct net_device *netdev)
{
	netif_stop_queue(netdev);
	netif_carrier_off(netdev);
	return 0;
}

static netdev_tx_t @NAME@_xmit(struct sk_buff *skb, struct net_device *netdev)
{
	/* TODO: put skb into the transmit ring (dma_map_single) and ring the
	 * doorbell; free it when the card says it is sent. */
	netdev->stats.tx_dropped++;
	dev_kfree_skb_any(skb);
	return NETDEV_TX_OK;
}

static const struct net_device_ops @NAME@_ops = {
	.ndo_open = @NAME@_open,
	.ndo_stop = @NAME@_stop,
	.ndo_start_xmit = @NAME@_xmit,
};

static int @NAME@_probe(struct pci_dev *pdev, const struct pci_device_id *id)
{
	struct net_device *netdev;
	struct @NAME@_priv *priv;
	int err;

	err = pci_enable_device(pdev);
	if (err)
		return err;
	err = pci_request_regions(pdev, "@NAME@");
	if (err)
		goto disable;
	pci_set_master(pdev);
	err = dma_set_mask_and_coherent(&pdev->dev, DMA_BIT_MASK(32));
	if (err)
		goto release;

	netdev = alloc_etherdev(sizeof(*priv));
	if (!netdev) {
		err = -ENOMEM;
		goto release;
	}
	SET_NETDEV_DEV(netdev, &pdev->dev);
	priv = netdev_priv(netdev);
	priv->pdev = pdev;
	priv->netdev = netdev;
	priv->regs = pci_iomap(pdev, 0, 0);
	if (!priv->regs) {
		err = -ENODEV;
		goto free;
	}
	netdev->netdev_ops = &@NAME@_ops;
	/* TODO: read the MAC address from the card (EEPROM/registers). */
	eth_hw_addr_random(netdev);
	pci_set_drvdata(pdev, netdev);

	err = register_netdev(netdev);
	if (err)
		goto unmap;
	netdev_info(netdev, "@NAME@: card %04x:%04x registered, %pM\n", pdev->vendor, pdev->device, netdev->dev_addr);
	return 0;

unmap:
	pci_iounmap(pdev, priv->regs);
free:
	free_netdev(netdev);
release:
	pci_release_regions(pdev);
disable:
	pci_disable_device(pdev);
	return err;
}

static void @NAME@_remove(struct pci_dev *pdev)
{
	struct net_device *netdev = pci_get_drvdata(pdev);
	struct @NAME@_priv *priv = netdev_priv(netdev);

	unregister_netdev(netdev);
	pci_iounmap(pdev, priv->regs);
	free_netdev(netdev);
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
