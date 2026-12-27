/* SPDX-License-Identifier: GPL-2.0-only */
/* Register model of the MT7626 blocks and the RTL8367S that Ethernet start-up
 * touches. The same code runs under the A8's stock U-Boot (Unicorn) and inside a
 * QEMU test kernel, so that both write sequences can be compared.
 * It is a bookkeeping model: it proves WHAT software writes, not that the
 * hardware reacts. MODEL_LOG(fmt, ...) and u32/u16 come from the includer. */
#ifndef A8_MODEL_H
#define A8_MODEL_H

#define M_SLOTS 4096
static u32 m_key[M_SLOTS], m_val[M_SLOTS];
static u16 m_sw[0x10000], m_phy[32][0x1000], m_sds[32][256];
static u16 m_lat[32];		/* registers of MDIO address 29 (switch) */
static u32 m_dropped;
static u16 m_id = 0x6367;	/* switch chip id */
static int m_eth_on;		/* ETHSYS already powered at the start */
static u16 m_option = 1;	/* chip option: picks the SerDes tuning */

static u32 *m_slot(u32 pa)
{
	u32 i = (pa * 2654435761u) >> 20, n;

	for (n = 0; n < M_SLOTS; n++, i = (i + 1) % M_SLOTS) {
		if (m_key[i] == pa)
			return &m_val[i];
		if (!m_key[i]) {
			m_key[i] = pa;
			return &m_val[i];
		}
	}
	m_dropped++;
	return &m_val[0];
}

static void m_phy_write(u32 p, u32 r, u16 v)
{
	m_phy[p][r] = r == 0x200 ? v & ~0x8200 : v;	/* BMCR: reset, restart clear */
}

static void m_sw_write(u32 a, u16 v)
{
	u32 p, r;

	m_sw[a] = v;
	if (a >= 0x2000 && a < 0x20a0) {	/* direct window to PHY registers */
		p = (a - 0x2000) >> 5;
		r = 0x200 + (a & 31);
		m_phy_write(p, r, v);
		MODEL_LOG("PHY p%u ocp %04x %04x\n", p, r * 2 + 0xa000, v);
		return;
	}
	if (a == 0x1f00) {			/* PHY (OCP) command */
		u32 ocp = (m_sw[0x1f02] & 0x1f) << 1 | ((m_sw[0x1f02] >> 8) & 0xf) << 6;

		p = (m_sw[0x1f02] >> 5) & 7;
		ocp |= (m_sw[0x1d15] & 0xfc0) << 4;
		r = ocp >> 1 & 0xfff;
		if (v & 1) {
			if (v & 2) {
				m_phy_write(p, r, m_sw[0x1f03]);
				MODEL_LOG("PHY p%u ocp %04x %04x\n", p, ocp, m_sw[0x1f03]);
			} else {
				m_sw[0x1f04] = m_phy[p][r];
			}
		}
		m_sw[a] = 0;
		return;
	}
	if (a == 0x1f02 || a == 0x1f03 || a == 0x1d15)
		return;
	if (a == 0x6600) {			/* SerDes command */
		p = m_sw[0x6601] >> 8 & 31;
		r = m_sw[0x6601] & 0xff;
		if ((v & 0xc0) == 0xc0) {
			m_sds[p][r] = m_sw[0x6602];
			MODEL_LOG("SDS %02x:%02x %04x (cmd %04x)\n", p, r, m_sw[0x6602], v);
		} else if (v & 0x80) {
			m_sw[0x6602] = m_sds[p][r];
		}
		return;
	}
	if (a == 0x6601 || a == 0x6602)
		return;
	MODEL_LOG("SW %04x %04x\n", a, v);
	if (a == 0x0500)			/* table: writes find a slot */
		m_sw[0x0502] = v & 8 ? 1u << 12 : 0;
	if (a == 0x1322 && (v & 1)) {		/* chip reset, clears itself */
		m_sw[a] = 0;
		MODEL_LOG("# switch chip reset\n");
	}
}

static u16 m_sw_read(u32 a)
{
	if (a == 0x1300)
		return m_sw[0x13c2] == 0x0249 ? m_id : 0;
	if (a == 0x1301)
		return m_sw[0x13c2] == 0x0249 ? 0x00a0 : 0;
	if (a == 0x13c1)
		return m_sw[0x13c0] == 0x0249 ? m_option : 0;
	if (a == 0x1f01)
		return 0;
	if (a >= 0x2000 && a < 0x20a0)
		return m_phy[(a - 0x2000) >> 5][0x200 + (a & 31)];
	return m_sw[a];
}

static u16 m_mdio(u32 p, u32 r, int wr, u16 v)
{
	if (p != 29) {				/* nothing else on the bus */
		if (wr)
			MODEL_LOG("MDIO %u.%u %04x (nobody there)\n", p, r, v);
		return 0xffff;
	}
	if (!wr)
		return m_lat[r];
	m_lat[r] = v;
	if (r == 21 && (v & 3) == 1)
		m_lat[25] = m_sw_read(m_lat[23]);
	else if (r == 21 && (v & 3) == 3)
		m_sw_write(m_lat[23], m_lat[24]);
	return 0;
}

