/*
 * An ESP32 in QEMU, in step with a breadboard.
 *
 * This is the QEMU side of highball's co-simulation of an ESP32 on its
 * development board (an ESP32-DevKitC, whose module is an ESP32-WROOM-32E):
 * one device, `highball-bridge`, added with `-device` to the `esp32` machine
 * of Espressif's QEMU. It is built into that QEMU as hw/xtensa/highball.c,
 * and the patches that lie beside this file are applied to it (see
 * third-party/build-qemu-esp32.sh). The other end is in
 * crates/highball-cosim/src. The device that does the same for a Raspberry
 * Pi, in another QEMU, is ../bridge.c: the conversation with the board is
 * that one's, and so is the way of keeping time.
 *
 * It does five things that the machine does not:
 *
 * The pins. Espressif's machine has the registers of an ESP32's pins in
 * name only: one of them answers (how the chip was strapped when it
 * started), the rest read 0 and forget what is written. The bridge lays its
 * own model over the three blocks of registers that an ESP32 keeps its pins
 * in, each at both of its addresses: the GPIO block (what a pad drives and
 * reads, its interrupts, and the matrix that joins pads to peripherals),
 * IO_MUX (what a pad is for, whether it reads, and the pulls of the pads
 * that are digital only) and the pads' part of the RTC block (the pulls of
 * the other pads, and a second way of driving and reading them). A pad
 * drives the board as a plain GPIO only, the GPIO block's or the RTC
 * block's: what a peripheral would send to a pad is not sent.
 *
 * Time. The machine runs only when the board says so and exactly as far
 * as it says. That is done with a timer on QEMU's virtual clock, which
 * under `-icount shift=2,sleep=off` counts four nanoseconds an instruction
 * and skips ahead when every processor sleeps: when the timer goes, the
 * bridge stops everything (it holds QEMU's lock while it waits) and
 * reports to the board. A sleeping machine stops there too, because the
 * skip goes no further than the next timer, and this one is the next.
 * QEMU is started with -S, its processors held, and the bridge lets them
 * go itself.
 *
 * Two processors. An ESP32 has two, and its firmware starts the second and
 * waits for it: there is no leaving one out, as is done for a Pi's other
 * three. QEMU runs them in turn, each for a share of the time to the next
 * timer, whichever timer that is, the board's among them: so the same
 * firmware would run otherwise for a board that cut its time up otherwise.
 * 0001-one-processor-a-slice.patch makes QEMU give each slice of the
 * machine's time to one processor, by the clock alone: the first slice to
 * the first processor, the next to the second, and so on, whether or not
 * the one whose turn it is has anything to do. The bridge's part is to say
 * how long a slice is. (The patch also has the clock skip by whole
 * instructions only, so that it is at the end of a slice, to the
 * nanosecond, whenever the bridge is to stop there.)
 *
 * Resets. Firmware resets the chip, or one of its processors, to start
 * again, or a watchdog does it. That is the machine's doing and stays
 * inside QEMU; what the bridge has to know is which resets reach the pins.
 * One of the chip's digital part puts the GPIO block and IO_MUX back as
 * they are at power-on and leaves what the RTC block keeps; one of a
 * processor alone leaves the pins as they are. (The reset button of the
 * board is not seen here at all: the board ends this QEMU and starts
 * another.)
 *
 * The console. What is typed arrives at stops and is handed to the first
 * serial port there, so that it happens at a known moment of the machine's
 * time and not whenever a socket delivers; and a byte at a time, no faster
 * than a serial line would bring it.
 *
 * The conversation, over a Unix socket, in lines of text:
 *
 *   machine: hello 2 <nanoseconds in a slice>
 *   machine: o <time> <drives> <high> <pulled up> <pulled down>
 *            (hex but for the time, bit n for GPIOn; one line for every
 *            change of the pins, each with the moment it happened)
 *   machine: t <time> <bytes the serial port can take>      (stopped)
 *   board:   key <bytes, hex>           -> machine: k <bytes taken>
 *   board:   screen                     -> machine: s 0 0   (it has none)
 *   board:   run <until> <levels, hex>
 *   ...
 *   machine: x <time> gone              (QEMU is going)
 *
 * Times are nanoseconds of the machine's clock, which is cut into slices
 * of equal length from its start. The machine stops when it gets to
 * <until>, or at the end of the slice in which its pins first changed
 * (which is the moment itself, if the last instruction of a slice changed
 * them), whichever is sooner. <levels> is what the board presents on GPIO0
 * to GPIO39, read for the whole of the run. A board that only ever says to
 * run to the end of a slice has a machine that only ever stops between
 * slices, and reads its pins at the same moments however time was cut up.
 */

#include "qemu/osdep.h"
#include "qemu/error-report.h"
#include "qemu/main-loop.h"
#include "qemu/module.h"
#include "qemu/timer.h"
#include "qapi/error.h"
#include "sysemu/cpu-timers.h"
#include "sysemu/reset.h"
#include "sysemu/runstate.h"
#include "sysemu/sysemu.h"
#include "block/block.h"
#include "exec/address-spaces.h"
#include "exec/memory.h"
#include "hw/irq.h"
#include "hw/qdev-properties.h"
#include "hw/resettable.h"
#include "hw/xtensa/esp32.h"
#include "chardev/char.h"
#include "qom/object.h"

#include <sys/socket.h>
#include <sys/un.h>

#define TYPE_HIGHBALL_BRIDGE "highball-bridge"
OBJECT_DECLARE_SIMPLE_TYPE(HighballState, HIGHBALL_BRIDGE)

/* A slice of the machine's time: changes of the pins within one are told
 * together, at its end, and one processor has the whole of it. */
#define HB_SLICE_NS 5000
/* The time a byte takes on the console's line: ten bits at 115200 baud,
 * which is what the ROM sets the first serial port to, and nearly all
 * firmware after it. */
#define HB_BYTE_NS 86806

/* An ESP32 numbers its pads GPIO0 to GPIO39 and has thirty-four of them:
 * there is no 20, no 24 and no 28 to 31. */
#define HB_PADS 40
#define HB_ALL ((1ULL << HB_PADS) - 1)
#define HB_REAL 0xff0eefffffULL
/* Those with a driver and pulls: GPIO34 to GPIO39 can only read. */
#define HB_OUTPUTS 0x030eefffffULL
/* Those that the board gets to: not GPIO6 to GPIO11, which the module's
 * flash chip is on, nor GPIO37 and GPIO38, which end inside the module. */
