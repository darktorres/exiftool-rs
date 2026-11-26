//! Perl's scalar, which every ExifTool value goes through.
//!
//! A Perl scalar is undef, a string, an integer (IV) or a float (NV), and
//! changes between them on use: `"12 34" + 0` is 12, `0.1 + 0.2` prints as
//! `0.3`, `"0.0"` is true. ExifTool's output depends on all of it, so the
//! conversions here follow perl's own (`sv_2pv`, `sv_2nv`, `grok_number`).
//! Strings are bytes, as in ExifTool, which reads them from files; a
//! character string (perl's UTF-8 flag on) is a separate variant, so that
//! byte strings cost nothing more for it.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

/// A Perl value.
#[derive(Clone, Default)]
pub enum Value {
    #[default]
    Undef,
    /// An integer (perl's IV).
    Int(i64),
    /// An unsigned integer above the IV range (perl's UV).
    UInt(u64),
    /// A float (perl's NV).
    Num(f64),
    /// A string of bytes (perl's PV).
    Str(Rc<[u8]>),
    /// A string of characters (perl's PV with the UTF-8 flag on), held as
    /// perl holds it: in (perl's extended) UTF-8.
    UStr(Rc<[u8]>),
    /// A reference to a scalar: `\$val`, how ExifTool marks binary data.
    ScalarRef(Rc<RefCell<Value>>),
    /// A reference to an array: list-type tags, `\@val`.
    ArrayRef(Rc<RefCell<Vec<Value>>>),
    /// A reference to a hash: Composite dependencies, structures.
    HashRef(Rc<RefCell<Hash>>),
    /// A reference to code: a Perl sub or a ported (native) one.
    Code(Rc<crate::interp::eval::Code>),
    /// A filehandle (`open(my $fh, ...)`).
    Handle(Rc<RefCell<crate::interp::eval::io::FileHandle>>),
    /// A reference to an array or hash element (`\$a[2]`, `\$$h{k}`): a
    /// SCALAR reference that reads and writes the element itself.
    LvRef(Rc<crate::interp::eval::Lv>),
}

/// A Perl hash. Insertion order is kept for reproducibility, but nothing may
/// rely on it: Perl's own order is random.
pub type Hash = indexmap_lite::IndexMap;

/// The concatenation of `parts`, made in place in its `Rc`: one allocation
/// (`Rc::from` a `Vec` copies the bytes into a new one).
pub fn rc_concat<'a>(parts: impl Iterator<Item = &'a [u8]> + Clone) -> Rc<[u8]> {
    let n: usize = parts.clone().map(<[u8]>::len).sum();
    let mut rc = Rc::<[u8]>::new_uninit_slice(n);
    // (just made: no other reference to it)
    let dst = Rc::get_mut(&mut rc).expect("a new Rc is unique");
    let mut at = 0;
    for p in parts {
        let d = &mut dst[at..at + p.len()];
        // SAFETY: d and p have p.len() bytes each, and d (the new Rc's) does
        // not overlap p.
        unsafe { std::ptr::copy_nonoverlapping(p.as_ptr(), d.as_mut_ptr().cast::<u8>(), p.len()) };
        at += p.len();
    }
    // SAFETY: the n bytes were all written above (the parts' lengths sum to n).
    unsafe { rc.assume_init() }
}

impl Value {
    /// A string value from bytes.
    pub fn bytes(b: impl AsRef<[u8]>) -> Value {
        Value::Str(Rc::from(b.as_ref()))
    }

    /// A character string from its UTF-8 form.
    pub fn chars(b: impl AsRef<[u8]>) -> Value {
        Value::UStr(Rc::from(b.as_ref()))
    }

    /// A string from bytes that are a character string's UTF-8 form when
    /// `utf8`, a byte string otherwise.
    pub fn string(b: impl AsRef<[u8]>, utf8: bool) -> Value {
        if utf8 {
            Value::chars(b)
        } else {
            Value::bytes(b)
        }
    }

