//! What is an ESP32's own in running one: which QEMU, what is in its flash,
//! how it is strapped, and how its QEMU is started. The conversation with
//! the machine once it runs is `qemu.rs`'s, the same as a Raspberry Pi's.
//!
//! The ESP32 is the one on an ESP32-DevKitC V4: an ESP32-WROOM-32E, which is
//! a chip of revision 3 with two processors and a flash of 4 MB. It runs in
//! Espressif's QEMU (`third-party/qemu-esp32`), which has the chip's own ROM
//! in it: the machine starts the way a chip does, from its flash.
//!
//! Which QEMU: the one `HIGHBALL_QEMU_ESP32` names, if it is set; else the
//! one that was built into `target/qemu-esp32`.
//!
//! # The flash
//!
//! A project names an image of the flash, as Espressif's tools and
//! MicroPython make them, or a program with nothing under it (an ELF file),
//! of which the image is made here ([`flash_of_elf`]). [`flash_of_file`]
//! takes either, and looks at how long a file is and how it begins before
//! it reads it.
//! Either way the ESP32 gets a copy of its own to start from and to write
//! to, [`Kept`], which it keeps for as long as it is not flashed anew:
//! through a press of its reset button too, as a board does.
//!
//! # The straps
//!
//! A chip reads six of its pads as it comes out of reset, to know how it is
//! to start, and this QEMU is told on its command line what they read:
//! [`strap`].

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use highball_core::error::{Error, Result};

use crate::qemu::{Emulator, Files, Kind, Pins, Qemu, choose_for, how_to_build, value};
use crate::spike::private_dir;

/// The QEMU for an ESP32 that is built along with this crate (`build.rs`),
/// if it was built where the source of one is.
pub const BUNDLED: Option<&str> = option_env!("HIGHBALL_BUNDLED_QEMU_ESP32");
/// The command that builds it there by hand.
const BY_HAND: Option<&str> = option_env!("HIGHBALL_QEMU_ESP32_BY_HAND");

/// An ESP32. What it writes to its flash is kept.
const KIND: Kind = Kind {
    name: "the ESP32",
    script: "third-party/build-qemu-esp32.sh",
    page: "docs/esp32.md",
    keeps: true,
    chatter: &["Adding SPI flash device"],
    advice: &[(
        "ROM code binary not found",
        "This QEMU has not got the ESP32's ROM beside it: it looks for esp32-v3-rom.bin and \
         esp32-v3-rom-app.bin in ../share/qemu from where its program is, which is where \
         third-party/build-qemu-esp32.sh puts them (see docs/esp32.md)",
    )],
};

fn failed(message: impl Into<String>) -> Error {
    Error::new("emulator_failed", message)
}

/// Which QEMU to run an ESP32 in: the one the user names, before the one
/// built here.
fn choose(named: Option<&OsStr>, bundled: Option<&Path>) -> Result<PathBuf> {
    let none = format!(
        "an ESP32 runs in Espressif's QEMU, with a device of highball's built into it, and there \
         is none. {} HIGHBALL_QEMU_ESP32 to a qemu-system-xtensa that has the device and \
         highball's patches in it, with the two files of the ESP32's ROM beside it in \
         ../share/qemu (see docs/esp32.md)",
        how_to_build(&KIND, BY_HAND, bundled)
    );
    choose_for("HIGHBALL_QEMU_ESP32", named, bundled, &none)
}

/// The QEMU that an ESP32 runs in.
pub fn locate() -> Result<Qemu> {
    let named = std::env::var_os("HIGHBALL_QEMU_ESP32").filter(|value| !value.is_empty());
    let binary = choose(named.as_deref(), BUNDLED.map(Path::new))?;
    Ok(Qemu { binary })
}

// ------------------------------------------------------------------ flash

/// The flash of the module on a DevKitC, in bytes: 4 MB.
pub const FLASH_SIZE: usize = 4 << 20;
/// The most that an ESP32 has, and that this QEMU takes.
const FLASH_MOST: usize = 16 << 20;
/// Where in its flash an ESP32's ROM looks for what it is to start: a
/// bootloader, as a rule, which then starts the application.
pub const IMAGE_AT: usize = 0x1000;
/// What an image begins with.
const IMAGE_MAGIC: u8 = 0xe9;
/// What an application begins with, after the image's header and the
/// address and length of its first segment: the word 0xABCD5432.
const APPLICATION_AT: usize = 0x20;
const APPLICATION_MAGIC: [u8; 4] = [0x32, 0x54, 0xcd, 0xab];
/// Where the chip sees its flash, through its cache, as data and as
/// instructions: addresses that a program can be built for and that are no
/// memory to put it in.
const FLASH_AS_DATA: std::ops::Range<u32> = 0x3f40_0000..0x3f80_0000;
const FLASH_AS_INSTRUCTIONS: std::ops::Range<u32> = 0x400c_2000..0x40c0_0000;

/// A flash with nothing in it but `image`, from `at` on: a flash that has
/// not been written reads as all ones.
fn flash_with(image: &[u8], at: usize, size: usize) -> Vec<u8> {
    let mut flash = vec![0xff; size];
    flash[at..at + image.len()].copy_from_slice(image);
    flash
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let word = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(word.try_into().expect("four bytes")))
}

fn half(bytes: &[u8], at: usize) -> Option<u16> {
    let half = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes(half.try_into().expect("two bytes")))
}

/// What is wrong with a file that is not a program for an ESP32 at all, by
/// how it begins: the end of a sentence that begins with the file's name.
/// `None` for one that begins as a program for an ESP32 does.
fn not_for_an_esp32(elf: &[u8]) -> Option<String> {
    const EM_XTENSA: u16 = 94;
    if elf.get(..4) != Some(b"\x7fELF") {
        return Some(
            "is not an ELF file: an ESP32's \"elf\" is a program with nothing under it, as \
             examples/firmware/esp32 makes them (an image of its flash goes in as \"image\")"
                .to_string(),
        );
    }
    let Some((&[class, order], machine)) = elf.get(4..6).zip(elf.get(18..20)) else {
        return Some(CUT_SHORT.to_string());
    };
    // Which processor it is for is said the same way in a program of 32
    // bits and in one of 64, in the order of bytes that the file says it
    // has: so one for another computer is called that, whatever else is
    // different about it. (One that says Xtensa in either order is taken
    // at that word, and is then not as an ESP32's is in some other way.)
    let machine: [u8; 2] = machine.try_into().expect("two bytes");
    let either = [u16::from_le_bytes(machine), u16::from_be_bytes(machine)];
    let machine = either[usize::from(order == 2)];
    if !either.contains(&EM_XTENSA) {
        let other = match machine {
            3 => "an x86 processor".to_string(),
            40 => "an ARM processor".to_string(),
            62 => "an x86-64 processor".to_string(),
            183 => "a 64-bit ARM processor".to_string(),
            243 => "a RISC-V processor".to_string(),
            other => format!("another processor (the one that ELF numbers {other})"),
        };
        return Some(format!(
            "is not a program for an ESP32, whose processors are Xtensa: it is for {other}"
        ));
    }
    if [class, order] != [1, 1] {
        return Some("is not a 32-bit little-endian program, as an ESP32's is".to_string());
    }
    None
}

const CUT_SHORT: &str = "is cut short: the file ends before the program that its headers describe";

/// A segment of a program that is to be loaded: the address it goes to,
/// and where in the file its contents are.
type Segment = (u32, std::ops::Range<usize>);

