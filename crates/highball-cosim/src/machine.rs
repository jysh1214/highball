//! The machine inside a computer module: what is where in its memory, and
//! the device tree that tells firmware and kernel about it.
//!
//! The processor, the timer, the interrupt controller and the serial port
//! are Spike's own; the pins and the frame buffer are highball's plugin
//! (`spike/bridge.cc`). Addresses and interrupt numbers here must agree
//! with both.

use highball_core::project::COMPUTER_GPIOS;

use crate::fdt::{Fdt, wide};

/// The processor: RV64GC with counters, and timer interrupts of its own
/// in supervisor mode.
pub const ISA: &str = "rv64imafdc_zicntr_zihpm_sstc";
const ISA_EXTENSIONS: &[&str] = &[
    "i", "m", "a", "f", "d", "c", "zicsr", "zifencei", "zicntr", "zihpm", "sstc",
];
pub const RAM_BASE: u64 = 0x8000_0000;
pub const RAM_MIB: u64 = 256;
const RAM_BYTES: u64 = RAM_MIB << 20;

const CLINT_BASE: u64 = 0x0200_0000;
const PLIC_BASE: u64 = 0x0c00_0000;
const UART_BASE: u64 = 0x1000_0000;
const UART_IRQ: u32 = 1;
/// The general-purpose pins: SiFive's GPIO block.
pub const GPIO_BASE: u64 = 0x1001_2000;
/// Pin `n` interrupts on line `GPIO_FIRST_IRQ + n`.
pub const GPIO_FIRST_IRQ: u32 = 8;
/// The frame buffer: 32 bits a pixel, red in the lowest byte.
pub const FB_BASE: u64 = 0x5000_0000;

/// Ticks of the timer in a second.
const TIMEBASE_HZ: u32 = 10_000_000;
/// The clock of the processor: Spike counts one nanosecond an instruction.
const CPU_HZ: u32 = 1_000_000_000;

/// The kernel command line used when a kernel is flashed without one:
/// messages on the screen, and a console on the serial port.
pub const DEFAULT_BOOTARGS: &str = "console=tty0 console=ttyS0 earlycon";

/// Where in memory Spike puts a kernel: this far from the start.
const KERNEL_OFFSET: u64 = 0x20_0000;

/// Where Spike puts an initial file system of `size` bytes: against the
/// top of memory, one page down.
pub fn initrd_range(size: u64) -> (u64, u64) {
    let end = RAM_BASE + RAM_BYTES - 0x1000;
    (end.saturating_sub(size), end)
}

/// Whether a kernel and an initial file system of these sizes go into the
/// machine's memory, by the rules Spike loads them by; if so, where the
/// file system ends up. Spike leaves out what does not fit without saying
/// so, and the kernel would be told of a file system that is not there.
pub fn fit(kernel: Option<u64>, initrd: Option<u64>) -> Result<Option<(u64, u64)>, String> {
    let megabytes = |size: u64| format!("{:.1} MiB", size as f64 / (1 << 20) as f64);
    if let Some(size) = kernel {
        if size == 0 {
            return Err("the kernel is an empty file".to_string());
        }
        if KERNEL_OFFSET.saturating_add(size) >= RAM_BYTES {
            return Err(format!(
                "the kernel is {}, more than fits in the computer's {RAM_MIB} MiB of memory",
                megabytes(size)
            ));
        }
    }
    let Some(size) = initrd else {
        return Ok(None);
    };
    if size == 0 {
        return Err("the initial file system is an empty file".to_string());
    }
    if size.saturating_add(0x1000) >= RAM_BYTES {
        return Err(format!(
            "the initial file system is {}, more than fits in the computer's {RAM_MIB} MiB of memory",
            megabytes(size)
        ));
    }
    let range = initrd_range(size);
    if kernel.is_some_and(|kernel| RAM_BASE + KERNEL_OFFSET + kernel > range.0) {
        return Err(format!(
            "the initial file system is {}, which with the kernel is more than fits in the \
             computer's {RAM_MIB} MiB of memory",
            megabytes(size)
        ));
    }
    Ok(Some(range))
}

