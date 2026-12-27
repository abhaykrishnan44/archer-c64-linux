// SPDX-License-Identifier: ISC
/* Software stand-in for the MT7626 radio, for User Mode Linux only.
 *
 * It lets the real mt76 driver run its whole start-up path without a router:
 * power checks, EMI images, ownership, WPDMA rings, patch and firmware
 * download, calibration upload and normal commands. Every frame the driver
 * hands to the "hardware" is recorded in /proc/a8sim for byte comparison.
 *
 * It answers every command with success. So it proves what the driver sends
 * and in which order, and nothing about what the real chip does with it.
 */
#include <linux/crc32.h>
#include <linux/etherdevice.h>
#include <linux/dma-mapping.h>
#include <linux/interrupt.h>
#include <linux/io.h>
#include <linux/irq.h>
#include <linux/irq_work.h>
#include <linux/logic_iomem.h>
#include <linux/module.h>
#include <linux/of.h>
#include <linux/platform_device.h>
#include <linux/proc_fs.h>
#include <linux/vmalloc.h>

/* The first gigabyte is RAM here, so the register blocks sit 2 GiB higher than
 * on the router. The driver only uses the addresses the device tells it.
 */
#define SHIFT		0x80000000UL
#define CONN_BASE	(SHIFT + 0x18000000)
#define CONN_SIZE	0x100000
#define EMI_BASE	0x40000000
#define EMI_SIZE	0x200000
#define LOG_SIZE	(8 << 20)

static int fault;
module_param(fault, int, 0444);
MODULE_PARM_DESC(fault, "1 bad power 2 stale MCU 3 no marker 4 no ownership 5 DMA busy 6 calibration rejected 7 wrong id 8 firmware never runs 9 patch semaphore busy 10 stale MCU marker that can be cleared");
static int silent;
module_param(silent, int, 0644);
MODULE_PARM_DESC(silent, "from now on: 1 no answer to band 1 channel commands, 2 no answer to anything");
static int debug;
module_param(debug, int, 0644);
static int free_ver;
module_param(free_ver, int, 0644);

static u32 *conn, *infra, *scpsys, *topck, *toprgu, *touched;
static u8 *emi, *logbuf;
static size_t loglen;
static bool in_reset = true;
static int fw_state = 1, regions;
static DEFINE_SPINLOCK(lock);
static int sim_irq;
static struct irq_work irq_work;
static struct platform_device *pdev;
static struct proc_dir_entry *proc;

struct desc {
	__le32 buf0, ctrl, buf1, info;
};

/* record: type, a, b, length, then the bytes padded to 4 */
static void log_rec(u32 type, u32 a, u32 b, const void *data, u32 len)
{
	u32 hdr[4] = { type, a, b, len };

	if (loglen + sizeof(hdr) + ALIGN(len, 4) > LOG_SIZE)
		return;
	memcpy(logbuf + loglen, hdr, sizeof(hdr));
	memcpy(logbuf + loglen + sizeof(hdr), data, len);
	loglen += sizeof(hdr) + ALIGN(len, 4);
}

static void eval_irq(void)
{
	if (conn[0x4200 / 4] & conn[0x4204 / 4])
		irq_work_queue(&irq_work);
}

static void do_irq_work(struct irq_work *w)
{
	if (debug)
		pr_info("a8sim: irq src %08x mask %08x\n", conn[0x4200 / 4],
			conn[0x4204 / 4]);
	generic_handle_irq_safe(sim_irq);
}

static void rx_push(int ring, const void *data, u32 len)
{
	u32 *r = &conn[(0x4400 + ring * 16) / 4];
	struct desc *d;
	u32 next;

	if (debug)
		pr_info("a8sim: rx ring %d n %u cpu %u dma %u glo %08x\n", ring,
			r[1], r[2], r[3], conn[0x4208 / 4]);
	if (!r[1] || !(conn[0x4208 / 4] & BIT(2)))
		return;
	next = (r[3] + 1) % r[1];
	if (r[3] == r[2]) {
		pr_warn("a8sim: RX ring %d full\n", ring);
		return;
	}
	d = phys_to_virt(r[0]);
	d += r[3];
	memcpy(phys_to_virt(le32_to_cpu(d->buf0)), data, len);
	d->ctrl = cpu_to_le32(BIT(31) | BIT(30) | (len << 16));
	r[3] = next;
	conn[0x4200 / 4] |= BIT(ring);
	eval_irq();
}