/// Where a program with nothing under it starts, and what of it has to be
/// in memory for that: its segments that are to be loaded, in the order of
/// their addresses. Nothing of the file is copied to find that out.
fn segments_of_elf(elf: &[u8]) -> std::result::Result<(u32, Vec<Segment>), String> {
    const PT_LOAD: u32 = 1;
    // The size of an entry in the list of segments of a 32-bit program.
    const ENTRY: usize = 32;
    let short = || CUT_SHORT.to_string();

    if let Some(what) = not_for_an_esp32(elf) {
        return Err(what);
    }
    let entry = word(elf, 24).ok_or_else(short)?;
    let headers = word(elf, 28).ok_or_else(short)? as usize;
    let size = half(elf, 42).ok_or_else(short)? as usize;
    let count = half(elf, 44).ok_or_else(short)? as usize;
    if count > 0 && size < ENTRY {
        return Err(format!(
            "is not a program that can be read: it says that an entry in its list of segments \
             is {size} bytes long, and one of a 32-bit program is {ENTRY}"
        ));
    }

    let mut segments = Vec::new();
    for n in 0..count {
        // Of a segment's entry: its kind, where it is in the file, where
        // it is to be loaded, and how much of it is in the file.
        let at = n.checked_mul(size).and_then(|at| at.checked_add(headers));
        let field = |n: usize| {
            at.and_then(|at| at.checked_add(4 * n))
                .and_then(|at| word(elf, at))
                .ok_or_else(short)
        };
        let (kind, offset, address, in_file) = (field(0)?, field(1)?, field(3)?, field(4)?);
        if kind != PT_LOAD || in_file == 0 {
            continue;
        }
        let contents = (offset as usize)
            .checked_add(in_file as usize)
            .map(|end| offset as usize..end)
            .filter(|contents| elf.get(contents.clone()).is_some())
            .ok_or_else(short)?;
        let goes = format!("has a segment that is to go to {address:#x}");
        // The ROM puts a segment in memory a word of four bytes at a time.
        if address % 4 != 0 {
            return Err(format!(
                "{goes}, which is not a multiple of 4: the ESP32's ROM puts a program in memory \
                 a word at a time"
            ));
        }
        if address >> 31 != 0 {
            return Err(format!(
                "{goes}: the ESP32's ROM takes an address from 0x80000000 up for something \
                 else than a place in memory"
            ));
        }
        if FLASH_AS_DATA.contains(&address) || FLASH_AS_INSTRUCTIONS.contains(&address) {
            return Err(format!(
                "{goes}, which is where an ESP32 sees its flash, and is no memory to load \
                 anything into: this is a program built to run behind a bootloader, as ESP-IDF \
                 and Arduino build them. Give the image of the whole flash as \"image\" instead \
                 (the file that `idf.py merge-bin` writes, or an Arduino build's merged .bin)"
            ));
        }
        segments.push((address, contents));
    }
    if segments.is_empty() {
        return Err(
            "has nothing in it to load: none of its segments has contents that go into memory"
                .to_string(),
        );
    }
    if segments.len() > 16 {
        return Err(format!(
            "has {} segments to load, and an image that the ESP32's ROM loads has 16 at the most",
            segments.len()
        ));
    }
    // (Two that are to go to one address: in the order of their contents.)
    segments.sort_by(|(a, at), (b, bt)| (a, &elf[at.clone()]).cmp(&(b, &elf[bt.clone()])));
    Ok((entry, segments))
}

/// The image that an ESP32's ROM loads and starts, made of a program with
/// nothing under it: an ELF file as `examples/firmware/esp32` makes them.
/// A header, the segments of the program with where in memory each goes, a
/// checksum, and a SHA-256 of all that.
///
/// It is, byte for byte, what Espressif's `esptool --chip esp32 elf2image
/// --flash-mode dio --flash-freq 40m --flash-size 4MB --use-segments` makes
/// of the same file. Without `--use-segments` esptool goes by the sections
/// of a program and not by its segments: that comes to the same image for
/// a program in which every segment is one section, as those are that
/// `examples/firmware/esp32` makes, and to another, which starts just the
/// same, for one that is laid out otherwise.
///
/// What is wrong with a file that no image can be made of is said as the
/// end of a sentence that begins with the file's name. Nothing is made of
/// a program before it is known to fit in the flash.
pub fn image_of_elf(elf: &[u8]) -> std::result::Result<Vec<u8>, String> {
    let (entry, segments) = segments_of_elf(elf)?;
    // What the image has before the segments, and with each of them: its
    // address and its length, and its contents made up to whole words.
    const HEADER: usize = 24;
    let padded = |contents: &std::ops::Range<usize>| contents.len().next_multiple_of(4);
    let body = segments.iter().fold(HEADER, |length, (_, contents)| {
        length + 8 + padded(contents)
    });
    // The checksum is the last byte of a block of sixteen, and the digest
    // follows it.
    let length = body + 16 - body % 16 + 32;
    let room = FLASH_SIZE - IMAGE_AT;
    if length > room {
        return Err(format!(
            "does not fit: the image of it is {length} bytes, and a flash of 4 MiB has room for \
             {room} from {IMAGE_AT:#x}"
        ));
    }

    // The header: an image of so many segments, for a flash of 4 MB that is
    // read on two data lines at 40 MHz (which any flash chip can do), and
    // where the program starts. Then: no pin for write-protect (0xee), the
    // flash's pins driven as they are, an ESP32 (chip 0) of any revision,
    // and a 1 to say that a SHA-256 of all this follows it.
    let mut image = Vec::with_capacity(length);
    image.extend([IMAGE_MAGIC, segments.len() as u8, 2, 0x20]);
    image.extend(entry.to_le_bytes());
    image.extend([0xee, 0, 0, 0]);
    image.extend([0, 0, 0, 0, 0, 0xff, 0xff, 0, 0, 0, 0, 1]);
    let mut checksum = 0xef;
    for (address, contents) in &segments {
        let data = &elf[contents.clone()];
        image.extend(address.to_le_bytes());
        image.extend((padded(contents) as u32).to_le_bytes());
        image.extend(data);
        image.resize(image.len() + padded(contents) - data.len(), 0);
        checksum = data.iter().fold(checksum, |sum, byte| sum ^ byte);
    }
    image.resize(image.len() + 15 - image.len() % 16, 0);
    image.push(checksum);
    let digest = sha256(&image);
    image.extend(digest);
    Ok(image)
}

/// The flash of an ESP32 that has been given a program with nothing under
/// it: 4 MB, with the image of the program where the ROM looks for one.
pub fn flash_of_elf(elf: &[u8]) -> std::result::Result<Vec<u8>, String> {
    let image = image_of_elf(elf)?;
    Ok(flash_with(&image, IMAGE_AT, FLASH_SIZE))
}

/// What the ESP32's ROM makes of the beginning of an image, before it does
/// anything else with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Header {
    /// It does not begin as an image does.
    None,
    /// The file ends before the header does: after so many bytes of it.
    Short(usize),
    /// It says that the image has so many segments, which is more than the
    /// ROM takes: 32.
    Segments(u8),
    /// It names another chip than the ESP32, which is chip 0.
    Chip(u16),
    /// The ROM goes on to load what it describes.
    Taken,
}

/// The length of an image's header, and the most segments that the ROM
/// takes one to have.
const HEADER_BYTES: usize = 24;
const ROM_SEGMENTS: u8 = 32;

/// What the ROM makes of an image that begins with `bytes`. One that it
/// does not take it calls an invalid header, or the wrong chip, and reads
/// again: for as long as it is left to, and at great cost to this QEMU.
/// So nothing is started that it would not take.
fn header(bytes: &[u8]) -> Header {
    if bytes.first() != Some(&IMAGE_MAGIC) {
        return Header::None;
    }
    if bytes.len() < HEADER_BYTES {
        return Header::Short(bytes.len());
    }
    if bytes[1] > ROM_SEGMENTS {
        return Header::Segments(bytes[1]);
    }
    match half(bytes, 12) {
        Some(0) => Header::Taken,
        chip => Header::Chip(chip.unwrap_or_default()),
    }
}

/// How much of a file is looked at before the whole of it is read: more
/// than enough to tell what the file is.
const HEAD: u64 = 64 << 10;
/// The longest file that is read as a program with nothing under it. What
/// of it goes into the flash is 4 MiB at the most; the rest of such a file
/// is what a compiler leaves in it for a debugger.
const ELF_MOST: u64 = 256 << 20;

/// Where in the flash an image file goes, and how big that flash is: by
/// the beginning of the file, which is `head` (all of it, or at least
/// [`HEAD`] of it), and the length of all of it.
fn place_of_image(head: &[u8], length: u64) -> std::result::Result<(usize, usize), String> {
    const WHOLE: &str = "the image of the whole flash, which has the bootloader and the \
                         partition table in it as well (the file that `idf.py merge-bin` or \
                         `esptool merge-bin` writes; an Arduino build's merged .bin)";
    if head.is_empty() {
        return Err(format!(
            "is an empty file: an ESP32's \"image\" is {WHOLE}, or a file for offset 0x1000 of \
             the flash, as MicroPython's are"
        ));
    }
    // A whole flash may begin with the byte that begins an image, too, by
    // whatever is in it before 0x1000. It is taken for a whole flash where
    // what it begins with is no header that the ROM would take, and what
    // is at 0x1000 is one.
    let inner = head.get(IMAGE_AT..).unwrap_or_default();
    let at = match header(head) {
        Header::Taken => IMAGE_AT,
        Header::None => 0,
        _ if header(inner) == Header::Taken => 0,
        _ => IMAGE_AT,
    };
    // The header of the image that the ROM will find, wherever in the
    // file that is.
    let found = if at == 0 { inner } else { head };
    match header(found) {
        Header::None if head.starts_with(b"\x7fELF") => {
            return Err(format!(
                "is an ELF file, not the image of a flash: a program with nothing under it \
                 goes in as \"elf\", and of one that ESP-IDF or Arduino built an ESP32 takes \
                 {WHOLE}"
            ));
        }
        Header::None => {
            return Err(format!(
                "is not the image of an ESP32's flash: it does not begin as an image does (with \
                 the byte 0xE9), and taken for a whole flash it has no image at 0x1000, which is \
                 where an ESP32 looks for what it is to start. Give {WHOLE}, or a file for offset \
                 0x1000 as MicroPython's are"
            ));
        }
        Header::Short(there) => {
            return Err(format!(
                "is cut short: the image that an ESP32 starts from begins with a header of \
                 {HEADER_BYTES} bytes, and the file ends after {there} of them"
            ));
        }
        Header::Segments(count) => {
            return Err(format!(
                "does not begin with a header that the ESP32's ROM takes: it says that the image \
                 has {count} segments, and the ROM takes one of {ROM_SEGMENTS} at the most"
            ));
        }
        Header::Chip(chip) => {
            let named = match chip {
                2 => "an ESP32-S2",
                5 => "an ESP32-C3",
                9 => "an ESP32-S3",
                12 => "an ESP32-C2",
                13 => "an ESP32-C6",
                16 => "an ESP32-H2",
                _ => "another chip",
            };
            return Err(format!(
                "is an image for {named}, not for an ESP32 (its header names chip {chip}, and \
                 an ESP32 is chip 0): build the firmware for the ESP32 that is on this board"
            ));
        }
        Header::Taken => {}
    }
    if at == IMAGE_AT && head.get(APPLICATION_AT..APPLICATION_AT + 4) == Some(&APPLICATION_MAGIC) {
        return Err(format!(
            "is an application on its own: a bootloader starts that from 0x10000 of the flash, \
             and there is none in this file. Give {WHOLE}"
        ));
    }
    // What the firmware was built for, where its header says: the high
    // half of the fourth byte.
    let built_for = match found[3] >> 4 {
        3 => 8 << 20,
        4 => 16 << 20,
        more @ 5..=7 => {
            return Err(format!(
                "was built for a flash of {} MB (its header says so), and an ESP32's is 16 MB at \
                 the most: build the firmware for a flash of 16 MB or less",
                1 << more
            ));
        }
        _ => FLASH_SIZE,
    };
    let needs = at as u64 + length;
    if needs > FLASH_MOST as u64 {
        return Err(format!(
            "needs a flash of more than 16 MiB (it is {length} bytes, from offset {at:#x} on), \
             and an ESP32's is 16 MiB at the most"
        ));
    }
    let size = (needs as usize).next_power_of_two().max(built_for);
    Ok((at, size))
}