#define HB_BOARD 0x9f0eeff03fULL
/* Those that are a GPIO from the start (IO_MUX's function 0). The others
 * are the serial port's, the debugger's and an SD card's until they are
 * given function 2, which is "GPIO" on every pad. */
#define HB_GPIO_AT_FIRST 0xff0eef0035ULL
/* After a reset: those that read, and the digital ones that are pulled
 * up. (The RTC block's pads have their pulls in its registers.) */
#define HB_READ_AT_RESET 0x0000efffffULL
#define HB_UP_AT_RESET 0x0000000feaULL

/* The GPIO block: ESP-IDF's soc/gpio_reg.h, and chapter 6 of the ESP32
 * Technical Reference Manual. OUT, ENABLE and STATUS hold a bit a pad, the
 * first thirty-two pads in one register and the rest in a second, and
 * each of the six is followed by two registers that set bits of it and
 * clear them. */
#define GPIO_BT_SELECT 0x000
#define GPIO_OUT 0x004
#define GPIO_OUT1 0x010
#define GPIO_SDIO_SELECT 0x01c
#define GPIO_ENABLE 0x020
#define GPIO_ENABLE1 0x02c
#define GPIO_STRAP 0x038
#define GPIO_IN 0x03c
#define GPIO_IN1 0x040
#define GPIO_STATUS 0x044
#define GPIO_STATUS1 0x050
#define GPIO_ACPU_INT 0x060             /* five views of STATUS */
#define GPIO_ACPU_INT1 0x074            /* and five of STATUS1 */
#define GPIO_PIN0 0x088                 /* a register a pad */
#define GPIO_CALI_CONF 0x128
#define GPIO_FUNC0_IN_SEL_CFG 0x130     /* one for each input of a peripheral */
#define GPIO_FUNC0_OUT_SEL_CFG 0x530    /* a register a pad */
#define GPIO_SIGMADELTA0 0xf00
#define GPIO_SIZE 0x1000

/* GPIO_PINn. */
#define PIN_PAD_DRIVER (1u << 2)        /* an open drain: drives only 0 */
#define PIN_INT_TYPE 7                  /* three bits: what sets STATUS */
#define PIN_INT_ENA 13                  /* five bits: where that goes */
#define PIN_BITS 0x0003ff84
enum { HB_NEVER, HB_RISING, HB_FALLING, HB_EITHER, HB_LOW, HB_HIGH };
/* The five bits of INT_ENA, in the order of the five views of STATUS:
 * the second processor's interrupt and the one it cannot mask, the same
 * two of the first processor, and an SD card's host. */
enum { TO_APP = 1, TO_APP_NMI = 2, TO_PRO = 4, TO_PRO_NMI = 8, TO_SDIO = 16 };

/* GPIO_FUNCn_OUT_SEL_CFG: which signal a pad sends. */
#define OUT_SEL 0x1ff
#define SIG_GPIO_OUT 0x100              /* none of a peripheral's: OUT's bit */
#define OUT_INV_SEL (1u << 9)
#define OEN_INV_SEL (1u << 11)
#define OUT_SEL_BITS 0xfff

/* IO_MUX: soc/io_mux_reg.h. A register a pad, after one for clocks. */
#define IO_MUX_PIN_CTRL 0x00
#define IO_MUX_SIZE 0x1000
#define FUN_WPD (1u << 7)               /* pulled down */
#define FUN_WPU (1u << 8)               /* pulled up */
#define FUN_IE (1u << 9)                /* reads */
#define FUN_DRV 10                      /* two bits: how hard it drives */
#define MCU_SEL 12                      /* three bits: what the pad is for */
#define IO_MUX_BITS 0x7fff

/* The pads' part of the RTC block: soc/rtc_io_reg.h. Eighteen pads, of
 * which the first is bit 14 of the registers that hold a bit a pad. */
#define RTC_GPIO_OUT 0x00               /* each of these three is followed */
#define RTC_GPIO_ENABLE 0x0c            /* by two that set and clear bits */
#define RTC_GPIO_STATUS 0x18            /* of it */
#define RTC_GPIO_IN 0x24
#define RTC_GPIO_PIN0 0x28              /* a register a pad */
#define RTC_IO_DATE 0xc8
#define RTC_IO_SIZE 0x400
#define RTC_PADS 18
#define RTC_FIRST 14
#define RTC_ALL 0xffffc000
#define RTC_REGS (RTC_IO_DATE / 4 + 1)

/* What the machine means to reset next, as hw/xtensa/esp32.c has it and
 * keeps to itself: bits of Esp32SocState.requested_reset. */
#define ESP32_SOC_RESET_PERIPH 0x4
#define ESP32_SOC_RESET_RTC 0x8

/* A register that is only kept: the bits of it that can be written, and
 * what it holds after a reset. */
typedef struct HbReg {
    uint32_t bits;
    uint32_t reset;
} HbReg;

/* The RTC block's registers, by their place in it. The pulls that seven
 * pads start with are here: GPIO0, GPIO14 and GPIO15 up, GPIO2, GPIO4,
 * GPIO12 and GPIO13 down. */
