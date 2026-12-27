//! A writer for flattened device trees: the binary form (`.dtb`) of the
//! description a machine hands to its firmware and kernel.
//!
//! Only what a writer needs: nodes, and properties made of 32-bit cells,
//! strings or raw bytes. The layout is that of version 17 of the format, as
//! the Devicetree Specification gives it.

use std::collections::BTreeMap;

const MAGIC: u32 = 0xd00d_feed;
const BEGIN_NODE: u32 = 1;
const END_NODE: u32 = 2;
const PROP: u32 = 3;
const END: u32 = 9;

#[derive(Default)]
pub struct Fdt {
    structure: Vec<u8>,
    strings: Vec<u8>,
    /// Offset of each property name already in the strings block.
    names: BTreeMap<String, u32>,
    depth: usize,
}

impl Fdt {
    pub fn new() -> Fdt {
        Fdt::default()
    }

    fn word(&mut self, value: u32) {
        self.structure.extend_from_slice(&value.to_be_bytes());
    }

    fn pad(&mut self) {
        while self.structure.len() % 4 != 0 {
            self.structure.push(0);
        }
    }

    /// Open a node. The root is the node with the empty name.
    pub fn begin(&mut self, name: &str) -> &mut Fdt {
        self.word(BEGIN_NODE);
        self.structure.extend_from_slice(name.as_bytes());
        self.structure.push(0);
        self.pad();
        self.depth += 1;
        self
    }

    /// Close the node opened last.
    pub fn end(&mut self) -> &mut Fdt {
        assert!(self.depth > 0, "no node is open");
        self.word(END_NODE);
        self.depth -= 1;
        self
    }

    /// A property of the open node, as raw bytes.
    pub fn bytes(&mut self, name: &str, value: &[u8]) -> &mut Fdt {
        assert!(self.depth > 0, "a property needs a node to be in");
        let offset = match self.names.get(name) {
            Some(&offset) => offset,
            None => {
                let offset = self.strings.len() as u32;
                self.strings.extend_from_slice(name.as_bytes());
                self.strings.push(0);
                self.names.insert(name.to_string(), offset);
                offset
            }
        };
        self.word(PROP);
        self.word(value.len() as u32);
        self.word(offset);
        self.structure.extend_from_slice(value);
        self.pad();
        self
    }

    /// A property that says something by being there.
    pub fn flag(&mut self, name: &str) -> &mut Fdt {
        self.bytes(name, &[])
    }

    /// A property made of 32-bit cells.
    pub fn cells(&mut self, name: &str, cells: &[u32]) -> &mut Fdt {
        let value: Vec<u8> = cells.iter().flat_map(|cell| cell.to_be_bytes()).collect();
        self.bytes(name, &value)
    }

    /// A string, or a list of them.
    pub fn strings(&mut self, name: &str, texts: &[&str]) -> &mut Fdt {
        let mut value = Vec::new();
        for text in texts {
            value.extend_from_slice(text.as_bytes());
            value.push(0);
        }
        self.bytes(name, &value)
    }

    pub fn string(&mut self, name: &str, text: &str) -> &mut Fdt {
        self.strings(name, &[text])
    }

    /// The finished blob.
    pub fn finish(mut self) -> Vec<u8> {
        assert_eq!(self.depth, 0, "a node was left open");
        self.word(END);
        const HEADER: usize = 40;
        // One empty entry ends the list of reserved memory.
        const RESERVED: usize = 16;
        let structure_at = HEADER + RESERVED;
        let strings_at = structure_at + self.structure.len();
        let total = strings_at + self.strings.len();
        let header = [
            MAGIC,
            total as u32,
            structure_at as u32,
            strings_at as u32,
            HEADER as u32,
            17,
            16,
            0,
            self.strings.len() as u32,
            self.structure.len() as u32,
        ];
        let mut blob = Vec::with_capacity(total);
        for field in header {
            blob.extend_from_slice(&field.to_be_bytes());
        }
        blob.extend_from_slice(&[0; RESERVED]);
        blob.extend_from_slice(&self.structure);
        blob.extend_from_slice(&self.strings);
        blob
    }
}

/// Two cells for a 64-bit number, most significant first.
pub fn wide(value: u64) -> [u32; 2] {
    [(value >> 32) as u32, value as u32]
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Read a blob back into lines like `/soc/uart@1000:reg=00000000...`,
    /// by the rules of the specification rather than by the writer's own.
    pub(crate) fn read(blob: &[u8]) -> Vec<String> {
        let be = |at: usize| u32::from_be_bytes(blob[at..at + 4].try_into().unwrap()) as usize;
        assert_eq!(be(0), MAGIC as usize);
        assert_eq!(be(4), blob.len());
        let (mut at, strings) = (be(8), be(12));
        assert_eq!(be(36), strings - at, "size of the structure block");
        assert_eq!(be(32), blob.len() - strings, "size of the strings block");
        assert_eq!(&blob[be(16)..be(16) + 16], &[0; 16]);
        let text = |from: usize| {
            let end = from + blob[from..].iter().position(|&b| b == 0).unwrap();
            String::from_utf8(blob[from..end].to_vec()).unwrap()
        };
        let mut lines = Vec::new();
        let mut path: Vec<String> = Vec::new();
        loop {
            assert_eq!(at % 4, 0);
            let token = be(at) as u32;
            at += 4;
            match token {
                BEGIN_NODE => {
                    let name = text(at);
                    at = (at + name.len() + 1).next_multiple_of(4);
                    path.push(name);
                }
                END_NODE => {
                    path.pop().expect("a node to close");
                }
                PROP => {
                    let (len, name) = (be(at), text(strings + be(at + 4)));
                    let value = &blob[at + 8..at + 8 + len];
                    let hex: String = value.iter().map(|b| format!("{b:02x}")).collect();
                    lines.push(format!("{}:{name}={hex}", path.join("/")));
                    at = (at + 8 + len).next_multiple_of(4);
                }
                END => break,
                other => panic!("unknown token {other}"),
            }
        }
        assert!(path.is_empty());
        assert_eq!(at, strings);
        lines
    }

    #[test]
    fn a_tree_reads_back_as_it_was_written() {
        let mut fdt = Fdt::new();
        fdt.begin("");
        fdt.cells("#address-cells", &[2]).string("model", "test");
        fdt.begin("soc").flag("ranges");
        fdt.begin("uart@1000")
            .cells("reg", &[0, 0x1000, 0, 0x100])
            .strings("compatible", &["a,b", "c"])
            .end();
        fdt.end();
        // A name used twice is stored once.
        fdt.begin("chosen").string("model", "x").end();
        fdt.end();
        let blob = fdt.finish();
        assert_eq!(
            read(&blob),
            [
                ":#address-cells=00000002",
                ":model=7465737400",
                "/soc:ranges=",
                "/soc/uart@1000:reg=00000000000010000000000000000100",
                "/soc/uart@1000:compatible=612c62006300",
                "/chosen:model=7800",
            ]
        );
        let names = b"#address-cells\0model\0ranges\0reg\0compatible\0";
        assert_eq!(&blob[blob.len() - names.len()..], names.as_slice());
        assert_eq!(wide(0x1_8000_0000), [1, 0x8000_0000]);
    }
}