/// What is in the flash of an ESP32 that is flashed with the file at
/// `path`: an image of its flash (`image`), or else a program with nothing
/// under it, of which the image is made here (see [`flash_of_elf`]).
///
/// An image that begins as one does (0xE9) is for offset 0x1000: a
/// bootloader with what follows it, as MicroPython's release files are, or
/// a program with nothing under it that esptool has made an image of. Any
/// other is the whole flash from its beginning, as `esptool merge-bin` and
/// `idf.py merge-bin` write it. The flash is 4 MB, or 8 or 16 where the
/// file is longer than that or says that it was built for more: nothing
/// else will do for this QEMU.
///
/// What is wrong with a file that no ESP32 could start from is said as the
/// end of a sentence that begins with the file's name.
///
/// A file is not read to be told that it is not what it was given as. Its
/// length and its beginning say so, and one that somebody named by
/// mistake may be the image of a disk: only when those are right is the
/// rest of it read.
pub fn flash_of_file(
    path: &Path,
    image: bool,
) -> std::io::Result<std::result::Result<Vec<u8>, String>> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut bytes = Vec::new();
    (&mut file).take(HEAD).read_to_end(&mut bytes)?;
    // (No more of it than it was said to have: it is not to be longer
    // than what was made room for, whatever has happened to it since.)
    let mut rest = (&mut file).take(length.saturating_sub(bytes.len() as u64));
    if image {
        let (at, size) = match place_of_image(&bytes, length) {
            Ok(place) => place,
            Err(what) => return Ok(Err(what)),
        };
        rest.read_to_end(&mut bytes)?;
        return Ok(Ok(flash_with(&bytes, at, size)));
    }
    if let Some(what) = not_for_an_esp32(&bytes) {
        return Ok(Err(what));
    }
    if length > ELF_MOST {
        return Ok(Err(format!(
            "is too long to be read as a program for an ESP32: it is {length} bytes, and one of \
             up to {} MiB is read. What of a program goes into an ESP32 has to fit in the 4 MiB \
             of its flash; where it is what a compiler leaves in the file for a debugger that \
             makes it so long, take that out (xtensa-esp32-elf-strip does)",
            ELF_MOST >> 20
        )));
    }
    rest.read_to_end(&mut bytes)?;
    Ok(flash_of_elf(&bytes))
}

/// The eFuses of the chip in an ESP32-WROOM-32E, which is of revision 3:
/// all as they leave the factory but for the two bits that say so. Firmware
/// reads its chip's revision there, and may refuse an older one.
fn efuses() -> [u8; 124] {
    let mut efuses = [0; 124];
    efuses[13] = 0x80;
    efuses[22] = 0x10;
    efuses
}

/// SHA-256 (FIPS 180-4), which ends an image: no more of it is needed here
/// than this, so it is not worth a library.
fn sha256(message: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    // The message, a one bit, zeros, and its length in bits: a whole number
    // of blocks of sixty-four bytes.
    let mut padded = message.to_vec();
    padded.push(0x80);
    padded.resize((padded.len() + 8).next_multiple_of(64) - 8, 0);
    padded.extend((message.len() as u64 * 8).to_be_bytes());
    for block in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (word, bytes) in w.iter_mut().zip(block.chunks_exact(4)) {
            *word = u32::from_be_bytes(bytes.try_into().expect("four bytes"));
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choice = (e & f) ^ (!e & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(choice)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(majority);
            (h, g, f, e) = (g, f, e, d.wrapping_add(t1));
            (d, c, b, a) = (c, b, a, t1.wrapping_add(t2));
        }
        for (sum, add) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *sum = sum.wrapping_add(add);
        }
    }
    let mut digest = [0; 32];
    for (bytes, word) in digest.chunks_exact_mut(4).zip(state) {
        bytes.copy_from_slice(&word.to_be_bytes());
    }
    digest
}

/// What an ESP32 keeps from one start to the next: its flash and its
/// eFuses, in files of its own that its QEMU reads and writes.
///
/// They are in a directory apart from those of the QEMUs that come and go
/// with every start, and they go when this does: when the ESP32 is flashed
/// anew, or is no more.
pub struct Kept {
    dir: PathBuf,
    /// Held for as long as `dir` is in use.
    _lock: File,
}

impl Kept {
    /// A flash with this in it, and eFuses as they leave the factory.
    pub fn new(flash: &[u8]) -> Result<Kept> {
        let (dir, lock) = private_dir()?;
        let kept = Kept { dir, _lock: lock };
        for (path, contents) in [(kept.flash(), flash), (kept.efuses(), &efuses()[..])] {
            fs::write(&path, contents).map_err(|e| failed(format!("{}: {e}", path.display())))?;
        }
        Ok(kept)
    }

    /// The file that is the flash.
    pub fn flash(&self) -> PathBuf {
        self.dir.join("flash")
    }