    /// Whether the value is a character string (perl's `utf8::is_utf8`).
    #[inline]
    pub fn is_utf8(&self) -> bool {
        matches!(self, Value::UStr(_))
    }

    /// Whether the value is a string, of bytes or of characters.
    #[inline]
    pub fn is_str(&self) -> bool {
        matches!(self, Value::Str(_) | Value::UStr(_))
    }

    /// The UTF-8 form of the string value (a byte string upgraded): what
    /// an operation that mixes it with a character string works on.
    pub fn utf8_bytes(&self) -> Rc<[u8]> {
        match self {
            Value::UStr(s) => s.clone(),
            Value::Str(s) if s.is_ascii() => s.clone(),
            Value::Str(s) => Rc::from(crate::perl::utf8::upgrade(s)),
            _ => self.to_bytes(),
        }
    }

    /// The string's bytes in the form an operation works on: the UTF-8
    /// form for a character string, the bytes for any other value; and
    /// whether they are characters.
    pub fn str_form(&self) -> (Rc<[u8]>, bool) {
        match self {
            Value::UStr(s) => (s.clone(), true),
            _ => (self.to_bytes(), false),
        }
    }

    /// A string value from text.
    pub fn str(s: &str) -> Value {
        Value::bytes(s.as_bytes())
    }

    /// A binary value: a reference to the bytes, as `\$data` in Perl.
    pub fn binary(b: impl AsRef<[u8]>) -> Value {
        Value::ScalarRef(Rc::new(RefCell::new(Value::bytes(b))))
    }

    pub fn is_undef(&self) -> bool {
        matches!(self, Value::Undef)
    }

    pub fn is_ref(&self) -> bool {
        matches!(self, Value::ScalarRef(_) | Value::ArrayRef(_) | Value::HashRef(_) | Value::Code(_) | Value::Handle(_) | Value::LvRef(_))
    }

    /// The string form (perl's `sv_2pv`): undef is empty, integers in decimal,
    /// floats with `%.15g`, references as `SCALAR(0x...)`-like text.
    ///
    /// A character string gives its characters as bytes when they are all
    /// below 256 (what print writes), its UTF-8 form otherwise.
    pub fn to_bytes(&self) -> Rc<[u8]> {
        match self {
            Value::Str(s) => s.clone(),
            Value::UStr(s) => {
                if crate::perl::utf8::is_downgradable(s) {
                    if s.is_ascii() {
                        s.clone()
                    } else {
                        Rc::from(crate::perl::utf8::downgrade(s).unwrap_or_default())
                    }
                } else {
                    s.clone()
                }
            }
            // (the others without the formatting machinery: a number's text and
            // a reference's are made all the time, for hash keys and matches)
            Value::Undef => text::empty(),
            Value::Int(i) => text::int(*i),
            Value::UInt(u) => text::uint(*u),
            // an integral float below 1e15 prints its integer under %.15g
            // (and -0 prints 0, as format_nv)
            Value::Num(n) if n.fract() == 0.0 && n.abs() < 1e15 => text::int(*n as i64),
            Value::Num(n) => Rc::from(format_nv(*n).into_bytes()),
            // (a hash keeps its text: see RefText)
            Value::HashRef(r) => {
                let h = r.borrow();
                let addr = Rc::as_ptr(r) as *const u8 as usize;
                if let Some(t) = h.ref_text.get(addr, &h.blessed) {
                    return t;
                }
                let t = text::reference(h.blessed.as_deref(), "HASH", addr);
                h.ref_text.set(addr, h.blessed.clone(), t.clone());
                t
            }
            _ => match self.ref_parts() {
                Some((class, kind, addr)) => text::reference(class.as_deref(), kind, addr),
                None => Rc::from(self.to_string().into_bytes()),
            },
        }
    }