static const HbReg hb_rtc_regs[RTC_REGS] = {
    [RTC_GPIO_OUT / 4] = { RTC_ALL, 0 },
    [RTC_GPIO_ENABLE / 4] = { RTC_ALL, 0 },
    [RTC_GPIO_STATUS / 4] = { RTC_ALL, 0 },
    [RTC_GPIO_PIN0 / 4 ... RTC_GPIO_PIN0 / 4 + RTC_PADS - 1] = { 0x784, 0 },
    [0x70 / 4] = { 0x03ffffff, 0 },             /* RTC_DEBUG_SEL */
    [0x74 / 4] = { 0xffffffff, 0 },             /* DIG_PAD_HOLD */
    [0x78 / 4] = { 0xc0000000, 0 },             /* HALL_SENS */
    [0x7c / 4] = { 0xfffffff0, 0 },             /* SENSOR_PADS: GPIO36 to 39 */
    [0x80 / 4] = { 0xfffc0000, 0 },             /* ADC_PAD: GPIO34, 35 */
    [0x84 / 4] = { 0xfffffc00, 0x80000000 },    /* PAD_DAC1: GPIO25 */
    [0x88 / 4] = { 0xfffffc00, 0x80000000 },    /* PAD_DAC2: GPIO26 */
    [0x8c / 4] = { 0xfffffffe, 0x84100010 },    /* XTAL_32K_PAD: GPIO33, 32 */
    [0x90 / 4] = { 0xff800000, 0x66000000 },    /* TOUCH_CFG */
    [0x94 / 4] = { 0xfbfff000, 0x52000000 },    /* TOUCH_PAD0: GPIO4 */
    [0x98 / 4] = { 0xfbfff000, 0x4a000000 },    /* TOUCH_PAD1: GPIO0 */
    [0x9c / 4] = { 0xfbfff000, 0x52000000 },    /* TOUCH_PAD2: GPIO2 */
    [0xa0 / 4] = { 0xfbfff000, 0x4a000000 },    /* TOUCH_PAD3: GPIO15 */
    [0xa4 / 4] = { 0xfbfff000, 0x52000000 },    /* TOUCH_PAD4: GPIO13 */
    [0xa8 / 4] = { 0xfbfff000, 0x52000000 },    /* TOUCH_PAD5: GPIO12 */
    [0xac / 4] = { 0xfbfff000, 0x4a000000 },    /* TOUCH_PAD6: GPIO14 */
    [0xb0 / 4] = { 0xfbfff000, 0x42000000 },    /* TOUCH_PAD7: GPIO27 */
    [0xb4 / 4] = { 0x03f80000, 0x02000000 },    /* TOUCH_PAD8 */
    [0xb8 / 4] = { 0x03f80000, 0x02000000 },    /* TOUCH_PAD9 */
    [0xbc / 4] = { 0xf8000000, 0 },             /* EXT_WAKEUP0 */
    [0xc0 / 4] = { 0xf8000000, 0 },             /* XTL_EXT_CTR */
    [0xc4 / 4] = { 0xff800000, 0 },             /* SAR_I2C_IO */
    [RTC_IO_DATE / 4] = { 0x0fffffff, 0x01603160 },
};

/* The eighteen pads that the RTC block can take over, in its order: which
 * pad each is, its register there, and where in that register it says
 * that the RTC block has the pad (MUX_SEL), what the pad then is (FUN_SEL,
 * two bits, 0 for a GPIO), that it reads (FUN_IE), and that it is pulled
 * up (RUE) and down (RDE): 0 where a pad has no pulls. */
typedef struct HbRtcPad {
    uint8_t gpio;
    uint8_t at;
    uint8_t mux, fun, ie, up, down;
} HbRtcPad;

static const HbRtcPad hb_rtc_pads[RTC_PADS] = {
    { 36, 0x7c, 27, 22, 19, 0, 0 },
    { 37, 0x7c, 26, 17, 14, 0, 0 },
    { 38, 0x7c, 25, 12, 9, 0, 0 },
    { 39, 0x7c, 24, 7, 4, 0, 0 },
    { 34, 0x80, 29, 26, 23, 0, 0 },
    { 35, 0x80, 28, 21, 18, 0, 0 },
    { 25, 0x84, 17, 15, 11, 27, 28 },
    { 26, 0x88, 17, 15, 11, 27, 28 },
    { 33, 0x8c, 18, 15, 11, 27, 28 },
    { 32, 0x8c, 17, 9, 5, 22, 23 },
    { 4, 0x94, 19, 17, 13, 27, 28 },
    { 0, 0x98, 19, 17, 13, 27, 28 },
    { 2, 0x9c, 19, 17, 13, 27, 28 },
    { 15, 0xa0, 19, 17, 13, 27, 28 },
    { 13, 0xa4, 19, 17, 13, 27, 28 },
    { 12, 0xa8, 19, 17, 13, 27, 28 },
    { 14, 0xac, 19, 17, 13, 27, 28 },
    { 27, 0xb0, 19, 17, 13, 27, 28 },
};

/* Which pad each of IO_MUX's registers is for: they are not in the order
 * of the pads. (The first is no pad's, and two are for pads that this
 * chip has not got.) */
static const int8_t hb_mux_pads[] = {
    -1, 36, 37, 38, 39, 34, 35, 32, 33, 25, 26, 27, 14, 12, 13, 15, 2, 0, 4,
    16, 17, 9, 10, 11, 6, 7, 8, 5, 18, 19, 20, 21, 22, 3, 1, 23, 24,
};

/* The sigma-delta modulators at the end of the GPIO block: eight of them,
 * a clock gate, a switch and a date. They are kept, and do nothing. */
static const HbReg hb_sigma_delta_regs[] = {
    [0 ... 7] = { 0xffff, 0xff00 },
    { 0x80000000, 0 },
    { 0x80000000, 0 },
    { 0x0fffffff, 0x01506190 },
};

/* The three blocks, and where the chip has each: there, and a second time
 * as far from 0x60000000 as it is from 0x3ff40000. */
enum { HB_GPIO, HB_IO_MUX, HB_RTC_IO, HB_BLOCKS };

static const struct {
    const char *name;
    hwaddr at;
    hwaddr size;
} hb_blocks[HB_BLOCKS] = {
    [HB_GPIO] = { "highball-gpio", DR_REG_GPIO_BASE, GPIO_SIZE },
    [HB_IO_MUX] = { "highball-io-mux", DR_REG_IO_MUX_BASE, IO_MUX_SIZE },
    [HB_RTC_IO] = { "highball-rtc-io", DR_REG_RTCIO_BASE, RTC_IO_SIZE },
};

typedef struct HbBlock {
    HighballState *of;
    MemoryRegion mmio;          /* over the machine's own registers */
    MemoryRegion again;         /* and over their second address */
} HbBlock;

struct HighballState {
    DeviceState parent_obj;

    /* Where the board is, and which serial port is the console's. */
    char *socket;
    char *console;

    Esp32SocState *soc;
    HbBlock block[HB_BLOCKS];
    qemu_irq irq[2];            /* the pins' interrupt, and the unmaskable */
    QEMUTimer *lease;           /* when the board said to stop */
    QEMUTimer *slice;           /* the end of the slice the pins changed in */
    QEMUTimer *still;           /* due at once, for as long as a stop lasts */
    Notifier going;
    int64_t line_free;          /* when the last byte typed has arrived */
    uint32_t resetting;         /* what the reset under way takes with it */

