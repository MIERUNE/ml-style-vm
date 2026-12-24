//! Records are emitted in dependency order. A reference is a typed, zero-based
//! index into earlier records. Never serialize pointers or a live cache.
use super::*;
use crate::{Expr, compiler::Program, expr::InterpolateNode, hash::IndexMap};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::hash::{BuildHasher, Hash};

pub(crate) trait Wire: Sized {
    // Only leaves that never call Reader::get or resolve references may opt in.
    const SCALAR: bool = false;
    fn put(&self, w: &mut Writer) -> Result<()>;
    fn get(r: &mut Reader<'_>) -> Result<Self>;
}

// The binary format uses declaration order as the tag ID.
macro_rules! tags {
    ($($tag:ident),+ $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq)]
        pub(super) enum Tag { $($tag),+ }
        const TAGS: &[Tag] = &[$(Tag::$tag),+];
    };
}
tags! {
    Expression,
    Program,
    Defaults,
    Interpolation,
    Binding,
    Array,
    Object,
    Tape,
    Style,
    FilterPlan,
    PropertyKeys,
}
use Tag::{
    Array as ARRAY, Binding as BINDING, Defaults as DEFAULTS, Expression as EXPRESSION, Interpolation as INTERPOLATION,
    Object as OBJECT, Program as PROGRAM,
};
const DEPTH: usize = 192;
// Bound cumulative expanded tree size of any single shared archive record
// (Array, Object, Binding, Expression, etc.) so compact DAGs cannot expand
// exponentially on subsequent tree walks (`to_json`, `evaluate`, etc.).
const MAX_WEIGHT: usize = 262_144;
// Retain each allocation so its address cannot be reused while building the archive.
// IDs are assigned in traversal order. Addresses and map iteration order never escape.
type Ids<T> = crate::hash::HashMap<usize, (Arc<T>, u32)>;
#[derive(Default)]
pub(crate) struct Writer {
    data: Vec<u8>,
    pub(super) records: Vec<(Tag, u32)>,
    pub(super) payload: Vec<u8>,
    // Reuse one scratch buffer per nesting level. Children finish first.
    spare: Vec<Vec<u8>>,
    pub(super) strings: IndexMap<String, u32>,
    counts: [u32; TAGS.len()],
    tapes: crate::hash::HashMap<u64, (core::ops::Range<usize>, u32)>,
    bindings: Ids<Expr>,
    arrays: Ids<[crate::Value]>,
    objects: Ids<crate::Object>,
    programs: Ids<Program>,
    expressions: Ids<Expression>,
    curves: Ids<InterpolateNode>,
    defaults: Ids<[Option<PropertyValue>]>,
}
impl Writer {
    pub(crate) fn put<T: Wire>(&mut self, v: &T) -> Result<()> {
        v.put(self)
    }
    pub(super) fn intern<T: Wire>(&mut self, tag: Tag, v: &T) -> Result<u32> {
        self.record(tag, |w| w.put(v))
    }
    fn record(&mut self, tag: Tag, save: impl FnOnce(&mut Writer) -> Result<()>) -> Result<u32> {
        let outer = core::mem::replace(&mut self.data, self.spare.pop().unwrap_or_default());
        let result = save(self);
        let mut data = core::mem::replace(&mut self.data, outer);
        result?;
        // Only tapes are interchangeable by content. The identity of other
        // shared objects is observable through Arc::ptr_eq.
        let id = if tag == Tag::Tape {
            let key = self.tapes.hasher().hash_one(&data);
            match self.tapes.get(&key) {
                Some((range, id)) if self.payload[range.clone()] == data => *id,
                _ => {
                    let start = self.payload.len();
                    let id = self.append(tag, &data)?;
                    self.tapes.insert(key, (start..self.payload.len(), id));
                    id
                }
            }
        } else {
            self.append(tag, &data)?
        };
        data.clear();
        self.spare.push(data);
        Ok(id)
    }
    fn append(&mut self, tag: Tag, data: &[u8]) -> Result<u32> {
        let count = &mut self.counts[tag as usize];
        let id = *count;
        *count = count.checked_add(1).ok_or(Limit)?;
        let len = u32::try_from(data.len()).map_err(|_| Limit)?;
        self.payload.extend_from_slice(data);
        self.records.push((tag, len));
        Ok(id)
    }
    pub(crate) fn tape(&mut self, tape: &crate::compiler::Tape) -> Result<()> {
        let id = self.intern(Tag::Tape, tape)?;
        self.put(&id)
    }
    pub(crate) fn put_str(&mut self, s: &str) -> Result<()> {
        let id = self.string(s)?;
        self.put(&id)
    }
    fn string(&mut self, s: &str) -> Result<u32> {
        if let Some(i) = self.strings.get(s) {
            return Ok(*i);
        }
        let id = u32::try_from(self.strings.len()).map_err(|_| Limit)?;
        self.strings.insert(s.to_owned(), id);
        Ok(id)
    }
}
#[derive(Default)]
pub(super) struct Tables {
    pub strings: Vec<Arc<str>>,
    pub expressions: Vec<Arc<Expression>>,
    pub programs: Vec<Arc<Program>>,
    pub defaults: Vec<Arc<[Option<PropertyValue>]>>,
    pub curves: Vec<Arc<InterpolateNode>>,
    pub bindings: Vec<Arc<Expr>>,
    arrays: Vec<Arc<[crate::Value]>>,
    objects: Vec<Arc<crate::Object>>,
    tapes: Vec<crate::compiler::Tape>,
    heights: [Vec<usize>; Tag::Style as usize],
    weights: [Vec<usize>; Tag::Style as usize],
}
pub(crate) struct Reader<'a> {
    bytes: &'a [u8],
    tables: &'a Tables,
    budget: &'a mut usize,
    depth: usize,
    height: usize,
    weight: usize,
    max_weight: usize,
}
impl<'a> Reader<'a> {
    pub(super) fn new(bytes: &'a [u8], tables: &'a Tables, budget: &'a mut usize) -> Self {
        Self::with_weight_limit(bytes, tables, budget, usize::MAX)
    }
    fn with_weight_limit(bytes: &'a [u8], tables: &'a Tables, budget: &'a mut usize, max_weight: usize) -> Self {
        Self { bytes, tables, budget, depth: 0, height: 0, weight: 1, max_weight }
    }
    pub(super) fn end(self) -> Result<(usize, usize)> {
        if self.bytes.is_empty() { Ok((self.height, self.weight)) } else { Err(Corrupt) }
    }
    fn add_weight(&mut self, amount: usize) -> Result<()> {
        self.weight = self.weight.saturating_add(amount);
        if self.weight > self.max_weight {
            return Err(Limit);
        }
        Ok(())
    }
    pub(crate) fn get<T: Wire>(&mut self) -> Result<T> {
        if T::SCALAR {
            self.height = self.height.max(self.depth + 1);
            if self.height > DEPTH {
                return Err(Limit);
            }
            return T::get(self);
        }
        self.depth += 1;
        self.height = self.height.max(self.depth);
        if self.height > DEPTH {
            return Err(Limit);
        }
        self.add_weight(1)?;
        let result = T::get(self);
        self.depth -= 1;
        result
    }
    pub(crate) fn tape(&mut self) -> Result<crate::compiler::Tape> {
        let id = self.index(Tag::Tape)?;
        self.tables.tapes.get(id).cloned().ok_or(Corrupt)
    }
    fn index(&mut self, tag: Tag) -> Result<usize> {
        let i = self.get::<u32>()? as usize;
        let h = *self.tables.heights[tag as usize].get(i).ok_or(Corrupt)?;
        let w = self.tables.weights[tag as usize][i];
        self.height = self.height.max(self.depth + h);
        if self.height > DEPTH {
            return Err(Limit);
        }
        self.add_weight(w)?;
        Ok(i)
    }
    pub(crate) fn claim(&mut self, n: usize) -> Result<()> {
        *self.budget = self.budget.checked_sub(n).ok_or(Limit)?;
        Ok(())
    }
    pub(crate) fn count<T>(&mut self) -> Result<usize> {
        let n = self.get::<u32>()? as usize;
        if n > self.bytes.len() {
            return Err(Corrupt);
        }
        self.claim(n.checked_mul(core::mem::size_of::<T>().max(1)).ok_or(Limit)?)?;
        Ok(n)
    }
}
impl Tables {
    pub(super) fn read(&mut self, tag: Tag, data: &[u8], budget: &mut usize) -> Result<()> {
        let mut r = Reader::with_weight_limit(data, self, budget, MAX_WEIGHT);
        macro_rules! read {
            ($field:ident,$t:ty) => {{
                r.claim(core::mem::size_of::<$t>() + 32)?;
                let v = r.get::<$t>()?;
                let metrics = r.end()?;
                self.$field.push(v.into());
                metrics
            }};
        }
        let (height, weight) = match tag {
            EXPRESSION => read!(expressions, Expression),
            Tag::Tape => read!(tapes, crate::compiler::Tape),
            PROGRAM => read!(programs, Program),
            DEFAULTS => read!(defaults, Vec<Option<PropertyValue>>),
            INTERPOLATION => read!(curves, InterpolateNode),
            BINDING => read!(bindings, Expr),
            ARRAY => read!(arrays, Vec<crate::Value>),
            OBJECT => read!(objects, crate::Object),
            _ => return Err(Corrupt),
        };
        self.heights[tag as usize].push(height);
        self.weights[tag as usize].push(weight);
        Ok(())
    }
}
impl Archive {
    /// Encode the archive in the built-in binary format. The format is
    /// versioned together with the record schema and the crate release.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let mut w = Writer::default();
        w.data.reserve(
            self.payload.len() + self.records.len() * 3 + self.strings.iter().map(|s| s.len() + 2).sum::<usize>() + 64,
        );
        w.data.extend_from_slice(b"MSEA");
        w.put(&self.version)?;
        w.put(&self.schema)?;
        w.put(&self.release.len())?;
        w.data.extend_from_slice(self.release.as_bytes());
        w.put(&self.checksum)?;
        w.put(&self.strings.len())?;
        for s in &self.strings {
            w.put(&s.len())?;
            w.data.extend_from_slice(s.as_bytes());
        }
        w.put(&self.records.len())?;
        for &(tag, len) in &self.records {
            w.put(&(tag as u8))?;
            w.put(&len)?;
        }
        w.data.extend_from_slice(&self.payload);
        Ok(w.data)
    }

    /// Decode a trusted binary cache. Call [`Self::restore`] to verify
    /// the checksum and validate the programs before use.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let mut budget = LIMIT;
        let tables = Tables::default();
        let mut r = Reader::new(bytes.strip_prefix(b"MSEA").ok_or(Corrupt)?, &tables, &mut budget);
        let version = r.get::<u16>()?;
        if version != ARCHIVE_VERSION {
            return Err(ArchiveError::Version);
        }
        let schema = r.get::<u64>()?;
        if schema != SCHEMA {
            return Err(ArchiveError::Version);
        }
        let release = r.text()?;
        if release != RELEASE {
            return Err(ArchiveError::Version);
        }
        let checksum = r.get()?;
        let count = r.count::<String>()?;
        let mut strings = Vec::with_capacity(count.min(4096));
        for _ in 0..count {
            strings.push(r.text()?);
        }
        let count = r.count::<(Tag, u32)>()?;
        let mut records = Vec::with_capacity(count.min(4096));
        let mut total = 0usize;
        for _ in 0..count {
            let tag = *TAGS.get(r.get::<u8>()? as usize).ok_or(Corrupt)?;
            let len = r.get::<u32>()?;
            total = total.checked_add(len as usize).ok_or(Limit)?;
            records.push((tag, len));
        }
        if total != r.bytes.len() {
            return Err(Corrupt);
        }
        r.claim(total)?;
        Ok(Self { version, schema, release, checksum, strings, records, payload: r.bytes.to_vec() })
    }
}
impl Reader<'_> {
    fn text(&mut self) -> Result<String> {
        let len = self.count::<u8>()?;
        let (s, rest) = self.bytes.split_at_checked(len).ok_or(Corrupt)?;
        self.bytes = rest;
        Ok(core::str::from_utf8(s).map_err(|_| Corrupt)?.to_owned())
    }
}