    /// A reference's text, in parts: its class when blessed, its kind and
    /// its address (`Class=HASH(0x...)`). None for a value that is not one.
    fn ref_parts(&self) -> Option<(Option<Rc<str>>, &'static str, usize)> {
        Some(match self {
            Value::ScalarRef(r) => (None, if r.borrow().is_ref() { "REF" } else { "SCALAR" }, Rc::as_ptr(r) as *const u8 as usize),
            Value::ArrayRef(r) => (None, "ARRAY", Rc::as_ptr(r) as *const u8 as usize),
            Value::HashRef(r) => (r.borrow().blessed.clone(), "HASH", Rc::as_ptr(r) as *const u8 as usize),
            Value::Code(r) => (None, "CODE", Rc::as_ptr(r) as *const u8 as usize),
            Value::Handle(r) => (None, "GLOB", Rc::as_ptr(r) as *const u8 as usize),
            Value::LvRef(r) => (None, "SCALAR", Rc::as_ptr(r) as *const u8 as usize),
            _ => return None,
        })
    }

    /// The string form as text, invalid UTF-8 replaced (for messages only).
    pub fn to_text(&self) -> String {
        match self {
            Value::Str(s) | Value::UStr(s) => String::from_utf8_lossy(s).into_owned(),
            _ => self.to_string(),
        }
    }

    /// The numeric form (perl's `sv_2nv` / `sv_2iv`).
    pub fn to_number(&self) -> Number {
        match self {
            Value::Undef => Number::Int(0),
            Value::Int(i) => Number::Int(*i),
            Value::UInt(u) => Number::UInt(*u),
            Value::Num(n) => Number::Float(*n),
            Value::Str(s) | Value::UStr(s) => grok_number(s).0,
            // A reference numifies to its address; nothing in ExifTool uses it.
            Value::ScalarRef(r) => Number::Int(Rc::as_ptr(r) as i64),
            Value::ArrayRef(r) => Number::Int(Rc::as_ptr(r) as *const u8 as i64),
            Value::HashRef(r) => Number::Int(Rc::as_ptr(r) as *const u8 as i64),
            Value::Code(r) => Number::Int(Rc::as_ptr(r) as *const u8 as i64),
            Value::Handle(r) => Number::Int(Rc::as_ptr(r) as *const u8 as i64),
            Value::LvRef(r) => Number::Int(Rc::as_ptr(r) as *const u8 as i64),
        }
    }

    pub fn to_f64(&self) -> f64 {
        self.to_number().as_f64()
    }

    /// Perl's integer conversion (`int()`-like truncation for floats, as IV).
    pub fn to_i64(&self) -> i64 {
        self.to_number().as_i64()
    }

    /// Perl's truth: undef, `""`, `"0"` and numeric zero are false; `"0.0"`,
    /// `"00"` and `" 0"` are true.
    pub fn truthy(&self) -> bool {
        match self {
            Value::Undef => false,
            Value::Int(i) => *i != 0,
            Value::UInt(u) => *u != 0,
            Value::Num(n) => *n != 0.0,
            Value::Str(s) | Value::UStr(s) => !(s.is_empty() || &s[..] == b"0"),
            _ => true,
        }
    }

    /// Whether the value is a number or a string that looks like one
    /// (perl's `looks_like_number`).
    pub fn looks_like_number(&self) -> bool {
        match self {
            Value::Int(_) | Value::UInt(_) | Value::Num(_) => true,
            Value::Str(s) | Value::UStr(s) => grok_number(s).1 == Grok::Whole,
            _ => false,
        }
    }
}

/// A number, integer or float, as perl keeps it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Number {
    Int(i64),
    UInt(u64),
    Float(f64),
}

impl Number {
    pub fn as_f64(self) -> f64 {
        match self {
            Number::Int(i) => i as f64,
            Number::UInt(u) => u as f64,
            Number::Float(f) => f,
        }
    }

    /// Truncation toward zero, saturating, as perl's IV conversion.
    pub fn as_i64(self) -> i64 {
        match self {
            Number::Int(i) => i,
            Number::UInt(u) => u as i64,
            Number::Float(f) if f.is_nan() => 0,
            Number::Float(f) => f as i64,
        }
    }