    /* The GPIO block. */
    uint64_t out;               /* what each pad drives when it is a GPIO */
    uint64_t enable;            /* and whether */
    uint64_t status;            /* the pads whose interrupt has happened */
    uint32_t pin[HB_PADS];
    uint16_t out_sel[HB_PADS];
    uint8_t in_sel[256];
    uint32_t bt_select, sdio_select, cali_conf;
    uint32_t sigma_delta[ARRAY_SIZE(hb_sigma_delta_regs)];
    /* IO_MUX: its registers for the pads, each under its pad's number. */
    uint32_t pin_ctrl;
    uint16_t pad[HB_PADS];
    /* The RTC block's pads: its registers as they lie. */
    uint32_t rtc[RTC_REGS];

    uint64_t board;             /* what the board presents */
    uint64_t level;             /* what each pad reads */

    int fd;
    char in[512];
    size_t in_len;
    GString *report;
    uint64_t told[4];
    bool told_any;
};

/* ------------------------------------------------------- the board's end */

/* The board has gone, and this machine goes with it: at once, with nothing
 * of QEMU's own to wind up but this. The flash chip sends what the firmware
 * erases and programs on to its image without waiting for it to arrive,
 * and the image is the board's to keep: whatever the firmware had written
 * when the machine last stopped is to be in it, however soon after that
 * the board went. */
static G_NORETURN void hb_gone(void)
{
    bdrv_drain_all();
    _exit(0);
}

static void hb_send(HighballState *s, const char *data, size_t len)
{
    while (len > 0) {
        ssize_t n = write(s->fd, data, len);
        if (n < 0 && errno == EINTR) {
            continue;
        }
        if (n <= 0) {
            /* Nobody there any more: nothing left to simulate for. */
            hb_gone();
        }
        data += n;
        len -= n;
    }
}

/* The next line from the board, without its end; false if there is none. */
static bool hb_line(HighballState *s, char *line, size_t cap)
{
    for (;;) {
        char *end = memchr(s->in, '\n', s->in_len);
        if (end) {
            size_t len = end - s->in;
            if (len >= cap) {
                return false;
            }
            memcpy(line, s->in, len);
            line[len] = '\0';
            s->in_len -= len + 1;
            memmove(s->in, end + 1, s->in_len);
            return true;
        }
        if (s->in_len == sizeof s->in) {
            return false;
        }
        ssize_t n = read(s->fd, s->in + s->in_len, sizeof s->in - s->in_len);
        if (n < 0 && errno == EINTR) {
            continue;
        }
        if (n <= 0) {
            return false;
        }
        s->in_len += n;
    }
}

/* ----------------------------------------------------------------- pins */

/* Say what the board's pads do, if it is not what was last said. */
static void hb_tell_pins(HighballState *s, const uint64_t now[4])
{
    int64_t time;

    if (s->told_any && memcmp(now, s->told, sizeof s->told) == 0) {
        return;
    }
    memcpy(s->told, now, sizeof s->told);
    s->told_any = true;
    time = qemu_clock_get_ns(QEMU_CLOCK_VIRTUAL);
    g_string_append_printf(s->report, "o %" PRId64 " %" PRIx64 " %" PRIx64
                           " %" PRIx64 " %" PRIx64 "\n",
                           time, now[0], now[1], now[2], now[3]);
    if (!timer_pending(s->slice)) {
        /* The end of the slice it happened in. The last instruction of a
         * slice ends with the slice, and what it does is of that slice
         * and not of the next: the stop is then at this very moment,
         * before anything else runs. (Were it a slice later, the board
         * would hear of the change there, or here if it happened to have
         * said to stop here: and the other processor, whose slice comes
         * next, would read the board's answer in the one case and not in
         * the other.) */
        timer_mod(s->slice, QEMU_ALIGN_UP(time, HB_SLICE_NS));
    }
}

/* The pads whose interrupt has happened and goes where `to` says, which
 * is one or more of the five bits of INT_ENA. */
static uint64_t hb_pending(HighballState *s, unsigned to)
{
    uint64_t pads = 0;

    for (int i = 0; i < HB_PADS; i++) {
        if (s->pin[i] >> PIN_INT_ENA & to) {
            pads |= 1ULL << i;
        }
    }
    return pads & s->status;
}

/* Work out what every pad does and reads, what that sets off, and say
 * what there is to say. To be called whenever anything about a pad has
 * changed. */
