//! Binary snapshots of compiled styles, expressions and filter plans.
//!
//! Enable the experimental `archive` feature to cache a compiled [`Style`] or [`Expression`] across runs. Store the bytes returned by [`Archive::to_bytes`]. To load them, call [`Archive::from_bytes`] and pass the archive by value to [`Style::from_archive`] or [`Expression::from_archive`].
//!
//! **Only load trusted archives.** CRC32 detects accidental corruption. Limit the input size before decoding. Restoration has a separate 64 MiB accounting budget, a nesting limit of 192 decoder frames, and a per-record expanded-weight limit of 262,144 nodes.
//!
//! ```
//! use ml_style_vm::{archive::Archive, style::Style};
//! let doc = Style::parse_lenient(serde_json::json!({"version":8,"sources":{},"layers":[]}));
//! let data = doc.to_archive()?.to_bytes()?;
//! let archive = Archive::from_bytes(&data)?;
//! let restored = Style::from_archive(archive)?;
//! assert!(restored.layers().is_empty());
//! # Ok::<(),Box<dyn core::error::Error>>(())
//! ```
//!
//! # Cache compatibility
//!
//! Combine [`format_key`] with a digest of the input and compilation options. The key covers the archive version, internal schema, math backend (standard library or `libm`) and crate release. For bit-exact results, keep caches local to the same target and toolchain.
//!
//! The binary format may change between patch releases. Keep the original JSON and recompile it if decoding or restoration fails.
//!
//! # Filter plans and property keys
//!
//! Use [`ArchiveBuilder`] to store filter plans and [`PropertyKeys`] alongside a style. Pass the result of [`PropertyKeys::for_layers`] to [`ArchiveBuilder::property_keys`] for the layers you select.
//!
//! Filter plans store their input expressions. After restoration, the first scan for a zoom interval builds its specialized program.
//!
//! Store the returned IDs and versioned renderer metadata in your own wrapper. Validate the metadata separately and resolve the IDs against the vectors returned by [`Archive::restore`].
//!
//! Restoration allocates new objects. Identical VM instruction sequences share one archive record and one immutable allocation after restoration. Each program has its own input slots, lookup tables and initially empty runtime caches.
use crate::{Expression, PropertyValue, analysis::PropertyKeys, plan::FilterPlan, style::Style};
use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;
use alloc::{collections::BTreeMap, sync::Arc};
mod codec;
mod schema;
pub(crate) use codec::{Reader, Wire, Writer};
use schema::SCHEMA;

/// Record schema revision. Bump on changes to the interpretation of any field.
pub const ARCHIVE_VERSION: u16 = 27;
const RELEASE: &str = env!("CARGO_PKG_VERSION");

/// Opaque cache key component for the archive version, schema, math and locale backends, and crate release.
/// Include a digest of the input and compilation options separately. A matching
/// key does not validate the bytes. Only load archives from trusted sources.
pub fn format_key() -> String {
    format!("{ARCHIVE_VERSION}-{SCHEMA:016x}-{RELEASE}")
}
const LIMIT: usize = 64 * 1024 * 1024;

/// Reason for rejecting an archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ArchiveError {
    /// Incompatible archive schema or crate release.
    Version,
    /// Damaged payload, invalid reference or malformed section.
    Corrupt,
    /// The archive exceeds a size, depth or allocation limit.
    Limit,
    /// A style has already been added.
    Duplicate,
    /// The program uses a testing backend or unsupported representation.
    Unsupported,
}
impl core::fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Version => "incompatible style archive version",
            Self::Corrupt => "invalid style archive",
            Self::Limit => "style archive exceeds limits",
            Self::Duplicate => "duplicate style archive section",
            Self::Unsupported => "unsupported style program",
        })
    }
}
impl core::error::Error for ArchiveError {}
pub(crate) use ArchiveError::{Corrupt, Limit};
pub(crate) type Result<T> = core::result::Result<T, ArchiveError>;

