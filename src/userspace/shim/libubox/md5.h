/* SPDX-License-Identifier: GPL-2.0-or-later */
/* Minimal stand-in for libubox's md5.h, used only by odhcp6c. */
#ifndef A8_MD5_H
#define A8_MD5_H
#include <stddef.h>
#include <stdint.h>
typedef struct { uint32_t s[4]; uint64_t n; uint8_t b[64]; } md5_ctx_t;
void md5_begin(md5_ctx_t *c);
void md5_hash(const void *p, size_t n, md5_ctx_t *c);
void md5_end(void *out, md5_ctx_t *c);
#endif