static void hb_update(HighballState *s)
{
    /* A bit a pad: it drives; what; as an open drain; it reads; its pulls. */
    uint64_t drives = 0, high = s->out, open = 0, reads = 0, up = 0, down = 0;
    uint64_t level, rose, fell, now[4];

    /* As the digital side has them. A pad drives what the GPIO block says
     * if IO_MUX has it for a GPIO and the matrix sends it the block's own
     * bit: a pad that is to send a peripheral's signal sends nothing. */
    for (int i = 0; i < HB_PADS; i++) {
        uint64_t pad = 1ULL << i;
        unsigned function = s->pad[i] >> MCU_SEL & 7;
        unsigned sel = s->out_sel[i];
        bool enabled = (s->enable & pad) != 0;

        if (sel & OEN_INV_SEL) {
            enabled = !enabled;
        }
        if ((function == 2 || (function == 0 && (HB_GPIO_AT_FIRST & pad))) &&
            (sel & OUT_SEL) == SIG_GPIO_OUT && enabled) {
            drives |= pad;
        }
        if (sel & OUT_INV_SEL) {
            high ^= pad;
        }
        if (s->pin[i] & PIN_PAD_DRIVER) {
            open |= pad;
        }
        if (s->pad[i] & FUN_IE) {
            reads |= pad;
        }
        if (s->pad[i] & FUN_WPU) {
            up |= pad;
        }
        if (s->pad[i] & FUN_WPD) {
            down |= pad;
        }
    }
    /* The pads that the RTC block can have. Their pulls are in its
     * registers whoever has the pad (IO_MUX's bits do nothing for them),
     * and so is the rest once it has taken the pad over. */
    for (int k = 0; k < RTC_PADS; k++) {
        const HbRtcPad *p = &hb_rtc_pads[k];
        uint64_t pad = 1ULL << p->gpio;
        uint32_t reg = s->rtc[p->at / 4];
        uint32_t bit = 1u << (RTC_FIRST + k);

        up &= ~pad;
        down &= ~pad;
        if (p->up && (reg >> p->up & 1)) {
            up |= pad;
        }
        if (p->down && (reg >> p->down & 1)) {
            down |= pad;
        }
        if (!(reg >> p->mux & 1)) {
            continue;
        }
        drives &= ~pad;
        high &= ~pad;
        open &= ~pad;
        reads &= ~pad;
        if ((reg >> p->fun & 3) == 0 && (s->rtc[RTC_GPIO_ENABLE / 4] & bit)) {
            drives |= pad;
        }
        if (s->rtc[RTC_GPIO_OUT / 4] & bit) {
            high |= pad;
        }
        if (s->rtc[RTC_GPIO_PIN0 / 4 + k] & PIN_PAD_DRIVER) {
            open |= pad;
        }
        if (reg >> p->ie & 1) {
            reads |= pad;
        }
    }
    /* An open drain lets go where it would drive 1, and a pad that drives
     * is not pulled. */
    drives &= HB_OUTPUTS & ~(open & high);
    high &= drives;
    up &= HB_OUTPUTS & ~drives;
    down &= HB_OUTPUTS & ~drives;

    /* A pad is at what it drives; or else at what the board presents, if
     * the board gets to it, and at its own pull if not. The chip sees that
     * only where the pad is set to read: elsewhere it sees 0. */
    level = high | (~drives & ((s->board & HB_BOARD) | (up & ~HB_BOARD)));
    level &= reads & HB_REAL;
    rose = level & ~s->level;
    fell = ~level & s->level;
    s->level = level;
    for (int i = 0; i < HB_PADS; i++) {
        uint64_t seen = 0;

        switch (s->pin[i] >> PIN_INT_TYPE & 7) {
        case HB_RISING:
            seen = rose;
            break;
        case HB_FALLING:
            seen = fell;
            break;
        case HB_EITHER:
            seen = rose | fell;
            break;
        /* A level is seen for as long as it lasts. */
        case HB_LOW:
            seen = ~level;
            break;
        case HB_HIGH:
            seen = level;
            break;
        }
        s->status |= seen & (1ULL << i);
    }
    /* The machine has one line for the pins' interrupt where the chip has
     * one for each processor: it goes up for either's. */
    qemu_set_irq(s->irq[0], hb_pending(s, TO_APP | TO_PRO) != 0);
    qemu_set_irq(s->irq[1], hb_pending(s, TO_APP_NMI | TO_PRO_NMI) != 0);

    now[0] = drives & HB_BOARD;
    now[1] = high & HB_BOARD;
    now[2] = up & HB_BOARD;
    now[3] = down & HB_BOARD;
    hb_tell_pins(s, now);
}

/* ------------------------------------------------------------ registers */

/* One of the six registers of the GPIO block that hold a bit a pad, or
 * one of the two after it: which of the three it is (the register, the
 * one that sets, the one that clears), and whether its pads are GPIO32
 * and up. */
static uint64_t *hb_word(HighballState *s, hwaddr at, int *which, bool *upper)
{
    static const struct {
        hwaddr at;
        size_t field;
        bool upper;
    } words[] = {
        { GPIO_OUT, offsetof(HighballState, out), false },
        { GPIO_OUT1, offsetof(HighballState, out), true },
        { GPIO_ENABLE, offsetof(HighballState, enable), false },
        { GPIO_ENABLE1, offsetof(HighballState, enable), true },
        { GPIO_STATUS, offsetof(HighballState, status), false },
        { GPIO_STATUS1, offsetof(HighballState, status), true },
    };

    for (size_t i = 0; i < ARRAY_SIZE(words); i++) {
        if (at >= words[i].at && at <= words[i].at + 8) {
            *which = (at - words[i].at) / 4;
            *upper = words[i].upper;
            return (uint64_t *)((char *)s + words[i].field);
        }
    }
    return NULL;
}

static uint32_t hb_gpio_get(HighballState *s, hwaddr at)
{
    uint64_t *word;
    int which;
    bool upper;

    if ((word = hb_word(s, at, &which, &upper))) {
        /* The two that set and clear are to be written, not read. */
        return which ? 0 : upper ? *word >> 32 : *word;
    } else if (at == GPIO_BT_SELECT) {
        return s->bt_select;
    } else if (at == GPIO_SDIO_SELECT) {
        return s->sdio_select;
    } else if (at == GPIO_STRAP) {
        /* As the machine was told that the chip was strapped. */
        return s->soc->gpio.strap_mode & 0xffff;
    } else if (at == GPIO_IN) {
        return s->level;
    } else if (at == GPIO_IN1) {
        return s->level >> 32;
    } else if (at >= GPIO_ACPU_INT && at < GPIO_ACPU_INT1) {
        return hb_pending(s, 1u << (at - GPIO_ACPU_INT) / 4);
    } else if (at >= GPIO_ACPU_INT1 && at < GPIO_PIN0) {
        return hb_pending(s, 1u << (at - GPIO_ACPU_INT1) / 4) >> 32;
    } else if (at >= GPIO_PIN0 && at < GPIO_PIN0 + 4 * HB_PADS) {
        return s->pin[(at - GPIO_PIN0) / 4];
    } else if (at == GPIO_CALI_CONF) {
        return s->cali_conf;
    } else if (at >= GPIO_FUNC0_IN_SEL_CFG && at < GPIO_FUNC0_OUT_SEL_CFG) {
        return s->in_sel[(at - GPIO_FUNC0_IN_SEL_CFG) / 4];
    } else if (at >= GPIO_FUNC0_OUT_SEL_CFG &&
               at < GPIO_FUNC0_OUT_SEL_CFG + 4 * HB_PADS) {
        return s->out_sel[(at - GPIO_FUNC0_OUT_SEL_CFG) / 4];
    } else if (at >= GPIO_SIGMADELTA0 &&
               at < GPIO_SIGMADELTA0 + sizeof s->sigma_delta) {
        return s->sigma_delta[(at - GPIO_SIGMADELTA0) / 4];
    }
    return 0;
}

