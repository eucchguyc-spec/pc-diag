//! Synthetic INF packages and versioned values in a private, fixed-page B-tree.
//! Page numbers are arena offsets, never OS handles or native pointers.
use super::super::Digest;
use alloc::vec::Vec;
use core::hint::black_box;

const DEVICES: usize = 256;
const VALUES: usize = 16;
const KEYS: usize = DEVICES * VALUES;
const DEGREE: usize = 8;
const FULL: usize = 2 * DEGREE - 1;
// Every non-root page contains at least DEGREE-1 entries after a split.
const PAGES: usize = 1 + (KEYS - 1) / (DEGREE - 1);
const LEAF: u16 = u16::MAX;

#[derive(Clone, Copy, Default)]
struct Entry {
    key: u64,
    version: u32,
}

#[derive(Clone, Copy)]
struct Page {
    count: usize,
    entries: [Entry; FULL],
    children: [u16; FULL + 1],
}

impl Page {
    const EMPTY: Self = Self {
        count: 0,
        entries: [Entry { key: 0, version: 0 }; FULL],
        children: [LEAF; FULL + 1],
    };

    fn position(&self, key: u64) -> usize {
        self.entries[..self.count].partition_point(|entry| entry.key < key)
    }

    fn insert(&mut self, at: usize, entry: Entry, right: u16) {
        self.entries.copy_within(at..self.count, at + 1);
        self.children.copy_within(at + 1..self.count + 1, at + 2);
        self.entries[at] = entry;
        self.children[at + 1] = right;
        self.count += 1;
    }
}

struct Tree {
    pages: Vec<Page>,
    root: u16,
    used: usize,
}

impl Tree {
    fn new() -> Option<Self> {
        let mut pages = Vec::new();
        pages.try_reserve_exact(PAGES).ok()?;
        pages.resize(PAGES, Page::EMPTY);
        Some(Self {
            pages,
            root: 0,
            used: 1,
        })
    }
    fn clear(&mut self) {
        self.root = 0;
        self.pages[0] = Page::EMPTY;
        self.used = 1;
    }
    fn alloc(&mut self) -> Option<u16> {
        let index = self.used;
        *self.pages.get_mut(index)? = Page::EMPTY;
        self.used += 1;
        Some(index as u16)
    }
    fn split(&mut self, parent: u16, index: usize) -> Option<()> {
        let right = self.alloc()?;
        let left = self.pages[parent as usize].children[index];
        let page = self.pages[left as usize];
        if page.count != FULL {
            return None;
        }
        let new = &mut self.pages[right as usize];
        new.count = DEGREE - 1;
        new.entries[..DEGREE - 1].copy_from_slice(&page.entries[DEGREE..]);
        new.children[..DEGREE].copy_from_slice(&page.children[DEGREE..]);
        self.pages[left as usize].count = DEGREE - 1;
        self.pages[parent as usize].insert(index, page.entries[DEGREE - 1], right);
        Some(())
    }
    fn insert(&mut self, entry: Entry) -> Option<()> {
        if self.pages[self.root as usize].count == FULL {
            let root = self.alloc()?;
            self.pages[root as usize].children[0] = self.root;
            self.root = root;
            self.split(root, 0)?;
        }
        let mut id = self.root;
        // At most four levels are needed for this data set. A corrupted
        // child link must not leave a worker spinning in a pointer cycle.
        for _ in 0..8 {
            let page = &mut self.pages[id as usize];
            let mut at = page.position(entry.key);
            if at < page.count && page.entries[at].key == entry.key {
                return None;
            }
            let child = page.children[at];
            if child == LEAF {
                page.insert(at, entry, LEAF);
                return Some(());
            }
            if self.pages[child as usize].count == FULL {
                self.split(id, at)?;
                let pivot = self.pages[id as usize].entries[at].key;
                if pivot == entry.key {
                    return None;
                }
                at += usize::from(pivot < entry.key);
            }
            id = self.pages[id as usize].children[at];
        }
        None
    }
    fn version(&mut self, key: u64) -> Option<&mut u32> {
        let mut id = self.root;
        for _ in 0..8 {
            let page = self.pages.get(id as usize)?;
            let at = page.position(key);
            if at < page.count && page.entries[at].key == key {
                return Some(&mut self.pages[id as usize].entries[at].version);
            }
            id = page.children[at];
        }
        None
    }
}