// Unsigned LEB128 with exactly one encoding per value. In the last
// possible group for u64, only the low bit can still fit.
#[inline]
fn put_leb128(mut n: u64, out: &mut Vec<u8>) {
    while n >= 128 {
        out.push((n as u8) | 128);
        n >>= 7;
    }
    out.push(n as u8);
}

#[inline]
fn get_leb128<T: TryFrom<u64>>(bytes: &mut &[u8], bits: u32) -> Result<T> {
    let mut n = 0u64;
    for shift in (0..bits).step_by(7) {
        let (&b, rest) = bytes.split_first().ok_or(Corrupt)?;
        *bytes = rest;
        if (shift == 63 && b > 1) || (shift > 0 && b == 0) {
            return Err(Corrupt);
        }
        n |= u64::from(b & 127) << shift;
        if b < 128 {
            return T::try_from(n).map_err(|_| Corrupt);
        }
    }
    Err(Corrupt)
}

macro_rules! scalar {
    ($t:ty) => {
        impl Wire for $t {
            const SCALAR: bool = true;
            fn put(&self, w: &mut Writer) -> Result<()> {
                put_leb128(u64::from(*self), &mut w.data);
                Ok(())
            }
            fn get(r: &mut Reader<'_>) -> Result<Self> {
                get_leb128(&mut r.bytes, Self::BITS)
            }
        }
    };
}
scalar!(u16);
scalar!(u32);
scalar!(u64);
impl Wire for u8 {
    const SCALAR: bool = true;
    fn put(&self, w: &mut Writer) -> Result<()> {
        w.data.push(*self);
        Ok(())
    }
    fn get(r: &mut Reader<'_>) -> Result<Self> {
        let (&b, rest) = r.bytes.split_first().ok_or(Corrupt)?;
        r.bytes = rest;
        Ok(b)
    }
}
impl Wire for bool {
    fn put(&self, w: &mut Writer) -> Result<()> {
        w.put(&u8::from(*self))
    }
    fn get(r: &mut Reader<'_>) -> Result<Self> {
        match r.get::<u8>()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Corrupt),
        }
    }
}
impl Wire for f64 {
    const SCALAR: bool = true;
    fn put(&self, w: &mut Writer) -> Result<()> {
        w.data.extend(self.to_le_bytes());
        Ok(())
    }
    fn get(r: &mut Reader<'_>) -> Result<Self> {
        let (v, rest) = r.bytes.split_first_chunk().ok_or(Corrupt)?;
        r.bytes = rest;
        Ok(Self::from_le_bytes(*v))
    }
}
impl Wire for usize {
    fn put(&self, w: &mut Writer) -> Result<()> {
        w.put(&u32::try_from(*self).map_err(|_| Limit)?)
    }
    fn get(r: &mut Reader<'_>) -> Result<Self> {
        Ok(r.get::<u32>()? as usize)
    }
}
impl Wire for PropertyKeys {
    fn put(&self, w: &mut Writer) -> Result<()> {
        match self {
            Self::All => w.put(&0u8),
            Self::Known(keys) => {
                w.put(&1u8)?;
                w.put(&keys.len())?;
                for key in keys {
                    w.put(key)?;
                }
                Ok(())
            }
        }
    }