static void hb_gpio_put(HighballState *s, hwaddr at, uint32_t value)
{
    uint64_t *word;
    int which;
    bool upper;

    if ((word = hb_word(s, at, &which, &upper))) {
        uint64_t half = upper ? 0xffffffffULL << 32 : 0xffffffffULL;
        uint64_t bits = upper ? (uint64_t)value << 32 : value;

        if (which == 0) {
            *word = (*word & ~half) | bits;
        } else if (which == 1) {
            *word |= bits;
        } else {
            *word &= ~bits;
        }
        *word &= HB_ALL;
    } else if (at == GPIO_BT_SELECT) {
        s->bt_select = value;
    } else if (at == GPIO_SDIO_SELECT) {
        s->sdio_select = value & 0xff;
    } else if (at >= GPIO_PIN0 && at < GPIO_PIN0 + 4 * HB_PADS) {
        s->pin[(at - GPIO_PIN0) / 4] = value & PIN_BITS;
    } else if (at == GPIO_CALI_CONF) {
        s->cali_conf = value & 0x800003ff;
    } else if (at >= GPIO_FUNC0_IN_SEL_CFG && at < GPIO_FUNC0_OUT_SEL_CFG) {
        s->in_sel[(at - GPIO_FUNC0_IN_SEL_CFG) / 4] = value;
    } else if (at >= GPIO_FUNC0_OUT_SEL_CFG &&
               at < GPIO_FUNC0_OUT_SEL_CFG + 4 * HB_PADS) {
        s->out_sel[(at - GPIO_FUNC0_OUT_SEL_CFG) / 4] = value & OUT_SEL_BITS;
    } else if (at >= GPIO_SIGMADELTA0 &&
               at < GPIO_SIGMADELTA0 + sizeof s->sigma_delta) {
        size_t n = (at - GPIO_SIGMADELTA0) / 4;

        s->sigma_delta[n] = value & hb_sigma_delta_regs[n].bits;
    }
}

static uint32_t hb_io_mux_get(HighballState *s, hwaddr at)
{
    size_t n = at / 4;

    if (at == IO_MUX_PIN_CTRL) {
        return s->pin_ctrl;
    } else if (n < ARRAY_SIZE(hb_mux_pads)) {
        return s->pad[hb_mux_pads[n]];
    }
    return 0;
}

static void hb_io_mux_put(HighballState *s, hwaddr at, uint32_t value)
{
    size_t n = at / 4;

    if (at == IO_MUX_PIN_CTRL) {
        s->pin_ctrl = value & 0xfff;
    } else if (n < ARRAY_SIZE(hb_mux_pads)) {
        s->pad[hb_mux_pads[n]] = value & IO_MUX_BITS;
    }
}

static uint32_t hb_rtc_io_get(HighballState *s, hwaddr at)
{
    size_t n = at / 4;
    uint32_t value = 0;

    if (at == RTC_GPIO_IN) {
        for (int k = 0; k < RTC_PADS; k++) {
            value |= (uint32_t)(s->level >> hb_rtc_pads[k].gpio & 1)
                     << (RTC_FIRST + k);
        }
    } else if (n < RTC_REGS) {
        /* (What sets and clears is not kept, and reads 0.) */
        value = s->rtc[n];
    }
    return value;
}

static void hb_rtc_io_put(HighballState *s, hwaddr at, uint32_t value)
{
    size_t n = at / 4;

    if (at < RTC_GPIO_IN) {
        /* A register that holds a bit a pad, or one of the two after it. */
        uint32_t *word = &s->rtc[n - n % 3];

        value &= RTC_ALL;
        if (n % 3 == 0) {
            *word = value;
        } else if (n % 3 == 1) {
            *word |= value;
        } else {
            *word &= ~value;
        }
    } else if (n < RTC_REGS) {
        s->rtc[n] = value & hb_rtc_regs[n].bits;
    }
}

static uint32_t hb_get(HighballState *s, int block, hwaddr at)
{
    switch (block) {
    case HB_GPIO:
        return hb_gpio_get(s, at);
    case HB_IO_MUX:
        return hb_io_mux_get(s, at);
    default:
        return hb_rtc_io_get(s, at);
    }
}

/* The registers are words, and firmware reads and writes them as words.
 * Asked for less, the bridge reads that part of the word, and writes it
 * and leaves the rest of the word as it was. */
static uint64_t hb_read(void *opaque, hwaddr addr, unsigned size)
{
    HbBlock *block = opaque;
    HighballState *s = block->of;

    return hb_get(s, block - s->block, addr & ~3) >> (8 * (addr & 3));
}

static void hb_write(void *opaque, hwaddr addr, uint64_t value, unsigned size)
{
    HbBlock *block = opaque;
    HighballState *s = block->of;
    hwaddr at = addr & ~3;

    if (size < 4) {
        int shift = 8 * (addr & 3);
        uint32_t part = ((1u << (8 * size)) - 1) << shift;

        value = (hb_get(s, block - s->block, at) & ~part) |
                (value << shift & part);
    }
    switch (block - s->block) {
    case HB_GPIO:
        hb_gpio_put(s, at, value);
        break;
    case HB_IO_MUX:
        hb_io_mux_put(s, at, value);
        break;
    default:
        hb_rtc_io_put(s, at, value);
        break;
    }
    hb_update(s);
}

static const MemoryRegionOps hb_ops = {
    .read = hb_read,
    .write = hb_write,
    .endianness = DEVICE_LITTLE_ENDIAN,
    .valid.min_access_size = 1,
    .valid.max_access_size = 4,
};

/* -------------------------------------------------------------- console */

static Chardev *hb_console(HighballState *s)
{
    return s->console ? qemu_chr_find(s->console) : NULL;
}

/* How many typed bytes the console takes now. The machine's serial port
 * takes all that it has room for at once, a hundred and more, and how long
 * it then waits it works out from a speed that it gets wrong. But the
 * console is a serial line, which brings a byte in the time of ten bits
 * and no sooner, and firmware counts on that. (MicroPython, for one, keeps
 * a few hundred bytes that it has not got round to, and drops what comes
 * on top.) So: one, when the one before it has had the time to arrive. */