static void mcu_event(const u8 *cmd)
{
	u8 ev[64] = {}, cid = cmd[36], ext = cmd[41], seq = cmd[39];
	u32 len = 40;

	/* channel switch and receive path carry the band at byte 6 */
	if (silent == 2 || (silent == 1 && cid == 0xed &&
			    (ext == 0x08 || ext == 0x4e) && cmd[64 + 6] == 1))
		return;

	/* RXD: length and type 7 (event), then the event header */
	put_unaligned_le32(len | (7u << 29), ev);
	put_unaligned_le16(len - 16, ev + 16);
	put_unaligned_le16(0xe000, ev + 18);
	/* event ids as the C80 port saw them on hardware */
	ev[20] = cid == 0xed ? 0xed : cid == 0x10 ? 4 : 1;
	ev[21] = seq;
	ev[28] = ext;
	if (cid == 0x10)	/* semaphore: 2 = granted, 3 = released */
		ev[24] = get_unaligned_le32(cmd + 64) ? (fault == 9 ? 0 : 2) : 3;
	if (cid == 0xed && ext == 0x21 && fault == 6)
		put_unaligned_le32(0x11, ev + 32);
	rx_push(1, ev, len);

	if (cid == 0x02 && fault != 8)
		fw_state = 3;
}

/* --- a very small access point on channel 157, only enough for one client to
 * scan, authenticate and associate. The layout of the receive descriptor is
 * the driver's own, so this proves nothing about the chip.
 */
#define AIR_CHAN	157
static const u8 air_bssid[6] = { 2, 0, 0, 0, 0x0a, 0x57 };

static void air_rx(const u8 *frame, u32 len)
{
	static u8 b[1024];
	__le32 *d = (__le32 *)b;
	u32 n = 16 + 24 + len;

	memset(b, 0, sizeof(b));
	d[0] = cpu_to_le32(n | (2u << 29) | BIT(27));	/* frame, RX vector */
	d[1] = cpu_to_le32((AIR_CHAN << 8) | (is_multicast_ether_addr(frame + 4) ? 6 : 2));
	d[2] = cpu_to_le32(BIT(31) | 0xff);
	d[4] = cpu_to_le32((1 << 12) | 11);		/* OFDM 6 Mbit/s */
	d[7] = cpu_to_le32(110 | (108 << 8) | (106 << 16));	/* -55 dBm */
	memcpy(b + 40, frame, len);
	rx_push(0, b, n);
}

static u32 air_ies(u8 *p)
{
	static const u8 ies[] = {
		1, 8, 0x8c, 18, 0x98, 36, 0xb0, 72, 96, 108,
		45, 26, 0xef, 0x01, 0x17, 0xff, 0xff, 0xff, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
		0, 0, 0, 0, 0, 0, 0, 0, 0,
		61, 22, AIR_CHAN, 5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
		0, 0, 0, 0,
		191, 12, 0xb2, 0xf8, 0x81, 0x33, 0xea, 0xff, 0, 0, 0xea, 0xff, 0, 0,
		192, 5, 1, 155, 0, 0, 0,
		/* WMM parameters: without them no HT and VHT */
		221, 24, 0, 0x50, 0xf2, 2, 1, 1, 0, 0, 3, 0xa4, 0, 0, 0x27, 0xa4,
		0, 0, 0x42, 0x43, 0x5e, 0, 0x62, 0x32, 0x2f, 0,
	};

	memcpy(p, ies, sizeof(ies));
	return sizeof(ies);
}

static void air_tx(const u8 *f, u32 len)
{
	u8 r[512] = {};
	u32 n = 24;

	if (len < 24 || (f[0] & 0x0c))		/* management frames only */
		return;
	memcpy(r + 4, f + 10, 6);
	memcpy(r + 10, air_bssid, 6);
	memcpy(r + 16, air_bssid, 6);
	switch (f[0]) {
	case 0x40:	/* probe request */
		r[0] = 0x50;
		n += 8;
		put_unaligned_le16(100, r + n);
		put_unaligned_le16(0x0001, r + n + 2);
		n += 4;
		memcpy(r + n, "\0\6uplink", 8);
		n += 8;
		n += air_ies(r + n);
		break;
	case 0xb0:	/* authentication */
		if (memcmp(f + 4, air_bssid, 6))
			return;
		r[0] = 0xb0;
		r[n + 2] = 2;
		n += 6;
		break;
	case 0x00:	/* association request */
		if (memcmp(f + 4, air_bssid, 6))
			return;
		r[0] = 0x10;
		put_unaligned_le16(0x0001, r + n);
		put_unaligned_le16(0xc001, r + n + 4);
		n += 6;
		n += air_ies(r + n);
		break;
	default:
		return;
	}
	air_rx(r, n);
}