    /// The file that is the eFuses.
    pub fn efuses(&self) -> PathBuf {
        self.dir.join("efuses")
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

// ----------------------------------------------------------------- straps

/// The pads that the chip itself pulls up as it comes out of reset, and
/// those that it pulls down: bit `n` is `GPIOn`. Nothing is driven. These
/// are what its bridge reports first, before the machine has run; they are
/// written down here as well because they are wanted before there is a QEMU
/// to ask: a pad that nothing on the board holds is strapped by them.
pub const PULLED_UP: u64 = 0xc02b;
pub const PULLED_DOWN: u64 = 0x3014;

/// The bits of what [`strap`] gives that are `GPIO0` and `GPIO12`.
const STRAP_GPIO0: u8 = 1 << 4;
const STRAP_GPIO12: u8 = 1 << 5;

/// What the chip is strapped to by the levels on six of its pads (bit `n`
/// of `levels` is `GPIOn`), as its `GPIO_STRAP` register then has it:
/// `GPIO12`, `GPIO0`, `GPIO2`, `GPIO4`, `GPIO15` and `GPIO5`, the highest
/// bit first. A board with nothing on those pads gives 0x13.
pub fn strap(levels: u64) -> u8 {
    [12, 0, 2, 4, 15, 5]
        .iter()
        .fold(0, |strap, pad| strap << 1 | (levels >> pad & 1) as u8)
}

/// Whether a chip strapped so waits for a program to be sent to it, and
/// starts none from its flash: `GPIO0` was low. Unless `GPIO2` was high
/// and `GPIO4` low, or those two high and both `GPIO15` and `GPIO5` low:
/// with these its ROM starts from the flash all the same (it calls them
/// `HSPI_FLASH_BOOT` and `SPI_FLASH_BOOT`).
pub fn waits_for_download(strap: u8) -> bool {
    let from_flash = 0b01000..=0b01100;
    strap & STRAP_GPIO0 == 0 && !from_flash.contains(&(strap & 0b11111))
}

/// Whether a chip strapped so gives its flash 1.8 V: `GPIO12` was high.
pub fn flash_at_1v8(strap: u8) -> bool {
    strap & STRAP_GPIO12 != 0
}

// ------------------------------------------------------------------ start

/// What an ESP32 is started with.
#[derive(Clone, Debug)]
pub struct Boot {
    /// Its flash and its eFuses: files that are its own, and are written.
    pub flash: PathBuf,
    pub efuses: PathBuf,
    /// What the board has strapped it to.
    pub strap: u8,
}

/// The command line of a QEMU that is an ESP32.
fn command(qemu: &Qemu, boot: &Boot, files: &Files) -> Result<Command> {
    let mut command = Command::new(&qemu.binary);
    command
        // Both of its processors: the machine has two by itself. And no
        // memory beyond the chip's own, which a WROOM-32E has not got.
        .args(["-M", "esp32", "-accel", "tcg"])
        // Four nanoseconds an instruction, and no waiting for the real
        // clock when the processors sleep: the machine's time is its own,
        // and the bridge's to hand out.
        .args(["-icount", "shift=2,sleep=off"])
        // Its processors held until the bridge lets them go.
        .arg("-S")
        // (A reset that the firmware makes, or a watchdog, is the machine's
        // own business and happens in this QEMU: so not `-no-reboot`,
        // which would end it there.)
        .args(["-display", "none", "-monitor", "none", "-nodefaults"])
        // The same "random" numbers every time.
        .args(["-seed", "1"])
        // What it prints on its first serial port goes to a file, which is
        // read back after each stop: the text is there exactly when the
        // machine has got that far.
        .arg("-chardev")
        .arg(format!("file,id=hbcon,path={}", value(files.console)?))
        .args(["-serial", "chardev:hbcon"])
        // The flash, which the machine writes to: the file is this ESP32's
        // own. Its size says which flash chip the machine has.
        .arg("-drive")
        .arg(format!("file={},if=mtd,format=raw", value(&boot.flash)?))
        .arg("-global")
        .arg(format!(
            "driver=esp32.gpio,property=strap_mode,value={:#x}",
            boot.strap
        ))
        .arg("-drive")
        .arg(format!(
            "file={},if=none,format=raw,id=efuse",
            value(&boot.efuses)?
        ))
        .args([
            "-global",
            "driver=nvram.esp32.efuse,property=drive,value=efuse",
        ])
        .arg("-device")
        .arg(format!(
            "highball-bridge,socket={},console=hbcon",
            value(files.socket)?
        ))
        // Whatever QEMU makes for itself while it runs, it makes here. (It
        // finds the two files of the ROM by itself, beside its program.)
        .env("TMPDIR", files.dir);
    Ok(command)
}

/// Start an ESP32. Its machine has stopped once when this returns, before
/// it has run at all.
pub fn start(qemu: &Qemu, boot: &Boot) -> Result<Emulator> {
    let emulator = Emulator::launch(KIND, |files| command(qemu, boot, files))?;
    as_strapped(emulator.began())?;
    Ok(emulator)
}

/// See that the pins of a machine begin as the board took them to: it was
/// given the chip's pulls before there was a QEMU to say what they are, and
/// the straps were read by them.
fn as_strapped(began: Option<Pins>) -> Result<()> {
    let pulls = Pins {
        up: PULLED_UP,
        down: PULLED_DOWN,
        ..Pins::default()
    };
    if began == Some(pulls) {
        return Ok(());
    }
    let began = began.unwrap_or_default();
    Err(failed(format!(
        "the bridge in QEMU says that an ESP32 starts with its pins pulled up {:#x} and down \
         {:#x}, and driving {:#x}, where this highball has pulled them up {PULLED_UP:#x} and \
         down {PULLED_DOWN:#x} to read the straps: this QEMU and this highball are not of an \
         age (build it again with {})",
        began.up, began.down, began.drives, KIND.script
    )))
}

/// For tests: the most memory that this process has had in use at one
/// time, in bytes, where the system says. Linux does.
#[cfg(test)]
pub(crate) fn most_memory() -> Option<u64> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|line| line.starts_with("VmHWM:"))?;
    let kilobytes: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kilobytes << 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// The flash of an ESP32 that is given the image `file`, all of which is
    /// here already.
    fn flash_of_image(file: &[u8]) -> std::result::Result<Vec<u8>, String> {
        let (at, size) = place_of_image(file, file.len() as u64)?;
        Ok(flash_with(file, at, size))
    }

