// highball's end of Spike: the two devices that tie a simulated RISC-V
// machine to a simulated breadboard.
//
//   highball_gpio  A block of general-purpose pins with the register map of
//                  SiFive's GPIO, so Linux drives it with its stock driver.
//                  The pins themselves are on the breadboard, in another
//                  process, at the other end of a Unix socket.
//   highball_fb    A frame buffer, kept in a file that the other process
//                  reads to show the picture.
//
// The GPIO block is also what keeps the two simulations in step. Spike runs
// in time slices (a few thousand instructions, a few microseconds of the
// machine's own time). After every slice the block may stop the machine and
// wait: it reports how far the machine got and what it did to its pins, and
// goes on only when it is told for how long and what its inputs read by
// then. Nothing here looks at a clock, so a run is repeated exactly.
//
// The protocol is lines of text:
//
//   machine: hello 2 <ticks in a slice>
//   board:   run <ticks> <inputs, hex>
//   machine: o <output enable> <output value> <pull-up enable>   (all hex;
//            one line for every change the pins saw, in order)
//   machine: t <ticks run>
//   board:   run <ticks> <inputs, hex>
//   ...
//   machine: x <ticks run>      (instead of t: its program has ended)
//
// A tick is one count of the machine's timer: 100 ns. The machine stops at
// the end of the first slice in which its pins changed, and otherwise when
// the ticks it was given have run out.
//
// The GPIO block does one more thing: before the machine's program is so
// much as loaded, it takes away the simulator's right to open files, start
// programs or reach the network (see confine() below). Spike lets the
// program it runs make system calls on the host's behalf, which is handy on
// a bench and not what anyone expects of a part on a breadboard.
//
// Built against the headers of the Spike it is loaded into:
//   c++ -O2 -shared -fPIC -std=c++20 -I<spike prefix>/include bridge.cc

#include <riscv/abstract_device.h>
#include <riscv/abstract_interrupt_controller.h>
#include <riscv/devices.h>
#include <riscv/sim.h>

#include <cerrno>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <csignal>
#include <cstring>
#include <fcntl.h>
#include <ostream>
#include <string>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <ucontext.h>
#include <unistd.h>
#include <vector>

// Confining the simulator is done with Linux's seccomp, for which system
// calls have to be known by number, and the registers that carry them by
// name. Rather than run firmware unconfined where that is not so, this
// does not build there. (It has only ever run on x86-64.)
#ifndef __linux__
#error "highball runs Spike confined, which it can only do on Linux"
#endif
#include <linux/audit.h>
#include <linux/filter.h>
#include <linux/seccomp.h>
#include <sys/prctl.h>
#include <sys/syscall.h>
#if __BYTE_ORDER__ != __ORDER_LITTLE_ENDIAN__
#error "highball runs Spike confined, and this plugin was written for little-endian machines"
#endif