static void tx_free(u16 token)
{
	u8 ev[16] = {};
	u32 len = free_ver ? 12 : 10;

	put_unaligned_le32(len | (1 << 16) | (6u << 29), ev);
	put_unaligned_le32((u32)free_ver << 16, ev + 4);
	put_unaligned_le32(token, ev + 8);
	rx_push(1, ev, len);
}

static void tx_run(int n)
{
	u32 *r = &conn[(0x4300 + n * 16) / 4];

	if (!r[1] || !(conn[0x4208 / 4] & BIT(0)))
		return;

	while (r[3] != r[2]) {
		struct desc *d = (struct desc *)phys_to_virt(r[0]) + r[3];
		u32 ctrl = le32_to_cpu(d->ctrl);
		u32 l0 = (ctrl >> 16) & 0x3fff, l1 = ctrl & 0x3fff;
		u8 *p = phys_to_virt(le32_to_cpu(d->buf0));

		log_rec(1, n, ctrl, p, l0);
		if (l1 && !(ctrl & BIT(30)))
			log_rec(2, n, l1, phys_to_virt(le32_to_cpu(d->buf1)),
				l1);

		if (n == 15 && l0 >= 64) {
			mcu_event(p);
		} else if (n < 3 || n == 4 || n == 5) {
			/* cut-through frame: TXD, then the token and pointers */
			u16 token = get_unaligned_le16(p + 32);
			u32 len = get_unaligned_le16(p + 32 + 12) & 0xfff;

			log_rec(3, n, token,
				phys_to_virt(get_unaligned_le32(p + 32 + 8)),
				len);
			air_tx(phys_to_virt(get_unaligned_le32(p + 32 + 8)), len);
			tx_free(token & 0x7fff);
		}
		d->ctrl |= cpu_to_le32(BIT(31));
		r[3] = (r[3] + 1) % r[1];
		conn[0x4200 / 4] |= BIT(4 + n);
	}
	eval_irq();
}

static u32 conn_read(u32 off)
{
	touched[off / 4] |= 1;

	switch (off) {
	case 0xc1140:
		return fw_state << 1;
	case 0x2600:
		return conn[off / 4];
	}

	return conn[off / 4];
}

static void conn_write(u32 off, u32 val)
{
	touched[off / 4] |= 2;

	if (off >= 0x4300 && off < 0x4420) {
		conn[off / 4] = val;
		if (off < 0x4400 && (off & 15) == 8)
			tx_run((off - 0x4300) / 16);
		return;
	}

	switch (off) {
	case 0x2600:
		if (fault == 2)
			return;
		break;
	case 0x4200:
		conn[off / 4] &= ~val;
		eval_irq();
		return;
	case 0x4204:
		conn[off / 4] = val;
		eval_irq();
		return;
	case 0x7000:
		if ((val & 2) && fault != 4)
			conn[off / 4] &= ~1;
		if (val & 1)
			conn[off / 4] |= 1;
		return;
	case 0x29830:	/* WTBL_UPDATE: finishes at once */
		conn[off / 4] = val & ~BIT(31);
		return;
	}
	conn[off / 4] = val;
}

static void rgu_write(u32 off, u32 val)
{
	if (off != 0x18) {
		toprgu[off / 4] = val;
		return;
	}
	if ((val >> 24) != 0x88) {
		pr_err("a8sim: reset write without key %08x\n", val);
		return;
	}
	toprgu[off / 4] = val & 0xffffff;
	log_rec(5, off, val, NULL, 0);
	if (in_reset && !(val & BIT(12))) {
		/* the two boot images must be in place by now */
		log_rec(4, 0x000000, crc32_le(~0, emi, 72096) ^ ~0, NULL, 0);
		log_rec(4, 0x043000, crc32_le(~0, emi + 0x43000, 169240) ^ ~0,
			NULL, 0);
		conn[0x7000 / 4] = 1;
		if (fault != 3)
			conn[0x2600 / 4] = 0x1d1e;
	}
	in_reset = val & BIT(12);
}

