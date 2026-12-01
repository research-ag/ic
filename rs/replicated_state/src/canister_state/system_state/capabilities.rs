//! Capabilities prototype: the per-canister capability list (c-list).
//!
//! A capability is an unforgeable reference to a canister (its `target`),
//! tagged with a `badge` that the target chose when it minted the capability.
//! Canister code only ever sees `u32` handles into its own c-list; the
//! `Capability` values themselves are held by the replica and travel between
//! canisters only inside `Request`s and `Response`s.
//!
//! The persisted part is the c-list itself, the next handle and the set of
//! badges this canister has revoked. The remaining fields are transient
//! per-execution context that is set up by the replica right before a message
//! is executed.

use ic_types::CanisterId;
use ic_types::messages::Capability;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Eq, PartialEq, Debug, Default, Deserialize, Serialize)]
pub struct CapabilityState {
    /// The c-list: handle -> capability.
    pub clist: BTreeMap<u32, Capability>,
    /// The next handle to be assigned. Handles are never reused.
    pub next_handle: u32,
    /// Badges (of capabilities targeting this canister) that this canister
    /// has revoked. Requests invoking a revoked badge are rejected by the
    /// replica before the canister sees them.
    pub revoked_badges: BTreeSet<u64>,

    // ---- Transient execution context (not persisted). ----
    /// Handles of the capabilities that arrived with the message currently
    /// being executed (already installed in `clist`).
    pub message_caps: Vec<u32>,
    /// Badge of the capability through which the request currently being
    /// executed was invoked, if any.
    pub message_badge: Option<u64>,
    /// Capabilities to be attached to the response produced by the current
    /// execution (resolved by the replica from handles reported by the
    /// execution).
    pub pending_reply_caps: Vec<Capability>,
}

impl CapabilityState {
    /// Creates the persisted part of a `CapabilityState` (used when loading
    /// from a checkpoint).
    pub fn new(
        clist: BTreeMap<u32, Capability>,
        next_handle: u32,
        revoked_badges: BTreeSet<u64>,
    ) -> Self {
        Self {
            clist,
            next_handle,
            revoked_badges,
            ..Default::default()
        }
    }

    /// Installs `cap` into the c-list, returning its new handle.
    pub fn install(&mut self, cap: Capability) -> u32 {
        let handle = self.next_handle;
        self.next_handle = self.next_handle.wrapping_add(1);
        self.clist.insert(handle, cap);
        handle
    }

    /// Looks up the capability for `handle`.
    pub fn get(&self, handle: u32) -> Option<&Capability> {
        self.clist.get(&handle)
    }

    /// Sets up the transient execution context for a message: installs the
    /// capabilities carried by the message into the c-list and records their
    /// handles and the invoked badge (if any). Must be called (possibly with
    /// empty arguments) before every message execution.
    pub fn begin_message(&mut self, caps: &[Capability], badge: Option<u64>) {
        let handles = caps.iter().map(|cap| self.install(*cap)).collect();
        self.message_caps = handles;
        self.message_badge = badge;
        self.pending_reply_caps.clear();
    }

    /// Reverts `begin_message`: removes the capabilities installed for the
    /// current message from the c-list, rewinds `next_handle` and clears the
    /// transient execution context.
    ///
    /// Used when a deterministic time slicing (DTS) execution is paused: the
    /// clean canister state kept while the execution is paused must not
    /// contain the message's capabilities. Otherwise, if the execution is
    /// aborted and restarted, they would be installed a second time. Instead,
    /// every resume (and every restart) calls `begin_message` on the clean
    /// state again, which installs them under the same handles, and only the
    /// state of the finished execution keeps them.
    pub fn undo_begin_message(&mut self) {
        // `begin_message` assigns consecutive handles starting at the then
        // `next_handle`, and nothing modifies the c-list of the clean state
        // between `begin_message` and this call.
        let count = self.message_caps.len() as u32;
        for handle in self.message_caps.drain(..) {
            self.clist.remove(&handle);
        }
        self.next_handle = self.next_handle.wrapping_sub(count);
        self.message_badge = None;
        self.pending_reply_caps.clear();
    }