namespace {

const reg_t GPIO_BASE = 0x10012000;
const reg_t GPIO_SIZE = 0x1000;
const unsigned GPIO_PINS = 16;
const uint32_t GPIO_MASK = (1u << GPIO_PINS) - 1;
// Each pin has an interrupt of its own at the interrupt controller.
const uint32_t GPIO_FIRST_IRQ = 8;

const reg_t FB_BASE = 0x50000000;

// Registers, by offset.
enum : reg_t {
  INPUT_VAL = 0x00,
  INPUT_EN = 0x04,
  OUTPUT_EN = 0x08,
  OUTPUT_VAL = 0x0c,
  PUE = 0x10,
  DS = 0x14,
  RISE_IE = 0x18,
  RISE_IP = 0x1c,
  FALL_IE = 0x20,
  FALL_IP = 0x24,
  HIGH_IE = 0x28,
  HIGH_IP = 0x2c,
  LOW_IE = 0x30,
  LOW_IP = 0x34,
  IOF_EN = 0x38,
  IOF_SEL = 0x3c,
  OUT_XOR = 0x40,
};

[[noreturn]] void give_up(const char* what) {
  fprintf(stderr, "highball bridge: %s: %s\n", what, strerror(errno));
  _exit(70);
}

// ---------------------------------------------------------- confinement
//
// Spike passes system calls of the program it simulates on to the host (its
// "HTIF" interface: open, write, unlink, ...). Firmware comes with a project
// file, and opening a project should not be a way to have files on this
// machine read, changed or removed. So the simulator is confined, with a
// seccomp filter, to what it needs to simulate: it may compute, use the
// memory it asks for, and read and write what it already has open. Every
// other system call fails with EPERM. The list is of what is allowed, not
// of what is not, so that nothing has to be thought of to be kept out.
//
// That has to be so before the program is loaded, not merely before it
// runs: Spike looks for a first request as soon as the program is in
// memory, and a program can come with one. But loading the program is
// itself opening a file. So the few system calls that name a file are not
// refused outright: they are stopped and answered here, by
// answer_for_files(), which knows of one file only. The program was opened
// before the filter went up, and whoever asks to open that very path is
// handed what was opened then. Nobody gets to name any other file, the
// simulator included.

// The registers of a stopped system call: its arguments, and its result.
#if defined(__x86_64__)
#define HIGHBALL_AUDIT_ARCH AUDIT_ARCH_X86_64
auto& argument(ucontext_t* context, int n) {
  static const int at[] = {REG_RDI, REG_RSI, REG_RDX, REG_R10, REG_R8, REG_R9};
  return context->uc_mcontext.gregs[at[n]];
}
auto& result(ucontext_t* context) { return context->uc_mcontext.gregs[REG_RAX]; }
#elif defined(__aarch64__)
#define HIGHBALL_AUDIT_ARCH AUDIT_ARCH_AARCH64
auto& argument(ucontext_t* context, int n) { return context->uc_mcontext.regs[n]; }
auto& result(ucontext_t* context) { return context->uc_mcontext.regs[0]; }
#elif defined(__riscv) && __riscv_xlen == 64
#define HIGHBALL_AUDIT_ARCH AUDIT_ARCH_RISCV64
auto& argument(ucontext_t* context, int n) { return context->uc_mcontext.__gregs[REG_A0 + n]; }
auto& result(ucontext_t* context) { return context->uc_mcontext.__gregs[REG_A0]; }
#else
#error "highball runs Spike confined, and does not know this processor's system calls"
#endif

// The machine's program: the one file that is still to be opened when the
// simulator is confined.
struct program_t {
  std::string path;
  // It, open for reading; or why it could not be opened.
  int fd = -1;
  int error = EPERM;
  // The machine is running: nothing is to be opened any more, this neither.
  bool loaded = false;
};
program_t program;

// What a stopped system call gets for an answer. The kernel does not carry
// these calls out: the caller gets what is put in its result register here.
void answer_for_files(int, siginfo_t* info, void* stopped) {
  int saved = errno;
  ucontext_t* context = (ucontext_t*)stopped;
  auto arg = [&](int n) { return (unsigned long)argument(context, n); };
  auto names_program = [&](int n) {
    const char* path = (const char*)arg(n);
    return !program.loaded && path && program.path == path;
  };
  long answer = -EPERM;
  int at = 1;  // which argument is the path: the second, after a directory
  switch (info->si_syscall) {
#ifdef SYS_open
    case SYS_open:
      at = 0;
      [[fallthrough]];
#endif
    case SYS_openat:
      // Another descriptor of the file as it was opened: for reading.
      if (names_program(at) && (arg(at + 1) & O_ACCMODE) == O_RDONLY) {
        answer = program.fd < 0 ? -1 : fcntl(program.fd, F_DUPFD_CLOEXEC, 0);
        if (answer < 0) answer = program.fd < 0 ? -program.error : -errno;
      }
      break;
#ifdef SYS_access
    case SYS_access:
      at = 0;
      [[fallthrough]];
#endif
#ifdef SYS_faccessat2
    case SYS_faccessat2:
#endif
    case SYS_faccessat:
      // "Is it there, can it be read?" Yes, and no more than that.
      if (names_program(at) && (arg(at + 1) & ~(unsigned long)R_OK) == 0) answer = 0;
      break;
#ifdef SYS_newfstatat
    case SYS_newfstatat: {
      // How some C libraries ask about a file they have open: as the file
      // of no name beside it. About a file with a name, nothing is told.
      const char* path = (const char*)arg(1);
      if (path && !*path && (arg(3) & AT_EMPTY_PATH)) {
        answer = syscall(SYS_fstat, (int)arg(0), (void*)arg(2));
        if (answer < 0) answer = -errno;
      }
      break;
    }
#endif
    default:
      break;
  }
  result(context) = answer;
  errno = saved;
}

// Confine the simulator; `path` is the program it has yet to load.
void confine(const std::string& path) {
  static const long allowed[] = {
    // What is open already.
    SYS_read, SYS_write, SYS_readv, SYS_writev, SYS_close, SYS_fstat, SYS_fcntl, SYS_ioctl, SYS_ppoll,
#ifdef SYS_poll
    SYS_poll,
#endif
    // Memory.
    SYS_mmap, SYS_munmap, SYS_mremap, SYS_mprotect, SYS_madvise, SYS_brk,
    // Signals, time, and the odds and ends a C library uses on its own.
    SYS_rt_sigaction, SYS_rt_sigprocmask, SYS_rt_sigreturn, SYS_sigaltstack, SYS_restart_syscall,
    SYS_clock_gettime, SYS_clock_nanosleep, SYS_nanosleep, SYS_gettimeofday,
#ifdef SYS_time
    SYS_time,
#endif
    SYS_futex, SYS_getpid, SYS_gettid, SYS_getrandom, SYS_sched_yield, SYS_set_robust_list,
#ifdef SYS_rseq
    SYS_rseq,
#endif
    // The way out.
    SYS_exit, SYS_exit_group,
  };
  // The calls that name a file: answered by answer_for_files().
  static const long answered[] = {
    SYS_openat, SYS_faccessat,
#ifdef SYS_open
    SYS_open,
#endif
#ifdef SYS_access
    SYS_access,
#endif
#ifdef SYS_faccessat2
    SYS_faccessat2,
#endif
#ifdef SYS_newfstatat
    SYS_newfstatat,
#endif
  };

  program.path = path;
  program.fd = open(path.c_str(), O_RDONLY | O_CLOEXEC);
  if (program.fd < 0) program.error = errno;  // for Spike to hear, and report
  struct sigaction answering {};
  answering.sa_sigaction = answer_for_files;
  answering.sa_flags = SA_SIGINFO;
  if (sigaction(SIGSYS, &answering, nullptr) != 0) give_up("cannot confine the simulator (sigaction)");

  std::vector<sock_filter> filter = {
    // These numbers mean what they mean on this architecture only.
    BPF_STMT(BPF_LD | BPF_W | BPF_ABS, offsetof(seccomp_data, arch)),
    BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, HIGHBALL_AUDIT_ARCH, 1, 0),
    BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_KILL_PROCESS),
    BPF_STMT(BPF_LD | BPF_W | BPF_ABS, offsetof(seccomp_data, nr)),
  };
  auto when = [&](long number, uint32_t then) {
    filter.push_back(BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, (uint32_t)number, 0, 1));
    filter.push_back(BPF_STMT(BPF_RET | BPF_K, then));
  };
  for (long number : allowed) when(number, SECCOMP_RET_ALLOW);
  for (long number : answered) when(number, SECCOMP_RET_TRAP);
  filter.push_back(BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_ERRNO | EPERM));
  sock_fprog rules = {(unsigned short)filter.size(), filter.data()};
  if (prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 || prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, &rules) != 0) {
    give_up("cannot confine the simulator (seccomp)");
  }
}

