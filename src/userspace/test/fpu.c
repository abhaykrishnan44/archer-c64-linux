/* SPDX-License-Identifier: GPL-2.0-or-later */
/* Control for the lab: one VFP and, with an argument, one NEON instruction. On the test machines (no FPU, like the
 * router's chip) both must die with "illegal instruction" (exit code 132). Never part of the firmware. */
int main(int n, char **v)
{
	(void)v;
	if (n > 1) __asm__(".fpu neon\n vadd.i32 q0, q0, q0");
	else __asm__(".fpu vfpv4\n vadd.f32 s0, s0, s0");
	return 0;
}