    fn get(r: &mut Reader<'_>) -> Result<Self> {
        match r.get::<u8>()? {
            0 => Ok(Self::All),
            1 => {
                let n = r.count::<String>()?;
                let mut keys = alloc::collections::BTreeSet::new();
                for _ in 0..n {
                    let key = r.get::<String>()?;
                    // IDs follow first use across the archive. Only the names are sorted.
                    if keys.last().is_some_and(|last| last >= &key) {
                        return Err(Corrupt);
                    }
                    keys.insert(key);
                }
                Ok(Self::Known(keys))
            }
            _ => Err(Corrupt),
        }
    }
}

impl Wire for Arc<str> {
    fn put(&self, w: &mut Writer) -> Result<()> {
        w.put_str(self)
    }
    fn get(r: &mut Reader<'_>) -> Result<Self> {
        let i = r.get::<usize>()?;
        r.tables.strings.get(i).cloned().ok_or(Corrupt)
    }
}
macro_rules! owned_string {
    ($t:ty) => {
        impl Wire for $t {
            fn put(&self, w: &mut Writer) -> Result<()> {
                w.put_str(self)
            }
            fn get(r: &mut Reader<'_>) -> Result<Self> {
                let s = r.get::<Arc<str>>()?;
                r.claim(s.len())?;
                Ok(s.as_ref().into())
            }
        }
    };
}
owned_string!(String);
owned_string!(Box<str>);
macro_rules! shared {
    ($t:ty,$tag:ident,$field:ident,$save:expr) => {
        impl Wire for Arc<$t> {
            fn put(&self, w: &mut Writer) -> Result<()> {
                let ptr = Arc::as_ptr(self).cast::<()>() as usize;
                if let Some((_, id)) = w.$field.get(&ptr) {
                    let id = *id;
                    return w.put(&id);
                }
                let i = w.record($tag, |w| $save(w, self.as_ref()))?;
                w.$field.insert(ptr, (self.clone(), i));
                w.put(&i)
            }
            fn get(r: &mut Reader<'_>) -> Result<Self> {
                let i = r.index($tag)?;
                Ok(r.tables.$field[i].clone())
            }
        }
    };
}
impl Wire for Arc<Expression> {
    fn put(&self, w: &mut Writer) -> Result<()> {
        let id = w.expression(self)?;
        w.put(&id)
    }
    fn get(r: &mut Reader<'_>) -> Result<Self> {
        let i = r.index(EXPRESSION)?;
        Ok(r.tables.expressions[i].clone())
    }
}
shared!(Program, PROGRAM, programs, Writer::put);
shared!(InterpolateNode, INTERPOLATION, curves, Writer::put);
shared!([Option<PropertyValue>], DEFAULTS, defaults, sequence);
shared!(Expr, BINDING, bindings, Writer::put);
// Value::strict_eq observes array and object identity, including between
// constants stored in the VM and the equivalent literal in the tree.
shared!([crate::Value], ARRAY, arrays, sequence);
shared!(crate::Object, OBJECT, objects, Writer::put);
impl<T: Wire> Wire for Option<T> {
    fn put(&self, w: &mut Writer) -> Result<()> {
        w.put(&self.is_some())?;
        if let Some(v) = self {
            w.put(v)?
        }
        Ok(())
    }
    fn get(r: &mut Reader<'_>) -> Result<Self> {
        if r.get()? { Ok(Some(r.get()?)) } else { Ok(None) }
    }
}
impl<T: Wire> Wire for Box<T> {
    fn put(&self, w: &mut Writer) -> Result<()> {
        w.put(self.as_ref())
    }
    fn get(r: &mut Reader<'_>) -> Result<Self> {
        r.claim(size_of::<T>())?;
        Ok(Box::new(r.get()?))
    }
}
impl<T: Wire + Copy + Default, const N: usize> Wire for [T; N] {
    fn put(&self, w: &mut Writer) -> Result<()> {
        for el in self {
            w.put(el)?
        }
        Ok(())
    }
    fn get(r: &mut Reader<'_>) -> Result<Self> {
        let mut a = [T::default(); N];
        for v in &mut a {
            *v = r.get()?
        }
        Ok(a)
    }
}
fn sequence<T: Wire>(w: &mut Writer, s: &[T]) -> Result<()> {
    w.put(&s.len())?;
    for v in s {
        w.put(v)?
    }
    Ok(())
}
impl<T: Wire> Wire for Vec<T> {
    fn put(&self, w: &mut Writer) -> Result<()> {
        sequence(w, self)
    }
    fn get(r: &mut Reader<'_>) -> Result<Self> {
        let n = r.count::<T>()?;
        let mut v = Vec::with_capacity(n.min(4096));
        for _ in 0..n {
            v.push(r.get()?)
        }
        Ok(v)
    }
}
impl<T: Wire> Wire for Box<[T]> {
    fn put(&self, w: &mut Writer) -> Result<()> {
        sequence(w, self)
    }
    fn get(r: &mut Reader<'_>) -> Result<Self> {
        Ok(r.get::<Vec<T>>()?.into())
    }
}
macro_rules! tuple {
    ($($t:ident:$i:tt),*) => {
        impl<$($t: Wire),*> Wire for ($($t,)*) {
            fn put(&self, w: &mut Writer) -> Result<()> {
                $(w.put(&self.$i)?;)*
                Ok(())
            }
            fn get(r: &mut Reader<'_>) -> Result<Self> {
                Ok(($(r.get::<$t>()?,)*))
            }
        }
    };
}
tuple!(A:0,B:1);
tuple!(A:0,B:1,C:2);
impl<T: Wire> Wire for core::ops::Range<T> {
    fn put(&self, w: &mut Writer) -> Result<()> {
        w.put(&self.start)?;
        w.put(&self.end)
    }
    fn get(r: &mut Reader<'_>) -> Result<Self> {
        Ok(r.get()?..r.get()?)
    }
}
impl Wire for &'static str {
    fn put(&self, w: &mut Writer) -> Result<()> {
        w.put_str(self)
    }
    fn get(r: &mut Reader<'_>) -> Result<Self> {
        match r.get::<Arc<str>>()?.as_ref() {
            "number" => Ok("number"),
            "string" => Ok("string"),
            "boolean" => Ok("boolean"),
            "object" => Ok("object"),
            _ => Err(Corrupt),
        }
    }
}
macro_rules! owned {
    ($($t:ty),*) => {$(
        impl Wire for Arc<$t> {
            fn put(&self, w: &mut Writer) -> Result<()> {
                w.put(self.as_ref())
            }
            fn get(r: &mut Reader<'_>) -> Result<Self> {
                r.claim(size_of::<$t>())?;
                Ok(Arc::new(r.get()?))
            }
        }
    )*};
}
owned!(
    crate::color::Color,
    [f64; 4],
    crate::value::Formatted,
    crate::value::ResolvedImage,
    crate::value::ProjectionDefinition,
    crate::intl::Collator,
    crate::function::LegacyFunction,
    crate::geometry::Within,
    crate::compiler::label::Label
);
macro_rules! slice {
    ($($t:ty),*) => {$(
        impl Wire for Arc<[$t]> {
            fn put(&self, w: &mut Writer) -> Result<()> {
                sequence(w, self)
            }
            fn get(r: &mut Reader<'_>) -> Result<Self> {
                Ok(r.get::<Vec<$t>>()?.into())
            }
        }
    )*};
}
slice!(f64, crate::color::Color, (f64, u32), crate::source::ClusterProperty);
macro_rules! read_map {
    () => {
        fn get(r: &mut Reader<'_>) -> Result<Self> {
            let n = r.count::<(K, V)>()?;
            let mut map = Self::default();
            for _ in 0..n {
                if map.insert(r.get()?, r.get()?).is_some() {
                    return Err(Corrupt);
                }
            }
            Ok(map)
        }
    };
}
impl<K: Wire + Hash + Ord, V: Wire> Wire for crate::hash::HashMap<K, V> {
    fn put(&self, w: &mut Writer) -> Result<()> {
        let mut entries: Vec<_> = self.iter().collect();
        entries.sort_unstable_by(|a, b| a.0.cmp(b.0));
        w.put(&entries.len())?;
        for (k, v) in entries {
            w.put(k)?;
            w.put(v)?
        }
        Ok(())
    }
    read_map!();
}
macro_rules! ordered {
    ($t:ty) => {
        impl<K: Wire + Hash + Ord, V: Wire> Wire for $t {
            fn put(&self, w: &mut Writer) -> Result<()> {
                w.put(&self.len())?;
                for (k, v) in self {
                    w.put(k)?;
                    w.put(v)?
                }
                Ok(())
            }
            read_map!();
        }
    };
}
ordered!(IndexMap<K,V>);
ordered!(BTreeMap<K,V>);
// Preserve object keys literally. Reparsing JSON would reinterpret reserved
// keys under arbitrary_precision and impose a second nesting limit.
type Json = serde_json::Value;
type JsonMap = serde_json::Map<String, Json>;

