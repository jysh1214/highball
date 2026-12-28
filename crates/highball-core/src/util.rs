//! Small shared helpers.

/// Union-find whose representative is always the smallest member, so group
/// numbering is canonical: it does not depend on the order of the unions.
pub struct UnionFind {
    parent: Vec<u32>,
}

impl UnionFind {
    pub fn new(n: usize) -> Self {
        UnionFind {
            parent: (0..n as u32).collect(),
        }
    }

    pub fn find(&mut self, x: usize) -> usize {
        let mut x = x as u32;
        while self.parent[x as usize] != x {
            let grandparent = self.parent[self.parent[x as usize] as usize];
            self.parent[x as usize] = grandparent;
            x = grandparent;
        }
        x as usize
    }

    pub fn union(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb {
            let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
            self.parent[hi] = lo as u32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn representative_is_smallest_member() {
        let mut uf = UnionFind::new(6);
        uf.union(5, 3);
        uf.union(3, 4);
        uf.union(1, 2);
        assert_eq!(uf.find(5), 3);
        assert_eq!(uf.find(4), 3);
        assert_eq!(uf.find(2), 1);
        assert_eq!(uf.find(0), 0);
        uf.union(4, 2);
        assert_eq!(uf.find(5), 1);
    }

    #[test]
    fn the_order_of_the_unions_does_not_matter() {
        // A row of six, joined link by link from either end and from inside.
        for links in [[0, 1, 2, 3, 4], [4, 3, 2, 1, 0], [2, 1, 3, 0, 4]] {
            for member in 0..6 {
                // Joined anew for every member: looking one up shortens the
                // way for the others.
                let mut uf = UnionFind::new(6);
                for link in links {
                    uf.union(link, link + 1);
                }
                assert_eq!(uf.find(member), 0, "member {member}, links {links:?}");
            }
        }
    }
}