// Fixed numeric tags are independent of Rust enum layout. Fields are positional.
macro_rules! record {
    ($name:ident { $($field:ident),* $(,)? } $(skip { $($skip:ident),* })?) => {
        impl $crate::archive::Wire for $name {
            fn put(&self, w: &mut $crate::archive::Writer) -> $crate::archive::Result<()> {
                $(w.put(&self.$field)?;)*
                Ok(())
            }
            fn get(r: &mut $crate::archive::Reader<'_>) -> $crate::archive::Result<Self> {
                Ok(Self {
                    $($field: r.get()?,)*
                    $($($skip: Default::default(),)*)?
                })
            }
        }
    };
}

macro_rules! variants {
    ($name:ident { $($tag:literal => $variant:ident $(($($arg:ident),*))? $({$($field:ident),*})?),* $(,)? }) => {
        impl $crate::archive::Wire for $name {
            fn put(&self, w: &mut $crate::archive::Writer) -> $crate::archive::Result<()> {
                match self {
                    $(Self::$variant $(($($arg),*))? $({$($field),*})? => {
                        w.put(&($tag as u8))?;
                        $($(w.put($arg)?;)*)?
                        $($(w.put($field)?;)*)?
                    }),*
                }
                Ok(())
            }
            fn get(r: &mut $crate::archive::Reader<'_>) -> $crate::archive::Result<Self> {
                Ok(match r.get::<u8>()? {
                    $($tag => Self::$variant
                        $(($(variants!(@field r $arg)),*))?
                        $({$($field: r.get()?),*})?,)*
                    _ => return Err($crate::archive::ArchiveError::Corrupt),
                })
            }
        }
    };
    (@field $r:ident $arg:ident) => { $r.get()? };
}

macro_rules! wrapper {
    ($name:ident) => {
        impl $crate::archive::Wire for $name {
            fn put(&self, w: &mut $crate::archive::Writer) -> $crate::archive::Result<()> {
                w.put(&self.0)
            }
            fn get(r: &mut $crate::archive::Reader<'_>) -> $crate::archive::Result<Self> {
                Ok(Self(r.get()?))
            }
        }
    };
}

use codec::{Tables, Tag};

/// Opaque compiled data. Decode first, then call [`Archive::restore`]
/// to resolve references and check programs before evaluating them.
pub struct Archive {
    version: u16,
    schema: u64,
    checksum: u32,
    release: String,
    strings: Vec<String>,
    // Store lengths instead of cumulative ends to keep small varints small.
    records: Vec<(Tag, u32)>,
    payload: Vec<u8>,
}

/// Assemble one archive with shared tables. Returned IDs index the corresponding
/// vector in [`Restored`]. Store IDs in your own versioned wrapper around [`Archive`].
#[derive(Default)]
pub struct ArchiveBuilder {
    writer: Writer,
    has_style: bool,
}

/// Checked objects in archive ID order. Keep the original order when resolving IDs.
#[derive(Default)]
#[non_exhaustive]
pub struct Restored {
    /// Compiled style, when included.
    pub style: Option<Style>,
    /// Property analyses in registration order, indexed by [`ArchiveBuilder::property_keys`].
    pub property_keys: Vec<PropertyKeys>,
    /// Explicit expressions and expressions referenced from the style or plans.
    pub expressions: Vec<Arc<Expression>>,
    /// Filter plans.
    pub filter_plans: Vec<FilterPlan>,
}

