/* The program's instructions where an ESP32 keeps instructions, the rest
   where it keeps data, then a stack of 32 KiB for each of its two
   processors. They are two memories: the processor does not run what is in
   the second, and a real ESP32 reads the first a whole word at a time only,
   so a text there could not be read. */
ENTRY(_start)
MEMORY {
  instructions (rx) : ORIGIN = 0x40080000, LENGTH = 128K
  data (rw) : ORIGIN = 0x3ffb0000, LENGTH = 192K
}
SECTIONS {
  .text : {
    KEEP(*(.vectors)) *(.text.start) *(.literal .literal.* .text .text.*)
    . = ALIGN(4);
  } > instructions
  /* Texts and other constants, then what starts with a value. In one
     piece, and a multiple of 16 bytes long: the ROM reads a program from
     the flash 16 bytes at a time, and says so ("ho 0 tail 12 room 4")
     when a piece ends where the next one's address and length straddle
     two of its reads. */
  .data : {
    *(.rodata .rodata.*) *(.data .data.*)
    . = ALIGN(16);
  } > data
  .bss (NOLOAD) : {
    . = ALIGN(4);
    _bss_start = .;
    *(.bss .bss.*) *(COMMON)
    . = ALIGN(4);
    _bss_end = .;
  } > data
  .stack (NOLOAD) : {
    . += 0x8000;
    . = ALIGN(16);
    _stack_top = .;
    . += 0x8000;
    _second_stack_top = .;
  } > data
  /DISCARD/ : { *(.comment) *(.note*) *(.eh_frame*) }
}
/* The processor finds its vectors by where they are. */
ASSERT(_vectors == ORIGIN(instructions) && _wake == _vectors + 0x340
       && _vectors_end == _vectors + 0x400,
       "the vectors are not where the processor looks for them")
