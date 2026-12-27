/* SPDX-License-Identifier: GPL-2.0-or-later */
/* wolfSSL build options: TLS 1.2/1.3 client and server for the router's own DNS-over-TLS,
 * block-list download and HTTPS admin page, plus the primitives hostapd needs for WPA2/WPA3-SAE.
 * No OPENSSL_EXTRA compatibility layer: a large share of 2026's wolfSSL CVEs live there. */
#pragma once
#define SINGLE_THREADED
#define WOLFSSL_SMALL_STACK
#define NO_FILESYSTEM
#define NO_WRITEV
#define WOLFSSL_USER_IO_KEEP
#define NO_MAIN_DRIVER
#define NO_ERROR_STRINGS
#define NO_WOLFSSL_MEMORY
#define XMALLOC_USER_NO
#define WOLFSSL_GETRANDOM	/* blocks until the kernel has enough entropy; no weak fallback */

/* math */
#define WOLFSSL_SP_MATH_ALL
#define WOLFSSL_SP_SMALL
#define SP_INT_BITS 4096
#define WOLFSSL_PUBLIC_MP
#define TFM_TIMING_RESISTANT
#define ECC_TIMING_RESISTANT
#define WC_RSA_BLINDING

/* curves */
#define HAVE_ECC
#define ECC_USER_CURVES
#define HAVE_ECC384
#define ECC_SHAMIR
#define HAVE_COMP_KEY
#define WOLFSSL_KEY_GEN
#define HAVE_CURVE25519
#define CURVE25519_SMALL

/* hashes and ciphers */
#define WOLFSSL_SHA384
#define WOLFSSL_SHA512
#define USE_SLOW_SHA256
#define USE_SLOW_SHA512
#define HAVE_HKDF
#define HAVE_AESGCM
#define GCM_SMALL
#define WOLFSSL_AES_SMALL_TABLES
#define WOLFSSL_AES_DIRECT
#define WOLFSSL_AES_COUNTER
#define HAVE_AES_KEYWRAP
#define WOLFSSL_CMAC
#define HAVE_AES_ECB
#define HAVE_CHACHA
#define HAVE_POLY1305
#define HAVE_ONE_TIME_AUTH
#define NO_DES3
#define NO_DSA
#define NO_RC4
#define NO_PKCS7
#ifndef HOSTAP_BUILD	/* hostapd only needs the declaration; the code is unused */
#define NO_DH
#define NO_MD4
#endif
#define NO_PSK

/* RSA: only to check certificates */
#define WC_RSA_PSS
#define WOLFSSL_RSA_PUBLIC_ONLY
#define WOLFSSL_RSA_VERIFY_ONLY_NOT

/* TLS */
#define WOLFSSL_TLS13
#define NO_OLD_TLS
#define WOLFSSL_NO_TLS12_CBC_NOT
#define HAVE_AEAD
#define HAVE_TLS_EXTENSIONS
#define HAVE_SNI
#define HAVE_SUPPORTED_CURVES
#define HAVE_EXTENDED_MASTER
#define HAVE_ENCRYPT_THEN_MAC_NOT
#define NO_SESSION_CACHE
#define HAVE_MAX_FRAGMENT
#define WOLFSSL_ALWAYS_VERIFY_CB
#define WOLFSSL_SYS_CA_CERTS_NOT
#define KEEP_PEER_CERT
#define LARGE_STATIC_BUFFERS_NOT

/* certificates */
#define WOLFSSL_CERT_GEN
#define WOLFSSL_CERT_EXT
#define WOLFSSL_ALT_NAMES
#define WOLFSSL_ASN_TEMPLATE
#define WOLFSSL_BASE64_ENCODE
#define WOLFSSL_DER_LOAD
#define NO_CHECK_PRIVATE_KEY
