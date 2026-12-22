//! Constructors for public structs marked `#[non_exhaustive]`.

use ml_style_vm::value::{Formatted, FormattedSection, ProjectionDefinition, ResolvedImage};
use ml_style_vm::{Collator, FeatureParts, GeometryType, Properties, PropertyRef};

#[test]
fn feature_parts_builders_set_each_field() {
    let props = Properties::default();
    let parts = FeatureParts::new(&props);
    assert!(parts.geometry_type.is_none() && parts.id.is_none());
    let parts = parts.with_geometry_type(GeometryType::Point).with_id(PropertyRef::Number(7.));
    assert_eq!(parts.geometry_type, Some(GeometryType::Point));
    assert!(matches!(parts.id, Some(PropertyRef::Number(n)) if n == 7.));
    let parts = parts.with_geometry_type(None).with_id(None);
    assert!(parts.geometry_type.is_none() && parts.id.is_none());
}

#[test]
fn value_constructors_fill_public_fields() {
    let image = ResolvedImage::new("marker", true);
    assert_eq!((image.name.as_str(), image.available), ("marker", true));
    let projection = ProjectionDefinition::new("mercator", "globe", 0.25);
    assert_eq!((projection.from.as_str(), projection.to.as_str(), projection.transition), ("mercator", "globe", 0.25));
    let mut section = FormattedSection::default();
    section.text = "label".into();
    let formatted = Formatted::new(vec![section]);
    assert_eq!(formatted.sections.len(), 1);
    assert!(!formatted.is_empty());
    let collator = Collator::default();
    assert!(!collator.case_sensitive && !collator.diacritic_sensitive && collator.locale.is_none());
}
