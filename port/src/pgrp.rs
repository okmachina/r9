//! Process-group mount tables, after Plan 9's port/pgrp.c.
//!
//! Sharing clones an Arc<Pgrp>; copying snapshots the table, shares the
//! channel references, and assigns fresh mount IDs in the original allocation
//! order. Rust's drop takes the place of closepgrp and mountfree. This module
//! does not install process groups or perform name resolution or syscalls.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::chan::Chan;
use crate::mcslock::{Lock, LockNode};

static NEXT_GROUP_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_MOUNT_ID: AtomicU64 = AtomicU64::new(1);

/// A mount-point identity. r9 currently has one instance per registered device
/// letter. A future device with multiple instances must include the instance
/// identity before using this key for its channels.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct MountKey {
    device: char,
    path: u64,
}

impl From<&Chan> for MountKey {
    fn from(chan: &Chan) -> Self {
        Self { device: chan.dev().dc(), path: chan.qid().path }
    }
}

/// Where to store a mount in the ordered union at its source.
/// This does not implement cmount's name resolution or fallback insertion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MountOrder {
    Replace,
    Before,
    After,
}

/// An owned snapshot of a mount, with the same target channel as the live entry.
#[derive(Clone)]
pub struct Mount {
    pub id: u64,
    pub target: Arc<Chan>,
    pub flags: u32,
    pub spec: Option<String>,
}

#[derive(Clone)]
struct MountHead {
    // Keep the source channel alive as Plan 9's Mhead holds its from channel.
    _source: Arc<Chan>,
    mounts: Vec<Mount>,
}

/// A process group's namespace table. The last owner releases its channels.
pub struct Pgrp {
    id: u64,
    heads: Lock<BTreeMap<MountKey, MountHead>>,
}

impl Pgrp {
    /// A fresh group with no mounts, as newpgrp.
    pub fn new() -> Self {
        Self::from_heads(BTreeMap::new())
    }

