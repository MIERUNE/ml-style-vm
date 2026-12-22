use super::*;
use alloc::vec::Vec;

impl Lowering<'_> {
    pub(super) fn curve(&mut self, e: &Expr, k: ResultKind) -> Option<NodeId> {
        Some(match &e.node {
            Node::Step { input, labels, outputs, .. } if labels.len() >= 2 && labels.len() <= 32 => {
                let x = self.lower(input, Number)?;
                let mut r = self.lower_conditional(outputs.last()?, k)?;
                for j in (1..labels.len()).rev() {
                    r = self.arena.branch(
                        self.arena.cmp(CmpOp::Lt, x, self.arena.lit(labels[j])),
                        self.lower_conditional(&outputs[j - 1], k)?,
                        r,
                    );
                }
                self.arena.guard(self.arena.cmp(CmpOp::Eq, x, x), r)
            }
            Node::Interpolate(n) if k == Choice && e.ty == Type::Color => self.color_match(n, self.zoom?)?,
            Node::Interpolate(n)
                if k == Number && (2..=32).contains(&n.labels.len()) && n.labels.windows(2).all(|w| w[0] < w[1]) =>
            {
                let (input, labels, outputs) = (&n.input, &n.labels, &n.outputs);
                // At an interior stop the original evaluator still evaluates
                // both endpoints, even if the factor is zero.
                if let Some(z) = self.zoom
                    && z != 0.
                    && unwrapped(input)?.compound_name() == Some("zoom")
                {
                    if z <= labels[0] {
                        return self.lower(&outputs[0], Number);
                    }
                    if z >= *labels.last()? {
                        return self.lower(outputs.last()?, Number);
                    }
                    let i = labels.partition_point(|&stop| stop <= z).checked_sub(1)?;
                    return self.interval(&outputs[i..=i + 1], self.arena.lit(n.factor(z, i)));
                }
                let base = match n.interpolation {
                    Interpolation::Linear => 1.,
                    Interpolation::Exponential(base) if base.is_finite() && base > 0. => base,
                    _ => return None,
                };
                let x = self.lower(input, Number)?;
                let mut v = outputs.iter().map(|e| self.lower_conditional(e, Number)).collect::<Option<Vec<_>>>()?;
                let shared = cse::extract(self.arena, &mut v);
                let mut r = *v.last()?;
                for j in (1..labels.len()).rev() {
                    let a = v[j - 1];
                    let progress = self.arena.bin(Bin::Sub, x, self.arena.lit(labels[j - 1]));
                    let t = if let Some(denominators) = &n.exponential_denominators {
                        let scaled = self.arena.bin(
                            Bin::Sub,
                            self.arena.bin(Bin::Pow, self.arena.lit(base), progress),
                            self.arena.lit(1.),
                        );
                        self.arena.bin(Bin::Div, scaled, self.arena.lit(denominators[j - 1]))
                    } else {
                        self.arena.bin(Bin::Div, progress, self.arena.lit(labels[j] - labels[j - 1]))
                    };
                    let y = self.arena.push(Op::Lerp { from: a, factor: t, to: v[j] });
                    r = self.arena.branch(self.arena.cmp(CmpOp::Lt, x, self.arena.lit(labels[j])), y, r);
                }
                let r = self.arena.branch(self.arena.cmp(CmpOp::Le, x, self.arena.lit(labels[0])), v[0], r);
                let r = cse::bind(self.arena, shared, r);
                self.arena.guard(self.arena.cmp(CmpOp::Eq, x, x), r)
            }
            _ => return None,
        })
    }
    pub(in crate::compiler) fn interval(&mut self, outputs: &[Expr], factor: NodeId) -> Option<NodeId> {
        let mut ends = [self.lower(&outputs[0], Number)?, self.lower(&outputs[1], Number)?];
        let shared = cse::extract(self.arena, &mut ends);
        let [from, to] = ends;
        Some(cse::bind(self.arena, shared, self.arena.push(Op::Lerp { from, factor, to })))
    }
}
