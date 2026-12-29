# Programs for the ESP32 that only the tests run, built like the examples'
# own (see ../../../examples/firmware/esp32, whose Makefile says with which
# compiler). The .elf files and the .bin file are kept in the repository.

CROSS ?= xtensa-esp32-elf-
ESPTOOL ?= esptool
BOARD = ../../../examples/firmware/esp32
CFLAGS = -O2 -ffreestanding -fno-builtin -fno-tree-loop-distribute-patterns \
	-mtext-section-literals -nostdlib -static -Wall -Wextra -I$(BOARD)
LDFLAGS = -T $(BOARD)/link.ld -Wl,--build-id=none -Wl,--nmagic

all: pulse.elf steps.elf follow.elf follow2.elf echo.elf edges.elf pulls.elf \
	again.elf watchdog.elf dual.elf strap.elf random.elf fault.elf flash.elf \
	sweep.elf quad.elf beyond.elf registers.elf harmless.elf mistakes.elf \
	mapped.elf products.elf alarms.elf frc.elf turns.elf button.elf

%.elf: %.c $(BOARD)/start.S $(BOARD)/esp32.h $(BOARD)/link.ld Makefile
	$(CROSS)gcc $(CFLAGS) $(LDFLAGS) -o $@ $(BOARD)/start.S $< -lgcc

# A program as Espressif's own tool puts it into a flash: the image that an
# ESP32 has at 0x1000, and what highball itself has to make of the .elf,
# byte for byte. Not made by `make` alone, since it takes that tool: the
# kept file is esptool 5.7.0's (`make pulse.bin` after pulse.c has changed).
%.bin: %.elf
	$(ESPTOOL) --chip esp32 elf2image --flash-mode dio --flash-freq 40m --flash-size 4MB -o $@ $<

.PHONY: all