static int hb_room(HighballState *s)
{
    Chardev *chr = hb_console(s);

    if (!chr || qemu_clock_get_ns(QEMU_CLOCK_VIRTUAL) < s->line_free) {
        return 0;
    }
    return MIN(qemu_chr_be_can_write(chr), 1);
}

/* Hand typed bytes (in hex) to the serial port: as many as it will take
 * now. The board keeps the rest for the next stop. */
static void hb_keys(HighballState *s, const char *hex)
{
    int room = hb_room(s);
    uint8_t bytes[64];
    int count = 0;
    char reply[32];

    while (count < room && count < (int)sizeof bytes &&
           g_ascii_isxdigit(hex[0]) && g_ascii_isxdigit(hex[1])) {
        bytes[count++] = g_ascii_xdigit_value(hex[0]) << 4 |
                         g_ascii_xdigit_value(hex[1]);
        hex += 2;
    }
    if (count > 0) {
        qemu_chr_be_write(hb_console(s), bytes, count);
        s->line_free = qemu_clock_get_ns(QEMU_CLOCK_VIRTUAL) +
                       count * HB_BYTE_NS;
    }
    snprintf(reply, sizeof reply, "k %d\n", count);
    hb_send(s, reply, strlen(reply));
}

/* ----------------------------------------------------------------- time */

/* Stop: tell the board how far the machine got and what its pins did on
 * the way, then do as it says until it says to run on. Everything of QEMU
 * waits meanwhile, since whoever calls this holds its lock.
 *
 * A machine that is asleep has its clock put forward to its next timer,
 * and this QEMU does that the moment a timer is set that is sooner than
 * all the others (unless it gives its processors their turns by the
 * clock: the patch takes this out). The serial port sets timers when it is
 * handed a byte, and the lease is a timer. So for as long as a stop lasts
 * there is a timer that is due already, `still`: with that one there, no
 * other is the soonest, and the clock stays where it is. And the lease is
 * set last, when the board's levels have been presented and have woken
 * whom they wake: a machine woken by a pin runs on from this moment, and
 * not from the end of the lease. */
static void hb_stop(void *opaque)
{
    HighballState *s = opaque;
    int64_t time = qemu_clock_get_ns(QEMU_CLOCK_VIRTUAL);
    char line[sizeof s->in];
    unsigned long long until, levels;

    timer_del(s->slice);
    timer_del(s->lease);
    timer_mod(s->still, time);
    g_string_append_printf(s->report, "t %" PRId64 " %d\n", time, hb_room(s));
    hb_send(s, s->report->str, s->report->len);
    g_string_truncate(s->report, 0);

    while (hb_line(s, line, sizeof line)) {
        if (sscanf(line, "run %llu %llx", &until, &levels) == 2) {
            s->board = levels & HB_BOARD;
            hb_update(s);
            timer_del(s->still);
            timer_mod(s->lease, until);
            return;
        } else if (strncmp(line, "key ", 4) == 0) {
            hb_keys(s, line + 4);
        } else if (strcmp(line, "screen") == 0) {
            /* An ESP32 on its board has no picture to show. */
            hb_send(s, "s 0 0\n", 6);
        } else {
            error_report("highball-bridge: the board said \"%s\"", line);
            _exit(1);
        }
    }
    /* The board has gone, and this machine with it. */
    hb_gone();
}

/* Nothing: `still` is there to be the soonest timer, not to do anything. */
static void hb_still(void *opaque)
{
}

/* QEMU has started up and sits in its main loop, the processors still
 * held: the first stop, and then they are let go. (Both of them: the
 * second does nothing until the firmware starts it.) */
static void hb_begin(void *opaque)
{
    HighballState *s = opaque;

    if (runstate_is_running()) {
        error_report("highball-bridge: run QEMU with -S; the bridge starts"
                     " the processors itself, when the board says so");
        _exit(1);
    }
    hb_stop(s);
    vm_start();
}

/* QEMU is on its way out, for a reason of its own. The board hears how
 * far the machine got. */
static void hb_going(Notifier *notifier, void *data)
{
    HighballState *s = container_of(notifier, HighballState, going);

    g_string_append_printf(s->report, "x %" PRId64 " gone\n",
                           qemu_clock_get_ns(QEMU_CLOCK_VIRTUAL));
    /* Not hb_send(): if nobody is listening, so be it. */
    if (write(s->fd, s->report->str, s->report->len) < 0) {
        /* nothing */
    }
}

/* --------------------------------------------------------------- resets */

/* The GPIO block and IO_MUX as they are when the chip starts: nothing
 * drives, every pad is its first function, and the pads read and are
 * pulled as the datasheet's list of pins has them "after reset". (The
 * manual leaves most of the GPIO block undefined at reset. That no pad
 * drives is the datasheet's; that the matrix sends each pad the block's
 * own bit, and not some peripheral's signal, is taken to be so.) */
static void hb_reset_digital(HighballState *s)
{
    s->out = s->enable = s->status = 0;
    s->bt_select = s->sdio_select = s->cali_conf = s->pin_ctrl = 0;
    memset(s->pin, 0, sizeof s->pin);
    memset(s->in_sel, 0, sizeof s->in_sel);
    for (int i = 0; i < HB_PADS; i++) {
        uint64_t pad = 1ULL << i;

        s->out_sel[i] = SIG_GPIO_OUT;
        s->pad[i] = (HB_REAL & ~HB_OUTPUTS & pad) ? 0 : 2 << FUN_DRV;
        if (HB_READ_AT_RESET & pad) {
            s->pad[i] |= FUN_IE;
        }
        if (HB_UP_AT_RESET & pad) {
            s->pad[i] |= FUN_WPU;
        }
    }
    for (size_t i = 0; i < ARRAY_SIZE(s->sigma_delta); i++) {
        s->sigma_delta[i] = hb_sigma_delta_regs[i].reset;
    }
}

/* And the RTC block's pads, which only a reset of the whole chip reaches. */
static void hb_reset_rtc(HighballState *s)
{
    for (size_t i = 0; i < RTC_REGS; i++) {
        s->rtc[i] = hb_rtc_regs[i].reset;
    }
}

/* QEMU resets the machine, in three passes over everything there is to
 * reset. What the machine means to reset this time (a processor, the
 * digital part, all of it) it knows until it has done it, which is in the
 * second pass: so the bridge asks in the first, and acts in the second,
 * after the machine. A reset that QEMU makes for itself, as it does once
 * before anything runs, is of everything. */
