# Programs for the ESP32 with nothing under them: no operating system, and
# none of Espressif's libraries or its bootloader. The .elf files are kept
# in the repository, so that the examples run without a cross compiler;
# `make` builds them again.
#
# It takes Espressif's compiler for the ESP32: xtensa-esp32-elf-gcc of their
# xtensa-esp-elf toolchain (not its plain xtensa-esp-elf-gcc, which compiles
# for another processor). The kept files were made by the toolchain's
# release 16.2.0_20261109, which is GCC 16.2.0: that compiler makes these
# same bytes of these sources wherever it is run, and another compiler makes
# others. Of its libraries only libgcc is used, for what the processor
# cannot do in one instruction (dividing 64 bits, say).

CROSS ?= xtensa-esp32-elf-
CFLAGS = -O2 -ffreestanding -fno-builtin -fno-tree-loop-distribute-patterns \
	-mtext-section-literals -nostdlib -static -Wall -Wextra
LDFLAGS = -T link.ld -Wl,--build-id=none -Wl,--nmagic

all: blink.elf

%.elf: %.c start.S esp32.h link.ld Makefile
	$(CROSS)gcc $(CFLAGS) $(LDFLAGS) -o $@ start.S $< -lgcc

.PHONY: all