// The program is in memory and the machine is running: from here on no
// file can be named at all.
void confine_for_good() {
  if (program.loaded) return;
  program.loaded = true;
  if (program.fd >= 0) close(program.fd);
  program.fd = -1;
}

}  // namespace

class highball_gpio_t : public abstract_device_t {
 public:
  highball_gpio_t(const sim_t* sim, const std::string& path, const std::string& program) : sim(sim) {
    fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    sockaddr_un address{};
    address.sun_family = AF_UNIX;
    if (fd < 0 || path.size() >= sizeof address.sun_path) give_up("socket");
    memcpy(address.sun_path, path.c_str(), path.size() + 1);
    if (connect(fd, (sockaddr*)&address, sizeof address) != 0) give_up(path.c_str());
    // Everything this plugin has to open is open (the frame buffer's file
    // was made before this, see below).
    confine(program);
    char hello[64];
    snprintf(hello, sizeof hello, "hello 2 %zu\n", sim_t::INTERLEAVE / sim_t::INSNS_PER_RTC_TICK);
    report = hello;
    wait();
  }

  // Spike is on its way out: the machine's program has ended. Say how far
  // it got, and what its pins did on the way, so that the board can let go
  // of them at the right moment and not at whatever moment it finds out.
  ~highball_gpio_t() override {
    char line[48];
    snprintf(line, sizeof line, "x %llu\n", (unsigned long long)run);
    report += line;
    for (size_t sent = 0; sent < report.size();) {
      ssize_t n = write(fd, report.data() + sent, report.size() - sent);
      if (n <= 0) break;
      sent += n;
    }
  }

