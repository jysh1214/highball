# The example firmware: bare-metal programs for the computer module.
#
#   make            build every program (needs a bare-metal RISC-V GCC)
#   make CROSS=...  with another toolchain prefix
#
# The .elf files are kept in the repository, so that the examples run
# without a cross compiler. Rebuild them after changing a source.

CROSS ?= riscv64-unknown-elf-
CFLAGS = -march=rv64imac_zicsr -mabi=lp64 -mcmodel=medany -O2 -ffreestanding \
	-fno-builtin -fno-tree-loop-distribute-patterns -nostdlib -static -Wall -Wextra
LDFLAGS = -T link.ld -Wl,--build-id=none -Wl,--no-warn-rwx-segments

PROGRAMS = hello blink paint button shell

all: $(PROGRAMS:=.elf)

%.elf: %.c start.S board.h link.ld Makefile
	$(CROSS)gcc $(CFLAGS) $(LDFLAGS) -o $@ start.S $<

clean:
	rm -f $(PROGRAMS:=.elf)

.PHONY: all clean
