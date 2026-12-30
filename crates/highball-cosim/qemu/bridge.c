/*
 * A Raspberry Pi in QEMU, in step with a breadboard.
 *
 * This is the QEMU side of highball's co-simulation of a Raspberry Pi: one
 * device, `highball-bridge`, added to QEMU's own raspi3b or raspi4b machine
 * with `-device`. It is built into QEMU as hw/misc/highball.c; nothing else
 * of QEMU is changed (see third-party/build-qemu.sh). The other end is in
 * crates/highball-cosim/src/qemu.rs.
 *
 * It does six things that QEMU's machines do not:
 *
 * The pins. QEMU's model of the Pi's GPIO has no way in for a level from
 * outside, no pulls to speak of and no interrupts. The bridge lays its own
 * model of those registers over QEMU's: pins as outputs and inputs, their
 * pulls, edge and level detection, and the interrupts that go with it.
 * Writes that choose a pin's function go on to QEMU's model as well, which
 * routes the SD card by them.
 *
 * Time. The machine runs only when the board says so and exactly as far
 * as it says. That is done with a timer on QEMU's virtual clock, which
 * under `-icount shift=0,sleep=off` counts one nanosecond an instruction
 * and skips ahead when every processor sleeps: when the timer goes, the
 * bridge stops everything (it holds QEMU's lock while it waits) and
 * reports to the board. A sleeping machine stops there too, because the
 * skip goes no further than the next timer, and this one is the next.
 * (It would go further now and then, if the bridge did not see to it: see
 * hb_is_idle().) QEMU is started with -S, its processors held, and the
 * bridge lets the first of them go itself.
 *
 * One processor. A Pi has four, and QEMU runs them in turn, a share of
 * instructions each. But other threads of QEMU cut a turn short whenever
 * it suits them (to free memory, to run a timer), so that which processor
 * has got how far when is different every time. With one processor there
 * is no order to upset: the other three are never started, and Linux is
 * told (`maxcpus=1`) not to wait for them.
 *
 * Going off. Linux switches a Pi off, or starts it again, by letting its
 * watchdog run out. QEMU's way of acting on that waits for its main loop,
 * with the processor running on meanwhile. The bridge keeps the watchdog
 * itself: when it runs out, that is the moment the machine is over, and
 * the board hears which of the two it was.
 *
 * The console. What is typed arrives at stops and is handed to the Pi's
 * serial port there, so that it happens at a known moment of the
 * machine's time and not whenever a socket delivers.
 *
 * The picture. On request, what is on the Pi's display is written to a
 * file, four bytes a pixel.
 *
 * Random numbers. A second thing in this file, `highball-rng`, is where a
 * Pi 4's random number generator gets its numbers, in place of the source
 * QEMU would give it: that one delivers from QEMU's main loop, at another
 * moment of the machine's time on every run. See there.
 *
 * The conversation, over a Unix socket, in lines of text:
 *
 *   machine: hello 2 <nanoseconds in a slice>
 *   machine: o <time> <drives> <high> <pulled up> <pulled down>
 *            (hex but for the time; one line for every change of the
 *            pins, each with the moment it happened)
 *   machine: t <time> <bytes the serial port can take>      (stopped)
 *   board:   key <bytes, hex>           -> machine: k <bytes taken>
 *   board:   screen                     -> machine: s <width> <height>
 *   board:   run <until> <levels, hex>
 *   ...
 *   machine: x <time> off|reboot|gone   (the Pi is over: it switched
 *            itself off, wants to start again, or QEMU is going)
 *
 * Times are nanoseconds of the machine's clock, which is cut into slices
 * of equal length from its start. The machine stops when it gets to
 * <until>, or at the end of the slice in which its pins first changed
 * (which is the moment itself, if the last instruction of a slice changed
 * them), whichever is sooner. <levels> is what the board presents on GPIO0
 * to GPIO27, read for the whole of the run. A board that only ever says to
 * run to the end of a slice has a machine that only ever stops between
 * slices, and so one that reads its pins at the same moments however the
 * board's own time was cut up.
 */