/* On the chip an access to an unpowered or bus-protected block can hang. */
static void m_powered(u32 pa)
{
	u32 c = *m_slot(0x100062e0);

	if (pa >> 24 == 0x1b && ((c & 0xf1f) != 0xd || *m_slot(0x10000220) & 0x20008))
		MODEL_LOG("# HANG: %08x touched with ETHSYS off (%04x)\n", pa, c);
}

static u32 model_read(u32 pa)
{
	u32 v = *m_slot(pa), c;

	m_powered(pa);

	switch (pa) {
	case 0x1000660c:			/* SPM power status */
	case 0x10006610:
		c = *m_slot(0x100062e0);
		return (c & (pa == 0x1000660c ? 4 : 8)) ? 1u << 24 : 0;
	case 0x100062e0:			/* SRAM ack follows power down */
		return (v & ~0xf000u) | ((v & 0xf00) << 4);
	case 0x10000228:			/* bus protection status */
		return *m_slot(0x10000220);
	}
	return v;
}

/* mask: bytes written, already shifted into the 32 bit word at pa */
static void model_write(u32 pa, u32 v, u32 mask)
{
	u32 *s = m_slot(pa), *c;

	m_powered(pa);
	if (pa != 0x1b100a20 && pa != 0x1b101a18)
		v = (*s & ~mask) | (v & mask);
	if (pa == 0x1b110004) {			/* MDIO master */
		if (v & 0x80000000u) {
			u32 p = v >> 20 & 31, r = v >> 25 & 31;

			if ((v >> 18 & 3) == 1)
				m_mdio(p, r, 1, v);
			else
				v = (v & ~0xffffu) | m_mdio(p, r, 0, 0);
		}
		*s = v & 0x7fffffffu;
		return;
	}
	if ((pa & ~0xffu) == 0x10217000 || (pa & ~0xffu) == 0x10217100) {
		u32 o = pa & 0xfc;		/* set and clear aliases */

		if ((o & 0xc) == 4 || (o & 0xc) == 8) {
			u32 *t = m_slot(pa & ~0xcu);

			*t = (o & 0xc) == 4 ? *t | v : *t & ~v;
			MODEL_LOG("W %08x %08x\n", pa & ~0xcu, *t);
			return;
		}
	}
	if (pa == 0x1b100a20 || pa == 0x1b101a18) {	/* interrupt status: write 1 to clear */
		*s &= ~v;
		return;
	}
	/* clock gate registers with separate set, clear and status words */
	if (pa == 0x10000040 || pa == 0x10000044)
		c = m_slot(0x10000048), *c = pa & 4 ? *c & ~v : *c | v;
	else if (pa >= 0x10002008 && pa <= 0x10002014)
		c = m_slot(0x10002018 + (pa & 4)),
		*c = pa >= 0x10002010 ? *c & ~v : *c | v;
	*s = v;
	MODEL_LOG("W %08x %08x\n", pa, v);
}

static void model_init(void)
{
	int p;

	*m_slot(0x10000220) = 0x00020008;	/* ETHSYS bus protection on */
	*m_slot(0x100062e0) = 0x00000f12;	/* domain off, SRAM down, isolated */
	if (m_eth_on) {
		*m_slot(0x10000220) = 0;
		*m_slot(0x100062e0) = 0x0000000d;
	}
	*m_slot(0x1b1280e8) = 0x10;		/* SGMII PHY powered down */
	*m_slot(0x1b128000) = 0x1140;		/* negotiation on after reset */
	*m_slot(0x1b128004) = 0x4d544950;	/* "MTIP", read on C80 hardware */
	*m_slot(0x1b128020) = 0x31120103;
	*m_slot(0x1b130004) = 0x4d544950;
	*m_slot(0x1b128014) = *m_slot(0x1b130014) = 0x00010000;	/* version 1 */
	m_sw[0x1d11] = 0x1000;			/* C80 hardware ends at 1f00 */
	for (p = 0; p < 5; p++) {
		u32 b = 0xa400 >> 1 & 0xfff;

		m_phy[p][b + 0] = 0x1940;	/* as factory code leaves it: power down */
		m_phy[p][b + 1] = 0x7949;
		m_phy[p][b + 2] = 0x001c;
		m_phy[p][b + 3] = 0xc942;
		m_phy[p][b + 4] = 0x0de1;
		m_phy[p][b + 9] = 0x0200;
		m_sw[0x130f] |= 0x20;		/* worst case: global PHY power down */
		m_phy[p][b + 15] = 0x2000;
		if (p == 1) {			/* a gigabit partner on port 1 */
			m_phy[p][b + 1] = 0x796d;
			m_phy[p][b + 5] = 0xc5e1;
			m_phy[p][b + 10] = 0x3c00;
			m_phy[p][0xa434 >> 1 & 0xfff] = 0x002e;	/* GENSTAT: link, 1000, full */
		}
	}
}
#endif
