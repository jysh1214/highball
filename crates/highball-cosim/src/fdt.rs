//! Flattened device trees: the binary form (`.dtb`) of the description a
//! machine hands to its firmware and kernel.
//!
//! A writer ([`Fdt`]): nodes, and properties made of 32-bit cells, strings
//! or raw bytes. And a [`Tree`], for a device tree that somebody else made:
//! read into nodes, to be changed and written out again. The layout is that
//! of version 17 of the format, as the Devicetree Specification gives it.

use std::collections::BTreeMap;

const MAGIC: u32 = 0xd00d_feed;
const BEGIN_NODE: u32 = 1;
const END_NODE: u32 = 2;
const PROP: u32 = 3;
const NOP: u32 = 4;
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
    pub fn finish(self) -> Vec<u8> {
        self.finish_with(&[], 0)
    }

    /// The finished blob, with memory that is spoken for (pairs of address
    /// and size) and the processor the machine starts on.
    pub fn finish_with(mut self, reserved: &[(u64, u64)], boot_cpu: u32) -> Vec<u8> {
        assert_eq!(self.depth, 0, "a node was left open");
        self.word(END);
        const HEADER: usize = 40;
        // One empty entry ends the list of reserved memory.
        let reserved_bytes = (reserved.len() + 1) * 16;
        let structure_at = HEADER + reserved_bytes;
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
            boot_cpu,
            self.strings.len() as u32,
            self.structure.len() as u32,
        ];
        let mut blob = Vec::with_capacity(total);
        for field in header {
            blob.extend_from_slice(&field.to_be_bytes());
        }
        for (address, size) in reserved.iter().chain(&[(0, 0)]) {
            blob.extend_from_slice(&address.to_be_bytes());
            blob.extend_from_slice(&size.to_be_bytes());
        }
        blob.extend_from_slice(&self.structure);
        blob.extend_from_slice(&self.strings);
        blob
    }
}

/// A node of a device tree that has been read: its properties and the
/// nodes inside it, in the order they were in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    pub name: String,
    pub properties: Vec<(String, Vec<u8>)>,
    pub children: Vec<Node>,
}

impl Node {
    /// A property's value, as it is.
    pub fn get(&self, name: &str) -> Option<&[u8]> {
        let found = self.properties.iter().find(|(known, _)| known == name);
        found.map(|(_, value)| value.as_slice())
    }

    /// A property that is one string.
    pub fn text(&self, name: &str) -> Option<&str> {
        let text = self.get(name)?.strip_suffix(&[0])?;
        let text = std::str::from_utf8(text).ok()?;
        (!text.contains('\0')).then_some(text)
    }

    /// Give a property a value, in its place if it is there already.
    pub fn set(&mut self, name: &str, value: Vec<u8>) {
        match self.properties.iter_mut().find(|(known, _)| known == name) {
            Some((_, old)) => *old = value,
            None => self.properties.push((name.to_string(), value)),
        }
    }

    pub fn set_text(&mut self, name: &str, text: &str) {
        self.set(name, [text.as_bytes(), &[0]].concat());
    }

    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|child| child.name == name)
    }

    pub fn child_mut(&mut self, name: &str) -> Option<&mut Node> {
        self.children.iter_mut().find(|child| child.name == name)
    }

    /// The node of that name inside this one, made if there is none.
    pub fn child_or_new(&mut self, name: &str) -> &mut Node {
        let at = match self.children.iter().position(|child| child.name == name) {
            Some(at) => at,
            None => {
                self.children.push(Node {
                    name: name.to_string(),
                    ..Node::default()
                });
                self.children.len() - 1
            }
        };
        &mut self.children[at]
    }

    /// The node at a path from here, like `soc/serial@7e201000`.
    pub fn at(&self, path: &str) -> Option<&Node> {
        let mut names = path.split('/').filter(|name| !name.is_empty());
        names.try_fold(self, |node, name| node.child(name))
    }

    pub fn at_mut(&mut self, path: &str) -> Option<&mut Node> {
        let mut names = path.split('/').filter(|name| !name.is_empty());
        names.try_fold(self, |node, name| node.child_mut(name))
    }

    fn write(&self, fdt: &mut Fdt) {
        fdt.begin(&self.name);
        for (name, value) in &self.properties {
            fdt.bytes(name, value);
        }
        for child in &self.children {
            child.write(fdt);
        }
        fdt.end();
    }
}

