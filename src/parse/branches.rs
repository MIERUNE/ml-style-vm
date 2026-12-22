//! Infer a shared result type and preserve source-order diagnostics for match labels.

use super::{Annotation, J, ParseCtx};
use crate::expr::{Cases, Expr, Node};
use crate::types::{Type, check_subtype, is_subtype};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

impl ParseCtx<'_> {
    pub(super) fn parse_case(&self, args: &[J]) -> Option<Expr> {
        if args.len() < 4 || !args.len().is_multiple_of(2) {
            return self.fail("'case' requires one or more condition/output pairs followed by a fallback value.", &[]);
        }
        let mut out = self.output_type();
        let mut branches = Vec::with_capacity((args.len() - 2) / 2);
        let mut i = 1;
        while i < args.len() - 1 {
            let test = self.parse_at(&args[i], i, Some(Type::Boolean))?;
            let result = self.parse_at(&args[i + 1], i + 1, out.clone())?;
            out.get_or_insert_with(|| result.ty.clone());
            branches.push((test, result));
            i += 2;
        }
        let otherwise = self.parse_at(&args[args.len() - 1], args.len() - 1, out.clone())?;
        Some(Expr { ty: out?, node: Node::Case { branches, otherwise: Box::new(otherwise) } })
    }

    pub(super) fn parse_coalesce(&self, args: &[J]) -> Option<Expr> {
        if args.len() < 2 {
            return self.fail("Expected at least one argument.", &[]);
        }
        let expected = self.expected.as_ref();
        let mut out = self.output_type();
        let mut parsed = Vec::with_capacity(args.len() - 1);
        for (i, a) in args.iter().enumerate().skip(1) {
            let p = self.child(i, out.clone()).parse_expression(a, Some(Annotation::Omit))?;
            out.get_or_insert_with(|| p.ty.clone());
            parsed.push(p);
        }
        let out = out?;
        let needs_annotation = expected.is_some_and(|e| parsed.iter().any(|a| !is_subtype(e, &a.ty)));
        Some(Expr { ty: if needs_annotation { Type::Value } else { out }, node: Node::Coalesce(parsed) })
    }

    pub(super) fn parse_match(&self, args: &[J]) -> Option<Expr> {
        if args.len() < 5 {
            return self.fail(format!("Expected at least 4 arguments, but found only {}.", args.len() - 1), &[]);
        }
        let (arms, tail) = args[2..args.len() - 1].as_chunks::<2>();
        if !tail.is_empty() {
            return self.fail("'match' requires an input, label/output pairs and a final fallback value.", &[]);
        }
        let cases = match_cases(arms);
        let mut out = self.output_type();
        // A label error takes precedence over its own output. Parse all
        // earlier outputs first so their errors keep their source order.
        let count = cases.as_ref().err().map_or(arms.len(), |(arm, _)| *arm);
        let mut outputs = Vec::with_capacity(count);
        for (arm, [_, output]) in arms.iter().take(count).enumerate() {
            // The reference parser reports match output errors at the label index.
            let result = self.parse_at(output, 2 * arm + 2, out.clone())?;
            out.get_or_insert_with(|| result.ty.clone());
            outputs.push(result);
        }
        let (input_type, cases) = match cases {
            Ok(cases) => cases,
            Err((arm, message)) => return self.fail(message, &[2 * arm + 2]),
        };
        let input = self.parse_at(&args[1], 1, Some(Type::Value))?;
        let otherwise = self.parse_at(&args[args.len() - 1], args.len() - 1, out.clone())?;
        if input.ty != Type::Value {
            self.child(1, None).require_subtype(&input_type, &input.ty)?;
        }
        Some(Expr {
            ty: out?,
            node: Node::Match { input: Box::new(input), cases, outputs, otherwise: Box::new(otherwise) },
        })
    }
}

