//! Memory for lists. Small blocks share 4 KiB pages, and each page holds blocks of one size.
//! A block that is given back is used again by the next one of its size, and a page that
//! becomes empty can serve any size. Large blocks come from the system, and the last few given
//! back wait as spares for a list of the same size class.

use std::alloc::{Layout, alloc, dealloc, realloc};
use std::cell::UnsafeCell;
use std::ptr::null_mut;

const PAGE: usize = 4096;
/// What the system gives at a time, to be cut into pages.
const CHUNK: usize = 1 << 18;
/// The largest block that shares a page. Larger ones would leave more of the page unused.
const SMALL: usize = 256;

/// The start of each page. The blocks follow it.
#[repr(C)]
struct Page {
    next: *mut Page,
    prev: *mut Page,
    /// Blocks given back: each holds the address of the next one.
    free: *mut u8,
    /// Where the part starts that was never used.
    fresh: usize,
    used: u32,
    size: u32,
}

impl Page {
    fn is_full(&self) -> bool {
        self.free.is_null() && self.fresh + self.size as usize > PAGE
    }
}

struct Pages {
    /// For each size, in steps of 8 bytes, the pages that still have room.
    open: [*mut Page; SMALL / 8 + 1],
    empty: *mut Page,
    /// Memory from the system that isn't a page yet.
    chunk: *mut u8,
    left: usize,
    /// Large blocks given back lately, with their sizes. Windows gives a block from 512 KiB on
    /// fresh pages each time, so a loop that makes the same list again pays for them every round.
    spare: [(usize, *mut u8); SPARE],
    /// The next place in `spare` to fill.
    turn: usize,
}

// shortcut: up to SPARE x KEEP bytes (32 MiB) stay held while a program goes on with smaller
// lists, until it ends. Give them back after a while without use once a server runs for days.
const SPARE: usize = 8;
/// Spare blocks from here up to `KEEP`. Smaller ones are quick to get anyway, and larger ones
/// would hold too much memory nobody uses.
const BIG: usize = 1 << 19;
pub const KEEP: usize = 4 << 20;

thread_local! {
    /// Blocks that nobody gave back yet. Only counted in debug builds, where a program that ends
    /// with any left has found a mistake in `ownership` or `codegen`.
    static LIVE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static PAGES: UnsafeCell<Pages> = const {
        UnsafeCell::new(Pages { open: [null_mut(); SMALL / 8 + 1], empty: null_mut(), chunk: null_mut(), left: 0, spare: [(0, null_mut()); SPARE], turn: 0 })
    };
}

pub fn live() -> usize {
    LIVE.get()
}

/// SAFETY, for every method: pages and blocks come only from this value, and `size` is a
/// multiple of 8 from 8 to `SMALL`.
impl Pages {
    unsafe fn link(&mut self, page: *mut Page) {
        unsafe {
            let first = &mut self.open[(*page).size as usize / 8];
            (*page).prev = null_mut();
            (*page).next = *first;
            if !first.is_null() {
                (**first).prev = page;
            }
            *first = page;
        }
    }

    unsafe fn unlink(&mut self, page: *mut Page) {
        unsafe {
            let Page { next, prev, size, .. } = *page;
            if prev.is_null() {
                self.open[size as usize / 8] = next;
            } else {
                (*prev).next = next;
            }
            if !next.is_null() {
                (*next).prev = prev;
            }
        }
    }

    /// Null when the system has no memory left.
    unsafe fn new_page(&mut self, size: usize) -> *mut Page {
        unsafe {
            let mut page = self.empty;
            if !page.is_null() {
                self.empty = (*page).next;
            } else {
                if self.left == 0 {
                    self.chunk = alloc(Layout::from_size_align_unchecked(CHUNK, PAGE));
                    if self.chunk.is_null() {
                        return null_mut();
                    }
                    self.left = CHUNK;
                }
                page = self.chunk.cast();
                self.chunk = self.chunk.add(PAGE);
                self.left -= PAGE;
            }
            let fresh = size_of::<Page>();
            page.write(Page { next: null_mut(), prev: null_mut(), free: null_mut(), fresh, used: 0, size: size as u32 });
            self.link(page);
            page
        }
    }

    unsafe fn take(&mut self, size: usize) -> *mut u8 {
        unsafe {
            let mut page = self.open[size / 8];
            if page.is_null() {
                page = self.new_page(size);
                if page.is_null() {
                    return null_mut();
                }
            }
            let mut block = (*page).free;
            if block.is_null() {
                block = page.cast::<u8>().add((*page).fresh);
                (*page).fresh += size;
            } else {
                (*page).free = *block.cast();
            }
            (*page).used += 1;
            if (*page).is_full() {
                self.unlink(page);
            }
            block
        }
    }