impl ArchiveBuilder {
    /// Include the compiled style once.
    pub fn style(&mut self, style: &Style) -> Result<()> {
        if self.has_style {
            return Err(ArchiveError::Duplicate);
        }
        self.writer.intern(Tag::Style, style)?;
        self.has_style = true;
        Ok(())
    }
    /// Store an existing analysis and return its index in [`Restored::property_keys`].
    /// The caller chooses which layers to analyze and keeps the mapping from groups to IDs.
    ///
    /// ```
    /// use ml_style_vm::{analysis::PropertyKeys, archive::ArchiveBuilder, style::Style};
    /// let doc = Style::parse_lenient(serde_json::json!({"layers":[
    ///     {"id":"roads","type":"line","filter":["has","class"]}
    /// ]}));
    /// let mut builder = ArchiveBuilder::default();
    /// builder.style(&doc)?;
    /// let id = builder.property_keys(&PropertyKeys::for_layers(doc.layers()))?;
    /// let restored = builder.finish().restore()?;
    /// assert!(restored.property_keys[id as usize].contains("class"));
    /// # Ok::<(), ml_style_vm::archive::ArchiveError>(())
    /// ```
    pub fn property_keys(&mut self, keys: &PropertyKeys) -> Result<u32> {
        self.writer.intern(Tag::PropertyKeys, keys)
    }
    /// Register an expression, preserving identity across plans and layers.
    pub fn expression(&mut self, e: &Arc<Expression>) -> Result<u32> {
        self.writer.expression(e)
    }
    /// Register a filter plan and return its ID.
    pub fn filter_plan(&mut self, p: &FilterPlan) -> Result<u32> {
        self.writer.intern(Tag::FilterPlan, p)
    }
    /// Finish building the serializable value.
    pub fn finish(self) -> Archive {
        let mut a = Archive {
            schema: SCHEMA,
            checksum: 0,
            version: ARCHIVE_VERSION,
            release: RELEASE.to_owned(),
            strings: self.writer.strings.into_keys().collect(),
            records: self.writer.records,
            payload: self.writer.payload,
        };
        a.checksum = a.checksum();
        a
    }
}

impl Archive {
    // Hash lengths and tags too, so changing a record boundary is detectable.
    fn checksum(&self) -> u32 {
        let mut h = crc32fast::Hasher::new();
        h.update(&(self.strings.len() as u64).to_le_bytes());
        for s in &self.strings {
            h.update(&(s.len() as u64).to_le_bytes());
            h.update(s.as_bytes());
        }
        h.update(&(self.records.len() as u64).to_le_bytes());
        for (tag, len) in &self.records {
            h.update(&[*tag as u8]);
            h.update(&len.to_le_bytes());
        }
        h.update(&self.payload);
        h.finalize()
    }
    /// Resolve records in dependency order. Forward references are invalid.
    pub fn restore(self) -> Result<Restored> {
        if self.schema != SCHEMA || self.version != ARCHIVE_VERSION || self.release != RELEASE {
            return Err(ArchiveError::Version);
        }
        if self.checksum != self.checksum() {
            return Err(Corrupt);
        }
        let mut budget = LIMIT;
        let mut tables = Tables::default();
        let mut out = Restored::default();
        for s in self.strings {
            budget = budget.checked_sub(s.len() + 48).ok_or(Limit)?;
            tables.strings.push(s.into());
        }
        let mut remaining = self.payload.as_slice();
        for (tag, len) in self.records {
            let (data, tail) = remaining.split_at_checked(len as usize).ok_or(Corrupt)?;
            remaining = tail;
            let mut r = Reader::new(data, &tables, &mut budget);
            r.claim(data.len() + 32)?;
            macro_rules! push {
                ($field:ident,$t:ty) => {{
                    r.claim(size_of::<$t>())?;
                    out.$field.push(r.get::<$t>()?);
                }};
            }
            match tag {
                Tag::Style => {
                    let doc = r.get::<Style>()?;
                    if out.style.is_some() || !doc.valid() {
                        return Err(Corrupt);
                    }
                    out.style = Some(doc)
                }
                Tag::FilterPlan => push!(filter_plans, FilterPlan),
                Tag::PropertyKeys => push!(property_keys, PropertyKeys),
                _ => {
                    tables.read(tag, data, &mut budget)?;
                    continue;
                }
            }
            r.end()?;
        }
        if !remaining.is_empty() {
            return Err(Corrupt);
        }
        out.expressions = tables.expressions;
        Ok(out)
    }
}