#include "qemu/osdep.h"
#include "qemu/accel.h"
#include "qemu/error-report.h"
#include "qemu/main-loop.h"
#include "qemu/module.h"
#include "qemu/timer.h"
#include "qapi/error.h"
#include "accel/accel-cpu-ops.h"
#include "accel/accel-ops.h"
#include "exec/icount.h"
#include "hw/core/cpu.h"
#include "hw/core/irq.h"
#include "hw/core/qdev-properties.h"
#include "hw/core/sysbus.h"
#include "hw/arm/bcm2838_peripherals.h"
#include "hw/gpio/bcm2835_gpio.h"
#include "hw/gpio/bcm2838_gpio.h"
#include "hw/intc/bcm2835_ic.h"
#include "hw/misc/bcm2838_rng200.h"
#include "system/address-spaces.h"
#include "system/memory.h"
#include "system/rng.h"
#include "system/runstate.h"
#include "system/system.h"
#include "qemu/guest-random.h"
#include "chardev/char.h"
#include "ui/console.h"
#include "qom/object.h"
#include "qom/object_interfaces.h"

#include <sys/socket.h>
#include <sys/un.h>

#define TYPE_HIGHBALL_BRIDGE "highball-bridge"
OBJECT_DECLARE_SIMPLE_TYPE(HighballState, HIGHBALL_BRIDGE)

/* GPIO0 to GPIO27 are on the header; the chip has more, on the board. */
#define HB_PINS 28
#define HB_LINES 58
#define HB_HEADER ((1u << HB_PINS) - 1)
#define HB_ALL ((1ULL << HB_LINES) - 1)
/* A slice of the machine's time: changes of the pins within one are told
 * together, at its end. */
#define HB_SLICE_NS 5000

/* The registers, as a BCM2835 and a BCM2711 have them. */
#define GPFSEL0 0x00
#define GPFSEL5 0x14
#define GPSET0 0x1c
#define GPCLR0 0x28
#define GPLEV0 0x34
#define GPEDS0 0x40
#define GPREN0 0x4c
#define GPFEN0 0x58
#define GPHEN0 0x64
#define GPLEN0 0x70
#define GPAREN0 0x7c
#define GPAFEN0 0x88
#define GPPUD 0x94      /* pulls, the BCM2835's way: say which, then clock */
#define GPPUDCLK0 0x98  /* it into the pins named here */
#define GPPUPPDN0 0xe4  /* pulls, the BCM2711's way: two bits a pin */
#define GPPUPPDN3 0xf0

/* The watchdog, which is also how a Pi is switched off and restarted: three
 * registers of the power management block. A write needs the password. */
#define PM_FROM_GPIO (0x100000 - 0x200000)
#define PM_RSTC 0x1c
#define PM_RSTS 0x20
#define PM_WDOG 0x24
#define PM_PASSWORD 0x5a000000
#define PM_RSTC_FULL_RESET 0x20
#define PM_RSTC_CONFIG 0x30
#define PM_RSTS_HALT 0x555      /* "partition 63": do not start again */
#define PM_WDOG_TIME 0xfffff
#define PM_TICKS_PER_SECOND 65536

enum { HB_NO_PULL, HB_PULL_UP, HB_PULL_DOWN };
/* The pulls a Pi starts with, two bits a pin in the BCM2711's coding. */
static const uint32_t hb_pulls_at_reset[4] = {
    0xaaa95555, 0xa0aaaaaa, 0x50aaa95a, 0x00055555,
};

struct HighballState {
    DeviceState parent_obj;

    /* Where the board is, which serial port is the console's, and where
     * the picture goes. */
    char *socket;
    char *console;
    char *screen;

    MemoryRegion mmio;
    MemoryRegion *theirs;       /* QEMU's own model of these registers */
    MemoryRegion watchdog;
    qemu_irq irq[4];
    QEMUTimer *lease;           /* when the board said to stop */
    QEMUTimer *slice;           /* the end of the slice the pins changed in */
    QEMUTimer *bite;            /* when the watchdog runs out */
    Notifier going;
    uint32_t rstc, rsts, wdog;
    bool over;

    uint8_t fsel[HB_LINES];
    uint8_t pull[HB_LINES];
    uint32_t pud;
    uint64_t latch;             /* what each pin drives when an output */
    uint64_t board;             /* what the board presents */
    uint64_t level;             /* what each pin reads */
    uint64_t eds, ren, fen, hen, len, aren, afen;