  bool load(reg_t addr, size_t len, uint8_t* bytes) override {
    if (len != 4 || addr % 4 != 0) return false;
    uint32_t value = 0;
    switch (addr) {
      case INPUT_VAL: value = inputs & input_en; break;
      case INPUT_EN: value = input_en; break;
      case OUTPUT_EN: value = output_en; break;
      case OUTPUT_VAL: value = output_val; break;
      case PUE: value = pue; break;
      case DS: value = ds; break;
      case RISE_IE: value = rise_ie; break;
      case RISE_IP: value = rise_ip; break;
      case FALL_IE: value = fall_ie; break;
      case FALL_IP: value = fall_ip; break;
      case HIGH_IE: value = high_ie; break;
      case HIGH_IP: value = high_ip; break;
      case LOW_IE: value = low_ie; break;
      case LOW_IP: value = low_ip; break;
      case OUT_XOR: value = out_xor; break;
      default: break;  // the rest read as zero
    }
    memcpy(bytes, &value, 4);
    return true;
  }

  bool store(reg_t addr, size_t len, const uint8_t* bytes) override {
    if (len != 4 || addr % 4 != 0) return false;
    uint32_t value;
    memcpy(&value, bytes, 4);
    value &= GPIO_MASK;
    switch (addr) {
      case INPUT_EN: input_en = value; break;
      case OUTPUT_EN: output_en = value; break;
      case OUTPUT_VAL: output_val = value; break;
      case PUE: pue = value; break;
      case DS: ds = value; break;
      case RISE_IE: rise_ie = value; break;
      case FALL_IE: fall_ie = value; break;
      case HIGH_IE: high_ie = value; break;
      case LOW_IE: low_ie = value; break;
      // Writing a 1 to a pending bit clears it.
      case RISE_IP: rise_ip &= ~value; break;
      case FALL_IP: fall_ip &= ~value; break;
      case HIGH_IP: high_ip &= ~value; break;
      case LOW_IP: low_ip &= ~value; break;
      case OUT_XOR: out_xor = value; break;
      default: break;  // read-only, or not there
    }
    note_pins();
    interrupts();
    return true;
  }

  void tick(reg_t rtc_ticks) override {
    // By the first tick the program is in memory.
    confine_for_good();
    run += rtc_ticks;
    if (report.empty() && run < lease) return;
    char line[48];
    snprintf(line, sizeof line, "t %llu\n", (unsigned long long)run);
    report += line;
    wait();
  }

  reg_t size() override { return GPIO_SIZE; }

 private:
  // What the pins do, as the board sees them: which drive, what they
  // drive, and which of the others are pulled up.
  void note_pins() {
    uint32_t now[3] = {output_en, (output_val ^ out_xor) & output_en, pue & ~output_en};
    if (memcmp(now, pins, sizeof pins) == 0) return;
    memcpy(pins, now, sizeof pins);
    char line[48];
    snprintf(line, sizeof line, "o %x %x %x\n", now[0], now[1], now[2]);
    report += line;
  }

  // Send what there is to say, then wait to be told to go on.
  void wait() {
    for (size_t sent = 0; sent < report.size();) {
      ssize_t n = write(fd, report.data() + sent, report.size() - sent);
      if (n <= 0) _exit(0);  // the board has gone, and so do we
      sent += n;
    }
    report.clear();
    std::string line;
    for (char c; ; line += c) {
      ssize_t n = read(fd, &c, 1);
      if (n <= 0) _exit(0);
      if (c == '\n') break;
    }
    unsigned long long ticks = 0;
    unsigned levels = 0;
    if (sscanf(line.c_str(), "run %llu %x", &ticks, &levels) != 2) {
      errno = EPROTO;
      give_up(line.c_str());
    }
    lease = ticks;
    run = 0;
    set_inputs(levels & GPIO_MASK);
  }

