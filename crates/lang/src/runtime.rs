//! What compiled programs call while they run.
//!
//! Every value travels as 64 bits: an int, the bits of a float, 0 or 1 for a bool, or a
//! tagged text handle or list pointer. The checker has already verified the type.
//!
//! shortcut: long texts accumulate during a run. They must be freed before Tuktuk can run
//! anything that stays open, such as a server.

use crate::error::json_text;
use crate::memory;
use crate::topics::topic;
use std::fmt::Write as _;
use std::io::{BufWriter, IsTerminal, Stdout, Write, stdout};
use std::mem::MaybeUninit;
use std::sync::Mutex;
use std::time::Instant;

/// Stack kept free below compiled code, for the functions in this file.
pub const STACK_RESERVE: usize = 1 << 20;

/// What is running now.
struct Program {
    file: String,
    source: String,
    /// When `clock` was first called.
    clock: Option<Instant>,
}

static PROGRAM: Mutex<Option<Program>> = Mutex::new(None);
static OUTPUT: Mutex<Option<(BufWriter<Stdout>, bool)>> = Mutex::new(None);

pub fn start(file: &str, source: &str) {
    let program = Program { file: file.to_string(), source: source.to_string(), clock: None };
    *PROGRAM.lock().expect("nothing panics while holding it") = Some(program);
}

// ---- errors

#[derive(Clone, Copy)]
#[repr(i64)]
pub enum Failure {
    DivideByZero,
    TooBig,
    Index,
    ListSize,
    Recursion,
    FloatToInt,
    Step,
    PopEmpty,
}

impl Failure {
    const ALL: [Failure; 8] = [
        Failure::DivideByZero,
        Failure::TooBig,
        Failure::Index,
        Failure::ListSize,
        Failure::Recursion,
        Failure::FloatToInt,
        Failure::Step,
        Failure::PopEmpty,
    ];
}

/// shortcut: an error ends the whole process. A server needs one failed request to end
/// alone.
pub extern "C" fn fail(failure: i64, line: i64, a: i64, b: i64) {
    let (code, message) = match Failure::ALL[failure as usize] {
        Failure::DivideByZero => ("divide-by-zero", "can't divide by zero".to_string()),
        Failure::TooBig => ("result-too-big", "the result is too big for an int".to_string()),
        Failure::Index => {
            let s = if b == 1 { "" } else { "s" };
            ("index-out-of-range", format!("index {a} is out of range, the list has {b} item{s}"))
        }
        Failure::ListSize => ("bad-list-size", format!("a list can't have {a} items")),
        Failure::Recursion => ("endless-recursion", "function calls are nested too deep".to_string()),
        Failure::FloatToInt => ("result-too-big", match f64::from_bits(a as u64) {
            value if value.is_nan() => "this float isn't a number (NaN), so it has no int".to_string(),
            value => format!("the float {value:?} is too big for an int"),
        }),
        Failure::Step => ("bad-step", format!("a loop can't go in steps of {a}")),
        Failure::PopEmpty => ("pop-empty", "there is no item left to take out of this list".to_string()),
    };
    let help = match Failure::ALL[failure as usize] {
        Failure::Index if b == 0 => "the list is empty, so check `len(...)` before reading an item".to_string(),
        Failure::Index => format!("the valid indexes here are 0 to {}", b - 1),
        Failure::FloatToInt if f64::from_bits(a as u64).is_nan() => {
            "NaN comes from a calculation without an answer, such as 0.0 / 0.0 or the square root of -1".to_string()
        }
        Failure::FloatToInt => "check that it is below 9.2e18 first, or keep it as a float".to_string(),
        _ => topic(code).tip.to_string(),
    };
    flush();
    let program = PROGRAM.lock().expect("nothing panics while holding it");
    let Program { file, source, .. } = program.as_ref().expect("set before the program starts");
    let text = source.lines().nth(line as usize - 1).unwrap_or("").trim();
    let gap = " ".repeat(line.to_string().len());
    eprintln!(
        "error[{code}]: {message}\n{gap}--> {file}:{line}\n{gap} |\n{line} | {text}\n{gap} |\n\
         {gap} = help: {help}\n{gap} = learn: tuktuk explain {code}"
    );
    std::process::exit(1);
}

// ---- output