    pub fn to_value(self) -> Value {
        match self {
            Number::Int(i) => Value::Int(i),
            Number::UInt(u) => Value::UInt(u),
            Number::Float(f) => Value::Num(f),
        }
    }
}

/// How much of a string a number was read from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grok {
    /// The whole string (after leading and trailing whitespace) is a number.
    Whole,
    /// A number followed by other characters (perl warns "isn't numeric").
    Prefix,
    /// No number at all: the value is 0.
    None,
}

/// Read the leading number of a string, as perl's `grok_number` and
/// `Atof`: optional whitespace, sign, digits with an optional fraction and
/// exponent, or `Inf`/`Infinity`/`NaN`. Hexadecimal is not a number here
/// (`"0x10" + 0` is 0).
pub fn grok_number(s: &[u8]) -> (Number, Grok) {
    let mut i = 0;
    while i < s.len() && is_space(s[i]) {
        i += 1;
    }
    let start = i;
    let neg = match s.get(i) {
        Some(b'-') => {
            i += 1;
            true
        }
        Some(b'+') => {
            i += 1;
            false
        }
        _ => false,
    };
    // Inf / Infinity / NaN, case-insensitive (compared in place: this runs
    // for every number read from a string).
    let rest = &s[i..];
    for (word, val) in [(&b"infinity"[..], f64::INFINITY), (b"inf", f64::INFINITY), (b"nan", f64::NAN)] {
        if rest.len() >= word.len() && rest[..word.len()].eq_ignore_ascii_case(word) {
            let end = i + word.len();
            let v = if neg { -val } else { val };
            return (Number::Float(v), finish(s, end));
        }
    }
    let int_start = i;
    while i < s.len() && s[i].is_ascii_digit() {
        i += 1;
    }
    let int_digits = i - int_start;
    let mut frac_digits = 0;
    let mut is_float = false;
    if i < s.len() && s[i] == b'.' {
        let dot = i;
        i += 1;
        while i < s.len() && s[i].is_ascii_digit() {
            i += 1;
            frac_digits += 1;
        }
        if int_digits == 0 && frac_digits == 0 {
            i = dot;
        } else {
            is_float = true;
        }
    }
    if int_digits == 0 && frac_digits == 0 {
        return (Number::Int(0), Grok::None);
    }
    if i < s.len() && (s[i] == b'e' || s[i] == b'E') {
        let mut j = i + 1;
        if j < s.len() && (s[j] == b'+' || s[j] == b'-') {
            j += 1;
        }
        let exp_start = j;
        while j < s.len() && s[j].is_ascii_digit() {
            j += 1;
        }
        if j > exp_start {
            i = j;
            is_float = true;
        }
    }
    let grok = finish(s, i);
    // an integer of at most 18 digits fits an IV: read without parsing text
    // (what text.parse gives below)
    if !is_float && int_digits <= 18 {
        let v = s[int_start..int_start + int_digits].iter().fold(0i64, |v, d| v * 10 + (d - b'0') as i64);
        if v == 0 && neg {
            return (Number::Float(-0.0), grok);
        }
        return (Number::Int(if neg { -v } else { v }), grok);
    }
    let text = std::str::from_utf8(&s[start..i]).unwrap_or("0");
    if !is_float {
        // An integer that fits an IV stays an integer; a larger one is an NV.
        // "-0" is perl's negative zero NV.
        if let Ok(v) = text.parse::<i64>() {
            if v == 0 && neg {
                return (Number::Float(-0.0), grok);
            }
            return (Number::Int(v), grok);
        }
        if !neg {
            if let Ok(v) = text.trim_start_matches('+').parse::<u64>() {
                return (Number::UInt(v), grok);
            }
        }
    }
    (Number::Float(text.parse::<f64>().unwrap_or(0.0)), grok)
}

fn finish(s: &[u8], mut i: usize) -> Grok {
    while i < s.len() && is_space(s[i]) {
        i += 1;
    }
    if i == s.len() {
        Grok::Whole
    } else {
        Grok::Prefix
    }
}

fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

/// Perl's stringification of a float: `%.15g`, with `Inf`, `-Inf`, `NaN`.
pub fn format_nv(n: f64) -> String {
    if n.is_nan() {
        return "NaN".into();
    }
    if n.is_infinite() {
        return if n > 0.0 { "Inf".into() } else { "-Inf".into() };
    }
    if n == 0.0 {
        // perl prints -0.0 as "-0" on some builds and "0" on others; Linux
        // perl 5.38 prints "-0" for a computed negative zero but ExifTool
        // never prints one, so keep "0".
        return "0".into();
    }
    crate::perl::sprintf::format_g(n, 15, false, false)
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Undef => Ok(()),
            Value::Int(i) => write!(f, "{i}"),
            Value::UInt(u) => write!(f, "{u}"),
            Value::Num(n) => f.write_str(&format_nv(*n)),
            Value::Str(s) | Value::UStr(s) => f.write_str(&String::from_utf8_lossy(s)),
            // (the same text as to_bytes makes: ref_parts for both)
            _ => {
                let Some((class, kind, addr)) = self.ref_parts() else { return Ok(()) };
                if let Some(class) = class {
                    write!(f, "{class}=")?;
                }
                write!(f, "{kind}({addr:#x})")
            }
        }
    }
}

/// The string forms `to_bytes` makes without `fmt`: decimal integers,
/// references, the empty string. Each is a new string, as before: none is
/// shared, since a string's identity tells pos() whether a variable still
/// holds the value it was set on (`PosTag`). (A hash's reference text is
/// the exception, kept by the hash: nothing matches `/g` on one.)
mod text {
    use std::rc::Rc;

    pub fn empty() -> Rc<[u8]> {
        Rc::from(&b""[..])
    }

    /// The decimal digits of `u`, at the end of `buf`: where they start.
    fn digits(mut u: u64, buf: &mut [u8; 20]) -> usize {
        let mut i = buf.len();
        loop {
            i -= 1;
            buf[i] = b'0' + (u % 10) as u8;
            u /= 10;
            if u == 0 {
                return i;
            }
        }
    }

    pub fn uint(u: u64) -> Rc<[u8]> {
        let mut buf = [0u8; 20];
        let i = digits(u, &mut buf);
        Rc::from(&buf[i..])
    }

    pub fn int(i: i64) -> Rc<[u8]> {
        if i >= 0 {
            return uint(i as u64);
        }
        let mut buf = [0u8; 21];
        let mut d = [0u8; 20];
        let at = digits(i.unsigned_abs(), &mut d);
        let n = d.len() - at;
        buf[0] = b'-';
        buf[1..=n].copy_from_slice(&d[at..]);
        Rc::from(&buf[..=n])
    }

    /// `Class=KIND(0x...)`, as perl prints a reference (lowercase hex).
    pub fn reference(class: Option<&str>, kind: &str, addr: usize) -> Rc<[u8]> {
        let mut hex = [0u8; 16];
        let mut i = hex.len();
        let mut a = addr;
        loop {
            i -= 1;
            hex[i] = b"0123456789abcdef"[a & 15];
            a >>= 4;
            if a == 0 {
                break;
            }
        }
        let parts: [&[u8]; 6] = match class {
            Some(c) => [c.as_bytes(), b"=", kind.as_bytes(), b"(0x", &hex[i..], b")"],
            None => [b"", b"", kind.as_bytes(), b"(0x", &hex[i..], b")"],
        };
        // (made on the stack, then one allocation: the Rc)
        const N: usize = 128;
        let n: usize = parts.iter().map(|p| p.len()).sum();
        if n > N {
            return Rc::from(parts.concat());
        }
        let mut buf = [0u8; N];
        let mut at = 0;
        for p in parts {
            buf[at..at + p.len()].copy_from_slice(p);
            at += p.len();
        }
        Rc::from(&buf[..n])
    }
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Undef => f.write_str("undef"),
            Value::Int(i) => write!(f, "{i}"),
            Value::UInt(u) => write!(f, "{u}"),
            Value::Num(n) => write!(f, "{}", format_nv(*n)),
            Value::Str(s) | Value::UStr(s) => write!(f, "{:?}", String::from_utf8_lossy(s)),
            Value::ScalarRef(r) => write!(f, "\\{:?}", r.borrow()),
            Value::ArrayRef(r) => write!(f, "{:?}", r.borrow()),
            Value::HashRef(r) => write!(f, "{:?}", r.borrow()),
            Value::Code(_) => f.write_str("CODE"),
            Value::Handle(_) => f.write_str("GLOB"),
            Value::LvRef(r) => write!(f, "\\{:?}", r.get()),
        }
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Value {
        Value::str(s)
    }
}