    int fd;
    char in[512];
    size_t in_len;
    GString *report;
    uint32_t told[4];
    bool told_any;
};

/* ------------------------------------------------------- the board's end */

static void hb_send(HighballState *s, const char *data, size_t len)
{
    while (len > 0) {
        ssize_t n = write(s->fd, data, len);
        if (n < 0 && errno == EINTR) {
            continue;
        }
        if (n <= 0) {
            /* Nobody there any more: nothing left to simulate for. */
            _exit(0);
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

static bool hb_is_output(HighballState *s, int line)
{
    return s->fsel[line] == 1;
}

/* Say what the header's pins do, if it is not what was last said. */
static void hb_tell_pins(HighballState *s)
{
    uint32_t now[4] = { 0, 0, 0, 0 };
    int64_t time;

    for (int i = 0; i < HB_PINS; i++) {
        if (hb_is_output(s, i)) {
            now[0] |= 1u << i;
            now[1] |= (s->latch >> i & 1) << i;
        } else if (s->pull[i] == HB_PULL_UP) {
            now[2] |= 1u << i;
        } else if (s->pull[i] == HB_PULL_DOWN) {
            now[3] |= 1u << i;
        }
    }
    if (s->told_any && memcmp(now, s->told, sizeof now) == 0) {
        return;
    }
    memcpy(s->told, now, sizeof now);
    s->told_any = true;
    time = qemu_clock_get_ns(QEMU_CLOCK_VIRTUAL);
    g_string_append_printf(s->report, "o %" PRId64 " %x %x %x %x\n",
                           time, now[0], now[1], now[2], now[3]);
    if (!timer_pending(s->slice)) {
        /* The end of the slice it happened in. The last instruction of a
         * slice ends with the slice, and what it does is of that slice
         * and not of the next: the stop is then at this very moment,
         * before anything else runs. (Were it a slice later, the board
         * would hear of the change there, or here if it happened to have
         * said to stop here: and the Pi would read the board's answer a
         * slice later in the one case than in the other.) */
        timer_mod(s->slice, QEMU_ALIGN_UP(time, HB_SLICE_NS));
    }
}

/* Work out what every pin reads, what that sets off, and say what there
 * is to say. To be called whenever anything about a pin has changed. */
static void hb_update(HighballState *s)
{
    uint64_t level = 0, rose, fell;

    for (int i = 0; i < HB_LINES; i++) {
        bool high;
        if (hb_is_output(s, i)) {
            high = s->latch >> i & 1;
        } else if (i < HB_PINS) {
            high = s->board >> i & 1;
        } else {
            /* Not on the header: nothing is there but its own pull. */
            high = s->pull[i] == HB_PULL_UP;
        }
        level |= (uint64_t)high << i;
    }
    rose = level & ~s->level;
    fell = ~level & s->level;
    s->level = level;
    s->eds |= rose & (s->ren | s->aren);
    s->eds |= fell & (s->fen | s->afen);
    /* A level is detected for as long as it lasts. */
    s->eds |= (level & s->hen) | (~level & s->len);
    s->eds &= HB_ALL;

    qemu_set_irq(s->irq[0], (s->eds & HB_HEADER) != 0);
    qemu_set_irq(s->irq[1], (s->eds >> 28 & 0x3ffff) != 0);
    qemu_set_irq(s->irq[2], (s->eds >> 46) != 0);
    qemu_set_irq(s->irq[3], s->eds != 0);
    hb_tell_pins(s);
}

static uint32_t hb_half(uint64_t value, int which)
{
    return which ? value >> 32 : value;
}

static void hb_set_half(uint64_t *value, int which, uint32_t half)
{
    if (which) {
        *value = (*value & 0xffffffffULL) | ((uint64_t)half << 32);
    } else {
        *value = (*value & ~0xffffffffULL) | half;
    }
    *value &= HB_ALL;
}

/* One of a pair of registers that hold a bit a pin: which pair it is,
 * and which of the two. */
static uint64_t *hb_pair(HighballState *s, hwaddr addr, int *which)
{
    static const struct {
        hwaddr at;
        size_t field;
    } pairs[] = {
        { GPEDS0, offsetof(HighballState, eds) },
        { GPREN0, offsetof(HighballState, ren) },
        { GPFEN0, offsetof(HighballState, fen) },
        { GPHEN0, offsetof(HighballState, hen) },
        { GPLEN0, offsetof(HighballState, len) },
        { GPAREN0, offsetof(HighballState, aren) },
        { GPAFEN0, offsetof(HighballState, afen) },
    };

    for (size_t i = 0; i < ARRAY_SIZE(pairs); i++) {
        if (addr == pairs[i].at || addr == pairs[i].at + 4) {
            *which = addr != pairs[i].at;
            return (uint64_t *)((char *)s + pairs[i].field);
        }
    }
    return NULL;
}

static uint64_t hb_read(void *opaque, hwaddr addr, unsigned size)
{
    HighballState *s = opaque;
    uint64_t *pair, value = 0;
    int which;

    if (addr <= GPFSEL5) {
        int first = addr / 4 * 10;
        for (int i = 0; i < 10 && first + i < HB_LINES; i++) {
            value |= (uint64_t)s->fsel[first + i] << (3 * i);
        }
    } else if (addr == GPLEV0 || addr == GPLEV0 + 4) {
        value = hb_half(s->level, addr != GPLEV0);
    } else if ((pair = hb_pair(s, addr, &which))) {
        value = hb_half(*pair, which);
    } else if (addr == GPPUD) {
        value = s->pud;
    } else if (addr >= GPPUPPDN0 && addr <= GPPUPPDN3) {
        int first = (addr - GPPUPPDN0) / 4 * 16;
        for (int i = 0; i < 16 && first + i < HB_LINES; i++) {
            value |= (uint64_t)s->pull[first + i] << (2 * i);
        }
    } else if (addr == GPSET0 || addr == GPSET0 + 4 ||
               addr == GPCLR0 || addr == GPCLR0 + 4 ||
               addr == GPPUDCLK0 || addr == GPPUDCLK0 + 4) {
        value = 0;  /* to be written, not read */
    } else {
        memory_region_dispatch_read(s->theirs, addr, &value, MO_32,
                                    MEMTXATTRS_UNSPECIFIED);
    }
    return value;
}

static void hb_write(void *opaque, hwaddr addr, uint64_t value, unsigned size)
{
    HighballState *s = opaque;
    uint64_t *pair;
    int which;

    if (addr <= GPFSEL5) {
        int first = addr / 4 * 10;
        for (int i = 0; i < 10 && first + i < HB_LINES; i++) {
            s->fsel[first + i] = value >> (3 * i) & 7;
        }
        /* QEMU's model switches the SD card between its two hosts by
         * the function of the pins the card is on. */
        memory_region_dispatch_write(s->theirs, addr, value, MO_32,
                                     MEMTXATTRS_UNSPECIFIED);
    } else if (addr == GPSET0 || addr == GPSET0 + 4) {
        s->latch |= addr == GPSET0 ? value : value << 32;
        s->latch &= HB_ALL;
    } else if (addr == GPCLR0 || addr == GPCLR0 + 4) {
        s->latch &= ~(addr == GPCLR0 ? value : value << 32);
    } else if (addr == GPEDS0 || addr == GPEDS0 + 4) {
        /* Writing a 1 says the event has been seen. */
        s->eds &= ~(addr == GPEDS0 ? value : value << 32);
    } else if ((pair = hb_pair(s, addr, &which))) {
        hb_set_half(pair, which, value);
    } else if (addr == GPPUD) {
        s->pud = value & 3;
    } else if (addr == GPPUDCLK0 || addr == GPPUDCLK0 + 4) {
        /* The BCM2835 codes its pulls the other way round. */
        static const uint8_t pull[4] = {
            HB_NO_PULL, HB_PULL_DOWN, HB_PULL_UP, HB_NO_PULL,
        };
        int first = addr == GPPUDCLK0 ? 0 : 32;
        for (int i = 0; i < 32 && first + i < HB_LINES; i++) {
            if (value >> i & 1) {
                s->pull[first + i] = pull[s->pud];
            }
        }
    } else if (addr >= GPPUPPDN0 && addr <= GPPUPPDN3) {
        int first = (addr - GPPUPPDN0) / 4 * 16;
        for (int i = 0; i < 16 && first + i < HB_LINES; i++) {
            uint8_t pull = value >> (2 * i) & 3;
            s->pull[first + i] = pull == 3 ? HB_NO_PULL : pull;
        }
    } else {
        memory_region_dispatch_write(s->theirs, addr, value, MO_32,
                                     MEMTXATTRS_UNSPECIFIED);
        return;
    }
    hb_update(s);
}

static const MemoryRegionOps hb_ops = {
    .read = hb_read,
    .write = hb_write,
    .endianness = DEVICE_NATIVE_ENDIAN,
    .valid.min_access_size = 4,
    .valid.max_access_size = 4,
};

/* -------------------------------------------------- console and picture */

static Chardev *hb_console(HighballState *s)
{
    return s->console ? qemu_chr_find(s->console) : NULL;
}

/* Hand typed bytes (in hex) to the serial port: as many as it will take
 * now. The board keeps the rest for the next stop. */
static void hb_keys(HighballState *s, const char *hex)
{
    Chardev *chr = hb_console(s);
    int room = chr ? qemu_chr_be_can_write(chr) : 0;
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
        qemu_chr_be_write(chr, bytes, count);
    }
    snprintf(reply, sizeof reply, "k %d\n", count);
    hb_send(s, reply, strlen(reply));
}

/* Write what the display shows to the picture's file: red, green, blue
 * and a fourth byte, for every pixel. */
static void hb_screen(HighballState *s)
{
    QemuConsole *con = qemu_console_lookup_by_index(0);
    DisplaySurface *surface;
    PixelFormat format;
    g_autofree uint8_t *out = NULL;
    g_autofree char *partial = NULL;
    int width = 0, height = 0;
    char reply[48];

    if (con && s->screen) {
        qemu_console_hw_update(con);
        surface = qemu_console_surface(con);
        if (surface) {
            width = surface_width(surface);
            height = surface_height(surface);
            format = qemu_pixelformat_from_pixman(surface_format(surface));
        }
    }
    if (width > 0 && height > 0 && format.bytes_per_pixel >= 2 &&
        format.bytes_per_pixel <= 4) {
        const uint8_t *data = surface_data(surface);
        int stride = surface_stride(surface);
        uint8_t *to = out = g_malloc((size_t)width * height * 4);

        for (int y = 0; y < height; y++) {
            const uint8_t *from = data + (size_t)y * stride;
            for (int x = 0; x < width; x++, from += format.bytes_per_pixel) {
                uint32_t pixel = 0;
                memcpy(&pixel, from, format.bytes_per_pixel);
                *to++ = ((pixel & format.rmask) >> format.rshift) * 255 /
                        MAX(format.rmax, 1);
                *to++ = ((pixel & format.gmask) >> format.gshift) * 255 /
                        MAX(format.gmax, 1);
                *to++ = ((pixel & format.bmask) >> format.bshift) * 255 /
                        MAX(format.bmax, 1);
                *to++ = 255;
            }
        }
        /* Whole or not at all: whoever reads it reads a picture. */
        partial = g_strdup_printf("%s.part", s->screen);
        if (!g_file_set_contents(partial, (const char *)out,
                                 (gssize)width * height * 4, NULL) ||
            rename(partial, s->screen) != 0) {
            width = height = 0;
        }
    } else {
        width = height = 0;
    }
    snprintf(reply, sizeof reply, "s %d %d\n", width, height);
    hb_send(s, reply, strlen(reply));
}

/* ----------------------------------------------------------------- time */

/* QEMU's main loop skips to the next timer when every processor sleeps.
 * This is what it asks about one that does: whether the clock is up to
 * date with it.
 *
 * A processor goes to sleep without QEMU's lock, and only afterwards is
 * the clock told of the instructions that it executed since the clock was
 * last read. A main loop that looks in between, as it now and then does,
 * works out the way to the next timer from a clock that is slow. With
 * those instructions counted as well the clock is past the timer, by as
 * many nanoseconds: the machine wakes late, or stops where nobody said to,
 * and on the next run it does not. So a processor does not count as asleep
 * while there are instructions of its to count. (The skip is not lost for
 * that: the main loop is woken again once they have been.) */
static bool hb_is_idle(CPUState *cpu)
{
    /* That it sleeps was read before this; the clock is read after it. */
    smp_rmb();
    return qatomic_load_acquire(&cpu->icount_budget) == 0;
}

static void hb_bite(void *opaque);

/* Stop: tell the board how far the machine got and what its pins did on
 * the way, then do as it says until it says to run on. Everything of QEMU
 * waits meanwhile, since whoever calls this holds its lock. */
static void hb_stop(void *opaque)
{
    HighballState *s = opaque;
    Chardev *chr = hb_console(s);
    char line[sizeof s->in];
    unsigned long long until;
    unsigned levels;

    timer_del(s->slice);
    timer_del(s->lease);
    /* If the watchdog runs out at this very moment the machine is over, and
     * does not stop first: which of the two timers QEMU comes to first goes
     * by which was set first, and that by how the board cuts time up. */
    if (timer_pending(s->bite) &&
        timer_expired(s->bite, qemu_clock_get_ns(QEMU_CLOCK_VIRTUAL))) {
        hb_bite(s);
    }
    g_string_append_printf(s->report, "t %" PRId64 " %d\n",
                           qemu_clock_get_ns(QEMU_CLOCK_VIRTUAL),
                           chr ? qemu_chr_be_can_write(chr) : 0);
    hb_send(s, s->report->str, s->report->len);
    g_string_truncate(s->report, 0);

    while (hb_line(s, line, sizeof line)) {
        if (sscanf(line, "run %llu %x", &until, &levels) == 2) {
            s->board = levels & HB_HEADER;
            timer_mod(s->lease, until);
            hb_update(s);
            return;
        } else if (strncmp(line, "key ", 4) == 0) {
            hb_keys(s, line + 4);
        } else if (strcmp(line, "screen") == 0) {
            hb_screen(s);
        } else {
            error_report("highball-bridge: the board said \"%s\"", line);
            _exit(1);
        }
    }
    /* The board has gone, and this machine with it. */
    _exit(0);
}

/* --------------------------------------------------------- the watchdog */

/* The machine is over: say when and how, and be gone. */
static void hb_over(HighballState *s, const char *how)
{
    s->over = true;
    g_string_append_printf(s->report, "x %" PRId64 " %s\n",
                           qemu_clock_get_ns(QEMU_CLOCK_VIRTUAL), how);
    hb_send(s, s->report->str, s->report->len);
    _exit(0);
}

static void hb_bite(void *opaque)
{
    HighballState *s = opaque;

    hb_over(s, (s->rsts & 0xfff) == PM_RSTS_HALT ? "off" : "reboot");
}

static void hb_watch(HighballState *s)
{
    if ((s->rstc & PM_RSTC_CONFIG) != PM_RSTC_FULL_RESET || s->wdog == 0) {
        timer_del(s->bite);
        return;
    }
    timer_mod(s->bite, qemu_clock_get_ns(QEMU_CLOCK_VIRTUAL) +
              muldiv64(s->wdog, NANOSECONDS_PER_SECOND, PM_TICKS_PER_SECOND));
}

static uint64_t hb_pm_read(void *opaque, hwaddr addr, unsigned size)
{
    HighballState *s = opaque;

    switch (addr + PM_RSTC) {
    case PM_RSTC:
        return s->rstc;
    case PM_RSTS:
        return s->rsts;
    default:
        return s->wdog;
    }
}

static void hb_pm_write(void *opaque, hwaddr addr, uint64_t value,
                        unsigned size)
{
    HighballState *s = opaque;

    if ((value & 0xff000000) != PM_PASSWORD) {
        return;
    }
    value &= 0x00ffffff;
    switch (addr + PM_RSTC) {
    case PM_RSTC:
        s->rstc = value;
        break;
    case PM_RSTS:
        s->rsts = value;
        break;
    default:
        s->wdog = value & PM_WDOG_TIME;
        break;
    }
    hb_watch(s);
}

static const MemoryRegionOps hb_pm_ops = {
    .read = hb_pm_read,
    .write = hb_pm_write,
    .endianness = DEVICE_NATIVE_ENDIAN,
    .valid.min_access_size = 4,
    .valid.max_access_size = 4,
};

/* QEMU has started up and sits in its main loop, the processors still
 * held: the first stop, and then the first of them is let go. */
static void hb_begin(void *opaque)
{
    HighballState *s = opaque;
    CPUState *cpu;

    if (runstate_is_running()) {
        error_report("highball-bridge: run QEMU with -S; the bridge starts"
                     " the processors itself, when the board says so");
        _exit(1);
    }
    ACCEL_GET_CLASS(current_accel())->ops->cpu_thread_is_idle = hb_is_idle;
    hb_stop(s);
    vm_start();
    /* The other processors stay as they are. (Whoever would run them is
     * waiting for the lock this holds, and finds them stopped.) */
    CPU_FOREACH(cpu) {
        if (cpu != first_cpu) {
            cpu->stopped = true;
        }
    }
}

/* QEMU is on its way out, for a reason of its own. The board hears how
 * far the machine got. */
static void hb_going(Notifier *notifier, void *data)
{
    HighballState *s = container_of(notifier, HighballState, going);

    if (s->over) {
        return;
    }
    g_string_append_printf(s->report, "x %" PRId64 " gone\n",
                           qemu_clock_get_ns(QEMU_CLOCK_VIRTUAL));
    /* Not hb_send(): if nobody is listening, so be it. */
    if (write(s->fd, s->report->str, s->report->len) < 0) {
        /* nothing */
    }
}

/* -------------------------------------------------------- random numbers */

/* Where a Pi 4's random number generator gets its numbers: a "backend", in
 * QEMU's word. The one it is given if nobody says otherwise hands them over
 * from QEMU's main loop, some time after they were asked for: how long
 * after, in the machine's time, depends on what the computer underneath is
 * busy with, so no two runs of a Linux that uses the generator are the same.
 * This one hands them over there and then. (Which numbers they are is the
 * same every time either way: QEMU is run with -seed.) The bridge puts it
 * in the other's place when it is set up; -object would not have it,
 * knowing only the kinds that QEMU was written with.
 */
#define TYPE_HIGHBALL_RNG "highball-rng"

static void hb_rng_request(RngBackend *backend, RngRequest *request)
{
    /* Whoever calls this puts the request in the backend's queue when it
     * returns, so this one cannot be done with here. The one before can. */
    while (!QSIMPLEQ_EMPTY(&backend->requests)) {
        rng_backend_finalize_request(backend,
                                     QSIMPLEQ_FIRST(&backend->requests));
    }
    qemu_guest_getrandom_nofail(request->data, request->size);
    request->receive_entropy(request->opaque, request->data, request->size);
}

static void hb_rng_class_init(ObjectClass *klass, const void *data)
{
    RNG_BACKEND_CLASS(klass)->request_entropy = hb_rng_request;
}

/* ------------------------------------------------------------ the device */

static void hb_realize(DeviceState *dev, Error **errp)
{
    HighballState *s = HIGHBALL_BRIDGE(dev);
    struct sockaddr_un address = { .sun_family = AF_UNIX };
    Object *gpio, *pi4, *ic, *generator;
    hwaddr base = 0;
    char hello[48];

    if (!icount_enabled()) {
        error_setg(errp, "highball-bridge keeps time by counting instructions:"
                   " run QEMU with -icount shift=0,sleep=off");
        return;
    }
    gpio = object_resolve_path_type("", TYPE_BCM2838_GPIO, NULL);
    if (!gpio) {
        gpio = object_resolve_path_type("", TYPE_BCM2835_GPIO, NULL);
    }
    if (!gpio) {
        error_setg(errp, "highball-bridge is for the Raspberry Pi machines"
                   " (raspi3b, raspi4b): this one has no such pins");
        return;
    }
    if (!s->socket || strlen(s->socket) >= sizeof address.sun_path) {
        error_setg(errp, "highball-bridge needs socket=PATH, the board's end");
        return;
    }

    /* Over QEMU's own registers, wherever this machine has them. */
    s->theirs = sysbus_mmio_get_region(SYS_BUS_DEVICE(gpio), 0);
    for (MemoryRegion *mr = s->theirs; mr->container; mr = mr->container) {
        base += mr->addr;
    }
    memory_region_init_io(&s->mmio, OBJECT(s), &hb_ops, s, "highball-gpio",
                          memory_region_size(s->theirs));
    memory_region_add_subregion_overlap(get_system_memory(), base,
                                        &s->mmio, 10);
    /* And over three registers of the power management block. */
    memory_region_init_io(&s->watchdog, OBJECT(s), &hb_pm_ops, s,
                          "highball-watchdog", 12);
    memory_region_add_subregion_overlap(get_system_memory(),
                                        base + PM_FROM_GPIO + PM_RSTC,
                                        &s->watchdog, 10);
    s->rsts = 0x1000;

    /* The pins' four interrupts: one for the header's pins, two for the
     * rest, one for any. A Pi 4 takes them at its GIC (whose inputs QEMU
     * hands on to the peripherals, numbered as the GIC numbers them), the
     * others at the interrupt controller of their own. */
    pi4 = object_resolve_path_type("", TYPE_BCM2838_PERIPHERALS, NULL);
    ic = object_resolve_path_type("", TYPE_BCM2835_IC, NULL);
    for (int i = 0; i < 4; i++) {
        if (pi4) {
            s->irq[i] = qdev_get_gpio_in(DEVICE(pi4), 113 + i);
        } else if (ic) {
            s->irq[i] = qdev_get_gpio_in_named(DEVICE(ic), BCM2835_IC_GPU_IRQ,
                                               49 + i);
        }
    }

    /* A Pi 4's random numbers come from here from now on. (The older
     * ones make theirs on the spot as it is.) */
    generator = object_resolve_path_type("", TYPE_BCM2838_RNG200, NULL);
    if (generator) {
        BCM2838Rng200State *rng200 = BCM2838_RNG200(generator);
        Object *source = object_new(TYPE_HIGHBALL_RNG);

        object_property_add_child(OBJECT(s), "rng", source);
        user_creatable_complete(USER_CREATABLE(source), &error_abort);
        if (rng200->rng) {
            object_unref(OBJECT(rng200->rng));
        }
        rng200->rng = RNG_BACKEND(source);
    }

    for (int i = 0; i < HB_LINES; i++) {
        uint8_t pull = hb_pulls_at_reset[i / 16] >> (2 * (i % 16)) & 3;
        s->pull[i] = pull == 3 ? HB_NO_PULL : pull;
    }
    s->report = g_string_new(NULL);
    s->lease = timer_new_ns(QEMU_CLOCK_VIRTUAL, hb_stop, s);
    s->slice = timer_new_ns(QEMU_CLOCK_VIRTUAL, hb_stop, s);
    s->bite = timer_new_ns(QEMU_CLOCK_VIRTUAL, hb_bite, s);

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
    /* What the pins are to begin with. The first stop is before the
     * machine has done anything: when QEMU is done starting up. */
    hb_update(s);
    timer_del(s->slice);
    aio_bh_schedule_oneshot(qemu_get_aio_context(), hb_begin, s);
}

static const Property hb_props[] = {
    DEFINE_PROP_STRING("socket", HighballState, socket),
    DEFINE_PROP_STRING("console", HighballState, console),
    DEFINE_PROP_STRING("screen", HighballState, screen),
};

static void hb_class_init(ObjectClass *klass, const void *data)
{
    DeviceClass *dc = DEVICE_CLASS(klass);

    dc->realize = hb_realize;
    dc->desc = "highball: a Raspberry Pi in step with a breadboard";
    dc->user_creatable = true;
    dc->hotpluggable = false;
    device_class_set_props(dc, hb_props);
    set_bit(DEVICE_CATEGORY_MISC, dc->categories);
}

static const TypeInfo hb_types[] = {
    {
        .name = TYPE_HIGHBALL_BRIDGE,
        .parent = TYPE_DEVICE,
        .instance_size = sizeof(HighballState),
        .class_init = hb_class_init,
    },
    {
        .name = TYPE_HIGHBALL_RNG,
        .parent = TYPE_RNG_BACKEND,
        .class_init = hb_rng_class_init,
    },
};

DEFINE_TYPES(hb_types)
