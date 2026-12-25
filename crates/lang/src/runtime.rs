//! What compiled programs call while they run.
//!
//! Every value travels as 64 bits: an int, the bits of a float, 0 or 1 for a bool, or a
//! tagged text handle or list pointer. The checker has already verified the type.

use crate::error::json_text;
use crate::memory;
use crate::topics::topic;
use std::fmt::Write as _;
use std::io::{BufWriter, IsTerminal, Stdout, Write, stdout};
use std::mem::MaybeUninit;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};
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

#[derive(Clone, Copy, PartialEq)]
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
    // SAFETY: for this one, compiled code gives the list that the index is for.
    let b = if failure == Failure::Index as i64 { unsafe { *(b as *const i64) } } else { b };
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
    report(code, &message, &help, line)
}

/// The line of the last `return error(...)`. No variable holds an error, so there is never more than
/// one on its way.
/// shortcut: one for the whole process. A server that runs requests side by side needs one for each.
pub static ERROR_LINE: AtomicI64 = AtomicI64::new(0);

/// A `try` outside every function got this error.
pub extern "C" fn stop(error: i64) {
    let code = "stopped-by-error";
    with_text(error, |error| report(code, error, topic(code).tip, ERROR_LINE.load(Ordering::Relaxed)))
}

fn report(code: &str, message: &str, help: &str, line: i64) -> ! {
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
    let list = List::from(value);
    out.push('[');
    // SAFETY: the tag says this is a list of these structs, each `width` words.
    for i in 0..unsafe { list.len() } {
        if i > 0 {
            out.push_str(", ");
        }
        // SAFETY: item i is inside the list.
        show(out, unsafe { list.items::<i64>().add(i * width) } as i64, tag, true);
    }
    out.push(']');
    Ok(())
}

