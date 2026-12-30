//! Retain a branch index across changes to a categorical or stepped palette.
use crate::{
    Dependencies, EvalContext, Expression, Feature, GlobalState, PropertyRef, PropertyValue, Value,
    color::Color,
    compound::Evaluator,
    dependencies::InputAnalysis,
    expr::{Cases, Expr, Node, TreeContext},
    property::PropertyRepr,
};
use alloc::{sync::Arc, vec::Vec};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Input {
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

    pub(crate) fn numeric(expr: &Expr) -> Option<Self> {
        // An untyped input gets a number assertion. An explicit assertion
        // with a fallback has different semantics.
        match &expr.node {
            Node::Assertion { args, .. } if args.len() == 1 && expr.ty == crate::Type::Number => Self::parse(&args[0]),
            _ => Self::parse(expr),
        }
    }

    pub(crate) fn read<'a>(&self, feature: &'a Feature) -> PropertyRef<'a> {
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
    /// Extract a palette using the declared defaults, without runtime overrides.
    /// See [Self::color_classification_with_state] for theme changes.
    pub fn color_classification(&self) -> Option<ColorClassification> {
        self.classification(&EvalContext::default())
    }

    /// Resolve a top-level `match` or numeric `step` with a direct property or
    /// feature ID input. Each color must be literal or depend only on global
    /// state. Resolve a fresh palette after a state change, and check
    /// [ColorClassification::same_classes] before reusing feature indices.
    ///
    /// Missing and null overrides use the declared defaults. As in ordinary
    /// evaluation, a bound state snapshot takes precedence over overrides.
    /// Returns `None` for unsupported expressions or non-color fallbacks.
    pub fn color_classification_with_state(&self, state: &GlobalState) -> Option<ColorClassification> {
        self.classification(&EvalContext::default().with_global_state(state.clone()))
    }

    fn classification(&self, ctx: &EvalContext<'_>) -> Option<ColorClassification> {
        let PropertyRepr::Expr(expr) = &self.0 else { return None };
        expr.with_bound_state(ctx, |ctx| {
            let tree = TreeContext::new(ctx);
            let color = |output: &Expr| {
                if let Node::Literal(Value::Color(c)) = &output.node {
                    return Some(**c);
                }
                if InputAnalysis::collect(output).dependencies != Dependencies::GLOBAL_STATE {
                    return None;
                }
                expr.with_default(output.eval(&tree)).as_color().copied()
            };
            let (input, outputs, fallback) = match &expr.expr.node {
                Node::Match { input, outputs, otherwise, .. } => (Input::parse(input)?, outputs, color(otherwise)?),
                Node::Step { input, labels, outputs, .. } if labels.len() > 1 => {
                    (Input::numeric(input)?, outputs, *expr.default.as_color()?)
                }
                _ => return None,
            };
            let mut colors = Vec::with_capacity(outputs.len() + 1);
            for output in outputs {
                colors.push(color(output)?);
            }
            colors.push(fallback);
            Some(ColorClassification { input, expression: expr.clone(), colors })
        })
    }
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