fn put_map(map: &JsonMap, w: &mut Writer, remaining: usize) -> Result<()> {
    w.put(&map.len())?;
    for (key, value) in map {
        w.put(key)?;
        put_json(value, w, remaining)?;
    }
    Ok(())
}

fn put_json(value: &Json, w: &mut Writer, remaining: usize) -> Result<()> {
    use alloc::string::ToString;
    match value {
        Json::Null => w.put(&0u8),
        Json::Bool(b) => w.put(&(1 + u8::from(*b))),
        Json::Number(n) => {
            w.put(&3u8)?;
            let text = n.to_string();
            w.put(&text.len())?;
            w.data.extend_from_slice(text.as_bytes());
            Ok(())
        }
        Json::String(s) => {
            w.put(&4u8)?;
            w.put(s)
        }
        Json::Array(items) => {
            let next = remaining.checked_sub(1).ok_or(Limit)?;
            w.put(&5u8)?;
            w.put(&items.len())?;
            for item in items {
                put_json(item, w, next)?;
            }
            Ok(())
        }
        Json::Object(map) => {
            w.put(&6u8)?;
            put_map(map, w, remaining.checked_sub(1).ok_or(Limit)?)
        }
    }
}

impl Wire for JsonMap {
    fn put(&self, w: &mut Writer) -> Result<()> {
        put_map(self, w, crate::MAX_JSON_DEPTH - 1)
    }