/// The device tree of the machine.
pub fn device_tree(bootargs: &str, initrd: Option<(u64, u64)>, screen: (u32, u32)) -> Vec<u8> {
    // Handles by which nodes refer to each other.
    const CPU_INTC: u32 = 1;
    const PLIC: u32 = 2;
    const GPIO: u32 = 3;
    let reg = |base: u64, size: u64| [wide(base), wide(size)].concat();

    let mut fdt = Fdt::new();
    fdt.begin("");
    fdt.cells("#address-cells", &[2])
        .cells("#size-cells", &[2])
        .string("compatible", "ucbbar,spike-bare-dev")
        .string("model", "highball,computer");

    fdt.begin("chosen");
    fdt.string("stdout-path", &format!("/soc/ns16550@{UART_BASE:x}"));
    if !bootargs.is_empty() {
        fdt.string("bootargs", bootargs);
    }
    if let Some((start, end)) = initrd {
        fdt.cells("linux,initrd-start", &wide(start))
            .cells("linux,initrd-end", &wide(end));
    }
    fdt.end();

    fdt.begin("cpus");
    fdt.cells("#address-cells", &[1])
        .cells("#size-cells", &[0])
        .cells("timebase-frequency", &[TIMEBASE_HZ]);
    fdt.begin("cpu@0");
    fdt.string("device_type", "cpu")
        .cells("reg", &[0])
        .string("status", "okay")
        .string("compatible", "riscv")
        // The same thing said twice: firmware reads the one string, a
        // current kernel wants the list.
        .string("riscv,isa", ISA)
        .string("riscv,isa-base", "rv64i")
        .strings("riscv,isa-extensions", ISA_EXTENSIONS)
        // Three levels of page table are plenty for this much memory, and
        // the fewer there are, the less the simulator has to walk.
        .string("mmu-type", "riscv,sv39")
        .cells("riscv,pmpregions", &[16])
        .cells("riscv,pmpgranularity", &[4])
        .cells("clock-frequency", &[CPU_HZ]);
    fdt.begin("interrupt-controller");
    fdt.cells("#address-cells", &[2])
        .cells("#interrupt-cells", &[1])
        .flag("interrupt-controller")
        .string("compatible", "riscv,cpu-intc")
        .cells("phandle", &[CPU_INTC]);
    fdt.end();
    fdt.end();
    fdt.end();

    fdt.begin(&format!("memory@{RAM_BASE:x}"));
    fdt.string("device_type", "memory")
        .cells("reg", &reg(RAM_BASE, RAM_BYTES));
    fdt.end();

    fdt.begin("soc");
    fdt.cells("#address-cells", &[2])
        .cells("#size-cells", &[2])
        .strings("compatible", &["ucbbar,spike-bare-soc", "simple-bus"])
        .flag("ranges");

    fdt.begin(&format!("clint@{CLINT_BASE:x}"));
    fdt.string("compatible", "riscv,clint0")
        // Machine software and machine timer interrupts.
        .cells("interrupts-extended", &[CPU_INTC, 3, CPU_INTC, 7])
        .cells("reg", &reg(CLINT_BASE, 0xc0000));
    fdt.end();

    fdt.begin(&format!("plic@{PLIC_BASE:x}"));
    fdt.string("compatible", "riscv,plic0")
        .cells("#address-cells", &[2])
        // Machine and supervisor external interrupts.
        .cells("interrupts-extended", &[CPU_INTC, 11, CPU_INTC, 9])
        .cells("reg", &reg(PLIC_BASE, 0x100_0000))
        .cells("riscv,ndev", &[31])
        .cells("riscv,max-priority", &[15])
        .cells("#interrupt-cells", &[1])
        .flag("interrupt-controller")
        .cells("phandle", &[PLIC]);
    fdt.end();

    fdt.begin(&format!("ns16550@{UART_BASE:x}"));
    fdt.string("compatible", "ns16550a")
        .cells("clock-frequency", &[TIMEBASE_HZ])
        .cells("interrupt-parent", &[PLIC])
        .cells("interrupts", &[UART_IRQ])
        .cells("reg", &reg(UART_BASE, 0x100))
        .cells("reg-shift", &[0])
        .cells("reg-io-width", &[1]);
    fdt.end();

    let lines: Vec<u32> = (0..COMPUTER_GPIOS as u32)
        .map(|pin| GPIO_FIRST_IRQ + pin)
        .collect();
    fdt.begin(&format!("gpio@{GPIO_BASE:x}"));
    fdt.string("compatible", "sifive,gpio0")
        .cells("reg", &reg(GPIO_BASE, 0x1000))
        .cells("interrupt-parent", &[PLIC])
        .cells("interrupts", &lines)
        .flag("gpio-controller")
        .cells("#gpio-cells", &[2])
        .flag("interrupt-controller")
        .cells("#interrupt-cells", &[2])
        .cells("ngpios", &[COMPUTER_GPIOS as u32])
        .cells("phandle", &[GPIO]);
    fdt.end();

    let (width, height) = screen;
    fdt.begin(&format!("framebuffer@{FB_BASE:x}"));
    fdt.string("compatible", "simple-framebuffer")
        .cells("reg", &reg(FB_BASE, width as u64 * height as u64 * 4))
        .cells("width", &[width])
        .cells("height", &[height])
        .cells("stride", &[width * 4])
        .string("format", "x8b8g8r8");
    fdt.end();

    fdt.end();

    // How firmware talks to Spike itself: to print, and to switch off.
    fdt.begin("htif");
    fdt.string("compatible", "ucb,htif0");
    fdt.end();

    fdt.end();
    fdt.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fdt::tests::read;

    #[test]
    fn the_device_tree_names_every_device_where_it_is() {
        let lines = read(&device_tree(
            "console=ttyS0",
            Some(initrd_range(0x1000)),
            (640, 480),
        ));
        let has = |line: &str| assert!(lines.iter().any(|l| l == line), "{line} not in {lines:#?}");
        has("/chosen:bootargs=636f6e736f6c653d747479533000");
        has("/chosen:linux,initrd-start=000000008fffe000");
        has("/chosen:linux,initrd-end=000000008ffff000");
        has("/memory@80000000:reg=00000000800000000000000010000000");
        has("/soc/gpio@10012000:reg=00000000100120000000000000001000");
        has("/soc/gpio@10012000:ngpios=00000010");
        has("/soc/framebuffer@50000000:reg=0000000050000000000000000012c000");
        has("/soc/framebuffer@50000000:stride=00000a00");
        // Sixteen pins, sixteen interrupts, from 8 up.
        let interrupts = lines
            .iter()
            .find(|l| l.starts_with("/soc/gpio@10012000:interrupts="))
            .unwrap();
        assert_eq!(
            interrupts.len(),
            "/soc/gpio@10012000:interrupts=".len() + 16 * 8
        );
        assert!(interrupts.ends_with("0000001600000017"));
        // Without a kernel there is nothing to say to one.
        let bare = read(&device_tree("", None, (640, 480)));
        assert!(
            !bare
                .iter()
                .any(|l| l.contains("bootargs") || l.contains("initrd"))
        );
    }

    #[test]
    fn what_does_not_fit_in_memory_is_refused() {
        const MIB: u64 = 1 << 20;
        assert_eq!(fit(None, None), Ok(None));
        assert_eq!(fit(Some(3 * MIB), None), Ok(None));
        // A file system goes against the top of memory, one page down.
        let top = RAM_BASE + RAM_MIB * MIB - 0x1000;
        assert_eq!(
            fit(Some(3 * MIB), Some(2 * MIB)),
            Ok(Some((top - 2 * MIB, top)))
        );
        assert_eq!(fit(None, Some(4096)), Ok(Some((top - 4096, top))));

        // Too big for the memory: said, not passed over as Spike would.
        let refused = |kernel, initrd| fit(kernel, initrd).unwrap_err();
        assert!(
            refused(Some(300 * MIB), None).starts_with("the kernel is 300.0 MiB, more than fits")
        );
        assert!(refused(None, Some(300 * MIB)).starts_with("the initial file system is 300.0 MiB"));
        assert!(refused(Some(MIB), Some(RAM_MIB * MIB - 0x1000)).contains("more than fits"));
        // Each fits alone, and not the two together.
        assert!(refused(Some(200 * MIB), Some(100 * MIB)).contains("with the kernel"));
        assert!(fit(Some(100 * MIB), Some(100 * MIB)).is_ok());
        // Sizes that would wrap a subtraction: a disk image named by mistake.
        assert!(refused(None, Some(3 << 30)).contains("more than fits"));
        assert!(refused(Some(u64::MAX), Some(u64::MAX)).contains("the kernel"));
        assert_eq!(initrd_range(u64::MAX).0, 0);
        assert_eq!(refused(Some(0), None), "the kernel is an empty file");
        assert_eq!(
            refused(None, Some(0)),
            "the initial file system is an empty file"
        );
    }
}