#define BLOCK(_name, _arr)						\
static unsigned long _name##_read(void *p, unsigned int off, int size)	\
{									\
	WARN_ON_ONCE(size != 4 || off & 3);				\
	return _arr[off / 4];						\
}									\
static void _name##_write(void *p, unsigned int off, int size,		\
			  unsigned long val)				\
{									\
	log_rec(6, (unsigned long)p, off, &val, 4);			\
	_arr[off / 4] = val;						\
}									\
static const struct logic_iomem_ops _name##_ops = {			\
	.read = _name##_read, .write = _name##_write,			\
};									\
static long _name##_map(unsigned long off, size_t size,			\
			const struct logic_iomem_ops **ops, void **priv)\
{									\
	*ops = &_name##_ops;						\
	return off;							\
}									\
static const struct logic_iomem_region_ops _name##_region = {		\
	.map = _name##_map,						\
}

BLOCK(infra, infra);
BLOCK(scpsys, scpsys);
BLOCK(topck, topck);

static unsigned long hw_conn_read(void *p, unsigned int off, int size)
{
	unsigned long flags;
	u32 val;

	WARN_ON_ONCE(size != 4 || off & 3);
	spin_lock_irqsave(&lock, flags);
	val = conn_read(off);
	spin_unlock_irqrestore(&lock, flags);

	return val;
}

static void hw_conn_write(void *p, unsigned int off, int size, unsigned long val)
{
	unsigned long flags;

	WARN_ON_ONCE(size != 4 || off & 3);
	spin_lock_irqsave(&lock, flags);
	conn_write(off, val);
	spin_unlock_irqrestore(&lock, flags);
}

static const struct logic_iomem_ops hw_conn_ops = {
	.read = hw_conn_read, .write = hw_conn_write,
};

static long hw_conn_map(unsigned long off, size_t size,
			const struct logic_iomem_ops **ops, void **priv)
{
	*ops = &hw_conn_ops;
	return off;
}

static const struct logic_iomem_region_ops hw_conn_region = {
	.map = hw_conn_map,
};

static unsigned long hw_rgu_read(void *p, unsigned int off, int size)
{
	return toprgu[off / 4];
}

static void hw_rgu_write(void *p, unsigned int off, int size, unsigned long val)
{
	rgu_write(off, val);
}

static const struct logic_iomem_ops hw_rgu_ops = {
	.read = hw_rgu_read, .write = hw_rgu_write,
};

static long hw_rgu_map(unsigned long off, size_t size,
		       const struct logic_iomem_ops **ops, void **priv)
{
	*ops = &hw_rgu_ops;
	return off;
}

static const struct logic_iomem_region_ops hw_rgu_region = {
	.map = hw_rgu_map,
};

static unsigned long emi_read(void *p, unsigned int off, int size)
{
	u32 val = 0;

	memcpy(&val, emi + off, min(size, 4));
	return val;
}

static void emi_write(void *p, unsigned int off, int size, unsigned long val)
{
	memcpy(emi + off, &val, size);
}

static void emi_from(void *p, void *buf, unsigned int off, int size)
{
	memcpy(buf, emi + off, size);
}

static void emi_to(void *p, unsigned int off, const void *buf, int size)
{
	memcpy(emi + off, buf, size);
}

static const struct logic_iomem_ops emi_ops = {
	.read = emi_read, .write = emi_write,
	.copy_from = emi_from, .copy_to = emi_to,
};

static long emi_map(unsigned long off, size_t size,
		    const struct logic_iomem_ops **ops, void **priv)
{
	*ops = &emi_ops;
	return off;
}

static const struct logic_iomem_region_ops emi_region = { .map = emi_map };

static struct resource regions_res[] = {
	DEFINE_RES_MEM_NAMED(CONN_BASE, CONN_SIZE, "conn"),
	DEFINE_RES_MEM_NAMED(SHIFT + 0x10000000, 0x1000, "infracfg"),
	DEFINE_RES_MEM_NAMED(SHIFT + 0x10006000, 0x1000, "scpsys"),
	DEFINE_RES_MEM_NAMED(SHIFT + 0x10210000, 0x1000, "topckgen"),
	DEFINE_RES_MEM_NAMED(SHIFT + 0x10212000, 0x1000, "toprgu"),
	DEFINE_RES_MEM_NAMED(EMI_BASE, EMI_SIZE, "emi"),
};

static const struct logic_iomem_region_ops *region_ops[] = {
	&hw_conn_region, &infra_region, &scpsys_region, &topck_region,
	&hw_rgu_region, &emi_region,
};