fn write_out(text: &str) {
    let mut output = OUTPUT.lock().expect("nothing panics while holding it");
    let (writer, live) = output.get_or_insert_with(|| (BufWriter::new(stdout()), stdout().is_terminal()));
    let mut result = writer.write_all(text.as_bytes()).and_then(|()| writer.write_all(b"\n"));
    if *live {
        result = result.and_then(|()| writer.flush());
    }
    // Whoever was reading is gone, so there is nothing left to do.
    if result.is_err() {
        std::process::exit(1);
    }
}

pub fn flush() {
    if let Some((writer, _)) = OUTPUT.lock().expect("nothing panics while holding it").as_mut() {
        let _ = writer.flush();
    }
}

pub extern "C" fn print(value: i64, tag: i64) {
    if tag == TEXT {
        with_text(value, write_out);
    } else {
        let mut out = String::new();
        show(&mut out, value, tag, false);
        write_out(&out);
    }
}

/// A type as a number: int 0, float 1, bool 2, text 3, the structs from `STRUCT` on, and
/// `LIST` more for each list around it. A struct's value is the address of its fields.
pub const TEXT: i64 = 3;
pub const STRUCT: i64 = 4;
pub const LIST: i64 = 1 << 32;

/// Each struct's name, and the name and tag of each field.
type Shape = (String, Vec<(String, i64)>);

thread_local! {
    static SHAPES: std::cell::RefCell<Vec<Shape>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Before the program runs, on the thread that runs it.
pub fn define_structs(shapes: Vec<Shape>) {
    SHAPES.set(shapes);
}

fn show(out: &mut String, value: i64, tag: i64, inside_list: bool) {
    let _ = match tag {
        0 => write!(out, "{value}"),
        1 => write!(out, "{:?}", f64::from_bits(value as u64)),
        2 => write!(out, "{}", value != 0),
        3 if inside_list => with_text(value, |s| out.write_str(&json_text(s))),
        3 => with_text(value, |s| out.write_str(s)),
        // A struct's fields, each eight bytes.
        STRUCT..LIST => SHAPES.with_borrow(|shapes| {
            let (name, fields) = &shapes[(tag - STRUCT) as usize];
            out.push_str(name);
            out.push('(');
            for (i, (field, field_tag)) in fields.iter().enumerate() {
                let _ = write!(out, "{}{field}: ", if i > 0 { ", " } else { "" });
                // SAFETY: codegen passes the address of exactly this struct's fields.
                show(out, unsafe { *(value as *const i64).add(i) }, *field_tag, true);
            }
            out.write_char(')')
        }),
        // Exactly [bool]. Outer lists still contain 64-bit pointers.
        _ if tag == LIST + 2 => show_list::<u8>(out, value, 2),
        _ if tag - LIST >= STRUCT && tag - LIST < LIST => show_rows(out, value, tag - LIST),
        _ => show_list::<i64>(out, value, tag - LIST),
    };
}

fn show_rows(out: &mut String, value: i64, tag: i64) -> std::fmt::Result {
    let width = SHAPES.with_borrow(|shapes| shapes[(tag - STRUCT) as usize].1.len());
    // SAFETY: the tag says this is a list of these structs, each `width` words.
    let list = unsafe { &*(value as *const List<i64>) };
    out.push('[');
    for i in 0..list.len {
        if i > 0 {
            out.push_str(", ");
        }
        // SAFETY: item i is inside the list.
        show(out, unsafe { list.items.add(i * width) } as i64, tag, true);
    }
    out.push(']');
    Ok(())
}

fn show_list<T: Item>(out: &mut String, value: i64, tag: i64) -> std::fmt::Result {
    // SAFETY: the type tag selects the same element type as the constructor.
    // No mutation can run while show() traverses this allocation.
    let items = unsafe {
        let list = &*(value as *const List<T>);
        std::slice::from_raw_parts(list.items, list.len)
    };
    out.push('[');
    for (i, &item) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        show(out, item.into(), tag, true);
    }
    out.push(']');
    Ok(())
}

// ---- text

