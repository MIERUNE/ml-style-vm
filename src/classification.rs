//! Retain a branch index across changes to a categorical or stepped palette.
use crate::{
    Expression, Feature, PropertyRef, PropertyValue, Value,
    color::Color,
    compound::Evaluator,
    expr::{Cases, Expr, Node},
    property::PropertyRepr,
};
use alloc::{sync::Arc, vec::Vec};

#[derive(Clone, Debug, PartialEq)]
enum Input {
    Id,
    Property(Arc<str>),
}

impl Input {
    fn parse(expr: &Expr) -> Option<Self> {
        match &expr.node {
            Node::Compound { name: "id", .. } => Some(Self::Id),
            Node::Compound { evaluator: Evaluator::GetProperty(key), .. } => Some(Self::Property(key.clone())),
            _ => None,
        }
    }

    fn read<'a>(&self, feature: &'a Feature) -> PropertyRef<'a> {
        match self {
            Self::Id => feature.id.as_ref().map(PropertyRef::from),
            Self::Property(key) => feature.properties.get(key),
        }
        .unwrap_or(PropertyRef::Null)
    }
}

#[derive(PartialEq)]
enum Rule<'a> {
    Match(&'a Cases),
    Step(&'a [f64]),
}

/// A discrete color property split into a classifier and its palette.
///
/// Keep the indices returned by [Self::classify] for unchanged features while
/// [Self::same_classes] holds. The indices are local to this classification.
/// Equal colors in different branches retain distinct indices. The classifier
/// retains the compiled expression, sharing its label and threshold tables.
#[derive(Clone, Debug)]
pub struct ColorClassification {
    input: Input,
    expression: Arc<Expression>,
    colors: Vec<Color>,
}

impl PropertyValue {
    /// Extract a palette for a top-level `match` or numeric `step` with constant
    /// colors and a direct property or feature ID input. Returns `None` when
    /// normal evaluation is required, including for interpolated colors and
    /// `step` properties whose fallback for invalid input is not a color.
    pub fn color_classification(&self) -> Option<ColorClassification> {
        let PropertyRepr::Expr(expr) = &self.0 else { return None };
        let (input, outputs, fallback) = match &expr.expr.node {
            Node::Match { input, outputs, otherwise, .. } => (Input::parse(input)?, outputs, literal_color(otherwise)?),
            Node::Step { input, labels, outputs, .. } if labels.len() > 1 => {
                // The parser wraps untyped numbers in an assertion. An explicit
                // assertion with a fallback has different semantics.
                let input = match &input.node {
                    Node::Assertion { args, .. } if args.len() == 1 && input.ty == crate::Type::Number => &args[0],
                    _ => input.as_ref(),
                };
                (Input::parse(input)?, outputs, *expr.default.as_color()?)
            }
            _ => return None,
        };
        let mut colors = Vec::with_capacity(outputs.len() + 1);
        for output in outputs {
            colors.push(literal_color(output)?);
        }
        colors.push(fallback);
        Some(ColorClassification { input, expression: expr.clone(), colors })
    }
}

fn literal_color(expr: &Expr) -> Option<Color> {
    let Node::Literal(Value::Color(color)) = &expr.node else { return None };
    Some(**color)
}

impl ColorClassification {
    fn rule(&self) -> Rule<'_> {
        match &self.expression.expr.node {
            Node::Match { cases, .. } => Rule::Match(cases),
            Node::Step { labels, .. } => Rule::Step(labels),
            _ => unreachable!("only discrete colors have a classification"),
        }
    }

    /// Branch colors in declaration order. The last entry is the unmatched
    /// color for `match`, or the property default for invalid `step` inputs.
    pub fn palette(&self) -> &[Color] {
        &self.colors
    }

    /// Whether indices can be reused for the same inputs, independent of color.
    /// The mapping includes grouped match labels and the order of the branches.
    pub fn same_classes(&self, other: &Self) -> bool {
        self.input == other.input && self.rule() == other.rule() && self.colors.len() == other.colors.len()
    }

    /// Index into [Self::palette] for this feature. Missing or invalid inputs
    /// select the same fallback as normal property evaluation.
    pub fn classify(&self, feature: &Feature) -> usize {
        let input = self.input.read(feature);
        let fallback = self.colors.len() - 1;
        match self.rule() {
            Rule::Match(cases) => cases.find(input).unwrap_or(fallback),
            Rule::Step(labels) => match input {
                PropertyRef::Number(n) if !n.is_nan() => labels.partition_point(|&v| v <= n).saturating_sub(1),
                _ => fallback,
            },
        }
    }
}
