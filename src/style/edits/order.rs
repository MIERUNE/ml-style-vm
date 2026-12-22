use super::{LayerChanges, LayerEditor};
use alloc::sync::Arc;
use alloc::vec::Vec;

/// Doubly linked by original layer index. The last slot is the end sentinel.
/// Only move batches allocate this list. Each splice takes constant time.
pub(super) struct Order(Vec<(usize, usize)>);

impl Order {
    pub(super) fn new(n: usize) -> Self {
        Self((0..=n).map(|i| (i.checked_sub(1).unwrap_or(n), if i == n { 0 } else { i + 1 })).collect())
    }

    pub(super) fn move_before(&mut self, i: usize, anchor: usize) {
        let (prev, next) = self.0[i];
        if i == anchor || next == anchor {
            return;
        }
        self.0[prev].1 = next;
        self.0[next].0 = prev;
        let left = self.0[anchor].0;
        self.0[left].1 = i;
        self.0[i] = (left, anchor);
        self.0[anchor].0 = i;
    }

    pub(super) fn into_indices(self) -> Vec<usize> {
        let end = self.0.len() - 1;
        let mut i = self.0[end].1;
        let mut indices = Vec::with_capacity(end);
        while i != end {
            indices.push(i);
            i = self.0[i].1;
        }
        if indices.iter().copied().eq(0..end) { Vec::new() } else { indices }
    }
}

impl LayerEditor {
    /// Group membership has already been resolved against the final declarations.
    /// Each old leader identifies an exact equivalence class, including on hash collisions.
    pub(super) fn reorder(&mut self, changes: &mut LayerChanges) {
        let order = &changes.previous_indices;
        let n = order.len();
        let mut destination = vec![0; n];
        let mut leaders = vec![(n, n); n];
        for (new, &old) in order.iter().enumerate().rev() {
            destination[old] = new;
            let layer = &self.layers[old];
            leaders[layer.layout_group_index].0 = new;
            leaders[layer.layout_zoom_group_index].1 = new;
        }
        for indices in [
            &mut changes.edited,
            &mut changes.paint_edited,
            &mut changes.layout_edited,
            &mut changes.filter_edited,
            &mut changes.zoom_edited,
            &mut changes.affected,
        ] {
            for i in indices.iter_mut() {
                *i = destination[*i];
            }
            indices.sort_unstable();
        }
        let previously_affected = changes.affected.len();
        for (new, &old) in order.iter().enumerate() {
            let layer = &mut self.layers.0[old];
            let group = leaders[layer.layout_group_index].0;
            let zoom = leaders[layer.layout_zoom_group_index].1;
            if order[group] != layer.layout_group_index || order[zoom] != layer.layout_zoom_group_index {
                changes.affected.push(new);
            }
            layer.layout_group_index = group;
            layer.layout_zoom_group_index = zoom;
        }
        if previously_affected != 0 && changes.affected.len() != previously_affected {
            changes.affected.sort_unstable();
            changes.affected.dedup();
        }
        for i in Arc::make_mut(&mut self.ids).values_mut() {
            *i = destination[*i];
        }
        self.readers = core::mem::take(&mut self.readers).into_iter().map(|(i, r)| (destination[i], r)).collect();
        for i in self.members.values_mut().flatten() {
            *i = destination[*i];
        }
        // Consume the permutation in place. No declaration decoding or program cloning.
        for i in 0..n {
            while destination[i] != i {
                let j = destination[i];
                self.layers.0.swap(i, j);
                self.definitions.swap(i, j);
                self.uncompiled.swap(i, j);
                destination.swap(i, j);
            }
        }
    }
}
