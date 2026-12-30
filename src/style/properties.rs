use super::{Layout, Paint, compatibility, programs::SharedDefaults};
use crate::PropertyValue;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::string::ToString;
use alloc::vec::Vec;
use core::{marker::PhantomData, ops::Index};

/// The form of a property's declaration before it was compiled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Declared {
    /// An explicit null in the source JSON. Evaluation uses the property's default.
    Null,
    /// An explicit literal or a legacy stop function.
    Value,
    /// A declaration written as an expression array.
    Expression,
}

/// Metadata for a generated layout or paint key.
/// Only keys generated from the bundled style reference implement this trait.
///
/// ```compile_fail
/// use ml_style_vm::style::Key;
/// #[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// struct Custom;
/// impl Key for Custom {
///     fn name(self) -> &'static str { "custom" }
///     fn from_name(_: &str) -> Option<Self> { Some(Self) }
/// }
/// ```
///
/// ```compile_fail
/// fn storage<K: ml_style_vm::style::Key>() { let _ = K::slots(0); }
/// ```
#[expect(private_bounds, reason = "Only generated keys may access property storage")]
pub trait Key: Storage + Copy + Eq + core::fmt::Debug + 'static {
    /// The exact spelling of this key in a style document.
    fn name(self) -> &'static str;
    /// Resolve the source JSON spelling to a generated key.
    fn from_name(name: &str) -> Option<Self>;
}

// Generated layout metadata. Keep the supertrait in this private module so
// consumers cannot supply incompatible slot indices or layer masks.
pub(crate) trait Storage: Sized {
    /// Storage slot shared by layers that support this key.
    fn slot(self) -> usize;
    /// Whether the reference enables substitution in literal strings.
    fn supports_tokens(self) -> bool;
    /// Bit set of the layer kinds declaring this property.
    fn types(self) -> u16;
    /// Map storage slots to the valid keys for one layer kind.
    fn slots(ty: usize) -> &'static [Option<Self>];
}

/// Look up a property by a typed key or by its JSON name.
pub trait PropertyName<'a, K> {
    /// Resolve this argument to a generated key or a property name.
    fn resolve(self) -> Result<K, &'a str>;
}

impl<'a, K: Key> PropertyName<'a, K> for K {
    fn resolve(self) -> Result<K, &'a str> {
        Ok(self)
    }
}

impl<'a, K> PropertyName<'a, K> for &'a str {
    fn resolve(self) -> Result<K, &'a str> {
        Err(self)
    }
}

impl<'a, K> PropertyName<'a, K> for &'a String {
    fn resolve(self) -> Result<K, &'a str> {
        Err(self.as_str())
    }
}

/// Compiled layout or paint values alongside their declaration forms.
/// Missing values use per-layer defaults.
#[derive(Debug)]
pub struct PropertyMap<K: Key> {
    /// Built-in layer kind used to interpret the slot indices.
    ty: Option<usize>,
    /// By slot ([`Storage::slot`]): the position in `written` of the value, or [`DEFAULT`].
    index: Box<[u8]>,
    /// The values the layer has of its own, with how it writes them.
    written: Vec<(PropertyValue, Option<Declared>)>,
    /// By slot: the defaults, shared by the layers of the type in one compilation.
    defaults: SharedDefaults,
    /// Custom reference properties without a generated slot.
    extra: Vec<(String, PropertyValue, Option<Declared>)>,
    key: PhantomData<K>,
}

/// An [`PropertyMap::index`] entry for a slot that takes the shared default.
const DEFAULT: u8 = u8::MAX;

impl<K: Key> PropertyMap<K> {
    pub(super) fn reserve(&mut self, count: usize) {
        self.written.reserve_exact(count.min(self.defaults.len()));
    }

    pub(super) fn uses_shared_default(&self, slot: usize) -> bool {
        self.index.is_empty() || self.index[slot] == DEFAULT
    }

    pub(super) fn new(ty: Option<usize>, defaults: SharedDefaults) -> Self {
        let slots = ty.map_or(0, |ty| K::slots(ty).len());
        assert!(slots < usize::from(DEFAULT));
        // A default-only map needs no per-layer slot table.
        let index = Box::default();
        PropertyMap { ty, index, written: Vec::new(), defaults, extra: Vec::new(), key: PhantomData }
    }