    unsafe fn give_back(&mut self, block: *mut u8, size: usize) {
        unsafe {
            let page = block.sub(block as usize % PAGE).cast::<Page>();
            debug_assert_eq!((*page).size as usize, size);
            let was_full = (*page).is_full();
            *block.cast() = (*page).free;
            (*page).free = block;
            (*page).used -= 1;
            if was_full {
                self.link(page);
            }
            if (*page).used == 0 {
                self.unlink(page);
                (*page).next = self.empty;
                self.empty = page;
            }
        }
    }
}

/// Unused bytes in front of a block from the system. Windows puts big blocks at a multiple of 64,
/// and with these the items of a list, after its 16 bytes of header, are at one as well. Vector
/// instructions are a third slower when they cross such a line.
fn gap(size: usize) -> usize {
    if size >= 1 << 16 { 48 } else { 0 }
}

/// The size a block really gets. Large ones go up to one of eight sizes between two powers of
/// two, so that lists of nearly the same length use the same spare blocks, and one that grows a
/// little stays where it is. The part at the end is never touched, so the system never gives it
/// memory.
fn rounded(size: usize) -> usize {
    let size = size.next_multiple_of(8);
    if (BIG..=KEEP).contains(&size) { size.next_multiple_of(size.next_power_of_two() / 16) } else { size }
}

/// SAFETY: as for `Pages`, but with any multiple of 8 for the size.
impl Pages {
    unsafe fn take_any(&mut self, size: usize) -> *mut u8 {
        unsafe {
            if size <= SMALL {
                return self.take(size);
            }
            let start = alloc(Layout::from_size_align_unchecked(size + gap(size), 8));
            if start.is_null() { start } else { start.add(gap(size)) }
        }
    }

    unsafe fn give_back_any(&mut self, block: *mut u8, size: usize) {
        unsafe {
            if size <= SMALL {
                self.give_back(block, size);
            } else if (BIG..=KEEP).contains(&size) {
                let (had, old) = std::mem::replace(&mut self.spare[self.turn], (size, block));
                self.turn = (self.turn + 1) % SPARE;
                if had > 0 {
                    self.give_back_large(old, had);
                }
            } else {
                self.give_back_large(block, size);
            }
        }
    }

    /// A spare block of exactly `size` bytes, or null. When every spare is smaller, the program
    /// has moved on to larger lists: the spares go back, so that they don't add to its peak memory.
    unsafe fn spare(&mut self, size: usize) -> *mut u8 {
        unsafe {
            if let Some(spare) = self.spare.iter_mut().find(|(had, _)| *had == size) {
                return std::mem::replace(spare, (0, null_mut())).1;
            }
            if self.spare.iter().all(|&(had, _)| had < size) {
                self.give_back_spares();
            }
            null_mut()
        }
    }

    unsafe fn give_back_spares(&mut self) {
        unsafe {
            for (had, block) in std::mem::replace(&mut self.spare, [(0, null_mut()); SPARE]) {
                if had > 0 {
                    self.give_back_large(block, had);
                }
            }
        }
    }

    unsafe fn give_back_large(&mut self, block: *mut u8, size: usize) {
        unsafe { dealloc(block.sub(gap(size)), Layout::from_size_align_unchecked(size + gap(size), 8)) }
    }
}

/// Moves a block of `had` bytes to one of `want` bytes, keeping what fits. With `had` at 0
/// there is no old block. Null means there isn't enough memory, and the old block stays.
///
/// # Safety
/// `old` came from this function on this thread with `want` equal to `had`, and isn't used
/// again. `want` is above 0 and at most `isize::MAX - 100`.
pub unsafe fn resize(old: *mut u8, had: usize, want: usize) -> *mut u8 {
    let used = had.min(want);
    let (had, want) = (rounded(had), rounded(want));
    if cfg!(debug_assertions) && had == 0 {
        LIVE.set(LIVE.get() + 1);
    }
    if had == want {
        return old;
    }
    // SAFETY: both sizes are multiples of 8, so every layout is valid. Nothing called in here
    // reaches PAGES again.
    unsafe {
        let gap = gap(want);
        PAGES.with(|pages| {
            let pages = &mut *pages.get();
            let spare = if want > SMALL { pages.spare(want) } else { null_mut() };
            // A spare block is already in memory, so copying to it is quicker than growing.
            if spare.is_null() && had > SMALL && want > SMALL && self::gap(had) == gap {
                let start = realloc(old.sub(gap), Layout::from_size_align_unchecked(had + gap, 8), want + gap);
                return if start.is_null() { start } else { start.add(gap) };
            }
            let new = if spare.is_null() { pages.take_any(want) } else { spare };
            if had > 0 && !new.is_null() {
                new.copy_from_nonoverlapping(old, used);
                pages.give_back_any(old, had);
            }
            new
        })
    }
}