static void hb_reset_enter(Object *obj, ResetType type)
{
    HighballState *s = HIGHBALL_BRIDGE(obj);
    uint32_t asked = s->soc->requested_reset;

    s->resetting = asked ? asked :
                   ESP32_SOC_RESET_PERIPH | ESP32_SOC_RESET_RTC;
}

static void hb_reset_hold(Object *obj, ResetType type)
{
    HighballState *s = HIGHBALL_BRIDGE(obj);

    if (s->resetting & ESP32_SOC_RESET_RTC) {
        hb_reset_rtc(s);
    }
    if (s->resetting & ESP32_SOC_RESET_PERIPH) {
        hb_reset_digital(s);
    }
    s->resetting = 0;
    /* The pins are told of, and the interrupt is as the registers now have
     * it: the machine's interrupt matrix has forgotten every level if it
     * was reset, and remembers them if it was not. */
    hb_update(s);
}

/* ------------------------------------------------------------ the device */

static void hb_realize(DeviceState *dev, Error **errp)
{
    HighballState *s = HIGHBALL_BRIDGE(dev);
    struct sockaddr_un address = { .sun_family = AF_UNIX };
    Object *soc;
    char hello[48];

    /* A slice has to be a whole number of instructions, or the clock would
     * go past the end of one before a timer there could stop it. */
    if (icount_enabled() != ICOUNT_PRECISE ||
        HB_SLICE_NS % icount_to_ns(1) != 0) {
        error_setg(errp, "highball-bridge keeps time by counting instructions:"
                   " run QEMU with -icount shift=2,sleep=off");
        return;
    }
    soc = object_resolve_path("/machine/soc", NULL);
    if (!soc || !object_dynamic_cast(soc, "xtensa.esp32")) {
        error_setg(errp, "highball-bridge is for the esp32 machine:"
                   " this one has no such pins");
        return;
    }
    if (!s->socket || strlen(s->socket) >= sizeof address.sun_path) {
        error_setg(errp, "highball-bridge needs socket=PATH, the board's end");
        return;
    }
    if (s->console && !qemu_chr_find(s->console)) {
        error_setg(errp, "highball-bridge: there is no chardev \"%s\" for"
                   " console= to name", s->console);
        return;
    }
    s->soc = (Esp32SocState *)soc;

    /* Over the machine's own registers (of which there is one, and two
     * blocks that it has only the place for), wherever the chip has them. */
    for (int i = 0; i < HB_BLOCKS; i++) {
        HbBlock *block = &s->block[i];
        g_autofree char *again = g_strdup_printf("%s-apb", hb_blocks[i].name);

        block->of = s;
        memory_region_init_io(&block->mmio, OBJECT(s), &hb_ops, block,
                              hb_blocks[i].name, hb_blocks[i].size);
        memory_region_add_subregion_overlap(get_system_memory(),
                                            hb_blocks[i].at, &block->mmio, 10);
        memory_region_init_alias(&block->again, OBJECT(s), again,
                                 &block->mmio, 0, hb_blocks[i].size);
        memory_region_add_subregion_overlap(get_system_memory(),
                                            hb_blocks[i].at -
                                            DR_REG_DPORT_APB_BASE +
                                            APB_REG_BASE, &block->again, 10);
    }

    /* The pins' two interrupts, which the machine leaves unconnected, go
     * into its interrupt matrix, and from there to whichever processor the
     * firmware says. */
    s->irq[0] = qdev_get_gpio_in(DEVICE(&s->soc->intmatrix),
                                 ETS_GPIO_INTR_SOURCE);
    s->irq[1] = qdev_get_gpio_in(DEVICE(&s->soc->intmatrix),
                                 ETS_GPIO_NMI_SOURCE);

    /* A processor's turn, from now on, is a slice (see the patch). */
    icount_slice_ns = HB_SLICE_NS;

    s->report = g_string_new(NULL);
    s->lease = timer_new_ns(QEMU_CLOCK_VIRTUAL, hb_stop, s);
    s->slice = timer_new_ns(QEMU_CLOCK_VIRTUAL, hb_stop, s);
    s->still = timer_new_ns(QEMU_CLOCK_VIRTUAL, hb_still, s);

    s->fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    strcpy(address.sun_path, s->socket);
    if (s->fd < 0 ||
        connect(s->fd, (struct sockaddr *)&address, sizeof address) != 0) {
        error_setg_errno(errp, errno, "highball-bridge: %s", s->socket);
        return;
    }
    snprintf(hello, sizeof hello, "hello 2 %d\n", HB_SLICE_NS);
    hb_send(s, hello, strlen(hello));

    s->going.notify = hb_going;
    qemu_add_exit_notifier(&s->going);
    /* What the pins are to begin with: the chip's own pulls. The first
     * stop is before the machine has done anything: when QEMU is done
     * starting up. */
    hb_reset_rtc(s);
    hb_reset_digital(s);
    hb_update(s);
    timer_del(s->slice);
    /* No bus resets this device, which is on none. */
    qemu_register_resettable(OBJECT(s));
    aio_bh_schedule_oneshot(qemu_get_aio_context(), hb_begin, s);
}

static const Property hb_props[] = {
    DEFINE_PROP_STRING("socket", HighballState, socket),
    DEFINE_PROP_STRING("console", HighballState, console),
    DEFINE_PROP_END_OF_LIST(),
};

static void hb_class_init(ObjectClass *klass, void *data)
{
    DeviceClass *dc = DEVICE_CLASS(klass);
    ResettableClass *rc = RESETTABLE_CLASS(klass);

    dc->realize = hb_realize;
    dc->desc = "highball: an ESP32 in step with a breadboard";
    dc->user_creatable = true;
    dc->hotpluggable = false;
    device_class_set_props(dc, hb_props);
    set_bit(DEVICE_CATEGORY_MISC, dc->categories);
    rc->phases.enter = hb_reset_enter;
    rc->phases.hold = hb_reset_hold;
}

static const TypeInfo hb_types[] = {
    {
        .name = TYPE_HIGHBALL_BRIDGE,
        .parent = TYPE_DEVICE,
        .instance_size = sizeof(HighballState),
        .class_init = hb_class_init,
    },
};

DEFINE_TYPES(hb_types)