    pub(super) fn clone_map(&self) -> Self {
        PropertyMap {
            ty: self.ty,
            index: self.index.clone(),
            written: self.written.clone(),
            defaults: self.defaults.clone(),
            extra: self.extra.clone(),
            key: PhantomData,
        }
    }

    pub(super) fn insert(&mut self, name: &str, value: PropertyValue, how: Option<Declared>) {
        match K::from_name(name).filter(|k| self.has_slot(*k)) {
            Some(k) => self.write(k.slot(), value, how),
            None => self.extra.push((name.to_string(), value, how)),
        }
    }

    pub(super) fn write(&mut self, slot: usize, value: PropertyValue, how: Option<Declared>) {
        if self.index.is_empty() {
            self.index = vec![DEFAULT; K::slots(self.ty.expect("typed slot")).len()].into_boxed_slice();
        }
        match self.index[slot] {
            DEFAULT => {
                self.index[slot] = self.written.len() as u8;
                self.written.push((value, how));
            }
            i => self.written[usize::from(i)] = (value, how),
        }
    }

    pub(super) fn slot(&self, slot: usize) -> Option<(&PropertyValue, Option<Declared>)> {
        match self.index.get(slot).copied().unwrap_or(DEFAULT) {
            DEFAULT => self.defaults.get(slot)?.as_ref().map(|v| (v, None)),
            i => self.written.get(usize::from(i)).map(|(v, how)| (v, *how)),
        }
    }

    pub(super) fn has_slot(&self, key: K) -> bool {
        self.ty.is_some_and(|ty| key.types() >> ty & 1 != 0)
    }

    fn entry<'n>(&self, name: impl PropertyName<'n, K>) -> Option<(&PropertyValue, Option<Declared>)> {
        match name.resolve() {
            Ok(key) => self.by_key(key),
            Err(name) => self.by_name(name),
        }
    }

    fn by_key(&self, key: K) -> Option<(&PropertyValue, Option<Declared>)> {
        if !self.has_slot(key) {
            return None;
        }
        self.slot(key.slot())
    }

    fn by_name(&self, name: &str) -> Option<(&PropertyValue, Option<Declared>)> {
        match K::from_name(name).filter(|k| self.has_slot(*k)) {
            Some(key) => self.by_key(key),
            None => self.extra.iter().find(|e| e.0 == name).map(|e| (&e.1, e.2)),
        }
    }

    /// Look up a compiled value or its default. Unknown names return `None`.
    pub fn get<'n>(&self, name: impl PropertyName<'n, K>) -> Option<&PropertyValue> {
        self.entry(name).map(|e| e.0)
    }

    /// Report the declaration form, if the document supplied a value.
    pub fn declared<'n>(&self, name: impl PropertyName<'n, K>) -> Option<Declared> {
        self.entry(name).and_then(|e| e.1)
    }

    /// Check for an explicit non-null declaration, including an explicit default.
    pub fn is_set<'n>(&self, name: impl PropertyName<'n, K>) -> bool {
        matches!(self.declared(name), Some(Declared::Value | Declared::Expression))
    }

    /// Iterate over compiled property values in storage order.
    pub fn values(&self) -> impl Iterator<Item = &PropertyValue> {
        (0..self.index.len().max(self.defaults.len()))
            .filter_map(|i| self.slot(i))
            .map(|e| e.0)
            .chain(self.extra.iter().map(|e| &e.1))
    }

    // Include shared defaults and custom properties, just like values().
    pub(crate) fn named_values(&self) -> impl Iterator<Item = (&str, &PropertyValue)> {
        let keys = self.ty.map_or(&[][..], K::slots);
        let typed = keys.iter().enumerate().filter_map(|(i, k)| Some((k.as_ref()?.name(), self.slot(i)?.0)));
        typed.chain(self.extra.iter().map(|e| (e.0.as_str(), &e.1)))
    }

    /// Iterate over properties explicitly present in the layer.
    pub fn declarations(&self) -> impl Iterator<Item = (&str, Declared)> {
        let keys = self.ty.map_or(&[][..], K::slots);
        let typed = keys.iter().enumerate().filter_map(|(i, k)| Some((k.as_ref()?.name(), self.slot(i)?.1?)));
        typed.chain(self.extra.iter().filter_map(|e| Some((e.0.as_str(), e.2?))))
    }

    /// Check whether this label or icon property uses feature substitution for braces.
    /// Expression syntax and feature-dependent functions provide their own values.
    /// Unknown keys and properties other than `text-field` and `icon-image` return false.
    pub fn resolves_tokens<'n>(&self, name: impl PropertyName<'n, K>) -> bool {
        let entry = match name.resolve() {
            Ok(key) if key.supports_tokens() => self.by_key(key),
            Err(name) if K::from_name(name).is_some_and(|key| key.supports_tokens()) => self.by_name(name),
            _ => None,
        };
        entry.is_some_and(|(value, how)| how != Some(Declared::Expression) && value.is_feature_constant())
    }
}