// Odd handles store up to 7 UTF-8 bytes, including embedded zeroes. Even
// handles index an immutable string table. Compilation and execution share
// a fresh worker thread (lib.rs); all long texts leave with that thread.
thread_local! {
    static TEXTS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn short(a: &str, b: &str) -> i64 {
    let n = a.len() + b.len();
    let mut bytes = [0u8; 8];
    bytes[0] = 1 + 2 * n as u8;
    bytes[1..1 + a.len()].copy_from_slice(a.as_bytes());
    bytes[1 + a.len()..1 + n].copy_from_slice(b.as_bytes());
    i64::from_le_bytes(bytes)
}

pub fn new_text(text: String) -> i64 {
    if text.len() <= 7 {
        return short(&text, "");
    }
    TEXTS.with_borrow_mut(|table| {
        let id = table.len() as i64;
        table.push(text);
        id * 2
    })
}

fn with_text<R>(handle: i64, read: impl FnOnce(&str) -> R) -> R {
    if handle & 1 == 0 {
        return TEXTS.with_borrow(|table| read(&table[(handle / 2) as usize]));
    }
    let bytes = handle.to_le_bytes();
    let end = 1 + usize::from(bytes[0] / 2);
    read(std::str::from_utf8(&bytes[1..end]).expect("a complete short text"))
}

pub extern "C" fn to_text(value: i64, tag: i64) -> i64 {
    if tag == 3 {
        return value;
    }
    if tag == 2 {
        return short(if value != 0 { "true" } else { "false" }, "");
    }
    if tag == 0 && (-999_999..=9_999_999).contains(&value) {
        let mut digits = [0u8; 8];
        let mut buf = &mut digits[1..];
        write!(&mut buf, "{value}").expect("at most seven ASCII characters");
        let len = 7 - buf.len();
        digits[0] = 1 + 2 * len as u8;
        return i64::from_le_bytes(digits);
    }
    let mut out = String::new();
    show(&mut out, value, tag, false);
    new_text(out)
}

pub extern "C" fn join(a: i64, b: i64) -> i64 {
    // Release both read borrows before inserting a long result.
    with_text(a, |x| {
        with_text(b, |y| {
            if x.is_empty() {
                Ok(b)
            } else if y.is_empty() {
                Ok(a)
            } else if x.len() + y.len() <= 7 {
                Ok(short(x, y))
            } else {
                Err([x, y].concat())
            }
        })
    }).unwrap_or_else(new_text)
}

pub extern "C" fn same_text(a: i64, b: i64) -> i64 {
    i64::from(a == b || with_text(a, |x| with_text(b, |y| x == y)))
}

pub extern "C" fn text_len(a: i64) -> i64 {
    with_text(a, |s| s.chars().count() as i64)
}

// ---- lists

/// Compiled code uses these fields directly, at `ITEMS`, `LEN` and `CAPACITY`.
#[repr(C)]
struct List<T> {
    items: *mut T,
    len: usize,
    capacity: usize,
}

pub const ITEMS: i32 = std::mem::offset_of!(List<i64>, items) as i32;
pub const LEN: i32 = std::mem::offset_of!(List<i64>, len) as i32;
pub const CAPACITY: i32 = std::mem::offset_of!(List<i64>, capacity) as i32;

// The same places for both element widths.
const _: () = assert!(ITEMS == std::mem::offset_of!(List<u8>, items) as i32);
const _: () = assert!(LEN == std::mem::offset_of!(List<u8>, len) as i32);
const _: () = assert!(CAPACITY == std::mem::offset_of!(List<u8>, capacity) as i32);

impl<T> List<T> {
    /// The address fits every type of item, because a copy only knows their size.
    const EMPTY: Self = List { items: std::ptr::dangling_mut::<i64>().cast(), len: 0, capacity: 0 };

    /// A header that stays in place while the items move, because lists are shared.
    fn new(line: i64) -> *mut Self {
        // SAFETY: there is no old block, and a header has three fields.
        let list = unsafe { memory::resize(std::ptr::null_mut(), 0, size_of::<Self>()) }.cast::<Self>();
        if list.is_null() {
            fail(Failure::ListSize as i64, line, 0, 0);
        }
        // SAFETY: the block was just made for one header.
        unsafe { list.write(Self::EMPTY) };
        list
    }

    /// Makes room for `capacity` items of `width` values each. `wanted` goes into the error.
    fn reserve(&mut self, capacity: usize, width: usize, wanted: i64, line: i64) {
        let size = width * size_of::<T>();
        let bytes = capacity.checked_mul(size).filter(|&bytes| bytes < isize::MAX as usize - 7);
        // SAFETY: the old block was made here with the same item size.
        let items = bytes.map(|bytes| unsafe { memory::resize(self.items.cast(), self.capacity * size, bytes) });
        match items {
            Some(items) if !items.is_null() => self.items = items.cast(),
            _ => fail(Failure::ListSize as i64, line, wanted, 0),
        }
        self.capacity = capacity;
    }

    /// Twice the room. A first block for bools fills all 8 bytes it gets anyway.
    fn grow(&mut self, width: usize, line: i64) {
        let capacity = (self.capacity * 2).max(4).max(8 / size_of::<T>());
        self.reserve(capacity, width, (self.len as i64).saturating_add(1), line);
    }
}

pub(crate) trait Item: Copy + Into<i64> {
    fn unpack(bits: i64) -> Self;
}

impl Item for u8 {
    fn unpack(bits: i64) -> Self {
        u8::from(bits != 0)
    }
}

impl Item for i64 {
    fn unpack(bits: i64) -> Self {
        bits
    }
}

// The JIT uses signed byte offsets. Reject impossible lengths before reserving
// storage, with the same rules for new lists and reused buffers.
fn reserve_list<T>(items: &mut Vec<T>, len: i64, line: i64) -> usize {
    let Some(size) = usize::try_from(len).ok().filter(|&n| {
        std::alloc::Layout::array::<T>(n).is_ok() && items.try_reserve_exact(n).is_ok()
    }) else {
        fail(Failure::ListSize as i64, line, len, 0);
        unreachable!("fail ends the process");
    };
    size
}

fn count(len: i64, line: i64) -> usize {
    usize::try_from(len).unwrap_or_else(|_| {
        fail(Failure::ListSize as i64, line, len, 0);
        unreachable!("fail ends the process")
    })
}

pub extern "C" fn new_list<T: Item>(len: i64, fill: i64, line: i64) -> i64 {
    let count = count(len, line);
    let list = List::<T>::new(line);
    if count > 0 {
        // SAFETY: the header was just made, and then it has room for `count` items.
        unsafe {
            (*list).reserve(count, 1, len, line);
            std::slice::from_raw_parts_mut((*list).items.cast::<MaybeUninit<T>>(), count).fill(MaybeUninit::new(T::unpack(fill)));
            (*list).len = count;
        }
    }
    list as i64
}

/// How a list keeps items with this tag: the bytes for each, and the lists inside one, each with
/// its place and tag.
fn item_shape(tag: i64) -> (usize, Vec<(usize, i64)>) {
    match tag {
        2 => (1, Vec::new()),
        STRUCT..LIST => SHAPES.with_borrow(|shapes| {
            let fields = &shapes[(tag - STRUCT) as usize].1;
            let lists = fields.iter().enumerate().filter(|(_, (_, tag))| *tag >= LIST);
            (8 * fields.len(), lists.map(|(i, (_, tag))| (8 * i, *tag)).collect())
        }),
        _ if tag >= LIST => (8, vec![(0, tag)]),
        _ => (8, Vec::new()),
    }
}

/// A new list with the same items. The lists inside are copied too, one after another rather
/// than each inside the last, because they can be nested without end.
pub extern "C" fn copy_list(mut list: i64, tag: i64, line: i64) -> i64 {
    let mut todo = vec![(&raw mut list, tag)];
    while let Some((place, tag)) = todo.pop() {
        let (size, inside) = item_shape(tag - LIST);
        // SAFETY: the tag says what the list at `place` holds. The copy has room for as many items
        // of `size` bytes, and only its own items are changed afterwards.
        unsafe {
            let old = &*(*place as *const List<u8>);
            let new = List::<u8>::new(line);
            if old.len > 0 {
                (*new).reserve(old.len, size, old.len as i64, line);
                std::ptr::copy_nonoverlapping(old.items, (*new).items, old.len * size);
                (*new).len = old.len;
            }
            *place = new as i64;
            for &(offset, tag) in &inside {
                todo.extend((0..(*new).len).map(|i| ((*new).items.add(i * size + offset).cast(), tag)));
            }
        }
    }
    list
}

/// `[value; count]` for a value with lists in it: every item gets its own. `fill` is the address
/// of one item.
pub extern "C" fn new_copies(len: i64, fill: i64, tag: i64, line: i64) -> i64 {
    let count = count(len, line);
    let (size, inside) = item_shape(tag);
    let list = List::<u8>::new(line);
    if count > 0 {
        // SAFETY: the header was just made, and then it has room for `count` items of `size` bytes.
        // `fill` points at one, and the tag says where its lists are.
        unsafe {
            (*list).reserve(count, size, len, line);
            for i in 0..count {
                let item = (*list).items.add(i * size);
                std::ptr::copy_nonoverlapping(fill as *const u8, item, size);
                for &(offset, tag) in &inside {
                    let place = item.add(offset).cast::<i64>();
                    *place = copy_list(*place, tag, line);
                }
            }
            (*list).len = count;
        }
    }
    list as i64
}

/// Frees a list whose items, of `size` bytes each, hold no lists.
pub extern "C" fn free_list(list: i64, size: i64) {
    // SAFETY: the list has one owner, which gives it up here. The size is the one it was made with.
    unsafe {
        let List { items, capacity, .. } = std::ptr::read(list as *const List<u8>);
        if capacity > 0 {
            memory::release(items, capacity * size as usize);
        }
        memory::release(list as *mut u8, size_of::<List<u8>>());
    }
}

/// Frees a list and every list inside it, one after another rather than each inside the last,
/// because they can be nested without end.
pub extern "C" fn free_nested(list: i64, tag: i64) {
    let mut todo = vec![(list, tag)];
    while let Some((list, tag)) = todo.pop() {
        let (size, inside) = item_shape(tag - LIST);
        // SAFETY: the tag says what the list holds. Each list inside is read once, just before the
        // memory it is in goes away.
        unsafe {
            let List { items, len, .. } = std::ptr::read(list as *const List<u8>);
            for &(offset, tag) in &inside {
                todo.extend((0..len).map(|i| (*items.add(i * size + offset).cast::<i64>(), tag)));
            }
        }
        free_list(list, size as i64);
    }
}

/// Gives the list at `target` the items of `source`, which nothing else uses, and frees what it
/// had before.
pub extern "C" fn replace_list(target: i64, source: i64, tag: i64) {
    // SAFETY: both are lists with the same type of items, and they are never the same one.
    unsafe { std::ptr::swap_nonoverlapping(target as *mut List<u8>, source as *mut List<u8>, 1) };
    free_nested(source, tag);
}

/// Only for a full list, like `push_row`: compiled code writes the item itself while there is room.
pub extern "C" fn push<T: Item>(target: i64, value: i64, line: i64) {
    // SAFETY: the checker selects the same T as the constructor, and no other reference to this
    // list exists during the call.
    unsafe {
        let list = &mut *(target as *mut List<T>);
        list.grow(1, line);
        list.items.add(list.len).write(T::unpack(value));
        list.len += 1;
    }
}

/// A list of structs keeps `width` words for each item, and its length and capacity count items.
/// `fill` is the address of one struct to copy into every item, or 0 to leave them for the caller.
pub extern "C" fn new_rows(len: i64, fill: i64, width: i64, line: i64) -> i64 {
    let (count, width) = (count(len, line), width as usize);
    let list = List::<i64>::new(line);
    if count > 0 {
        // SAFETY: the header was just made, and then it has room for `count` items of `width`
        // words. `fill` points at one.
        unsafe {
            (*list).reserve(count, width, len, line);
            for i in 0..count {
                if fill == 0 {
                    std::ptr::write_bytes((*list).items.add(i * width), 0, width);
                } else {
                    std::ptr::copy_nonoverlapping(fill as *const i64, (*list).items.add(i * width), width);
                }
            }
            (*list).len = count;
        }
    }
    list as i64
}

pub extern "C" fn push_row(target: i64, value: i64, width: i64, line: i64) {
    let width = width as usize;
    // SAFETY: the checker made sure this is a list of structs `width` words wide, and `value`
    // points at one of them.
    unsafe {
        let list = &mut *(target as *mut List<i64>);
        list.grow(width, line);
        std::ptr::copy_nonoverlapping(value as *const i64, list.items.add(list.len * width), width);
        list.len += 1;
    }
}

// A successful guard proves the full signed index range and disjointness.
// Keep this check in the same function as the raw-pointer conversion.
pub extern "C" fn update_row(dst: i64, src: i64, a: i64, b: i64, from: i64, to: i64, k: f64, sub: i64) -> i64 {
    if from >= to {
        return 1;
    }
    let range = |base: i64| Some(usize::try_from(base.checked_add(from)?).ok()?..usize::try_from(base.checked_add(to)?).ok()?);
    let (Some(x), Some(y)) = (range(a), range(b)) else { return 0 };
    // SAFETY: codegen passes only two [float] headers. Both are read-only here.
    let (d, s) = unsafe { (&*(dst as *const List<i64>), &*(src as *const List<i64>)) };
    if x.end > d.len || y.end > s.len || (dst == src && x.start < y.end && y.start < x.end) {
        return 0;
    }
    // SAFETY: aliases always share a header, and distinct headers own distinct
    // buffers. Copy-on-write lists would break this and need another test. Checked
    // ranges are nonempty and disjoint. f64 and i64 have identical size and
    // alignment on this target, and every bit pattern is a valid float.
    let (d, s) = unsafe {
        let d = std::slice::from_raw_parts_mut(d.items.cast::<f64>().add(x.start), x.len());
        let s = std::slice::from_raw_parts(s.items.cast::<f64>().add(y.start), y.len());
        (d, s)
    };
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        // SAFETY: the runtime feature check also covers OS support for YMM.
        unsafe { wide_row(d, s, k, sub != 0) };
        return 1;
    }
    scalar_row(d, s, k, sub != 0);
    1
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn wide_row(d: &mut [f64], s: &[f64], k: f64, sub: bool) {
    // Separate multiply and add, as in the scalar loop (no fused rounding).
    // LLVM can use packed operations and emits the remainder loop.
    scalar_row(d, s, k, sub);
}

#[inline(always)]
fn scalar_row(d: &mut [f64], s: &[f64], k: f64, sub: bool) {
    if sub {
        for (x, y) in d.iter_mut().zip(s) {
            *x -= k * y;
        }
    } else {
        for (x, y) in d.iter_mut().zip(s) {
            *x += k * y;
        }
    }
}

// Each site owns one Vec for this worker's lifetime. Code generation
// finishes registering all sites before any header address reaches the JIT.
// Only immediate, non-growing list operations may see these headers.
struct Buffer<T> {
    data: Vec<T>,
    header: List<T>,
}

impl<T: Item> Buffer<T> {
    fn empty() -> Self {
        Self { data: Vec::new(), header: List::EMPTY }
    }

    fn reset(&mut self, len: i64, fill: i64, line: i64) -> i64 {
        self.data.clear();
        let size = reserve_list(&mut self.data, len, line);
        self.data.resize(size, T::unpack(fill));
        self.header = List { items: self.data.as_mut_ptr(), len: size, capacity: self.data.capacity() };
        &raw mut self.header as i64
    }
}

enum Slot {
    Bytes(Buffer<u8>),
    Words(Buffer<i64>),
}

thread_local! {
    static BUFFERS: std::cell::RefCell<Vec<std::cell::RefCell<Slot>>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub fn buffer_slot(bytes: bool) -> i64 {
    let buffer = if bytes { Slot::Bytes(Buffer::empty()) } else { Slot::Words(Buffer::empty()) };
    BUFFERS.with_borrow_mut(|slots| {
        let id = slots.len();
        slots.push(std::cell::RefCell::new(buffer));
        id as i64
    })
}

pub extern "C" fn reset_buffer(slot: i64, len: i64, fill: i64, line: i64) -> i64 {
    BUFFERS.with_borrow(|slots| {
        let mut buffer = slots[slot as usize].borrow_mut();
        match &mut *buffer {
            Slot::Bytes(b) => b.reset(len, fill, line),
            Slot::Words(b) => b.reset(len, fill, line),
        }
    })
}

// ---- time

pub extern "C" fn clock() -> f64 {
    let mut program = PROGRAM.lock().expect("nothing panics while holding it");
    let program = program.as_mut().expect("set before the program starts");
    program.clock.get_or_insert_with(Instant::now).elapsed().as_secs_f64()
}