/// A whole device tree, read from a blob.
#[derive(Clone, Debug, PartialEq)]
pub struct Tree {
    pub root: Node,
    /// Memory that is spoken for: address and size.
    pub reserved: Vec<(u64, u64)>,
    pub boot_cpu: u32,
}

impl Tree {
    /// Read a blob. Nothing about it is taken on trust: it is a file that
    /// somebody named, and what is wrong with it is said, not run into.
    pub fn read(blob: &[u8]) -> Result<Tree, String> {
        // Nodes within nodes: no real tree goes deeper than a dozen or so.
        const DEEPEST: usize = 64;
        let be = |at: usize| -> Result<u32, String> {
            let bytes = at.checked_add(4).and_then(|end| blob.get(at..end));
            let bytes = bytes.ok_or("it ends before it should")?;
            Ok(u32::from_be_bytes(bytes.try_into().expect("four bytes")))
        };
        let wide = |at: usize| -> Result<u64, String> {
            Ok(((be(at)? as u64) << 32) | be(at + 4)? as u64)
        };
        if blob.len() < 40 || be(0)? != MAGIC {
            return Err("it does not begin as a device tree does".to_string());
        }
        let (version, compatible) = (be(20)?, be(24)?);
        if version < 17 || compatible > 17 {
            return Err(format!(
                "it is in version {version} of the format, and version 17 is the one read here"
            ));
        }
        let total = (be(4)? as usize).min(blob.len());
        let blob = &blob[..total];
        let (structure, strings) = (be(8)? as usize, be(12)? as usize);
        let (strings_size, structure_size) = (be(32)? as usize, be(36)? as usize);
        let within = |from: usize, size: usize| -> Result<&[u8], String> {
            let end = from.checked_add(size).ok_or("it ends before it should")?;
            blob.get(from..end)
                .ok_or("it ends before it should".to_string())
        };
        let (structure, strings) = (
            within(structure, structure_size)?,
            within(strings, strings_size)?,
        );
        let text = |bytes: &[u8]| -> Result<String, String> {
            let end = bytes.iter().position(|&b| b == 0);
            let end = end.ok_or("a name in it does not end")?;
            let text = std::str::from_utf8(&bytes[..end]);
            Ok(text.map_err(|_| "a name in it is not text")?.to_string())
        };

        let mut reserved = Vec::new();
        let mut at = be(16)? as usize;
        loop {
            let (address, size) = (wide(at)?, wide(at + 8)?);
            if (address, size) == (0, 0) {
                break;
            }
            reserved.push((address, size));
            at += 16;
        }

        // The structure: nodes open and close, properties in between.
        let word = |at: usize| -> Result<u32, String> {
            let bytes = structure
                .get(at..at + 4)
                .ok_or("it ends in the middle of a node")?;
            Ok(u32::from_be_bytes(bytes.try_into().expect("four bytes")))
        };
        let mut open: Vec<Node> = Vec::new();
        let mut root = None;
        let mut at = 0;
        loop {
            let token = word(at)?;
            at += 4;
            match token {
                BEGIN_NODE if root.is_none() && open.len() < DEEPEST => {
                    let name = text(&structure[at..])?;
                    at = (at + name.len() + 1).next_multiple_of(4);
                    open.push(Node {
                        name,
                        ..Node::default()
                    });
                }
                BEGIN_NODE if root.is_some() => return Err("it has two roots".to_string()),
                BEGIN_NODE => return Err("its nodes are too deep in each other".to_string()),
                END_NODE => {
                    let node = open.pop().ok_or("a node in it ends that never began")?;
                    match open.last_mut() {
                        Some(parent) => parent.children.push(node),
                        None => root = Some(node),
                    }
                }
                PROP => {
                    let (size, name) = (word(at)? as usize, word(at + 4)? as usize);
                    let name = text(strings.get(name..).ok_or("a name in it is not there")?)?;
                    let value = (at + 8)
                        .checked_add(size)
                        .and_then(|end| structure.get(at + 8..end));
                    let value = value.ok_or("it ends in the middle of a property")?;
                    let node = open.last_mut().ok_or("a property in it is in no node")?;
                    node.properties.push((name, value.to_vec()));
                    at = (at + 8 + size).next_multiple_of(4);
                }
                NOP => {}
                END if open.is_empty() => break,
                END => return Err("it ends in the middle of a node".to_string()),
                other => {
                    return Err(format!(
                        "there is something in it that is not known ({other})"
                    ));
                }
            }
        }
        Ok(Tree {
            root: root.ok_or("it has no nodes")?,
            reserved,
            boot_cpu: be(28)?,
        })
    }