// Sort by key and then by source arm. Among all adjacent equal keys the
// earliest second occurrence is the first duplicate in source order.
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn sort_labels<K: Ord>(keys: &mut Vec<(K, u32)>, sort: impl FnOnce(&mut Vec<(K, u32)>)) -> Result<(), (usize, String)> {
    let Some(i) = keys.windows(2).position(|p| p[0].0 >= p[1].0) else {
        return Ok(());
    };
    if i == 0 && keys.is_sorted_by(|a, b| a.0 > b.0) {
        keys.reverse();
        return Ok(());
    }
    // One misplaced label can be inserted into the increasing prefix.
    let j = i + 1;
    let tail = &keys[j + 1..];
    if tail.first().is_none_or(|p| keys[i].0 < p.0) && tail.is_sorted_by(|a, b| a.0 < b.0) {
        let Err(at) = keys[..j].binary_search_by(|p| p.0.cmp(&keys[j].0)) else {
            return Err((keys[j].1 as usize, "Branch labels must be unique.".into()));
        };
        keys[at..=j].rotate_right(1);
        return Ok(());
    }
    sort(keys);
    if let Some(arm) = keys.windows(2).filter(|p| p[0].0 == p[1].0).map(|p| p[1].1).min() {
        return Err((arm as usize, "Branch labels must be unique.".into()));
    }
    Ok(())
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
fn match_cases(arms: &[[J; 2]]) -> Result<(Type, Cases), (usize, String)> {
    let mut numbers = Vec::new();
    let mut strings = Vec::new();
    let valid = 'scan: {
        for (arm, [input, _]) in arms.iter().enumerate() {
            let labels = match input {
                J::Array(a) => a.as_slice(),
                l => core::slice::from_ref(l),
            };
            if labels.is_empty() {
                break 'scan Err((arm, "Expected at least one branch label.".into()));
            }
            if arm == 0 {
                // Each later arm contributes at least one more key. Leave room
                // for small multi-label arms with the usual Vec growth policy.
                let count = labels.len() + arms.len() - 1;
                if labels[0].is_number() {
                    numbers.reserve(count);
                } else {
                    strings.reserve(count);
                }
            }
            for label in labels {
                match label {
                    J::Number(n) => {
                        let Some(n) = n.as_f64().filter(|n| n.abs() <= 9007199254740991.0) else {
                            break 'scan Err((
                                arm,
                                "Branch labels must be integers no larger than 9007199254740991.".into(),
                            ));
                        };
                        // Safe integers round-trip exactly and both signs of zero map to 0.
                        let k = n as i64;
                        if k as f64 != n {
                            break 'scan Err((arm, "Numeric branch labels must be integer values.".into()));
                        }
                        if !strings.is_empty()
                            && let Some(message) = check_subtype(&Type::String, &Type::Number)
                        {
                            break 'scan Err((arm, message));
                        }
                        numbers.push((k, arm as u32));
                    }
                    J::String(s) => {
                        if !numbers.is_empty()
                            && let Some(message) = check_subtype(&Type::Number, &Type::String)
                        {
                            break 'scan Err((arm, message));
                        }
                        strings.push((s.as_str(), arm as u32));
                    }
                    _ => break 'scan Err((arm, "Branch labels must be numbers or strings.".into())),
                }
            }
        }
        Ok(())
    };
    // Only valid labels before the first error can contain an earlier duplicate.
    sort_labels(&mut numbers, |keys| {
        if cfg!(target_arch = "wasm32") {
            // Reuse the allocation for heap sort. On Wasm this saves a second
            // copy of the general sorter. String comparisons favor sort_unstable.
            *keys = alloc::collections::BinaryHeap::from(core::mem::take(keys)).into_sorted_vec();
        } else {
            keys.sort_unstable();
        }
    })?;
    sort_labels(&mut strings, |keys| keys.sort_unstable())?;
    valid?;
    if strings.is_empty() {
        Ok((Type::Number, Cases::Numbers(numbers.into_iter().map(|(key, i)| (key as f64, i)).collect())))
    } else {
        Ok((Type::String, Cases::Strings(strings.into_iter().map(|(key, i)| (key.into(), i)).collect())))
    }
}