fn show_list<T: Item>(out: &mut String, value: i64, tag: i64) -> std::fmt::Result {
    // SAFETY: the type tag selects the same element type as the constructor.
    // No mutation can run while show() traverses this allocation.
    let items: &[T] = unsafe { List::from(value).slice() };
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

/// The start of a text that is longer than 7 bytes. Its bytes follow. Texts never change while more
/// than one place uses them, so places can share one block, and the last of them frees it.
#[repr(C)]
struct TextHeader {
    users: usize,
    len: usize,
    /// Bytes there is room for.
    capacity: usize,
}

// An odd handle stores up to 7 UTF-8 bytes itself, including embedded zeroes. An even one is the
// address of a `TextHeader`.
thread_local! {
    /// The long texts written in the program. The code uses them until it ends.
    static WRITTEN: std::cell::RefCell<Vec<i64>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// What a variable holds after its text moved somewhere else.
pub const NO_TEXT: i64 = 1;

fn short(a: &str, b: &str) -> i64 {
    let n = a.len() + b.len();
    let mut bytes = [0u8; 8];
    bytes[0] = 1 + 2 * n as u8;
    bytes[1..1 + a.len()].copy_from_slice(a.as_bytes());
    bytes[1 + a.len()..1 + n].copy_from_slice(b.as_bytes());
    i64::from_le_bytes(bytes)
}

fn is_long(handle: i64) -> bool {
    handle & 1 == 0
}

/// Moves a long text to a block with room for `capacity` bytes, or makes a new empty one from null.
///
/// SAFETY: nobody else uses `old`.
unsafe fn resize_text(old: *mut TextHeader, capacity: usize) -> *mut TextHeader {
    unsafe {
        let had = if old.is_null() { 0 } else { size_of::<TextHeader>() + (*old).capacity };
        let want = size_of::<TextHeader>() + capacity;
        let text = memory::resize(old.cast(), had, want).cast::<TextHeader>();
        if text.is_null() {
            std::alloc::handle_alloc_error(std::alloc::Layout::from_size_align_unchecked(want, 8));
        }
        if had == 0 {
            (*text).users = 1;
            (*text).len = 0;
        }
        (*text).capacity = capacity;
        text
    }
}

/// SAFETY: there is room, and nobody else uses `text`.
unsafe fn append(text: *mut TextHeader, more: &str) {
    unsafe {
        let end = text.add(1).cast::<u8>().add((*text).len);
        end.copy_from_nonoverlapping(more.as_ptr(), more.len());
        (*text).len += more.len();
    }
}

fn new_text(parts: [&str; 2]) -> i64 {
    let len = parts[0].len() + parts[1].len();
    if len <= 7 {
        return short(parts[0], parts[1]);
    }
    // SAFETY: the new block has room for both parts.
    unsafe {
        let text = resize_text(std::ptr::null_mut(), len);
        parts.into_iter().for_each(|part| append(text, part));
        text as i64
    }
}

/// A text in the program itself, which no place in it owns.
pub fn written_text(text: &str) -> i64 {
    let handle = new_text([text, ""]);
    if is_long(handle) {
        WRITTEN.with_borrow_mut(|texts| texts.push(handle));
    }
    handle
}

/// After the program has ended.
pub fn free_written() {
    for text in WRITTEN.take() {
        free_text(text);
    }
}

fn with_text<R>(handle: i64, read: impl FnOnce(&str) -> R) -> R {
    // SAFETY: every text was made from whole pieces of UTF-8.
    with_bytes(handle, |bytes| read(unsafe { std::str::from_utf8_unchecked(bytes) }))
}

fn with_bytes<R>(handle: i64, read: impl FnOnce(&[u8]) -> R) -> R {
    if is_long(handle) {
        let text = handle as *const TextHeader;
        // SAFETY: the place this handle came from still uses the text, which doesn't change meanwhile.
        return read(unsafe { std::slice::from_raw_parts(text.add(1).cast(), (*text).len) });
    }
    let bytes = handle.to_le_bytes();
    read(&bytes[1..=usize::from(bytes[0] / 2)])
}

/// Reads a whole number, written as in a program but without `_`. Gives an error or 0.
///
/// Only `-` and digits: spaces, `+` and digits of other languages are an error, so that nobody
/// wonders later what was accepted.
pub extern "C" fn read_int(text: i64, place: *mut i64, line: i64) -> i64 {
    // Nearly every number: up to 18 digits always fit.
    let short = with_bytes(text, |bytes| {
        let digits = bytes.strip_prefix(b"-").unwrap_or(bytes);
        if digits.is_empty() || digits.len() > 18 || !digits.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let number = digits.iter().fold(0, |number, digit| 10 * number + i64::from(digit - b'0'));
        Some(if digits.len() < bytes.len() { -number } else { number })
    });
    if let Some(number) = short {
        // SAFETY: compiled code gives eight bytes of its stack.
        unsafe { *place = number };
        return 0;
    }
    with_text(text, |text| {
        let digits = text.strip_prefix('-').unwrap_or(text);
        if !is_digits(digits) {
            return no_number(text, "a whole number", line);
        }
        let Ok(number) = text.parse() else { return new_error(&format!("`{}` is too big for an int", start_of(text)), line) };
        // SAFETY: as above.
        unsafe { *place = number };
        0
    })
}

/// The same for a float: `2`, `-0.5` or `1.5e10`.
pub extern "C" fn read_float(text: i64, place: *mut f64, line: i64) -> i64 {
    with_text(text, |text| {
        let number = text.strip_prefix('-').unwrap_or(text);
        let (number, power) = number.split_once(['e', 'E']).unwrap_or((number, "0"));
        let (whole, part) = number.split_once('.').unwrap_or((number, "0"));
        if ![whole, part, power.strip_prefix(['-', '+']).unwrap_or(power)].into_iter().all(is_digits) {
            return no_number(text, "a number", line);
        }
        let number: f64 = text.parse().expect("the parts were checked");
        if number.is_infinite() {
            return new_error(&format!("`{}` is too big for a float", start_of(text)), line);
        }
        // SAFETY: as in `read_int`.
        unsafe { *place = number };
        0
    })
}

fn is_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

fn new_error(message: &str, line: i64) -> i64 {
    ERROR_LINE.store(line, Ordering::Relaxed);
    new_text([message, ""])
}

fn no_number(text: &str, kind: &str, line: i64) -> i64 {
    let reason = if text.trim() != text && !text.trim().is_empty() { ", there is a space around it" } else { "" };
    new_error(&format!("`{}` isn't {kind}{reason}", start_of(text)), line)
}

/// Enough of a text to recognize it.
fn start_of(text: &str) -> String {
    match text.char_indices().nth(40) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text.to_string(),
    }
}

/// One more place uses this text.
pub extern "C" fn share_text(handle: i64) -> i64 {
    if is_long(handle) {
        // SAFETY: the place it is shared from uses it, so it is there.
        unsafe { (*(handle as *mut TextHeader)).users += 1 };
    }
    handle
}

/// One place less.
pub extern "C" fn free_text(handle: i64) {
    if is_long(handle) {
        let text = handle as *mut TextHeader;
        // SAFETY: this place was counted, so the text is there. The last one takes it away.
        unsafe {
            (*text).users -= 1;
            if (*text).users == 0 {
                memory::release(text.cast(), size_of::<TextHeader>() + (*text).capacity);
            }
        }
    }
}

pub extern "C" fn to_text(value: i64, tag: i64) -> i64 {
    if tag == TEXT {
        return share_text(value);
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
    new_text([&out, ""])
}

/// `b` goes after `a`, which this takes over: when nobody else uses `a`, it grows where it is, so
/// that a long text can be built piece by piece.
pub extern "C" fn join(a: i64, b: i64) -> i64 {
    with_text(b, |more| {
        if more.is_empty() {
            return a;
        }
        let text = a as *mut TextHeader;
        // SAFETY: `a` is used by the caller, who gives it up. With one user, that can't be `b`.
        unsafe {
            if is_long(a) && (*text).users == 1 {
                let len = (*text).len + more.len();
                let text = if len > (*text).capacity { resize_text(text, len.max(2 * (*text).capacity)) } else { text };
                append(text, more);
                return text as i64;
            }
        }
        let joined = with_text(a, |start| new_text([start, more]));
        free_text(a);
        joined
    })
}

pub extern "C" fn same_text(a: i64, b: i64) -> i64 {
    i64::from(a == b || with_text(a, |x| with_text(b, |y| x == y)))
}

pub extern "C" fn text_len(a: i64) -> i64 {
    with_text(a, |s| s.chars().count() as i64)
}

// ---- lists

/// A list is one block of memory: this header, then its items. It moves when it grows, and the
/// place that owns the list then gets the new address. Compiled code uses `LEN`, `CAPACITY` and
/// `ITEMS` directly.
#[repr(C)]
struct Header {
    len: usize,
    /// Items there is room for.
    capacity: usize,
}

pub const LEN: i32 = std::mem::offset_of!(Header, len) as i32;
pub const CAPACITY: i32 = std::mem::offset_of!(Header, capacity) as i32;
pub const ITEMS: i32 = size_of::<Header>() as i32;

/// Every list without memory of its own. Nobody writes to one that has no room.
static EMPTY: Header = Header { len: 0, capacity: 0 };

#[derive(Clone, Copy)]
struct List(*mut Header);

/// SAFETY, for every method: this came from compiled code or a function here, so it is a list with
/// one owner. `size` is the bytes for each item, the same as when it was made.
impl List {
    const fn empty() -> Self {
        List((&raw const EMPTY).cast_mut())
    }

    fn from(bits: i64) -> Self {
        List(bits as *mut Header)
    }

    fn bits(self) -> i64 {
        self.0 as i64
    }

    unsafe fn len(self) -> usize {
        unsafe { (*self.0).len }
    }

    unsafe fn capacity(self) -> usize {
        unsafe { (*self.0).capacity }
    }

    unsafe fn items<T>(self) -> *mut T {
        unsafe { self.0.add(1).cast() }
    }

    unsafe fn slice<'a, T>(self) -> &'a [T] {
        unsafe { std::slice::from_raw_parts(self.items(), self.len()) }
    }

    /// The bytes of a block with room for this many items, when that is possible at all.
    fn block(capacity: usize, size: usize) -> Option<usize> {
        capacity.checked_mul(size)?.checked_add(size_of::<Header>()).filter(|&bytes| bytes < isize::MAX as usize - 100)
    }

    /// Makes room for `capacity` items, which is more than there was. `wanted` goes into the error.
    unsafe fn resize(self, capacity: usize, size: usize, wanted: i64, line: i64) -> Self {
        unsafe {
            let before = self.capacity();
            let had = if before > 0 { size_of::<Header>() + before * size } else { 0 };
            let block = Self::block(capacity, size).map_or(std::ptr::null_mut(), |want| memory::resize(self.0.cast(), had, want));
            if block.is_null() {
                fail(Failure::ListSize as i64, line, wanted, 0);
            }
            let list = List(block.cast());
            if before == 0 {
                (*list.0).len = 0;
            }
            (*list.0).capacity = capacity;
            list
        }
    }

    /// Twice the room, when every place is taken. A first block for bools fills all 8 bytes it
    /// gets anyway.
    unsafe fn grow(self, size: usize, line: i64) -> Self {
        unsafe {
            let capacity = (self.capacity() * 2).max(4).max(8 / size);
            self.resize(capacity, size, (self.len() as i64).saturating_add(1), line)
        }
    }

    /// Only the list itself, not the ones inside.
    unsafe fn free(self, size: usize) {
        unsafe {
            let capacity = self.capacity();
            if capacity > 0 {
                memory::release(self.0.cast(), size_of::<Header>() + capacity * size);
            }
        }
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

fn count(len: i64, line: i64) -> usize {
    usize::try_from(len).unwrap_or_else(|_| {
        fail(Failure::ListSize as i64, line, len, 0);
        unreachable!("fail ends the process")
    })
}

/// `old` is a list that nothing needs any more, to be used again, or 0 for a new one.
pub extern "C" fn new_list<T: Item>(old: i64, len: i64, fill: i64, line: i64) -> i64 {
    let count = count(len, line);
    let mut list = if old == 0 { List::empty() } else { List::from(old) };
    // SAFETY: the list is only used here, and has room for `count` items before they are written.
    unsafe {
        if count > list.capacity() {
            // Its items are of no use, so they shouldn't be copied to the new place.
            list.free(size_of::<T>());
            list = List::empty().resize(count, size_of::<T>(), len, line);
        }
        if list.capacity() > 0 {
            std::slice::from_raw_parts_mut(list.items::<MaybeUninit<T>>(), count).fill(MaybeUninit::new(T::unpack(fill)));
            (*list.0).len = count;
        }
    }
    list.bits()
}

/// How a list keeps items with this tag: the bytes for each, and the texts and lists inside one,
/// each with its place and tag.
fn item_shape(tag: i64) -> (usize, Vec<(usize, i64)>) {
    match tag {
        2 => (1, Vec::new()),
        STRUCT..LIST => SHAPES.with_borrow(|shapes| {
            let fields = &shapes[(tag - STRUCT) as usize].1;
            let inside = fields.iter().enumerate().filter(|(_, (_, tag))| *tag == TEXT || *tag >= LIST);
            (8 * fields.len(), inside.map(|(i, (_, tag))| (8 * i, *tag)).collect())
        }),
        _ if tag == TEXT || tag >= LIST => (8, vec![(0, tag)]),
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
            let old = List::from(*place);
            let len = old.len();
            if len == 0 {
                *place = List::empty().bits();
                continue;
            }
            let new = List::empty().resize(len, size, len as i64, line);
            std::ptr::copy_nonoverlapping(old.items::<u8>(), new.items::<u8>(), len * size);
            (*new.0).len = len;
            *place = new.bits();
            for &(offset, tag) in &inside {
                let places = (0..len).map(|i| new.items::<u8>().add(i * size + offset).cast::<i64>());
                if tag == TEXT {
                    places.for_each(|place| _ = share_text(*place));
                } else {
                    todo.extend(places.map(|place| (place, tag)));
                }
            }
        }
    }
    list
}

/// `[value; count]` for a value with texts or lists in it: every item gets its own. `fill` is the address
/// of one item.
pub extern "C" fn new_copies(len: i64, fill: i64, tag: i64, line: i64) -> i64 {
    let count = count(len, line);
    let (size, inside) = item_shape(tag);
    if count == 0 {
        return List::empty().bits();
    }
    // SAFETY: the list has room for `count` items of `size` bytes. `fill` points at one, and the
    // tag says where its texts and lists are.
    unsafe {
        let list = List::empty().resize(count, size, len, line);
        for i in 0..count {
            let item = list.items::<u8>().add(i * size);
            std::ptr::copy_nonoverlapping(fill as *const u8, item, size);
            for &(offset, tag) in &inside {
                let place = item.add(offset).cast::<i64>();
                *place = if tag == TEXT { share_text(*place) } else { copy_list(*place, tag, line) };
            }
        }
        (*list.0).len = count;
        list.bits()
    }
}

/// Frees a list whose items, of `size` bytes each, hold no texts or lists.
pub extern "C" fn free_list(list: i64, size: i64) {
    // SAFETY: the list has one owner, which gives it up here.
    unsafe { List::from(list).free(size as usize) }
}

/// A list that gets new items can stay where it is, unless it holds more memory than a spare block
/// may. Then it is freed, and this gives 0.
pub extern "C" fn trim_list(list: i64, size: i64) -> i64 {
    // SAFETY: as in `free_list`, and `new_list` takes over a list that stays.
    if list == 0 || unsafe { List::from(list).capacity() } * size as usize <= memory::KEEP {
        return list;
    }
    free_list(list, size);
    0
}

/// Frees a list and everything inside it, one list after another rather than each inside the last,
/// because they can be nested without end.
pub extern "C" fn free_nested(list: i64, tag: i64) {
    let mut todo = vec![(list, tag)];
    while let Some((list, tag)) = todo.pop() {
        let (size, inside) = item_shape(tag - LIST);
        // SAFETY: the tag says what the list holds. Each value inside is read once, just before the
        // memory it is in goes away.
        unsafe {
            let list = List::from(list);
            for &(offset, tag) in &inside {
                let values = (0..list.len()).map(|i| *list.items::<u8>().add(i * size + offset).cast::<i64>());
                if tag == TEXT {
                    for text in values {
                        free_text(text);
                    }
                } else {
                    todo.extend(values.map(|list| (list, tag)));
                }
            }
            list.free(size);
        }
    }
}

/// Only for a full list, like `push_row`: compiled code writes the item itself while there is
/// room. Both give the new address of the list.
pub extern "C" fn push<T: Item>(target: i64, value: i64, line: i64) -> i64 {
    // SAFETY: the checker selects the same T as the constructor, and the list just got room.
    unsafe {
        let list = List::from(target).grow(size_of::<T>(), line);
        list.items::<T>().add(list.len()).write(T::unpack(value));
        (*list.0).len += 1;
        list.bits()
    }
}

/// A list of structs keeps `width` words for each item, and its length and capacity count items.
/// `fill` is the address of one struct to copy into every item, or 0 to leave them for the caller.
pub extern "C" fn new_rows(len: i64, fill: i64, width: i64, line: i64) -> i64 {
    let (count, width) = (count(len, line), width as usize);
    if count == 0 {
        return List::empty().bits();
    }
    // SAFETY: the list has room for `count` items of `width` words. `fill` points at one.
    unsafe {
        let list = List::empty().resize(count, 8 * width, len, line);
        for i in 0..count {
            let item = list.items::<i64>().add(i * width);
            if fill == 0 {
                std::ptr::write_bytes(item, 0, width);
            } else {
                std::ptr::copy_nonoverlapping(fill as *const i64, item, width);
            }
        }
        (*list.0).len = count;
        list.bits()
    }
}

pub extern "C" fn push_row(target: i64, value: i64, width: i64, line: i64) -> i64 {
    let width = width as usize;
    // SAFETY: the checker made sure this is a list of structs `width` words wide, and `value`
    // points at one of them. The list just got room.
    unsafe {
        let list = List::from(target).grow(8 * width, line);
        std::ptr::copy_nonoverlapping(value as *const i64, list.items::<i64>().add(list.len() * width), width);
        (*list.0).len += 1;
        list.bits()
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
    let (d, s) = (List::from(dst), List::from(src));
    // SAFETY: codegen passes only two lists of floats.
    if unsafe { x.end > d.len() || y.end > s.len() } || (dst == src && x.start < y.end && y.start < x.end) {
        return 0;
    }
    // SAFETY: two lists are never in the same memory. The checked ranges are inside the lists,
    // not empty, and apart when both are the same list.
    let (d, s) = unsafe {
        let d = std::slice::from_raw_parts_mut(d.items::<f64>().add(x.start), x.len());
        let s = std::slice::from_raw_parts(s.items::<f64>().add(y.start), y.len());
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

// ---- time

pub extern "C" fn clock() -> f64 {
    let mut program = PROGRAM.lock().expect("nothing panics while holding it");
    let program = program.as_mut().expect("set before the program starts");
    program.clock.get_or_insert_with(Instant::now).elapsed().as_secs_f64()
}
