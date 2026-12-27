/* SPDX-License-Identifier: GPL-2.0-or-later */
/* TLS library self test on the build machine (qemu-arm): context, certificate, RNG. */
#include "../a8/c/tls_shim.c"
#include <stdio.h>
int main(int c, char **v)
{
	WC_RNG r; printf("rng %d\n", wc_InitRng(&r));
	ecc_key k; wc_ecc_init(&k); printf("key %d\n", wc_ecc_make_key(&r, 32, &k));
	unsigned char key[256], cert[1024], san[] = {0x30, 3, 0x82, 1, 'a'}; int kn = 256, cn = 1024;
	printf("gencert %d", a8_gencert("router", san, 5, key, &kn, cert, &cn)); printf(" key %d cert %d\n", kn, cn);
	Cert ct; wc_InitCert(&ct); strcpy(ct.subject.commonName, "x"); ct.sigType = CTC_SHA256wECDSA; ct.daysValid = 10; ct.selfSigned = 1;
	int n = wc_MakeCert(&ct, cert, 1024, NULL, &k, &r); printf("MakeCert %d\n", n); if (n > 0) printf("Sign %d\n", wc_SignCert(ct.bodySz, ct.sigType, cert, 1024, NULL, &k, &r));
	void *s = a8_ctx_server(cert, cn, key, kn); printf("server ctx %d\n", !!s);
	static unsigned char roots[99999]; FILE *f = fopen(v[1], "rb"); n = fread(roots, 1, sizeof roots, f); void *cl = a8_ctx_client(roots, n); printf("client ctx %d tls %d\n", !!cl, !!a8_tls_new(cl, 0, "x.example", 0));
	WOLFSSL_CTX *q = wolfSSL_CTX_new(wolfSSLv23_client_method()); printf("ctx %p\n", (void *)q); printf("load %d\n", wolfSSL_CTX_load_verify_buffer(q, roots + 2, roots[0] << 8 | roots[1], WOLFSSL_FILETYPE_ASN1));
	return 0;
}