  void set_inputs(uint32_t levels) {
    uint32_t before = inputs & input_en;
    inputs = levels;
    uint32_t after = inputs & input_en;
    rise_ip |= ~before & after;
    fall_ip |= before & ~after;
    interrupts();
  }

  void interrupts() {
    // The level interrupts stay pending for as long as the level lasts.
    uint32_t seen = inputs & input_en;
    high_ip |= seen;
    low_ip |= ~seen & GPIO_MASK;
    uint32_t wanted = (rise_ip & rise_ie) | (fall_ip & fall_ie) | (high_ip & high_ie) | (low_ip & low_ie);
    uint32_t changed = wanted ^ raised;
    raised = wanted;
    for (unsigned pin = 0; changed; pin++, changed >>= 1) {
      if (changed & 1) sim->get_intctrl()->set_interrupt_level(GPIO_FIRST_IRQ + pin, (wanted >> pin) & 1);
    }
  }

  const sim_t* sim;
  int fd = -1;
  std::string report;
  uint64_t lease = 0;
  uint64_t run = 0;
  uint32_t pins[3] = {0, 0, 0};
  uint32_t inputs = 0, input_en = 0, output_en = 0, output_val = 0, pue = 0, ds = 0, out_xor = 0;
  uint32_t rise_ie = 0, rise_ip = 0, fall_ie = 0, fall_ip = 0, high_ie = 0, high_ip = 0, low_ie = 0, low_ip = 0;
  uint32_t raised = 0;
};

// A frame buffer that is ordinary memory to the machine (so drawing costs
// no more than writing to RAM) and a file to everyone else.
class highball_fb_t : public abstract_mem_t {
 public:
  highball_fb_t(const std::string& path, size_t bytes) : bytes(bytes) {
    int file = open(path.c_str(), O_RDWR | O_CREAT | O_CLOEXEC, 0600);
    if (file < 0 || ftruncate(file, bytes) != 0) give_up(path.c_str());
    pixels = (char*)mmap(nullptr, bytes, PROT_READ | PROT_WRITE, MAP_SHARED, file, 0);
    if (pixels == MAP_FAILED) give_up("mmap");
    close(file);
  }
  bool load(reg_t addr, size_t len, uint8_t* to) override {
    if (addr + len > bytes) return false;
    memcpy(to, pixels + addr, len);
    return true;
  }
  bool store(reg_t addr, size_t len, const uint8_t* from) override {
    if (addr + len > bytes) return false;
    memcpy(pixels + addr, from, len);
    return true;
  }
  char* contents(reg_t addr) override { return pixels + addr; }
  reg_t size() override { return bytes; }
  void dump(std::ostream&) override {}

 private:
  char* pixels;
  size_t bytes;
};

// --device=highball_gpio,<socket path>,<the program Spike is to load>
// To be given after highball_fb: this is where the simulator loses the
// right to open files.
static highball_gpio_t* highball_gpio_parse(const void*, const sim_t* sim, reg_t* base, const std::vector<std::string>& args) {
  if (args.size() != 2) {
    errno = EINVAL;
    give_up("highball_gpio takes the path of the board's socket and that of the program");
  }
  *base = GPIO_BASE;
  return new highball_gpio_t(sim, args[0], args[1]);
}

// --device=highball_fb,<file>,<width>,<height>
// To be given before highball_gpio, while a file can still be made.
static highball_fb_t* highball_fb_parse(const void*, const sim_t*, reg_t* base, const std::vector<std::string>& args) {
  if (args.size() != 3) {
    errno = EINVAL;
    give_up("highball_fb takes a file, a width and a height");
  }
  *base = FB_BASE;
  return new highball_fb_t(args[0], strtoul(args[1].c_str(), nullptr, 10) * strtoul(args[2].c_str(), nullptr, 10) * 4);
}

// The device tree always comes from the board's side (--dtb), which knows
// what is wired to the pins.
static std::string no_dts(const sim_t*, const std::vector<std::string>&) { return ""; }

REGISTER_DEVICE(highball_gpio, highball_gpio_parse, no_dts)
REGISTER_DEVICE(highball_fb, highball_fb_parse, no_dts)