/// Gives the spare blocks back to the system, for when the program has ended and what comes
/// after it shouldn't add to its memory.
pub fn give_back_spares() {
    // SAFETY: the spares came from this thread's `Pages`, and nothing else is using it.
    PAGES.with(|pages| unsafe { (*pages.get()).give_back_spares() });
}

/// Gives back a block of `had` bytes.
///
/// # Safety
/// `old` came from `resize` on this thread with `want` equal to `had`, and isn't used again.
/// `had` is above 0.
pub unsafe fn release(old: *mut u8, had: usize) {
    let had = rounded(had);
    // SAFETY: as in `resize`.
    unsafe {
        if cfg!(debug_assertions) {
            LIVE.set(LIVE.get() - 1);
            // Whoever still reads this block gets nonsense.
            old.write_bytes(0xDD, had);
        }
        PAGES.with(|pages| (*pages.get()).give_back_any(old, had));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pages_left() -> usize {
        PAGES.with(|pages| unsafe { (*pages.get()).left / PAGE })
    }

    /// Every live block holds its own pattern, so a block given out twice, cut short or lost
    /// while it moves shows up.
    #[test]
    fn blocks_never_overlap_and_keep_their_bytes() {
        let mut live: Vec<(*mut u8, usize, u8)> = Vec::new();
        let mut seed = 1u64;
        let mut random = |limit: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 20) as usize % limit
        };
        let holds = |at: *mut u8, size: usize, mark: u8| unsafe { std::slice::from_raw_parts(at, size).iter().all(|&b| b == mark) };
        for round in 0..60_000 {
            // Most are small. A few are around the size where the gap starts, or kept as spares.
            let limit = match round % 64 {
                0 if round % 256 == 0 => 3 * BIG + KEEP,
                0 => 140_000,
                _ => [24, SMALL + 20, 3000][random(3)],
            };
            let want = 1 + random(limit);
            // Grow to thousands of blocks, so that pages fill up, and then replace them.
            let old = if live.len() < 4000 { None } else { Some(live.swap_remove(random(4000))) };
            let (at, had, mark) = old.unwrap_or((null_mut(), 0, 0));
            assert!(had == 0 || holds(at, had, mark), "round {round}");
            let new = unsafe { resize(at, had, want) };
            assert!(!new.is_null() && (new as usize).is_multiple_of(8));
            assert!(had == 0 || holds(new, had.min(want), mark), "round {round}: moved from {had} to {want}");
            unsafe { new.write_bytes(round as u8, want) };
            live.push((new, want, round as u8));
        }
        assert!(live.iter().all(|&(at, size, mark)| holds(at, size, mark)));
    }

    #[test]
    fn freed_blocks_and_empty_pages_are_used_again() {
        let small = |size| unsafe { resize(null_mut(), 0, size) };
        // Either way to give a block back: on its own, or by moving it to a larger one.
        let free = |at, size| unsafe { if at as usize % 64 < 32 { release(at, size) } else { release(resize(at, size, 2 * SMALL), 2 * SMALL) } };
        let mut first: Vec<_> = (0..1000).map(|_| small(24)).collect();
        let left = pages_left();
        for _ in 0..50 {
            free(small(24), 24);
        }
        assert_eq!(pages_left(), left, "one block at a time needs no more pages");
        // Full pages take blocks again once some of theirs are free.
        first.iter_mut().step_by(2).for_each(|at| free(*at, 24));
        first.iter_mut().step_by(2).for_each(|at| *at = small(24));
        assert_eq!(pages_left(), left, "every free block is found");
        first.into_iter().for_each(|at| free(at, 24));
        // The same memory now holds another size.
        (0..100).for_each(|_| _ = small(200));
        assert_eq!(pages_left(), left, "empty pages serve every size");
    }

    #[test]
    fn large_blocks_wait_as_spares_until_larger_ones_come() {
        let sizes = || PAGES.with(|pages| unsafe { (*pages.get()).spare.iter().map(|s| s.0).filter(|&s| s > 0).collect::<Vec<_>>() });
        let spares = || sizes().len();
        let a = unsafe { resize(null_mut(), 0, BIG + 100) };
        unsafe { release(a, BIG + 100) };
        assert_eq!(sizes(), [BIG + BIG / 8], "kept with the size it really has");
        let b = unsafe { resize(null_mut(), 0, BIG + 5000) };
        assert_eq!(a, b, "a list of nearly the same length takes the spare");
        assert_eq!(spares(), 0);
        let c = unsafe { resize(b, BIG + 5000, BIG + 9000) };
        assert_eq!(b, c, "growing inside its size class doesn't move");
        unsafe { release(c, BIG + 9000) };
        let d = unsafe { resize(null_mut(), 0, 2 * KEEP) };
        assert_eq!(spares(), 0, "a larger list than every spare sends them back");
        unsafe { release(d, 2 * KEEP) };
        assert_eq!(spares(), 0, "blocks above KEEP aren't kept");
    }
}
