//! Constructors for public structs marked `#[non_exhaustive]`.

use ml_style_vm::Collator;
use ml_style_vm::value::{Formatted, FormattedSection, ProjectionDefinition, ResolvedImage};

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
