use super::{LayerChanges, LayerEditor};
use crate::hash::HashSet;
use alloc::sync::Arc;
use alloc::vec::Vec;

/// Doubly linked by original layer index. The original length is the end sentinel.
/// Only structural batches allocate this list. Each splice takes constant time.
pub(super) struct Order {
    links: Vec<(usize, usize)>,
    end: usize,
    removed: Vec<usize>,
}

impl Order {
    pub(super) fn new(n: usize) -> Self {
        let links = (0..=n).map(|i| (i.checked_sub(1).unwrap_or(n), if i == n { 0 } else { i + 1 })).collect();
        Self { links, end: n, removed: Vec::new() }
    }

    fn detach(&mut self, i: usize) {
        let (prev, next) = self.links[i];
        self.links[prev].1 = next;
        self.links[next].0 = prev;
    }

    pub(super) fn unlink(&mut self, i: usize) {
        self.detach(i);
        if i < self.end {
            self.removed.push(i);
        }
    }

    pub(super) fn insert_before(&mut self, anchor: usize) -> usize {
        let slot = self.links.len();
        self.links.push((0, 0));
        self.link(slot, anchor);
        slot
    }

    pub(super) fn move_before(&mut self, i: usize, anchor: usize) {
        if i == anchor || self.links[i].1 == anchor {
            return;
        }
        self.detach(i);
        self.link(i, anchor);
    }

    fn link(&mut self, i: usize, anchor: usize) {
        let left = self.links[anchor].0;
        self.links[left].1 = i;
        self.links[i] = (left, anchor);
        self.links[anchor].0 = i;
    }

    pub(super) fn finish(mut self) -> (Vec<usize>, Vec<usize>) {
        let end = self.end;
        let mut i = self.links[end].1;
        let mut indices = Vec::with_capacity(end);
        while i != end {
            indices.push(i);
            i = self.links[i].1;
        }
        self.removed.sort_unstable();
        if indices.iter().copied().eq(0..end) {
            indices.clear();
        }
        (indices, self.removed)
    }
}

impl LayerEditor {
    /// Group membership has already been resolved against the final declarations.
    /// Each old leader identifies an exact equivalence class, including on hash collisions.
    pub(super) fn reorder(&mut self, changes: &mut LayerChanges) {
        let order = &changes.previous_indices;
        let n = self.layers.len();
        let mut lost = HashSet::default();
        for &old in &changes.removed {
            lost.insert(self.layers[old].layout_group_index);
        }
        let mut destination = vec![0; n];
        let mut leaders = vec![(n, n); n];
        for (new, &old) in order.iter().enumerate().rev() {
            destination[old] = new;
            let layer = &self.layers[old];
            leaders[layer.layout_group_index].0 = new;
            leaders[layer.layout_zoom_group_index].1 = new;
        }
        // Move dead slots to the tail to make this a full permutation.
        for (offset, &old) in changes.removed.iter().enumerate() {
            destination[old] = order.len() + offset;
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
            if lost.contains(&layer.layout_group_index)
                || order[group] != layer.layout_group_index
                || order[zoom] != layer.layout_zoom_group_index
            {
                changes.affected.push(new);
            }
            layer.layout_group_index = group;
            layer.layout_zoom_group_index = zoom;
        }
        if previously_affected != 0 && changes.affected.len() != previously_affected {
            changes.affected.sort_unstable();
            changes.affected.dedup();
        }
        let ids = Arc::make_mut(&mut self.ids);
        for &old in &changes.removed {
            ids.remove(self.layers[old].id());
        }
        for i in ids.values_mut() {
            *i = destination[*i];
        }
        for &new in &changes.inserted {
            ids.insert(self.layers[order[new]].id().into(), new);
        }
        for (i, keys) in core::mem::take(&mut self.readers) {
            let new = destination[i];
            if new < order.len() {
                self.readers.insert(new, keys);
            }
        }
        if changes.removed.is_empty() {
            for i in self.members.values_mut().flatten() {
                *i = destination[*i];
            }
        } else {
            self.members.retain(|_, peers| {
                peers.retain_mut(|i| {
                    *i = destination[*i];
                    *i < order.len()
                });
                !peers.is_empty()
            });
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
        self.layers.0.truncate(order.len());
        self.definitions.truncate(order.len());
        self.uncompiled.truncate(order.len());
        for &i in &changes.inserted {
            changes.previous_indices[i] = usize::MAX;
        }
    }
}