impl From<String> for Value {
    fn from(s: String) -> Value {
        Value::bytes(s.into_bytes())
    }
}

impl From<i64> for Value {
    fn from(i: i64) -> Value {
        Value::Int(i)
    }
}

impl From<f64> for Value {
    fn from(n: f64) -> Value {
        Value::Num(n)
    }
}

/// A small insertion-ordered map, enough for Perl hashes without pulling a
/// crate in.
pub mod indexmap_lite {
    use super::Value;
    use std::hash::Hasher;
    use std::rc::Rc;

    /// An entry of a hash: its key and value, or a hole a removal left.
    type Slot = Option<(Rc<[u8]>, Value)>;

    /// The hash of a key in the index (FxHash of its bytes).
    #[inline]
    fn key_hash(k: &[u8]) -> u64 {
        let mut h = rustc_hash::FxHasher::default();
        h.write(k);
        h.finish()
    }

    /// The hash of the key in slot `i` (the index's entries are slot
    /// numbers: their hashes, when the table grows, come from the slots).
    #[inline]
    fn slot_hash(slots: &[Slot], i: usize) -> u64 {
        slots[i].as_ref().map_or(0, |(k, _)| key_hash(k))
    }

    /// The entries in insertion order. A removal leaves a hole (`None`) in
    /// `slots` instead of shifting the entries after it, which made each
    /// removal cost the length of the hash (and emptying one, the square of
    /// it); the holes are squeezed out once they are half the slots, so a
    /// removal costs O(1) amortized, the order of the others is kept, and
    /// the slots stay within twice the entries.
    ///
    /// A small hash (most of ExifTool's: a tag's information, a new value's,
    /// a group list) is searched through its slots, without an index: hashing
    /// the key and probing cost more than comparing a few keys. The index is
    /// made when the hash grows past `SMALL` keys, and kept from then on.
    #[derive(Default, Clone, Debug)]
    pub struct IndexMap {
        slots: Vec<Option<(Rc<[u8]>, Value)>>,
        /// The slot of each key, once `indexed` (empty before): slot numbers
        /// by their key's hash, the keys themselves in `slots` only.
        index: hashbrown::HashTable<usize>,
        indexed: bool,
        /// The holes in `slots`.
        holes: usize,
        /// The package this hash is blessed into (`bless`).
        pub blessed: Option<Rc<str>>,
        /// The keys that are character strings with a character above
        /// 0xFF (held in UTF-8; perl's UTF-8 keys): `keys` gives them back
        /// as character strings. None for almost every hash.
        utf8_keys: Option<Box<rustc_hash::FxHashSet<Rc<[u8]>>>>,
        /// The text of a reference to this hash, once made (`Value::to_bytes`).
        pub ref_text: RefText,
        /// Counts the changes to the entries (a key set, removed, or a value
        /// handed out to be changed): a result worked out from them holds
        /// while this is the same, for this hash (`version`).
        version: u64,
    }

    /// The most keys a hash holds without its index.
    const SMALL: usize = 8;

