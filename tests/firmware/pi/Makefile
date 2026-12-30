# Programs for the Raspberry Pi that only the tests run, built like the
# examples' own (see ../../../examples/firmware/pi). The .elf files and the
# .img file are kept in the repository.

CROSS ?= aarch64-linux-
BOARD = ../../../examples/firmware/pi
CFLAGS = -mcpu=cortex-a72 -mgeneral-regs-only -O2 -ffreestanding -fno-builtin \
	-fno-pic -fno-pie -fno-stack-protector -fno-tree-loop-distribute-patterns -nostdlib -static -Wall -Wextra -I$(BOARD)
LDFLAGS = -T $(BOARD)/link.ld -no-pie -Wl,--build-id=none -Wl,--no-warn-rwx-segments

all: pulse.elf again.elf restart.elf echo.elf follow.elf sweep.elf doze.elf off.elf random.elf card.elf tree.img

%.elf: %.c $(BOARD)/start.S $(BOARD)/pi.h $(BOARD)/link.ld Makefile
	$(CROSS)gcc $(CFLAGS) $(LDFLAGS) -o $@ $(BOARD)/start.S $<

# A kernel: no ELF file but the bare image, and with a beginning of its own.
%.img: %.c $(BOARD)/pi.h $(BOARD)/link.ld Makefile
	$(CROSS)gcc $(CFLAGS) $(LDFLAGS) -o $@.elf $<
	$(CROSS)objcopy -O binary $@.elf $@
	rm $@.elf

.PHONY: all