    /// Clears the transient execution context.
    pub fn clear_message_context(&mut self) {
        self.message_caps.clear();
        self.message_badge = None;
    }

    /// Takes the capabilities to be attached to the next reply.
    pub fn take_pending_reply_caps(&mut self) -> Vec<Capability> {
        std::mem::take(&mut self.pending_reply_caps)
    }

    /// Returns `true` if `badge` was revoked by this canister.
    pub fn is_revoked(&self, badge: u64) -> bool {
        self.revoked_badges.contains(&badge)
    }

    /// Returns `true` if the persisted part is empty.
    pub fn is_empty(&self) -> bool {
        self.clist.is_empty() && self.next_handle == 0 && self.revoked_badges.is_empty()
    }

    /// Applies a single operation performed by a Wasm execution of the canister
    /// with ID `own_id`. Returns an error message if the operation is invalid.
    pub fn apply_op(&mut self, own_id: CanisterId, op: &CapOp) -> Result<(), String> {
        match op {
            CapOp::Mint { handle, badge } => {
                if *handle != self.next_handle {
                    return Err(format!(
                        "cap_mint: expected handle {}, execution reported {}",
                        self.next_handle, handle
                    ));
                }
                self.install(Capability {
                    target: own_id,
                    badge: *badge,
                });
            }
            CapOp::Drop { handle } => {
                self.clist.remove(handle);
            }
            CapOp::Revoke { badge } => {
                self.revoked_badges.insert(*badge);
            }
        }
        Ok(())
    }
}

/// A c-list operation performed by a Wasm execution. Reported by the
/// (sandboxed) execution and applied by the replica. Note that mints carry
/// only the badge: the target is always the minting canister itself, so a
/// compromised sandbox cannot forge capabilities to other canisters.
#[derive(Clone, Eq, PartialEq, Debug, Deserialize, Serialize)]
pub enum CapOp {
    Mint { handle: u32, badge: u64 },
    Drop { handle: u32 },
    Revoke { badge: u64 },
}

/// Capability handles used by an outgoing request. Resolved into a
/// `RequestCaps` by the replica (against the c-list) when the request is
/// enqueued.
#[derive(Clone, Eq, PartialEq, Debug, Default, Deserialize, Serialize)]
pub struct OutputRequestCaps {
    /// Handle of the capability the request is sent through, if any.
    pub invoke: Option<u32>,
    /// Handles of the capabilities to transfer to the callee.
    pub attach: Vec<u32>,
    /// Whether the callee should see the anonymous principal as caller.
    pub suppress_caller: bool,
}

impl OutputRequestCaps {
    pub fn is_empty(&self) -> bool {
        self.invoke.is_none() && self.attach.is_empty() && !self.suppress_caller
    }
}

mod proto {
    use super::CapabilityState;
    use ic_protobuf::{
        proxy::{ProxyDecodeError, try_from_option_field},
        state::canister_state_bits::v1 as pb,
    };
    use ic_types::messages::Capability;

    impl From<&CapabilityState> for pb::CapabilityState {
        fn from(state: &CapabilityState) -> Self {
            Self {
                clist: state
                    .clist
                    .iter()
                    .map(|(handle, cap)| pb::CListEntry {
                        handle: *handle,
                        capability: Some(cap.into()),
                    })
                    .collect(),
                next_handle: state.next_handle,
                revoked_badges: state.revoked_badges.iter().copied().collect(),
            }
        }
    }

    impl TryFrom<pb::CapabilityState> for CapabilityState {
        type Error = ProxyDecodeError;

        fn try_from(state: pb::CapabilityState) -> Result<Self, Self::Error> {
            let clist = state
                .clist
                .into_iter()
                .map(|entry| {
                    let cap: Capability =
                        try_from_option_field(entry.capability, "CListEntry::capability")?;
                    Ok((entry.handle, cap))
                })
                .collect::<Result<_, ProxyDecodeError>>()?;
            Ok(CapabilityState::new(
                clist,
                state.next_handle,
                state.revoked_badges.into_iter().collect(),
            ))
        }
    }
}