    fn from_heads(heads: BTreeMap<MountKey, MountHead>) -> Self {
        Self {
            id: NEXT_GROUP_ID.fetch_add(1, Ordering::Relaxed),
            heads: Lock::new("mount table", heads),
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    /// Copy a single consistent view. The parent and child mutate independent
    /// tables, but both retain the same source and target channels.
    pub fn copy(&self) -> Self {
        let node = LockNode::new();
        let mut heads = self.heads.lock(&node).clone();

        // pgrpcpy keeps each union in walking order but assigns new IDs in
        // original allocation order, including across different mount heads.
        let mut order: Vec<_> = heads.values_mut().flat_map(|head| &mut head.mounts).collect();
        order.sort_unstable_by_key(|mount| mount.id);
        let first = NEXT_MOUNT_ID.fetch_add(order.len() as u64, Ordering::Relaxed);
        for (i, mount) in order.into_iter().enumerate() {
            mount.id = first + i as u64;
        }
        Self::from_heads(heads)
    }

    /// Take a snapshot instead of holding a table lock while walking devices.
    pub fn mounts_at(&self, source: &Chan) -> Vec<Mount> {
        let node = LockNode::new();
        self.heads
            .lock(&node)
            .get(&MountKey::from(source))
            .map(|head| head.mounts.clone())
            .unwrap_or_default()
    }

    /// Insert a target at an already-resolved source, returning its new ID.
    pub fn insert(
        &self,
        source: &Arc<Chan>,
        target: Arc<Chan>,
        order: MountOrder,
        flags: u32,
        spec: Option<String>,
    ) -> u64 {
        let node = LockNode::new();
        let mut heads = self.heads.lock(&node);
        let id = NEXT_MOUNT_ID.fetch_add(1, Ordering::Relaxed);
        let mount = Mount { id, target, flags, spec };
        let head = heads
            .entry(MountKey::from(source.as_ref()))
            .or_insert_with(|| MountHead { _source: source.clone(), mounts: Vec::new() });
        let replaced = match order {
            MountOrder::Replace => core::mem::replace(&mut head.mounts, alloc::vec![mount]),
            MountOrder::Before => {
                head.mounts.insert(0, mount);
                Vec::new()
            }
            MountOrder::After => {
                head.mounts.push(mount);
                Vec::new()
            }
        };
        // A channel's device close may take locks or sleep.
        drop(heads);
        drop(replaced);
        id
    }

    /// Remove an entire mount head or one target by ID. Return false if absent.
    pub fn remove(&self, source: &Chan, id: Option<u64>) -> bool {
        let node = LockNode::new();
        let mut heads = self.heads.lock(&node);
        let key = MountKey::from(source);
        if let Some(id) = id {
            let Some(head) = heads.get_mut(&key) else {
                return false;
            };
            let Some(index) = head.mounts.iter().position(|mount| mount.id == id) else {
                return false;
            };
            let target = head.mounts.remove(index);
            let empty = if head.mounts.is_empty() { heads.remove(&key) } else { None };
            drop(heads);
            drop(target);
            drop(empty);
            true
        } else {
            let removed = heads.remove(&key);
            drop(heads);
            removed.is_some()
        }
    }
}

impl Default for Pgrp {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chan::OREAD;
    use crate::dev::open_name;

    fn chan(path: &str) -> Arc<Chan> {
        open_name(path, OREAD).expect("test channel")
    }

    #[test]
    fn new_and_shared_group_lifetime() {
        let source = chan("#c");
        let target = chan("#//boot");
        let group = Arc::new(Pgrp::new());
        let shared = group.clone();
        assert_ne!(group.id(), Pgrp::new().id());
        assert_eq!(shared.id(), group.id());
        assert!(group.mounts_at(&source).is_empty());
        assert!(!group.remove(&source, None));
        group.insert(&source, target.clone(), MountOrder::After, 0, None);
        assert_eq!(shared.mounts_at(&source).len(), 1);
        drop(group);
        assert_eq!(Arc::strong_count(&source), 2);
        assert_eq!(Arc::strong_count(&target), 2);
        drop(shared);
        assert_eq!(Arc::strong_count(&source), 1);
        assert_eq!(Arc::strong_count(&target), 1);
    }

    #[test]
    fn copy_preserves_union_and_id_order_independently() {
        let a = chan("#c");
        let b = chan("#/");
        // Both are root qids, but distinct devices.
        assert_eq!(a.qid().path, b.qid().path);
        let target = chan("#//boot");
        let extra = chan("#c/cons");
        let parent = Pgrp::new();
        parent.insert(&a, target.clone(), MountOrder::After, 3, Some(String::from("spec")));
        let middle = parent.insert(&b, extra.clone(), MountOrder::After, 0, None);
        let last = parent.insert(&a, extra.clone(), MountOrder::Before, 0, None);
        let child = parent.copy();
        assert_ne!(parent.id(), child.id());
        let a_mounts = child.mounts_at(&chan("#c"));
        let b_mounts = child.mounts_at(&b);
        assert_eq!(a_mounts.len(), 2);
        assert_eq!(b_mounts.len(), 1);
        assert!(Arc::ptr_eq(&a_mounts[0].target, &extra));
        assert!(Arc::ptr_eq(&a_mounts[1].target, &target));
        assert_eq!(a_mounts[1].spec.as_deref(), Some("spec"));
        assert_eq!(a_mounts[1].flags, 3);
        assert!(last < a_mounts[1].id);
        assert!(a_mounts[1].id < b_mounts[0].id && b_mounts[0].id < a_mounts[0].id);
        assert!(!child.remove(&b, Some(middle)), "parent ID cannot remove child mount");
        assert!(child.remove(&b, Some(b_mounts[0].id)));
        assert!(child.mounts_at(&b).is_empty());
        assert_eq!(parent.mounts_at(&b)[0].id, middle);
        assert_eq!(parent.mounts_at(&a)[0].id, last);
    }

    #[test]
    fn replacing_and_removing_release_old_references() {
        let source = chan("#c");
        let old = chan("#c/cons");
        let replacement = chan("#//boot");
        let group = Pgrp::new();
        let old_id = group.insert(&source, old.clone(), MountOrder::After, 0, None);
        let new_id = group.insert(&source, replacement.clone(), MountOrder::Replace, 0, None);
        assert_eq!(Arc::strong_count(&old), 1);
        assert_eq!(group.mounts_at(&source)[0].id, new_id);
        assert!(!group.remove(&source, Some(old_id)));
        assert!(group.remove(&source, None));
        assert_eq!(Arc::strong_count(&replacement), 1);
        assert_eq!(Arc::strong_count(&source), 1);
        assert!(group.mounts_at(&source).is_empty());
    }
}