// Fixed path components: simulated root, device class, instance, value.
fn path(device: u16, field: u16) -> u64 {
    0x484b_0000_0000_0000
        | (u64::from(device & 15) << 32)
        | (u64::from(device) << 16)
        | u64::from(field)
}
fn initial(device: u16, field: u16, seed: usize) -> u32 {
    0x1200_0000 + u32::from(device) * 257 + u32::from(field) * 11 + seed as u32 * 19
}
fn instance(rank: usize) -> u16 {
    ((rank * 197 + 19) & 255) as u16
}

struct Driver {
    instance: u16,
    requires: [u16; 3],
}

pub(super) struct Hive {
    tree: Tree,
    graph: [Driver; DEVICES],
}

impl Hive {
    pub(super) fn new() -> Option<Self> {
        let graph = core::array::from_fn(|rank| Driver {
            instance: instance(rank),
            requires: if rank == 0 {
                [LEAF; 3]
            } else {
                [
                    instance((rank - 1) / 2),
                    instance((rank - 1) / 3),
                    instance(rank / 7),
                ]
            },
        });
        Some(Self {
            tree: Tree::new()?,
            graph,
        })
    }

    #[inline(never)]
    pub(super) fn transaction(&mut self, seed: usize) -> Option<u64> {
        let mut crc = Digest::default();
        let tree = &mut self.tree;
        tree.clear();
        // An odd stride permutes all 4096 paths, independently of dependency order.
        for n in 0..KEYS {
            let index = (n * 1601 + seed * 769) & (KEYS - 1);
            let device = (index / VALUES) as u16;
            let field = (index % VALUES) as u16;
            tree.insert(Entry {
                key: path(device, field),
                version: initial(device, field, seed),
            })?;
        }
        // Process packages in topological order. Version checks follow the
        // actual committed parent values, including updates to internal pages.
        for (rank, driver) in black_box(&self.graph).iter().enumerate() {
            let mut dependency = seed as u64 + 1;
            for parent in driver.requires {
                if parent != LEAF {
                    dependency = 33 * dependency + u64::from(*tree.version(path(parent, 0))?);
                }
            }
            crc.word(dependency);
            for field in 0..VALUES as u16 {
                let key = path(driver.instance, field);
                let current = tree.version(key)?;
                let prior = *current;
                let revision = ((dependency + u64::from(field) * 3 + rank as u64) % 17) as u32;
                let candidate = initial(driver.instance, field, seed) + revision - 8;
                if candidate > prior {
                    *current = candidate;
                }
                crc.word(key);
                crc.word((u64::from(prior) << 32) | u64::from(*current));
            }
        }
        // Validate every committed path in key order, independently of the
        // recursive B-tree split order and initial insertion permutation.
        for class in 0..16u16 {
            for device in (class..DEVICES as u16).step_by(16) {
                for field in 0..VALUES as u16 {
                    let key = path(device, field);
                    crc.word(key);
                    crc.word(u64::from(*tree.version(key)?));
                }
            }
        }
        Some(crc.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn graph_and_split_pages_are_reused_without_growth() {
        let mut hive = Hive::new().unwrap();
        let address = hive.tree.pages.as_ptr();
        let capacity = hive.tree.pages.capacity();
        for seed in [0, 3, 2, 1, 0] {
            assert_eq!(hive.transaction(seed), Some(super::super::EXPECTED[seed]));
            assert_eq!(
                (hive.tree.pages.as_ptr(), hive.tree.pages.capacity()),
                (address, capacity)
            );
            assert!(hive.tree.used > 100 && hive.tree.used <= PAGES);
        }
        hive.graph[78].requires[1] ^= 1;
        assert_ne!(hive.transaction(0), Some(super::super::EXPECTED[0]));
    }
}