impl Style {
    /// Snapshot compiled layers, sources, resources and global state.
    pub fn to_archive(&self) -> Result<Archive> {
        let mut b = ArchiveBuilder::default();
        b.style(self)?;
        Ok(b.finish())
    }
    /// Restore the document in a checked archive.
    pub fn from_archive(a: Archive) -> Result<Self> {
        a.restore()?.style.ok_or(Corrupt)
    }
}
impl Expression {
    /// Snapshot one compiled expression, including its fallback tree.
    pub fn to_archive(&self) -> Result<Archive> {
        let mut b = ArchiveBuilder::default();
        b.writer.intern(Tag::Expression, self)?;
        Ok(b.finish())
    }
    /// Restore a standalone expression snapshot.
    pub fn from_archive(a: Archive) -> Result<Self> {
        let mut out = a.restore()?;
        if out.expressions.len() != 1 || out.style.is_some() {
            return Err(Corrupt);
        }
        Ok(Arc::unwrap_or_clone(out.expressions.pop().ok_or(Corrupt)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Archive {
        crate::compile_expression(
            &serde_json::json!(["+", ["number", ["get", "x"]], 1]),
            &serde_json::json!({"type":"number"}),
            None,
        )
        .unwrap()
        .to_archive()
        .unwrap()
    }

    #[test]
    fn format_key_matches_archive_metadata() {
        let archive = Archive::from_bytes(&sample().to_bytes().unwrap()).unwrap();
        assert_eq!(format_key(), format!("{}-{:016x}-{}", archive.version, archive.schema, archive.release));
    }

    #[test]
    fn incompatible_collation_backend() {
        let mut archive = sample();
        archive.schema =
            schema::for_backend(cfg!(feature = "std"), !cfg!(feature = "intl-collator"), cfg!(feature = "intl-number"));
        assert!(matches!(archive.restore(), Err(ArchiveError::Version)));
    }

    #[test]
    fn incompatible_number_backend() {
        let mut archive = sample();
        archive.schema =
            schema::for_backend(cfg!(feature = "std"), cfg!(feature = "intl-collator"), !cfg!(feature = "intl-number"));
        assert!(matches!(Archive::from_bytes(&archive.to_bytes().unwrap()), Err(ArchiveError::Version)));
        assert!(matches!(archive.restore(), Err(ArchiveError::Version)));
    }

    #[test]
    fn incompatible_math_backend() {
        let mut archive = sample();
        archive.schema =
            schema::for_backend(!cfg!(feature = "std"), cfg!(feature = "intl-collator"), cfg!(feature = "intl-number"));
        let bytes = archive.to_bytes().unwrap();
        assert!(matches!(Archive::from_bytes(&bytes), Err(ArchiveError::Version)));
        assert!(matches!(archive.restore(), Err(ArchiveError::Version)));
    }

    #[test]
    fn incompatible_version() {
        let mut archive = sample();
        archive.version ^= 1;
        assert!(matches!(archive.restore(), Err(ArchiveError::Version)));
    }

    #[test]
    fn property_keys_share_strings_with_document() {
        let doc = Style::parse_lenient(serde_json::json!({"layers":[
            {"id":"a","type":"line","filter":["==",["get","class"],"road"]}
        ]}));
        let mut builder = ArchiveBuilder::default();
        builder.style(&doc).unwrap();
        let keys = PropertyKeys::for_layers(doc.layers());
        assert_eq!(keys, PropertyKeys::Known(["class".into()].into()));
        builder.property_keys(&keys).unwrap();
        builder.property_keys(&keys).unwrap();
        let archive = builder.finish();
        assert_eq!(archive.strings.iter().filter(|s| *s == "class").count(), 1);
    }

    #[test]
    fn identical_tapes_keep_independent_input_layouts() {
        let mut builder = ArchiveBuilder::default();
        for key in ["a", "b"] {
            let expr = crate::compile_expression(
                &serde_json::json!(["+", ["number", ["get", key]], 1]),
                &serde_json::json!({"type":"number"}),
                None,
            )
            .unwrap();
            builder.expression(&Arc::new(expr)).unwrap();
        }
        let mut a = builder.finish();
        assert_eq!(a.records.iter().filter(|r| r.0 == Tag::Tape).count(), 1);
        let out = Archive::from_bytes(&a.to_bytes().unwrap()).unwrap().restore().unwrap();
        assert_eq!(out.expressions.len(), 2);
        assert_ne!(out.expressions[0].property_keys(), out.expressions[1].property_keys());
        let mut start = 0;
        let i = a.records.iter().position(|r| r.0 == Tag::Tape).unwrap();
        for (_, len) in &a.records[..i] {
            start += *len as usize;
        }
        a.payload.drain(start..start + a.records.remove(i).1 as usize);
        a.checksum = a.checksum();
        assert!(matches!(a.restore(), Err(Corrupt)));
    }
    #[test]
    fn check_references_independently_of_checksum() {
        let mut a = sample();
        let mut start = 0;
        for (i, &(tag, len)) in a.records.iter().enumerate() {
            if tag == Tag::Program {
                a.payload.drain(start..start + len as usize);
                a.records.remove(i);
                break;
            }
            start += len as usize;
        }
        a.checksum = a.checksum();
        assert!(matches!(a.restore(), Err(Corrupt)));
        let mut a = sample();
        a.strings.clear();
        a.checksum = a.checksum();
        assert!(matches!(a.restore(), Err(Corrupt)));
    }
    #[test]
    fn invalid_record_boundaries() {
        for len in [0, 1, u32::MAX] {
            let mut a = sample();
            a.records[0].1 = len;
            a.checksum = a.checksum();
            assert!(matches!(a.restore(), Err(Corrupt)));
        }
        let mut a = sample();
        a.payload.push(0);
        a.checksum = a.checksum();
        assert!(matches!(a.restore(), Err(Corrupt)));
    }
    #[test]
    fn property_keys_reject_invalid_references_and_noncanonical_sets() {
        let mut builder = ArchiveBuilder::default();
        builder.property_keys(&PropertyKeys::Known(["a".into(), "b".into()].into())).unwrap();
        let valid = builder.finish();
        assert_eq!(valid.strings, ["a", "b"]);
        assert_eq!(valid.payload, [1, 2, 0, 1]);
        for ids in [[0, 2], [1, 0], [0, 0]] {
            let mut a = ArchiveBuilder::default().finish();
            a.strings = valid.strings.clone();
            a.records = valid.records.clone();
            a.payload = valid.payload.clone();
            a.payload[2..].copy_from_slice(&ids);
            a.checksum = a.checksum();
            assert!(matches!(a.restore(), Err(Corrupt)));
        }
    }

    #[test]
    fn reject_corruption() {
        let mut a = sample();
        a.payload[0] ^= 1;
        assert!(matches!(a.restore(), Err(Corrupt)));
        let mut a = sample();
        a.schema ^= 1;
        assert!(matches!(a.restore(), Err(ArchiveError::Version)));
    }
    #[cfg(not(target_arch = "wasm32"))]
    proptest::proptest! {
        #[test]
        fn mutated_records_do_not_panic(
            index in 0usize..256,
            offset in 0usize..1024,
            byte in proptest::prelude::any::<u8>(),
            truncate in proptest::prelude::any::<bool>(),
        ) {
            let mut a = sample();
            let n = a.records.len();
            let record = index % n;
            let start: usize = a.records[..record].iter().map(|(_, len)| *len as usize).sum();
            let i = offset % a.records[record].1 as usize;
            if truncate {
                a.records[record].1 = i as u32;
            } else {
                a.payload[start+i] = byte;
            }
            // Exercise the decoder beyond the integrity check.
            a.checksum = a.checksum();
            let _ = a.restore();
        }
    }
}
