# Firmware that only the tests run, built like the examples' own (see
# ../../examples/firmware). The .elf files are kept in the repository.

CROSS ?= riscv64-unknown-elf-
BOARD = ../../examples/firmware
CFLAGS = -march=rv64imac_zicsr -mabi=lp64 -mcmodel=medany -O2 -ffreestanding \
	-fno-builtin -fno-tree-loop-distribute-patterns -nostdlib -static -Wall -Wextra -I$(BOARD)
LDFLAGS = -T $(BOARD)/link.ld -Wl,--build-id=none -Wl,--no-warn-rwx-segments

all: escape.elf orders.elf pulse.elf early-unlink.elf early-open.elf

%.elf: %.c $(BOARD)/start.S $(BOARD)/board.h $(BOARD)/link.ld Makefile
	$(CROSS)gcc $(CFLAGS) $(LDFLAGS) -o $@ $(BOARD)/start.S $<

# All of it assembly, its start included; one source, two requests.
early-unlink.elf: early.S $(BOARD)/link.ld Makefile
	$(CROSS)gcc $(CFLAGS) $(LDFLAGS) -o $@ $<

early-open.elf: early.S $(BOARD)/link.ld Makefile
	$(CROSS)gcc $(CFLAGS) $(LDFLAGS) -DOPEN -o $@ $<

.PHONY: all