    /// The text of a reference to a hash (`Class=HASH(0x...)`), kept with the
    /// address and class it was made for: a hash used as a key (a tag's
    /// information in NEW_VALUE) is turned into it over and over. It holds
    /// only for that address and class, so a `bless` or a hash moved into
    /// another container makes it anew; a copy of the hash starts without it.
    #[derive(Default)]
    pub struct RefText(std::cell::RefCell<Option<RefTextEntry>>);

    /// (the address and class the text was made for, the text)
    type RefTextEntry = (usize, Option<Rc<str>>, Rc<[u8]>);

    impl Clone for RefText {
        fn clone(&self) -> Self {
            RefText::default()
        }
    }

    impl std::fmt::Debug for RefText {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("RefText")
        }
    }

    impl RefText {
        pub fn get(&self, addr: usize, class: &Option<Rc<str>>) -> Option<Rc<[u8]>> {
            match &*self.0.borrow() {
                Some((a, c, t)) if *a == addr && c == class => Some(t.clone()),
                _ => None,
            }
        }

        pub fn set(&self, addr: usize, class: Option<Rc<str>>, text: Rc<[u8]>) {
            *self.0.borrow_mut() = Some((addr, class, text));
        }
    }

    impl IndexMap {
        /// An empty hash with room for `n` keys (a dump's tables).
        pub fn with_capacity(n: usize) -> Self {
            let indexed = n > SMALL;
            let index = if indexed { hashbrown::HashTable::with_capacity(n) } else { hashbrown::HashTable::new() };
            IndexMap { slots: Vec::with_capacity(n), index, indexed, holes: 0, blessed: None, utf8_keys: None, ref_text: RefText::default(), version: 0 }
        }

        /// The count of changes to the entries (see the field).
        pub fn version(&self) -> u64 {
            self.version
        }

        /// The slot of key `k`.
        #[inline]
        fn find(&self, k: &[u8]) -> Option<usize> {
            if self.indexed {
                let slots = &self.slots;
                self.index.find(key_hash(k), |&i| matches!(&slots[i], Some((key, _)) if key[..] == *k)).copied()
            } else {
                // (the length and first byte compared inline: most keys differ
                // there, without a call to memcmp)
                let first = k.first().copied();
                self.slots.iter().position(|s| matches!(s, Some((key, _)) if key.len() == k.len() && key.first().copied() == first && key[..] == *k))
            }
        }

        /// Make the index of the slots (the hash grew past SMALL keys).
        fn build_index(&mut self) {
            self.indexed = true;
            let slots = &self.slots;
            self.index.clear();
            self.index.reserve(slots.len(), |&i| slot_hash(slots, i));
            for (j, s) in slots.iter().enumerate() {
                if let Some((key, _)) = s {
                    self.index.insert_unique(key_hash(key), j, |&i| slot_hash(slots, i));
                }
            }
        }

        /// Note that key `k` (the UTF-8 form) is a character string's.
        pub fn mark_utf8(&mut self, k: &[u8]) {
            self.version += 1;
            self.utf8_keys.get_or_insert_with(Default::default).insert(Rc::from(k));
        }

        /// A key as a value: a character string for a key noted so, bytes
        /// otherwise.
        pub fn key_value(&self, k: &Rc<[u8]>) -> Value {
            match &self.utf8_keys {
                Some(u) if u.contains(k) => Value::UStr(k.clone()),
                _ => Value::Str(k.clone()),
            }
        }

        pub fn get(&self, k: &[u8]) -> Option<&Value> {
            self.find(k).and_then(|i| self.slots[i].as_ref()).map(|(_, v)| v)
        }

        pub fn insert(&mut self, k: &[u8], v: Value) {
            self.version += 1;
            if let Some(i) = self.find(k) {
                if let Some((_, slot)) = &mut self.slots[i] {
                    *slot = v;
                }
            } else {
                let key: Rc<[u8]> = Rc::from(k);
                if self.indexed {
                    let slots = &self.slots;
                    self.index.insert_unique(key_hash(k), slots.len(), |&i| slot_hash(slots, i));
                }
                self.slots.push(Some((key, v)));
                if !self.indexed && self.len() > SMALL {
                    self.build_index();
                }
            }
        }

        pub fn get_mut(&mut self, k: &[u8]) -> Option<&mut Value> {
            self.version += 1;
            match self.find(k) {
                Some(i) => self.slots[i].as_mut().map(|(_, v)| v),
                None => None,
            }
        }

        pub fn values(&self) -> impl Iterator<Item = &Value> {
            self.slots.iter().flatten().map(|(_, v)| v)
        }

        /// The values, the hash left empty.
        pub fn take_values(&mut self) -> Vec<Value> {
            let values = std::mem::take(&mut self.slots).into_iter().flatten().map(|(_, v)| v).collect();
            self.clear();
            values
        }

        pub fn clear(&mut self) {
            self.version += 1;
            self.slots.clear();
            self.index.clear();
            self.indexed = false;
            self.holes = 0;
            self.utf8_keys = None;
        }

        pub fn contains(&self, k: &[u8]) -> bool {
            self.find(k).is_some()
        }

        pub fn remove(&mut self, k: &[u8]) -> Option<Value> {
            let i = self.find(k)?;
            self.version += 1;
            if self.indexed {
                if let Ok(e) = self.index.find_entry(key_hash(k), |&j| j == i) {
                    e.remove();
                }
            }
            let (_, v) = self.slots[i].take()?;
            self.holes += 1;
            // (holes at the end go at once: a hash used as a stack, or emptied
            // from its last key, never compacts)
            while let Some(None) = self.slots.last() {
                self.slots.pop();
                self.holes -= 1;
            }
            if self.holes > 8 && self.holes * 2 > self.slots.len() {
                self.compact();
            }
            Some(v)
        }

        /// Squeeze the holes out of `slots`, the order kept.
        fn compact(&mut self) {
            self.slots.retain(Option::is_some);
            self.holes = 0;
            // (the slots moved: the index made anew)
            if self.indexed {
                self.build_index();
            }
        }

        pub fn keys(&self) -> impl Iterator<Item = &Rc<[u8]>> {
            self.slots.iter().flatten().map(|(k, _)| k)
        }

        pub fn iter(&self) -> impl Iterator<Item = (&Rc<[u8]>, &Value)> {
            self.slots.iter().flatten().map(|(k, v)| (k, v))
        }

        pub fn len(&self) -> usize {
            self.slots.len() - self.holes
        }

        pub fn is_empty(&self) -> bool {
            self.len() == 0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_from_strings() {
        assert_eq!(Value::str("12 34").to_number(), Number::Int(12));
        assert_eq!(Value::str("  3.5e2xyz").to_number(), Number::Float(350.0));
        assert_eq!(Value::str("0x10").to_number(), Number::Int(0));
        assert_eq!(Value::str("abc").to_number(), Number::Int(0));
        assert_eq!(Value::str("-inf").to_f64(), f64::NEG_INFINITY);
        assert_eq!(Value::str(".5").to_number(), Number::Float(0.5));
        assert_eq!(Value::str("99999999999999999999").to_number(), Number::Float(1e20));
    }

    #[test]
    fn truth() {
        for s in ["", "0"] {
            assert!(!Value::str(s).truthy(), "{s:?}");
        }
        for s in ["0.0", "00", " 0", "0E0", "a"] {
            assert!(Value::str(s).truthy(), "{s:?}");
        }
        assert!(!Value::Num(0.0).truthy());
    }

    #[test]
    fn float_strings() {
        assert_eq!(Value::Num(0.1 + 0.2).to_string(), "0.3");
        assert_eq!(Value::Num(1e15).to_string(), "1e+15");
        assert_eq!(Value::Num(123456789012345.0).to_string(), "123456789012345");
        assert_eq!(Value::Num(0.0001).to_string(), "0.0001");
        assert_eq!(Value::Num(0.00001).to_string(), "1e-05");
        assert_eq!(Value::Num(5.0).to_string(), "5");
        assert_eq!(Value::Num(-2.5).to_string(), "-2.5");
    }
}