    /// The tree as a blob again.
    pub fn write(&self) -> Vec<u8> {
        let mut fdt = Fdt::new();
        self.root.write(&mut fdt);
        fdt.finish_with(&self.reserved, self.boot_cpu)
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

    fn sample() -> Fdt {
        let mut fdt = Fdt::new();
        fdt.begin("");
        fdt.cells("#address-cells", &[2]).string("model", "test");
        fdt.begin("soc").flag("ranges");
        fdt.begin("uart@1000")
            .cells("reg", &[0, 0x1000, 0, 0x100])
            .strings("compatible", &["a,b", "c"])
            .end();
        fdt.end();
        fdt.begin("chosen").string("model", "x").end();
        fdt.end();
        fdt
    }

    #[test]
    fn a_tree_somebody_else_made_is_read_changed_and_written() {
        let blob = sample().finish_with(&[(0, 0x1000), (0x8000_0000, 0x10_0000)], 3);
        let mut tree = Tree::read(&blob).unwrap();
        assert_eq!(tree.reserved, [(0, 0x1000), (0x8000_0000, 0x10_0000)]);
        assert_eq!(tree.boot_cpu, 3);
        assert_eq!(tree.root.name, "");
        assert_eq!(tree.root.text("model"), Some("test"));
        let uart = tree.root.at("/soc/uart@1000").unwrap();
        assert_eq!(uart.get("reg").unwrap().len(), 16);
        assert_eq!(uart.text("compatible"), None, "two strings are not one");
        assert_eq!(tree.root.at("soc/no-such"), None);
        assert_eq!(
            tree.root.at("").unwrap().name,
            "",
            "the root is at no path at all"
        );
        // Written as it was read, it is the same blob byte for byte.
        assert_eq!(tree.write(), blob);

        // A property in its place, a new one after the others, a new node.
        tree.root
            .at_mut("soc/uart@1000")
            .unwrap()
            .set_text("status", "disabled");
        tree.root.set_text("model", "another");
        tree.root
            .child_or_new("system")
            .set("linux,revision", vec![0, 0xb0, 0x31, 0x15]);
        tree.root.child_or_new("system").set_text("note", "once");
        let again = Tree::read(&tree.write()).unwrap();
        assert_eq!(again, tree);
        assert_eq!(
            read_with_reservations(&again.write()),
            [
                ":#address-cells=00000002",
                ":model=616e6f7468657200",
                "/soc:ranges=",
                "/soc/uart@1000:reg=00000000000010000000000000000100",
                "/soc/uart@1000:compatible=612c62006300",
                "/soc/uart@1000:status=64697361626c656400",
                "/chosen:model=7800",
                "/system:linux,revision=00b03115",
                "/system:note=6f6e636500",
            ]
        );
    }

    /// `read`, for a blob whose list of reserved memory is not empty.
    fn read_with_reservations(blob: &[u8]) -> Vec<String> {
        let mut plain = Tree::read(blob).unwrap();
        plain.reserved.clear();
        read(&plain.write())
    }

    #[test]
    fn what_is_wrong_with_a_tree_is_said_and_not_run_into() {
        let blob = sample().finish();
        assert!(Tree::read(&blob).is_ok());
        // Cut short anywhere, it is refused; never a panic, never a hang.
        for end in 0..blob.len() {
            assert!(Tree::read(&blob[..end]).is_err(), "cut at {end}");
        }
        // And so is one with any single byte of its header or its tokens
        // turned into something else, unless it still reads as a tree.
        for at in 0..blob.len() {
            for value in [0x00, 0x01, 0x7f, 0xff] {
                let mut bad = blob.clone();
                bad[at] = value;
                let _ = Tree::read(&bad);
            }
        }
        let why = Tree::read(b"\x7fELF and so on, forty bytes of it at the least....").unwrap_err();
        assert_eq!(why, "it does not begin as a device tree does");
        let mut old = blob.clone();
        old[20..24].copy_from_slice(&16u32.to_be_bytes());
        assert!(Tree::read(&old).unwrap_err().contains("version 16"));
    }

    #[test]
    fn a_tree_of_a_later_version_is_read_if_a_reader_of_this_one_can() {
        // A header says two things: the version the tree is in, and the
        // oldest version whose readers will still get it right.
        let of = |version: u32, readable_as: u32| {
            let mut blob = sample().finish();
            blob[20..24].copy_from_slice(&version.to_be_bytes());
            blob[24..28].copy_from_slice(&readable_as.to_be_bytes());
            blob
        };
        let tree = Tree::read(&sample().finish());
        assert!(tree.is_ok());
        assert_eq!(Tree::read(&of(18, 16)), tree);
        assert_eq!(Tree::read(&of(18, 17)), tree);
        assert!(Tree::read(&of(18, 18)).unwrap_err().contains("version 18"));
    }

    #[test]
    fn what_was_struck_out_of_a_tree_is_not_read() {
        // To take a property out of a finished blob without moving the rest,
        // it is written over with FDT_NOP, the number 4, which means nothing.
        let mut blob = sample().finish();
        let value = blob.windows(5).position(|w| w == b"test\0").unwrap();
        // Three words come before the value: that this is a property, how
        // long it is, and its name. The value itself fills two.
        for word in blob[value - 12..value + 8].chunks_exact_mut(4) {
            word.copy_from_slice(&[0, 0, 0, 4]);
        }
        let mut without = Tree::read(&sample().finish()).unwrap();
        without.root.properties.retain(|(name, _)| name != "model");
        assert_eq!(Tree::read(&blob), Ok(without));
    }

    #[test]
    fn nodes_within_nodes_are_followed_only_so_far() {
        let nested = |depth: usize| {
            let mut fdt = Fdt::new();
            for level in 0..depth {
                fdt.begin(if level == 0 { "" } else { "inner" });
            }
            for _ in 0..depth {
                fdt.end();
            }
            Tree::read(&fdt.finish()).map(|_| ())
        };
        // As deep as real trees go; and far deeper, as a file would be that
        // was made to exhaust the stack of whoever follows it.
        assert_eq!(nested(12), Ok(()));
        let why = nested(1000).expect_err("a thousand is no real tree");
        assert!(why.contains("too deep"), "{why}");
    }

    #[test]
    fn a_tree_is_one_node_with_everything_else_inside_it() {
        // By the specification, the structure of a tree is its root, with
        // all the properties and the other nodes between where that begins
        // and where it ends, and then the end of the whole (`finish` adds
        // it). Only the root has no name. No property here has a value.
        const BEGIN: &[u32] = &[BEGIN_NODE, 0];
        const ONE: &[u32] = &[BEGIN_NODE, u32::from_be_bytes(*b"one\0")];
        const TWO: &[u32] = &[BEGIN_NODE, u32::from_be_bytes(*b"two\0")];
        const CLOSE: &[u32] = &[END_NODE];
        const FLAG: &[u32] = &[PROP, 0, 0];
        let read = |pieces: &[&[u32]]| {
            let mut fdt = Fdt::new();
            fdt.strings = b"flag\0".to_vec();
            pieces.concat().into_iter().for_each(|word| fdt.word(word));
            Tree::read(&fdt.finish()).map(|tree| tree.root)
        };
        let node = |name: &str, children: Vec<Node>| Node {
            name: name.to_string(),
            properties: vec![("flag".to_string(), vec![])],
            children,
        };
        assert_eq!(read(&[BEGIN, CLOSE]), Ok(Node::default()));
        assert_eq!(
            read(&[BEGIN, FLAG, ONE, FLAG, CLOSE, TWO, FLAG, CLOSE, CLOSE]),
            Ok(node("", vec![node("one", vec![]), node("two", vec![])]))
        );

        let refused: [(&str, &[&[u32]]); 10] = [
            ("nothing at all", &[]),
            ("a second root", &[BEGIN, CLOSE, BEGIN, CLOSE]),
            ("a root that does not end", &[BEGIN, ONE, CLOSE]),
            ("the end of a node that never began", &[BEGIN, CLOSE, CLOSE]),
            ("a property before the root", &[FLAG, BEGIN, CLOSE]),
            ("a property after the root", &[BEGIN, CLOSE, FLAG]),
            ("a name that is not there", &[BEGIN, &[PROP, 0, 5], CLOSE]),
            ("a value cut short", &[BEGIN, &[PROP, 100, 0], CLOSE]),
            ("a word that means nothing", &[BEGIN, &[5], CLOSE]),
            ("the end within the root", &[BEGIN, &[END], CLOSE]),
        ];
        for (what, pieces) in refused {
            assert!(read(pieces).is_err(), "{what} is taken for a tree");
        }
    }
}
