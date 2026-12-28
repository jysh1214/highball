# Programs for the Raspberry Pi with no operating system under them. The
# .elf files are kept in the repository, so that the examples run without a
# cross compiler; `make` builds them again.
#
# Any AArch64 gcc will do: nothing of its libraries is used.

CROSS ?= aarch64-linux-
CFLAGS = -mcpu=cortex-a72 -mgeneral-regs-only -O2 -ffreestanding -fno-builtin \
	-fno-pic -fno-pie -fno-stack-protector -fno-tree-loop-distribute-patterns -nostdlib -static -Wall -Wextra
LDFLAGS = -T link.ld -no-pie -Wl,--build-id=none -Wl,--no-warn-rwx-segments

all: blink.elf

%.elf: %.c start.S pi.h link.ld Makefile
	$(CROSS)gcc $(CFLAGS) $(LDFLAGS) -o $@ start.S $<

.PHONY: all