    fn get(r: &mut Reader<'_>) -> Result<Self> {
        let n = r.count::<(String, Json)>()?;
        let mut map = Self::new();
        for _ in 0..n {
            if map.insert(r.get()?, r.get()?).is_some() {
                return Err(Corrupt);
            }
        }
        Ok(map)
    }
}

impl Wire for Json {
    fn put(&self, w: &mut Writer) -> Result<()> {
        put_json(self, w, crate::MAX_JSON_DEPTH)
    }

    fn get(r: &mut Reader<'_>) -> Result<Self> {
        Ok(match r.get::<u8>()? {
            0 => Self::Null,
            1 => Self::Bool(false),
            2 => Self::Bool(true),
            3 => Self::Number(r.text()?.parse().map_err(|_| Corrupt)?),
            4 => Self::String(r.get()?),
            5 => Self::Array(<Vec<Json> as Wire>::get(r)?),
            6 => Self::Object(<JsonMap as Wire>::get(r)?),
            _ => return Err(Corrupt),
        })
    }
}

impl Writer {
    pub(super) fn expression(&mut self, e: &Arc<Expression>) -> Result<u32> {
        let ptr = Arc::as_ptr(e) as usize;
        if let Some((_, id)) = self.expressions.get(&ptr) {
            return Ok(*id);
        }
        let id = self.intern(EXPRESSION, e.as_ref())?;
        self.expressions.insert(ptr, (e.clone(), id));
        Ok(id)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn decode<T: Wire>(bytes: &[u8]) -> Result<T> {
        let tables = Tables::default();
        let mut limit = LIMIT;
        let mut r = Reader::new(bytes, &tables, &mut limit);
        let value = r.get()?;
        r.end()?;
        Ok(value)
    }
    #[test]
    fn scalar_reads_preserve_the_depth_limit_and_record_height() {
        let tables = Tables::default();
        let mut budget = LIMIT;
        let mut r = Reader::new(&[1, 2], &tables, &mut budget);
        r.depth = DEPTH - 1;
        assert_eq!(r.get::<u32>(), Ok(1));
        assert_eq!(r.depth, DEPTH - 1);
        assert_eq!(r.height, DEPTH);
        r.depth = DEPTH;
        assert_eq!(r.get::<u8>(), Err(Limit));
        assert_eq!(r.bytes, &[2]);
    }
    #[test]
    fn source_json_limits_nesting_when_writing() {
        let mut value = Json::from(-0.0);
        for _ in 0..crate::MAX_JSON_DEPTH {
            value = Json::Array(vec![value]);
        }
        let mut w = Writer::default();
        w.put(&value).unwrap();
        assert_eq!(decode::<Json>(&w.data).unwrap(), value);
        assert_eq!(Writer::default().put(&Json::Array(vec![value])), Err(Limit));
    }

    #[test]
    fn strict_scalars() {
        for bytes in [&[128][..], &[129, 0], &[255; 11], &[255, 255, 255, 255, 255, 255, 255, 255, 255, 2]] {
            assert_eq!(decode::<u64>(bytes), Err(Corrupt));
        }
        assert_eq!(decode::<bool>(&[2]), Err(Corrupt));
        assert_eq!(decode::<u16>(&[128, 128, 4]), Err(Corrupt));
        assert_eq!(decode::<u32>(&[255, 255, 255, 255, 16]), Err(Corrupt));
        assert_eq!(decode::<u64>(&[255, 255, 255, 255, 255, 255, 255, 255, 255, 1]), Ok(u64::MAX));
        for n in [-0.0, f64::from_bits(0x7ff8_0000_0000_1234)] {
            let mut w = Writer::default();
            w.put(&n).unwrap();
            assert_eq!(decode::<f64>(&w.data).unwrap().to_bits(), n.to_bits());
        }
    }

    fn finish_writer(writer: Writer) -> Archive {
        ArchiveBuilder { writer, has_style: false }.finish()
    }

    #[test]
    fn rejects_exponential_array_and_object_dags_within_height_limit() {
        // Depth 8 binary Array DAG (256 leaves) fits well within MAX_WEIGHT.
        let mut small = crate::Value::Array(Arc::from([crate::Value::Null]));
        for _ in 0..8 {
            small = crate::Value::Array(Arc::from([small.clone(), small]));
        }
        let mut w = Writer::default();
        w.intern(ARRAY, &vec![small]).unwrap();
        let bytes = finish_writer(w).to_bytes().unwrap();
        Archive::from_bytes(&bytes).unwrap().restore().unwrap();

        // Depth 24 binary Array DAG (16M leaves) fits in ~200 B and height < 192,
        // but must be rejected by MAX_WEIGHT instead of expanding exponentially.
        let mut arr = crate::Value::Array(Arc::from([crate::Value::Null]));
        for _ in 0..24 {
            arr = crate::Value::Array(Arc::from([arr.clone(), arr]));
        }
        let mut w = Writer::default();
        w.intern(ARRAY, &vec![arr]).unwrap();
        let bytes = finish_writer(w).to_bytes().unwrap();
        assert!(bytes.len() < 1024);
        assert_eq!(Archive::from_bytes(&bytes).unwrap().restore().err(), Some(Limit));

        // Depth 24 binary Object DAG must also be rejected by MAX_WEIGHT.
        let mut obj = crate::Value::Object(Arc::new(crate::Object::default()));
        for _ in 0..24 {
            let mut next = crate::Object::default();
            next.insert("a".into(), obj.clone());
            next.insert("b".into(), obj);
            obj = crate::Value::Object(Arc::new(next));
        }
        let mut w = Writer::default();
        let mut root = crate::Object::default();
        root.insert("root".into(), obj);
        w.intern(OBJECT, &root).unwrap();
        let bytes = finish_writer(w).to_bytes().unwrap();
        assert!(bytes.len() < 1024);
        assert_eq!(Archive::from_bytes(&bytes).unwrap().restore().err(), Some(Limit));
    }

    #[test]
    fn rejects_exponential_binding_dag_within_height_limit() {
        let seed = crate::compile_expression(
            &serde_json::json!(["+", ["number", ["get", "x"], 1], ["number", ["get", "x"], 1]]),
            &serde_json::json!({"type": "number"}),
            None,
        )
        .unwrap();
        let crate::Node::Compound { name, evaluation, evaluator, .. } = &seed.expr.node else { unreachable!() };
        let mut node = Arc::new(Expr { ty: crate::Type::Number, node: crate::Node::Literal(crate::Value::Number(1.)) });
        for _ in 0..20 {
            let var = Expr {
                ty: crate::Type::Number,
                node: crate::Node::Var { bound: node.clone(), name: "v".into(), key: String::new() },
            };
            node = Arc::new(Expr {
                ty: crate::Type::Number,
                node: crate::Node::Compound {
                    name,
                    evaluation: *evaluation,
                    evaluator: evaluator.clone(),
                    args: Box::new([var.clone(), var]),
                },
            });
        }
        let mut w = Writer::default();
        w.intern(BINDING, node.as_ref()).unwrap();
        let bytes = finish_writer(w).to_bytes().unwrap();
        assert!(bytes.len() < 2048);
        assert_eq!(Archive::from_bytes(&bytes).unwrap().restore().err(), Some(Limit));
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

    fn check_roundtrip<T>(value: T, max_len: usize, bits: u32)
    where
        T: Copy + Eq + core::fmt::Debug + TryFrom<u64>,
        u64: From<T>,
    {
        let mut buf = Vec::with_capacity(max_len + 1);
        put_leb128(u64::from(value), &mut buf);
        let encoded_len = buf.len();
        assert!((1..=max_len).contains(&encoded_len));

        let mut slice = buf.as_slice();
        assert_eq!(get_leb128::<T>(&mut slice, bits), Ok(value));
        assert!(slice.is_empty());

        // Self-delimiting: an arbitrary trailing byte is left untouched.
        let trailer: u8 = kani::any();
        buf.push(trailer);
        let mut slice = buf.as_slice();
        assert_eq!(get_leb128::<T>(&mut slice, bits), Ok(value));
        assert_eq!(slice, &[trailer]);
    }

    fn check_canonical<T, const N: usize>(bits: u32, max_len: usize)
    where
        T: Copy + TryFrom<u64>,
        u64: From<T>,
    {
        let buf: [u8; N] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= N);
        let input = &buf[..len];
        let mut rest = input;
        if let Ok(value) = get_leb128::<T>(&mut rest, bits) {
            let consumed = &input[..input.len() - rest.len()];
            let mut reencoded = Vec::with_capacity(max_len);
            put_leb128(u64::from(value), &mut reencoded);
            assert_eq!(reencoded.as_slice(), consumed);
        }
    }

    #[kani::proof]
    #[kani::unwind(12)]
    fn leb128_roundtrip() {
        check_roundtrip::<u16>(kani::any(), 3, u16::BITS);
        check_roundtrip::<u32>(kani::any(), 5, u32::BITS);
        check_roundtrip::<u64>(kani::any(), 10, u64::BITS);
    }

    #[kani::proof]
    #[kani::unwind(12)]
    fn leb128_canonical() {
        check_canonical::<u16, 4>(u16::BITS, 3);
        check_canonical::<u32, 6>(u32::BITS, 5);
        check_canonical::<u64, 11>(u64::BITS, 10);
    }
}