    /// A file of the tests' own programs for the ESP32.
    fn kept_file(name: &str) -> Vec<u8> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/firmware/esp32")
            .join(name);
        fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    #[test]
    fn a_digest_is_what_the_standard_says_it_is() {
        // The examples of FIPS 180-4: no message, one of a block, and one
        // that takes two.
        for (message, digest) in [
            (
                "",
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            ),
            (
                "abc",
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
            (
                "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
                "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
            ),
        ] {
            assert_eq!(hex(&sha256(message.as_bytes())), digest, "{message:?}");
        }
        // And lengths on either side of where the padding takes a block
        // more: a million times "a" is the standard's too.
        assert_eq!(
            hex(&sha256(&[b'a'; 55])),
            "9f4390f8d30c2dd92ec9f095b65e2b9ae9b0a925a5258e241c9f1e910f734318"
        );
        assert_eq!(
            hex(&sha256(&[b'a'; 56])),
            "b35439a4ac6f0948b6d6f9e3c6af0f5f590ce20f1bde7090ef7970686ec6738a"
        );
        assert_eq!(
            hex(&sha256(&vec![b'a'; 1_000_000])),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn the_image_of_a_program_is_what_espressifs_tool_makes_of_it() {
        // pulse.bin is esptool's image of pulse.elf (see the Makefile
        // beside them): highball's own has to be that, byte for byte.
        let (elf, theirs) = (kept_file("pulse.elf"), kept_file("pulse.bin"));
        let ours = image_of_elf(&elf).unwrap();
        assert!(ours == theirs, "the image of pulse.elf is not pulse.bin");
        // In the flash it is at 0x1000, and the rest reads as a flash does
        // that has not been written.
        let flash = flash_of_elf(&elf).unwrap();
        assert_eq!(flash.len(), 4 << 20);
        assert!(flash[0x1000..0x1000 + theirs.len()] == theirs[..]);
        let written = 0x1000..0x1000 + theirs.len();
        let blank = (0..flash.len()).filter(|at| !written.contains(at));
        assert!(blank.into_iter().all(|at| flash[at] == 0xff));
    }

    /// A program as an ELF file: for the processor that ELF numbers
    /// `machine`, in segments that are each to go to an address.
    fn elf(machine: u16, segments: &[(u32, &[u8])]) -> Vec<u8> {
        let word = |n: u32| n.to_le_bytes();
        let half = |n: u16| n.to_le_bytes();
        let mut elf = b"\x7fELF\x01\x01\x01".to_vec();
        elf.resize(16, 0);
        elf.extend(half(2));
        elf.extend(half(machine));
        // The version, where it starts, where its segments are listed, and
        // where its sections would be; flags; then the sizes of things.
        for n in [1, 0x4008_0000, 52, 0, 0] {
            elf.extend(word(n));
        }
        for n in [52, 32, segments.len() as u16, 0, 0, 0] {
            elf.extend(half(n));
        }
        let mut at = 52 + 32 * segments.len() as u32;
        for (address, data) in segments {
            let length = data.len() as u32;
            // A segment to load: where it is in the file, where the
            // processor sees it, where it goes, how long it is here and
            // in memory, what may be done with it, how it is aligned.
            for n in [1, at, 0x1234_5678, *address, length, length + 8, 7, 4] {
                elf.extend(word(n));
            }
            at += length;
        }
        for (_, data) in segments {
            elf.extend(*data);
        }
        elf
    }

    const XTENSA: u16 = 94;

    #[test]
    fn an_image_has_the_segments_of_its_program_in_the_order_of_their_addresses() {
        // Four segments, not in order: one of a length that is no multiple
        // of four, one that has nothing in the file, and one that is not
        // there to be loaded (a note, by the number of its kind).
        let mut program = elf(
            XTENSA,
            &[
                (0x4008_0000, b"instructions"),
                (0x3ffb_0010, b""),
                (0x3ffb_0000, b"data!"),
                (0x3ffb_0020, b"a note, and no part of the program"),
            ],
        );
        program[52 + 3 * 32] = 4;
        let image = image_of_elf(&program).unwrap();
        // The header: an image of two segments, read on two lines at
        // 40 MHz from a flash of 4 MB, starting at the program's start;
        // no write-protect pin, chip 0, any revision, a digest follows.
        let header = [
            0xe9, 2, 2, 0x20, 0x00, 0x00, 0x08, 0x40, 0xee, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0,
            0, 0, 0, 1,
        ];
        assert_eq!(image[..24], header);
        let mut body = Vec::new();
        body.extend(0x3ffb_0000_u32.to_le_bytes());
        body.extend(8_u32.to_le_bytes());
        body.extend(b"data!\0\0\0");
        body.extend(0x4008_0000_u32.to_le_bytes());
        body.extend(12_u32.to_le_bytes());
        body.extend(b"instructions");
        assert_eq!(image[24..24 + body.len()], body[..]);
        // Zeros up to the last byte of a block of sixteen, which is the
        // checksum: 0xef and every byte of the segments, one over the
        // other. Then the digest of all of it.
        let end = image.len() - 32;
        assert_eq!(end % 16, 0);
        assert!(
            image[24 + body.len()..end - 1]
                .iter()
                .all(|byte| *byte == 0)
        );
        let sum = b"data!instructions"
            .iter()
            .fold(0xef, |sum, byte| sum ^ byte);
        assert_eq!(image[end - 1], sum);
        assert_eq!(image[end..], sha256(&image[..end]));
        // Sixteen segments is the most.
        let many: Vec<(u32, &[u8])> = (0..17)
            .map(|n| (0x3ffb_0000 + 16 * n, &b"word"[..]))
            .collect();
        assert_eq!(image_of_elf(&elf(XTENSA, &many[..16])).unwrap()[1], 16);
    }

    #[test]
    fn a_program_that_the_rom_could_not_load_is_refused_for_what_is_wrong_with_it() {
        let whole = elf(XTENSA, &[(0x3ffb_0000, b"data")]);
        let goes_to = |address: u32| image_of_elf(&elf(XTENSA, &[(address, b"data")]));
        let seventeen: Vec<(u32, &[u8])> = (0..17)
            .map(|n| (0x3ffb_0000 + 16 * n, &b"word"[..]))
            .collect();
        let cut = "is cut short: the file ends before the program that its headers describe";
        let flash = "which is where an ESP32 sees its flash, and is no memory to load anything \
                     into: this is a program built to run behind a bootloader, as ESP-IDF and \
                     Arduino build them. Give the image of the whole flash as \"image\" instead \
                     (the file that `idf.py merge-bin` writes, or an Arduino build's merged .bin)";
        // A program for an Xtensa processor that is of 64 bits, and one
        // whose bytes are the other way round, or that says they are:
        // none of them is an ESP32's.
        let (mut wide, mut turned, mut marked) = (whole.clone(), whole.clone(), whole.clone());
        wide[4] = 2;
        (turned[5], marked[5]) = (2, 2);
        turned[18..20].copy_from_slice(&XTENSA.to_be_bytes());
        // The programs of the other computers here, as far as this looks
        // at them: 64 bits, for a RISC-V processor and for an ARM one.
        let (mut module, mut pi) = (elf(243, &[]), elf(183, &[]));
        (module[4], pi[4]) = (2, 2);
        // And one that says that an entry in its list of segments has no
        // length, or less than it has to have.
        let (mut none, mut less) = (whole.clone(), whole.clone());
        none[42..44].copy_from_slice(&0_u16.to_le_bytes());
        less[42..44].copy_from_slice(&31_u16.to_le_bytes());
        let entries = |size: u32| {
            format!(
                "is not a program that can be read: it says that an entry in its list of \
                 segments is {size} bytes long, and one of a 32-bit program is 32"
            )
        };
        for (refused, why) in [
            (
                image_of_elf(b"\xe9 an image, say"),
                "is not an ELF file: an ESP32's \"elf\" is a program with nothing under it, as \
                 examples/firmware/esp32 makes them (an image of its flash goes in as \"image\")"
                    .to_string(),
            ),
            (
                image_of_elf(&wide),
                "is not a 32-bit little-endian program, as an ESP32's is".to_string(),
            ),
            (
                image_of_elf(&turned),
                "is not a 32-bit little-endian program, as an ESP32's is".to_string(),
            ),
            (
                image_of_elf(&marked),
                "is not a 32-bit little-endian program, as an ESP32's is".to_string(),
            ),
            (
                image_of_elf(&elf(243, &[(0x4200_0000, b"data")])),
                "is not a program for an ESP32, whose processors are Xtensa: it is for a RISC-V \
                 processor"
                    .to_string(),
            ),
            (
                image_of_elf(&module),
                "is not a program for an ESP32, whose processors are Xtensa: it is for a RISC-V \
                 processor"
                    .to_string(),
            ),
            (
                image_of_elf(&pi),
                "is not a program for an ESP32, whose processors are Xtensa: it is for a 64-bit \
                 ARM processor"
                    .to_string(),
            ),
            (
                image_of_elf(&elf(8, &[(0x3ffb_0000, b"data")])),
                "is not a program for an ESP32, whose processors are Xtensa: it is for another \
                 processor (the one that ELF numbers 8)"
                    .to_string(),
            ),
            (image_of_elf(&none), entries(0)),
            (image_of_elf(&less), entries(31)),
            // Cut off after the four bytes that begin it, in its header,
            // in the list of its segments, and in the last of them.
            (image_of_elf(&whole[..4]), cut.to_string()),
            (image_of_elf(&whole[..17]), cut.to_string()),
            (image_of_elf(&whole[..19]), cut.to_string()),
            (image_of_elf(&whole[..43]), cut.to_string()),
            (image_of_elf(&whole[..80]), cut.to_string()),
            (image_of_elf(&whole[..whole.len() - 1]), cut.to_string()),
            (
                image_of_elf(&elf(XTENSA, &[])),
                "has nothing in it to load: none of its segments has contents that go into memory"
                    .to_string(),
            ),
            (
                image_of_elf(&elf(XTENSA, &[(0x3ffb_0000, b"")])),
                "has nothing in it to load: none of its segments has contents that go into memory"
                    .to_string(),
            ),
            (
                goes_to(0x3ffb_0002),
                "has a segment that is to go to 0x3ffb0002, which is not a multiple of 4: the \
                 ESP32's ROM puts a program in memory a word at a time"
                    .to_string(),
            ),
            (
                goes_to(0x8000_0000),
                "has a segment that is to go to 0x80000000: the ESP32's ROM takes an address \
                 from 0x80000000 up for something else than a place in memory"
                    .to_string(),
            ),
            // As ESP-IDF lays an application out: its constants and its
            // instructions where the flash is seen.
            (
                goes_to(0x3f40_0020),
                format!("has a segment that is to go to 0x3f400020, {flash}"),
            ),
            (
                goes_to(0x400d_0020),
                format!("has a segment that is to go to 0x400d0020, {flash}"),
            ),
            (
                goes_to(0x3f7f_fffc),
                format!("has a segment that is to go to 0x3f7ffffc, {flash}"),
            ),
            (
                goes_to(0x400c_2000),
                format!("has a segment that is to go to 0x400c2000, {flash}"),
            ),
            (
                goes_to(0x40bf_fffc),
                format!("has a segment that is to go to 0x40bffffc, {flash}"),
            ),
            (
                image_of_elf(&elf(XTENSA, &seventeen)),
                "has 17 segments to load, and an image that the ESP32's ROM loads has 16 at the \
                 most"
                    .to_string(),
            ),
        ] {
            assert_eq!(refused, Err(why));
        }
        // Memory on either side of where the flash is seen is memory.
        for address in [
            0x3f3f_fffc,
            0x3f80_0000,
            0x400c_1ffc,
            0x40c0_0000,
            0x7fff_fffc,
        ] {
            assert!(goes_to(address).is_ok(), "{address:#x}");
        }
        // And a program can be too long for the flash: all of it has to
        // fit behind 0x1000.
        let most = vec![0; (4 << 20) - 0x1000 - 24 - 8 - 16 - 32];
        assert_eq!(
            flash_of_elf(&elf(XTENSA, &[(0x3ffb_0000, &most)])).map(|flash| flash.len()),
            Ok(4 << 20)
        );
        let more = vec![0; most.len() + 16];
        assert_eq!(
            flash_of_elf(&elf(XTENSA, &[(0x3ffb_0000, &more)])),
            Err(
                "does not fit: the image of it is 4190224 bytes, and a flash of 4 MiB has room \
                 for 4190208 from 0x1000"
                    .to_string()
            )
        );
    }

    #[test]
    fn a_program_of_too_many_segments_is_refused_before_any_of_them_is_copied() {
        // A made-up file of 4 MiB that lists a thousand segments to load,
        // each of them all of the file: four gigabytes, if they were
        // copied to be counted.
        let (segments, length) = (1000, 4_usize << 20);
        let mut program = elf(XTENSA, &vec![(0x3ffb_0000, &b""[..]); segments]);
        for n in 0..segments {
            let entry = 52 + 32 * n;
            program[entry + 4..entry + 8].copy_from_slice(&0_u32.to_le_bytes());
            program[entry + 16..entry + 20].copy_from_slice(&(length as u32).to_le_bytes());
        }
        program.resize(length, 0);
        let before = most_memory();
        assert_eq!(
            image_of_elf(&program),
            Err(
                "has 1000 segments to load, and an image that the ESP32's ROM loads has 16 at \
                 the most"
                    .to_string()
            )
        );
        // Nor is an image made of sixteen of them to find that it does not
        // fit: it would be of 64 MiB.
        program[44..46].copy_from_slice(&16_u16.to_le_bytes());
        assert_eq!(
            image_of_elf(&program),
            Err(
                "does not fit: the image of it is 67109056 bytes, and a flash of 4 MiB has room \
                 for 4190208 from 0x1000"
                    .to_string()
            )
        );
        if let (Some(before), Some(after)) = (before, most_memory()) {
            let more = after.saturating_sub(before) >> 20;
            assert!(more < 1024, "{more} MiB more were in use at one time");
        }
    }

    #[test]
    fn a_file_is_looked_at_by_its_length_and_its_beginning_before_it_is_read() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("highball-test-long-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // A file of a gigabyte and a half that begins with this: the rest
        // of it is a hole, and takes no room.
        let long = |name: &str, begins: &[u8]| {
            let path = dir.join(name);
            let mut file = File::create(&path).unwrap();
            file.write_all(begins).unwrap();
            file.set_len(3 << 29).unwrap();
            path
        };
        let refused = |path: &Path, image: bool| {
            let flash = flash_of_file(path, image).unwrap();
            flash.map(|flash| flash.len()).expect_err("refused")
        };
        let (image, program) = (kept_file("pulse.bin"), kept_file("pulse.elf"));
        let before = most_memory();
        // The image of a disk, say, that was named by mistake: it is not
        // read to be told that it is none of an ESP32's flash, nor that it
        // is no program.
        let disk = long("disk.img", b"");
        assert!(refused(&disk, true).starts_with("is not the image of an ESP32's flash: "));
        assert!(refused(&disk, false).starts_with("is not an ELF file: "));
        // Nor is one that begins as it should, and is far too long.
        assert_eq!(
            refused(&long("long.bin", &image), true),
            "needs a flash of more than 16 MiB (it is 1610612736 bytes, from offset 0x1000 on), \
             and an ESP32's is 16 MiB at the most"
        );
        assert_eq!(
            refused(&long("long.elf", &program), false),
            "is too long to be read as a program for an ESP32: it is 1610612736 bytes, and one \
             of up to 256 MiB is read. What of a program goes into an ESP32 has to fit in the 4 \
             MiB of its flash; where it is what a compiler leaves in the file for a debugger that \
             makes it so long, take that out (xtensa-esp32-elf-strip does)"
        );
        // And a file that is an image is no program, however long it is.
        assert!(refused(&long("image.elf", &image), false).starts_with("is not an ELF file: "));
        if let (Some(before), Some(after)) = (before, most_memory()) {
            let more = after.saturating_sub(before) >> 20;
            assert!(more < 1024, "{more} MiB more were in use at one time");
        }

        // A file that is what it was given as is read whole, and its flash
        // is what its bytes come to: also when it is longer than what is
        // looked at first, here a whole flash of 8 MiB.
        let mut whole = vec![0xff; 8 << 20];
        whole[0x1000..][..image.len()].copy_from_slice(&image);
        whole[0x70_0000..][..7].copy_from_slice(b"written");
        for (name, bytes, is_image) in [
            ("pulse.bin", &image, true),
            ("pulse.elf", &program, false),
            ("whole.bin", &whole, true),
        ] {
            let path = dir.join(name);
            fs::write(&path, bytes).unwrap();
            let expected = match is_image {
                true => flash_of_image(bytes),
                false => flash_of_elf(bytes),
            };
            assert!(
                flash_of_file(&path, is_image).unwrap() == expected,
                "{name}"
            );
            assert!(expected.is_ok(), "{name}");
        }
        // One that is not there is the system's to say.
        assert!(flash_of_file(&dir.join("none.bin"), true).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_image_goes_where_its_first_byte_says_into_a_flash_that_is_big_enough() {
        let image = kept_file("pulse.bin");
        let of_elf = flash_of_elf(&kept_file("pulse.elf")).unwrap();
        // An image goes to 0x1000, where the ROM looks for one.
        assert!(flash_of_image(&image).unwrap() == of_elf);
        // Any other file is the whole flash, from its beginning: as short
        // as `esptool merge-bin` leaves it, or made up to a size.
        let mut merged = vec![0xff; 0x1000];
        merged.extend(&image);
        assert!(flash_of_image(&merged).unwrap() == of_elf);
        assert!(flash_of_image(&of_elf).unwrap() == of_elf);
        // The flash is of 4 MB, or of 8 or 16 when the file needs it.
        let size_of = |file: &[u8]| flash_of_image(file).map(|flash| flash.len());
        let whole = |length: usize| {
            let mut whole = merged.clone();
            whole.resize(length, 0xff);
            whole
        };
        let from_0x1000 = |length: usize| {
            let mut file = image.clone();
            file.resize(length, 0xff);
            file
        };
        for (file, megabytes) in [
            (whole(2 << 20), 4),
            (whole((4 << 20) + 1), 8),
            (whole(8 << 20), 8),
            (whole((8 << 20) + 1), 16),
            (whole(16 << 20), 16),
            (from_0x1000((4 << 20) - 0x1000), 4),
            (from_0x1000((4 << 20) - 0x1000 + 1), 8),
            (from_0x1000((16 << 20) - 0x1000), 16),
        ] {
            assert_eq!(size_of(&file), Ok(megabytes << 20), "{} bytes", file.len());
        }
        assert_eq!(
            size_of(&whole((16 << 20) + 1)),
            Err(
                "needs a flash of more than 16 MiB (it is 16777217 bytes, from offset 0x0 on), \
                 and an ESP32's is 16 MiB at the most"
                    .to_string()
            )
        );
        assert_eq!(
            size_of(&from_0x1000((16 << 20) - 0x1000 + 1)),
            Err(
                "needs a flash of more than 16 MiB (it is 16773121 bytes, from offset 0x1000 \
                 on), and an ESP32's is 16 MiB at the most"
                    .to_string()
            )
        );
        // Or when the firmware says, in the high half of the fourth byte of
        // its header, that it was built for more: in a flash smaller than
        // that it would start and then give up.
        let built_for = |size: u8, merged: bool| {
            let mut file = image.clone();
            file[3] = size << 4 | file[3] & 15;
            if merged {
                file.splice(..0, vec![0xff; 0x1000]);
            }
            size_of(&file)
        };
        for merged in [false, true] {
            for (size, megabytes) in [(0, 4), (1, 4), (2, 4), (3, 8), (4, 16), (8, 4), (15, 4)] {
                assert_eq!(built_for(size, merged), Ok(megabytes << 20), "{size}");
            }
            for (size, megabytes) in [(5, 32), (6, 64), (7, 128)] {
                assert_eq!(
                    built_for(size, merged),
                    Err(format!(
                        "was built for a flash of {megabytes} MB (its header says so), and an \
                         ESP32's is 16 MB at the most: build the firmware for a flash of 16 MB \
                         or less"
                    ))
                );
            }
        }
        // What is put in is all there, and the rest reads as a flash does
        // that has not been written.
        let flash = flash_of_image(&whole((4 << 20) + 1)).unwrap();
        assert!(flash[..0x1000 + image.len()] == merged[..]);
        assert!(
            flash[0x1000 + image.len()..]
                .iter()
                .all(|byte| *byte == 0xff)
        );
    }

    #[test]
    fn a_file_that_is_no_image_of_an_esp32s_flash_is_refused_for_what_it_is() {
        let image = kept_file("pulse.bin");
        let whole = "the image of the whole flash, which has the bootloader and the partition \
                     table in it as well (the file that `idf.py merge-bin` or `esptool \
                     merge-bin` writes; an Arduino build's merged .bin)";
        let refused = |file: &[u8]| {
            flash_of_image(file)
                .map(|flash| flash.len())
                .expect_err("refused")
        };
        assert_eq!(
            refused(b""),
            format!(
                "is an empty file: an ESP32's \"image\" is {whole}, or a file for offset 0x1000 \
                 of the flash, as MicroPython's are"
            )
        );
        // An application as ESP-IDF, Arduino and PlatformIO build it: an
        // image, with the word that begins its description of itself after
        // the header and the address and length of the first segment.
        let mut application = image.clone();
        application[0x20..0x24].copy_from_slice(&0xabcd_5432_u32.to_le_bytes());
        assert_eq!(
            refused(&application),
            format!(
                "is an application on its own: a bootloader starts that from 0x10000 of the \
                 flash, and there is none in this file. Give {whole}"
            )
        );
        // (In a whole flash that word means nothing at that place.)
        let mut merged = vec![0xff; 0x1000];
        merged.extend(&application);
        merged[0x20..0x24].copy_from_slice(&0xabcd_5432_u32.to_le_bytes());
        assert!(flash_of_image(&merged).is_ok());
        // An image for another chip, by the number in its header: alone,
        // and in a whole flash.
        for (chip, named) in [
            (2, "an ESP32-S2"),
            (5, "an ESP32-C3"),
            (9, "an ESP32-S3"),
            (12, "an ESP32-C2"),
            (13, "an ESP32-C6"),
            (16, "an ESP32-H2"),
            (1, "another chip"),
            (0x0100, "another chip"),
        ] {
            let mut other = image.clone();
            other[12..14].copy_from_slice(&u16::to_le_bytes(chip));
            let why = format!(
                "is an image for {named}, not for an ESP32 (its header names chip {chip}, and \
                 an ESP32 is chip 0): build the firmware for the ESP32 that is on this board"
            );
            assert_eq!(refused(&other), why);
            other.splice(..0, vec![0xff; 0x1000]);
            assert_eq!(refused(&other), why);
        }
        // Neither an image nor a flash with one in it where the ROM looks.
        let nothing = format!(
            "is not the image of an ESP32's flash: it does not begin as an image does (with \
             the byte 0xE9), and taken for a whole flash it has no image at 0x1000, which is \
             where an ESP32 looks for what it is to start. Give {whole}, or a file for offset \
             0x1000 as MicroPython's are"
        );
        let mut elsewhere = vec![0xff; 0x1001];
        elsewhere.extend(&image);
        for file in [&b"notes"[..], &[0xff; 0x1000], &[0xff; 0x1001], &elsewhere] {
            assert_eq!(refused(file), nothing, "{} bytes", file.len());
        }
        assert_eq!(
            refused(&kept_file("pulse.elf")),
            format!(
                "is an ELF file, not the image of a flash: a program with nothing under it goes \
                 in as \"elf\", and of one that ESP-IDF or Arduino built an ESP32 takes {whole}"
            )
        );
        // An image that is cut off before its header ends: the ROM would
        // find no header there that it takes, and look again without end.
        // Alone, and in a whole flash.
        for there in [1, 2, 4, 8, 12, 13, 14, 23] {
            let why = format!(
                "is cut short: the image that an ESP32 starts from begins with a header of 24 \
                 bytes, and the file ends after {there} of them"
            );
            assert_eq!(refused(&image[..there]), why);
            let mut merged = vec![0xff; 0x1000];
            merged.extend(&image[..there]);
            assert_eq!(refused(&merged), why);
        }
        // With all of its header it is taken, whatever is missing after
        // that: the ROM says what it makes of the rest.
        assert!(flash_of_image(&image[..24]).is_ok());
        // And a header that says more segments than the ROM takes, which
        // is 32.
        let mut many = image.clone();
        many[1] = 32;
        assert!(flash_of_image(&many).is_ok());
        for count in [33, 255] {
            many[1] = count;
            let why = format!(
                "does not begin with a header that the ESP32's ROM takes: it says that the \
                 image has {count} segments, and the ROM takes one of 32 at the most"
            );
            assert_eq!(refused(&many), why);
            let mut merged = vec![0xff; 0x1000];
            merged.extend(&many);
            assert_eq!(refused(&merged), why);
        }
    }

    #[test]
    fn a_whole_flash_that_begins_as_an_image_does_is_a_whole_flash_all_the_same() {
        // The first byte of a file says whether it is an image for 0x1000
        // or a whole flash. But a whole flash can begin with that byte as
        // well, by whatever is in it before 0x1000: it is taken for what
        // it is when what it begins with is no header that the ROM would
        // take, and what it has at 0x1000 is one.
        let image = kept_file("pulse.bin");
        let of_elf = flash_of_elf(&kept_file("pulse.elf")).unwrap();
        let mut whole = vec![0xff; 0x1000];
        whole.extend(&image);
        for begins in [
            &[0xe9][..],
            &[0xe9, 0xff],
            &[0xe9, 3, 2, 0x20, 0, 0, 8, 0x40, 0xee, 0, 0, 0, 5, 0],
        ] {
            whole[..begins.len()].copy_from_slice(begins);
            let mut expected = of_elf.clone();
            expected[..begins.len()].copy_from_slice(begins);
            assert!(flash_of_image(&whole).unwrap() == expected, "{begins:02x?}");
        }
        // One that begins with a header that the ROM would take is an
        // image for 0x1000, whatever is further on in it. And one that has
        // nothing at 0x1000 either is refused for what it begins with.
        let mut twice = image.clone();
        twice.resize(0x1000, 0xff);
        twice.extend(&image);
        let flash = flash_of_image(&twice).unwrap();
        assert!(flash[0x1000..0x1000 + twice.len()] == twice[..]);
        let mut other = image.clone();
        other[12] = 5;
        other.resize(0x2000, 0xff);
        assert!(
            flash_of_image(&other)
                .unwrap_err()
                .starts_with("is an image for an ESP32-C3")
        );
    }

    #[test]
    fn the_chip_is_strapped_by_six_of_its_pads() {
        // With nothing on them, its own pulls decide.
        assert_eq!(strap(PULLED_UP), 0x13);
        assert_eq!(strap(0), 0);
        assert_eq!(strap(u64::MAX), 0x3f);
        // Each pad has its bit, and no other pad has any.
        for (pad, bit) in [
            (12, 0x20),
            (0, 0x10),
            (2, 0x08),
            (4, 0x04),
            (15, 0x02),
            (5, 0x01),
        ] {
            assert_eq!(strap(1 << pad), bit, "GPIO{pad}");
        }
        assert_eq!(
            strap(!(1 << 12 | 1 | 1 << 2 | 1 << 4 | 1 << 15 | 1 << 5)),
            0
        );
        // GPIO0 low is the way into the mode in which it waits for a
        // program: but for the straps with which the ROM starts from the
        // flash all the same, which have GPIO2 high. (This is what the
        // ROM in this QEMU did with each of the sixty-four.) GPIO12 high
        // sets the voltage of the flash.
        let from_flash_all_the_same = [0x08, 0x09, 0x0a, 0x0b, 0x0c];
        for strap in 0..0x40_u8 {
            let starts = strap & 0x10 != 0 || from_flash_all_the_same.contains(&(strap & 0x0f));
            assert_eq!(waits_for_download(strap), !starts, "{strap:#x}");
            assert_eq!(flash_at_1v8(strap), strap & 0x20 != 0, "{strap:#x}");
        }
        assert!(!waits_for_download(0x13) && !flash_at_1v8(0x13));
        let waiting = (0..0x40).filter(|strap| waits_for_download(*strap));
        assert_eq!(waiting.count(), 22);
    }

    #[test]
    fn the_efuses_are_those_of_a_chip_of_revision_three() {
        let efuses = efuses();
        assert_eq!(efuses.len(), 124);
        let set: Vec<(usize, u8)> = (0..124)
            .map(|at| (at, efuses[at]))
            .filter(|(_, byte)| *byte != 0)
            .collect();
        assert_eq!(set, [(13, 0x80), (22, 0x10)]);
    }

    #[test]
    fn what_an_esp32_keeps_is_in_files_of_its_own_until_it_is_dropped() {
        use std::os::unix::fs::PermissionsExt;
        let flash = [0xff, 0xe9, 0x00, 0x7f];
        let kept = Kept::new(&flash).unwrap();
        let dir = kept.flash().parent().unwrap().to_path_buf();
        assert_eq!(kept.efuses().parent(), Some(dir.as_path()));
        assert_ne!(kept.flash(), kept.efuses());
        assert_eq!(fs::read(kept.flash()).unwrap(), flash);
        assert_eq!(fs::read(kept.efuses()).unwrap(), efuses());
        // Nobody else gets at them, and nobody sweeps them away while this
        // is there: the directory is locked as a machine's is.
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert!(dir.join("lock").is_file());
        // QEMU writes to both.
        fs::write(kept.flash(), b"written").unwrap();
        assert_eq!(fs::read(kept.flash()).unwrap(), b"written");
        drop(kept);
        assert!(!dir.exists());
    }

    #[test]
    fn what_an_esp32_has_written_to_its_flash_is_in_the_file_when_its_qemu_has_gone() {
        // This one starts the QEMU that an ESP32 runs in, and says so where
        // there is none.
        let qemu = match locate() {
            Ok(qemu) => qemu,
            Err(e) if e.code == "no_emulator" => {
                assert!(std::env::var_os("HIGHBALL_QEMU_ESP32").is_none(), "{e}");
                eprintln!(
                    "skipped, there being no QEMU to run an ESP32 in: {}",
                    e.message
                );
                return;
            }
            Err(e) => panic!("{e}"),
        };
        // flash.elf reads a number from the last sector of its flash, here
        // 7, erases the sector, writes the number that follows and reads
        // it back: "flash: wrote 8".
        const WORD_AT: usize = 0x3f_f000;
        let mut flash = flash_of_elf(&kept_file("flash.elf")).unwrap();
        flash[WORD_AT..][..4].copy_from_slice(&7_u32.to_le_bytes());
        let kept = Kept::new(&flash).unwrap();
        let boot = Boot {
            flash: kept.flash(),
            efuses: kept.efuses(),
            strap: 0x13,
        };
        // Its QEMU is started as always, but for one thing: what it writes
        // to the file of the flash is held up, to 5000 bytes a second, as
        // a slow disk or a busy one would hold it up. The erased sector
        // goes through at once, and the page that is then written waits.
        let mut emulator = Emulator::launch(KIND, |files| {
            let made = command(&qemu, &boot, files)?;
            let mut slow = Command::new(made.get_program());
            for word in made.get_args() {
                let word = word.to_str().expect("text");
                match word.ends_with(",if=mtd,format=raw") {
                    true => slow.arg(format!("{word},throttling.bps-write=5000")),
                    false => slow.arg(word),
                };
            }
            for (name, value) in made.get_envs() {
                slow.env(name, value.expect("a value"));
            }
            Ok(slow)
        })
        .expect("a machine");
        // The board lets it run, with what a bare board presents on its
        // pins, and stops it at the end of the slice of its time in which
        // it said that it had written.
        let mut console = Vec::new();
        while !String::from_utf8_lossy(&console).contains("flash: wrote 8") {
            let said = String::from_utf8_lossy(&console).into_owned();
            assert!(emulator.time() < 400_000_000, "nothing written: {said:?}");
            let lease = match emulator.time() < 300_000_000 {
                true => 1_000_000,
                false => emulator.slice(),
            };
            let ran = emulator.run(emulator.time() + lease, PULLED_UP);
            assert_eq!(ran.over, None, "{said:?}");
            emulator.read_console(&mut console);
        }
        // And then the board has done with it, at once. Its QEMU is told
        // so and finishes what it was writing before it goes: a QEMU that
        // is stopped there, or one that goes without having seen to its
        // drives, leaves the sector erased and nothing in it.
        drop(emulator);
        let file = fs::read(kept.flash()).unwrap();
        let word = u32::from_le_bytes(file[WORD_AT..][..4].try_into().unwrap());
        assert_eq!(word, 8, "{word:#x} is in the file");
    }

    #[test]
    fn an_esp32s_qemu_is_told_to_go_so_that_its_flash_is_whole() {
        // What an ESP32 has written to its flash is kept, and the QEMU
        // that goes may still be writing it: so that one is not stopped.
        // (`qemu.rs` has what being told and being stopped come to.)
        assert_eq!((KIND.name, KIND.keeps), ("the ESP32", true));
    }

    #[test]
    fn the_command_line_of_an_esp32s_qemu_is_the_one_that_was_proved() {
        let qemu = Qemu {
            binary: PathBuf::from("/somewhere/qemu-system-xtensa"),
        };
        let boot = Boot {
            flash: PathBuf::from("/kept, here/flash"),
            efuses: PathBuf::from("/kept, here/efuses"),
            strap: 0x13,
        };
        let dir = Path::new("/run/machine");
        let (socket, console) = (dir.join("pins"), dir.join("console,1"));
        let files = Files {
            dir,
            socket: &socket,
            console: &console,
        };
        let command = command(&qemu, &boot, &files).unwrap();
        assert_eq!(command.get_program(), "/somewhere/qemu-system-xtensa");
        let words: Vec<&str> = command
            .get_args()
            .map(|word| word.to_str().unwrap())
            .collect();
        // No -no-reboot, no -L, no -smp, no -m. A comma in a path is
        // doubled, as QEMU wants it.
        assert_eq!(
            words,
            [
                "-M",
                "esp32",
                "-accel",
                "tcg",
                "-icount",
                "shift=2,sleep=off",
                "-S",
                "-display",
                "none",
                "-monitor",
                "none",
                "-nodefaults",
                "-seed",
                "1",
                "-chardev",
                "file,id=hbcon,path=/run/machine/console,,1",
                "-serial",
                "chardev:hbcon",
                "-drive",
                "file=/kept,, here/flash,if=mtd,format=raw",
                "-global",
                "driver=esp32.gpio,property=strap_mode,value=0x13",
                "-drive",
                "file=/kept,, here/efuses,if=none,format=raw,id=efuse",
                "-global",
                "driver=nvram.esp32.efuse,property=drive,value=efuse",
                "-device",
                "highball-bridge,socket=/run/machine/pins,console=hbcon",
            ]
        );
        let set: Vec<_> = command.get_envs().collect();
        assert_eq!(set, [(OsStr::new("TMPDIR"), Some(dir.as_os_str()))]);
    }

    #[test]
    fn the_users_qemu_for_an_esp32_comes_before_the_one_built_here() {
        // There is always a directory to be had, and a program: this one.
        let (directory, program) = (std::env::temp_dir(), std::env::current_exe().unwrap());
        let gone = directory.join("highball-test-no-such-qemu-system-xtensa");
        let named = |path: &Path| Some(path.as_os_str().to_owned());
        assert_eq!(
            choose(named(&program).as_deref(), Some(&gone)).unwrap(),
            program
        );
        assert_eq!(choose(None, Some(&program)).unwrap(), program);
        // Named and not there, or no file: an error, not a reason to look
        // further.
        for wrong in [&gone, &directory] {
            let e = choose(named(wrong).as_deref(), Some(&program)).unwrap_err();
            assert_eq!(e.code, "no_emulator");
            assert_eq!(
                e.message,
                format!(
                    "HIGHBALL_QEMU_ESP32 is set to {}, which is not a file",
                    wrong.display()
                )
            );
        }
        // None at all: said, with what to do about it. Where one was to be
        // built, it can be built still; and what was not built in the
        // repository has no such place.
        let here = "This builds it by hand, or says what is missing for that: ";
        let away = "This highball was built away from its repository, and so without one.";
        for (bundled, how) in [
            (None, away),
            (Some(gone.as_path()), here),
            (Some(directory.as_path()), here),
        ] {
            let e = choose(None, bundled).unwrap_err();
            assert_eq!(e.code, "no_emulator");
            for said in [
                how,
                "an ESP32 runs in Espressif's QEMU, with a device of highball's built into it",
                "third-party/build-qemu-esp32.sh",
                "set HIGHBALL_QEMU_ESP32 to a qemu-system-xtensa",
                "the two files of the ESP32's ROM beside it in ../share/qemu",
                "(see docs/esp32.md)",
            ] {
                assert!(e.message.contains(said), "{}", e.message);
            }
        }
    }

    #[test]
    fn a_qemu_that_is_no_use_for_an_esp32_is_said_to_be_none_and_what_builds_one() {
        // One without the bridge in it says so itself, and is gone.
        let boot = Boot {
            flash: PathBuf::from("flash"),
            efuses: PathBuf::from("efuses"),
            strap: 0x13,
        };
        let mut qemu = Command::new("sh");
        qemu.arg("-c").arg(
            "echo \"qemu-system-xtensa: -device highball-bridge,socket=pins: 'highball-bridge' \
             is not a valid device model name\" >&2; exit 1",
        );
        let said = Emulator::launch(KIND, |_| Ok(qemu))
            .err()
            .expect("no machine")
            .message;
        assert!(
            said.ends_with(
                "\nThis QEMU has not got highball's bridge in it: build one with \
                 third-party/build-qemu-esp32.sh (see docs/esp32.md)"
            ),
            "{said}"
        );
        // One that has not got the ESP32's ROM beside it says that in
        // words of its own, to which what there is to do is added.
        let mut qemu = Command::new("sh");
        qemu.arg("-c").arg(
            "echo \"qemu-system-xtensa: Error: -bios argument not set, and ROM code binary not \
             found (1)\" >&2; exit 1",
        );
        let said = Emulator::launch(KIND, |_| Ok(qemu))
            .err()
            .expect("no machine")
            .message;
        assert_eq!(
            said,
            "QEMU would not start (exit status: 1):\nqemu-system-xtensa: Error: -bios argument \
             not set, and ROM code binary not found (1)\nThis QEMU has not got the ESP32's ROM \
             beside it: it looks for esp32-v3-rom.bin and esp32-v3-rom-app.bin in ../share/qemu \
             from where its program is, which is where third-party/build-qemu-esp32.sh puts \
             them (see docs/esp32.md)"
        );
        // One that is no QEMU at all is not started: what it said is said.
        let no_qemu = Qemu {
            binary: PathBuf::from("/bin/sh"),
        };
        let e = start(&no_qemu, &boot).err().expect("no machine");
        assert_eq!(e.code, "emulator_failed");
        assert!(
            e.message.starts_with("QEMU would not start (exit status: "),
            "{}",
            e.message
        );
        // And one whose bridge has the chip's pins begin otherwise than the
        // board was given them is not of an age with this highball.
        let pulls = Pins {
            up: PULLED_UP,
            down: PULLED_DOWN,
            ..Pins::default()
        };
        assert!(as_strapped(Some(pulls)).is_ok());
        let other = Pins {
            up: 0xc02b,
            down: 0x3010,
            drives: 4,
            high: 4,
        };
        for began in [Some(other), None] {
            let e = as_strapped(began).unwrap_err();
            assert_eq!(e.code, "emulator_failed");
            assert!(
                e.message.ends_with(
                    "where this highball has pulled them up 0xc02b and down 0x3014 to read \
                     the straps: this QEMU and this highball are not of an age (build it again \
                     with third-party/build-qemu-esp32.sh)"
                ),
                "{}",
                e.message
            );
        }
        let said = as_strapped(Some(other)).unwrap_err().message;
        assert!(
            said.starts_with(
                "the bridge in QEMU says that an ESP32 starts with its pins pulled up 0xc02b \
                 and down 0x3010, and driving 0x4, where"
            ),
            "{said}"
        );
    }
}