static ssize_t a8sim_read(struct file *file, char __user *buf, size_t n,
			  loff_t *pos)
{
	return simple_read_from_buffer(buf, n, pos, logbuf, loglen);
}

/* writing appends the register map and an EMI checksum of the main images */
static ssize_t a8sim_write(struct file *file, const char __user *buf, size_t n,
			   loff_t *pos)
{
	log_rec(4, 0x075000, crc32_le(~0, emi + 0x75000, 395008) ^ ~0, NULL, 0);
	log_rec(4, 0x146800, crc32_le(~0, emi + 0x146800, 119036) ^ ~0, NULL, 0);
	log_rec(7, conn[0x4208 / 4], conn[0x4204 / 4], touched, CONN_SIZE);
	log_rec(8, 0, 0, conn, CONN_SIZE);

	return n;
}

static const struct proc_ops a8sim_proc = {
	.proc_read = a8sim_read,
	.proc_write = a8sim_write,
	.proc_lseek = default_llseek,
};

static int __init a8sim_init(void)
{
	struct resource res[ARRAY_SIZE(regions_res)];
	int i, ret;

	conn = vzalloc(CONN_SIZE);
	touched = vzalloc(CONN_SIZE);
	infra = vzalloc(0x1000);
	scpsys = vzalloc(0x1000);
	topck = vzalloc(0x1000);
	toprgu = vzalloc(0x1000);
	emi = vzalloc(EMI_SIZE);
	logbuf = vzalloc(LOG_SIZE);
	if (!conn || !touched || !infra || !scpsys || !topck || !toprgu ||
	    !emi || !logbuf)
		return -ENOMEM;

	/* state after the vendor boot loader, as the C80 port checks it */
	infra[0x370 / 4] = 0x40;
	scpsys[0] = 1;
	scpsys[0x608 / 4] = fault == 1 ? 0 : 0x20800000;
	scpsys[0x60c / 4] = scpsys[0x610 / 4] = 0x07000000;
	toprgu[0x18 / 4] = 0x1000;
	conn[0xb1010 / 4] = 0x10040101;
	conn[0x2000 / 4] = fault == 7 ? 0x8a10 : 0x8a00;
	conn[0x2004 / 4] = 0x8a00;
	conn[0x2600 / 4] = fault == 2 || fault == 10 ? 0x1d1e : 0;
	conn[0x4208 / 4] = fault == 5 ? 5 : 0;

	init_irq_work(&irq_work, do_irq_work);
	/* no owner, or the driver's request_irq() would pin this module */
	sim_irq = __irq_alloc_descs(-1, 0, 1, 0, NULL, NULL);
	if (sim_irq < 0)
		return sim_irq;
	irq_set_chip_and_handler(sim_irq, &dummy_irq_chip, handle_simple_irq);

	for (i = 0; i < ARRAY_SIZE(regions_res); i++) {
		ret = logic_iomem_add_region(&regions_res[i], region_ops[i]);
		if (ret) {
			pr_err("a8sim: region %pR: %d\n", &regions_res[i], ret);
			return ret;
		}
		regions++;
	}

	proc = proc_create("a8sim", 0600, NULL, &a8sim_proc);

	pdev = platform_device_alloc("mt7626-wmac", -1);
	if (!pdev)
		return -ENOMEM;
	for (i = 0; i < 5; i++)
		res[i] = (struct resource)DEFINE_RES_MEM_NAMED(regions_res[i].start,
				resource_size(&regions_res[i]), regions_res[i].name);
	res[5] = (struct resource)DEFINE_RES_IRQ(sim_irq);
	ret = platform_device_add_resources(pdev, res, 6);
	if (ret)
		return ret;
	pdev->dev.of_node = of_find_compatible_node(NULL, NULL,
						    "mediatek,mt7626-wmac");
	pdev->dev.coherent_dma_mask = DMA_BIT_MASK(32);
	pdev->dev.dma_mask = &pdev->dev.coherent_dma_mask;

	return platform_device_add(pdev);
}

static void __exit a8sim_exit(void)
{
	platform_device_unregister(pdev);
	pr_info("a8sim: driver removed, MCU %s, DMA %s, irq mask %08x\n",
		in_reset ? "in reset" : "STILL RUNNING",
		conn[0x4208 / 4] & 5 ? "STILL ON" : "off", conn[0x4204 / 4]);
}

module_init(a8sim_init);
module_exit(a8sim_exit);
MODULE_DESCRIPTION("MT7626 radio stand-in for User Mode Linux");
MODULE_LICENSE("Dual BSD/GPL");