impl PropertyMap<Paint> {
    /// Return the paint key to use when the requested declaration is absent.
    /// An omitted fill outline follows the fill, including its pattern. An
    /// explicit null counts as a declaration. This does not change [Self::get].
    pub fn fallback_key(&self, key: Paint) -> Option<Paint> {
        let (_, declaration) = self.by_key(key)?;
        compatibility::paint_fallback(key, declaration).filter(|&fallback| self.has_slot(fallback))
    }
}

impl PropertyMap<Layout> {
    /// Resolve `icon-overlap` or `text-overlap` with the legacy boolean fallback.
    /// A missing or null mode uses the corresponding `*-allow-overlap`.
    /// Returns `None` for unrelated keys and non-symbol layers.
    pub fn overlap_mode(&self, key: Layout, ctx: &crate::EvalContext) -> Option<&'static str> {
        let (value, declaration) = self.by_key(key)?;
        let rule = compatibility::overlap_rule(key, declaration)?;
        if !rule.use_legacy
            && let Some(mode) = value.evaluate(ctx).as_str()
            && let Some(&mode) = compatibility::OVERLAP_MODES.iter().find(|&&m| m == mode)
        {
            return Some(mode);
        }
        Some(rule.values[self.get(rule.allow)?.evaluate(ctx).is_truthy() as usize])
    }
}

impl<'n, K: Key, N: PropertyName<'n, K>> Index<N> for PropertyMap<K> {
    type Output = PropertyValue;

    fn index(&self, name: N) -> &PropertyValue {
        match name.resolve() {
            Ok(key) => self.by_key(key).unwrap_or_else(|| missing(key.name())).0,
            Err(name) => self.by_name(name).unwrap_or_else(|| missing(name)).0,
        }
    }
}

#[cold]
#[inline(never)]
fn missing(name: &str) -> ! {
    panic!("no property {name:?} in the layer type")
}

#[cfg(feature = "archive")]
mod wire_schema {
    use super::*;
    use crate::archive::{Reader, Result, Wire, Writer};
    variants!(Declared {
        0 => Null,
        1 => Value,
        2 => Expression,
    });

    impl<K: Key> PropertyMap<K> {
        pub(crate) fn valid(&self, ty: Option<usize>) -> bool {
            let len = ty.map_or(0, |t| K::slots(t).len());
            self.ty == ty
                && self.defaults.len() == len
                && (self.index.is_empty() || self.index.len() == len)
                && self.index.iter().all(|&x| x == DEFAULT || (x as usize) < self.written.len())
        }
    }
    impl<K: Key> Wire for PropertyMap<K> {
        fn put(&self, w: &mut Writer) -> Result<()> {
            w.put(&self.ty)?;
            w.put(&self.index)?;
            w.put(&self.written)?;
            w.put(&self.defaults)?;
            w.put(&self.extra)
        }
        fn get(r: &mut Reader<'_>) -> Result<Self> {
            Ok(Self {
                ty: r.get()?,
                index: r.get()?,
                written: r.get()?,
                defaults: r.get()?,
                extra: r.get()?,
                key: PhantomData,
            })
        }
    }
}
