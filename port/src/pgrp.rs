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
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use sys::{MAFTER, MBEFORE, MMASK, MORDER, MREPL};

use crate::chan::{Chan, QTDIR};
use crate::error::{EBADARG, EMOUNT};
use crate::mcslock::{Lock, LockNode};

static NEXT_GROUP_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_MOUNT_ID: AtomicU64 = AtomicU64::new(1);

/// Two channels name the same directory, as Plan 9's eqchan with the
/// version skipped: the same device, and the same qid.
pub(crate) fn same_dir(a: &Chan, b: &Chan) -> bool {
    a.dev().dc() == b.dev().dc() && a.qid() == b.qid()
}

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
    /// Whether this group's processes may attach or mount, as Plan 9's
    /// `noattach`: set by RFNOMNT, and inherited by a child group.
    noattach: AtomicBool,
}

impl Pgrp {
    /// A fresh group with no mounts, as newpgrp.
    pub fn new() -> Self {
        Self::from_heads(BTreeMap::new(), false)
    }

    fn from_heads(heads: BTreeMap<MountKey, MountHead>, noattach: bool) -> Self {
        Self {
            id: NEXT_GROUP_ID.fetch_add(1, Ordering::Relaxed),
            heads: Lock::new("mount table", heads),
            noattach: AtomicBool::new(noattach),
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    /// Whether this group's processes may attach or mount, as Plan 9's
    /// noattach: set by RFNOMNT, and inherited by a child group.
    pub fn noattach(&self) -> bool {
        self.noattach.load(Ordering::Relaxed)
    }

    /// Forbid this group's processes from attaching or mounting, as Plan
    /// 9's `up->pgrp->noattach = 1` for RFNOMNT.
    pub fn set_noattach(&self) {
        self.noattach.store(true, Ordering::Relaxed);
    }

    /// The number of mounts in the whole table, across all heads.
    pub fn mount_count(&self) -> usize {
        let node = LockNode::new();
        self.heads.lock(&node).values().map(|head| head.mounts.len()).sum()
    }

    /// Copy a single consistent view. The parent and child mutate independent
    /// tables, but both retain the same source and target channels. The copy
    /// inherits noattach, as Plan 9's pgrpcpy copies the group whole.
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
        Self::from_heads(heads, self.noattach())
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

    /// Every (source, mount) pair in the table, in mount-id order, as
    /// Plan 9's devproc walks the mount table for the ns file: the
    /// source is the directory the mount is on, the mount the tree
    /// mounted there.  Mount ids are handed out in insertion order, so
    /// sorting by id is the order the mounts were made.
    pub(crate) fn mounts(&self) -> Vec<(Arc<Chan>, Mount)> {
        let node = LockNode::new();
        let heads = self.heads.lock(&node);
        let mut pairs: Vec<(Arc<Chan>, Mount)> = Vec::new();
        for head in heads.values() {
            for mount in &head.mounts {
                pairs.push((head._source.clone(), mount.clone()));
            }
        }
        pairs.sort_by_key(|(_, mount)| mount.id);
        pairs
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

    /// Bind `target` over `source`, as Plan 9's cmount: validate the flag
    /// and the directory-ness, then insert. The flag's order is MREPL,
    /// MBEFORE or MAFTER, or'ed with MCREATE; the source and target must
    /// agree on being directories, and a non-directory mount needs
    /// MREPL. When a head is made with an order other than MREPL, the
    /// old node (the source itself) is added to the union, so the
    /// original contents stay visible. Returns the new binding's mount id.
    pub fn bind(
        &self,
        source: &Arc<Chan>,
        target: Arc<Chan>,
        flag: u32,
        spec: Option<String>,
    ) -> crate::Result<u64> {
        if (flag & !MMASK) != 0 || (flag & MORDER) == (MBEFORE | MAFTER) {
            return Err(EBADARG);
        }
        let order = flag & MORDER;
        let from_dir = source.qid().kind & QTDIR != 0;
        let to_dir = target.qid().kind & QTDIR != 0;
        if from_dir != to_dir || (!from_dir && order != MREPL) {
            return Err(EMOUNT);
        }
        let node = LockNode::new();
        let mut heads = self.heads.lock(&node);
        let key = MountKey::from(source.as_ref());
        let is_new = !heads.contains_key(&key);
        if is_new && order != MREPL {
            // The old node goes in first, so it has the lower id and
            // sits after the new target for MBEFORE, before it for
            // MAFTER (the target is inserted next, in its order).
            let old_id = NEXT_MOUNT_ID.fetch_add(1, Ordering::Relaxed);
            let old = Mount { id: old_id, target: source.clone(), flags: 0, spec: None };
            heads
                .entry(key)
                .or_insert_with(|| MountHead { _source: source.clone(), mounts: Vec::new() });
            let head = heads.get_mut(&key).expect("just created");
            if order == MBEFORE {
                head.mounts.push(old);
            } else {
                head.mounts.insert(0, old);
            }
        }
        let id = NEXT_MOUNT_ID.fetch_add(1, Ordering::Relaxed);
        let mount = Mount { id, target, flags: flag, spec };
        let head = heads
            .entry(key)
            .or_insert_with(|| MountHead { _source: source.clone(), mounts: Vec::new() });
        let replaced = match order {
            MREPL => core::mem::replace(&mut head.mounts, alloc::vec![mount]),
            MBEFORE => {
                head.mounts.insert(0, mount);
                Vec::new()
            }
            _ => {
                head.mounts.push(mount);
                Vec::new()
            }
        };
        // A channel's device close may take locks or sleep.
        drop(heads);
        drop(replaced);
        Ok(id)
    }

    /// Unmount the binding for the tree `mounted` names at `source`, or
    /// all of them if `mounted` is none, as Plan 9's cunmount. The
    /// mounted tree is matched by directory (same device and qid), as
    /// Plan 9's eqchan matches it. Returns EUNMOUNT when `source` is
    /// not a mount point, EUNION when the tree is not in its union.
    pub fn unmount(&self, source: &Arc<Chan>, mounted: Option<&Arc<Chan>>) -> crate::Result<()> {
        use crate::error::{EUNION, EUNMOUNT};
        let node = LockNode::new();
        let mut heads = self.heads.lock(&node);
        let key = MountKey::from(source.as_ref());
        let Some(head) = heads.get_mut(&key) else {
            return Err(EUNMOUNT);
        };
        match mounted {
            None => {
                heads.remove(&key);
            }
            Some(mounted) => {
                let Some(index) =
                    head.mounts.iter().position(|mount| same_dir(&mount.target, mounted))
                else {
                    return Err(EUNION);
                };
                head.mounts.remove(index);
                if head.mounts.is_empty() {
                    heads.remove(&key);
                }
            }
        }
        Ok(())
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
        // A fresh, empty group: these are # names, which never cross a
        // mount point, so the group is only there for the signature.
        open_name(path, OREAD, &Pgrp::new(), &crate::dev::root()).expect("test channel")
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
