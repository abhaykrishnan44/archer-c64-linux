/* SPDX-License-Identifier: GPL-2.0-only */
/* Just enough of U-Boot to compile its http_upgrade.c as a normal program. */
#ifndef SHIM_COMMON_H
#define SHIM_COMMON_H
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <arpa/inet.h>
typedef unsigned long ulong;
#define DECLARE_GLOBAL_DATA_PTR extern int shim_gd
/* Flash layout of the Archer A8 (table inside its own stock firmware) */
#define CFG_FLASH_BASE 0x60000000	/* real one: 0x30000000; moved out of the way of qemu-arm */
#define CFG_FLASH_SIZE 0x400000
#define FACTORY_BOOT_OFFSET 0x0
#define FACTORY_BOOT_LEN 0x25000
#define FIRMWARE_OFFSET 0x25000
#define FIRMWARE_LEN 0x3c3000
#define FACTORY_INFO_OFFSET 0x3fe000
#define FACTORY_INFO_LEN 0x1000
#define USER_CONFIG_OFFSET 0x3f6000
#define USER_CONFIG_LEN 0x6000
#define BOOTCFG_OFFSET 0
#define BOOTCFG_LEN 0
#define FIRMWARE2_OFFSET 0
#define FIRMWARE2_LEN 0
#define CONFIG_DEFAULT_PRODUCT_ID 0x0C800001
#define WEBFAILSAFE_UPLOAD_RAM_ADDRESS 0x50000000	/* real one: 0x40200000 */
#define WEBFAILSAFE_LOCAL_VALIDATION_IN_RAM
#define WEBFAILSAFE_PROGRESS_START 0
#define WEBFAILSAFE_PROGRESS_TIMEOUT 1
#define WEBFAILSAFE_PROGRESS_UPLOAD_READY 2
#define WEBFAILSAFE_PROGRESS_UPGRADE_READY 3
#define WEBFAILSAFE_PROGRESS_UPGRADE_FAILED 4
#define WEBFAILSAFE_PROGRESS_UPGRADE_ABORTED 5
#define milisecdelay(x) ((void)0)
#define all_leds_on(x) ((void)0)
#endif
