//! Capabilities prototype: the `ic0.cap_*`, `ic0.msg_cap_*`, `ic0.msg_badge*`,
//! `ic0.call_*_cap` and `ic0.msg_reply_attach_cap` system API functions.
//!
//! Canister code only manipulates `u32` handles into its own c-list. All
//! operations are recorded in `SystemStateModifications` and re-validated and
//! resolved by the replica when the changes are applied, so a compromised
//! sandbox cannot forge capabilities.

use super::{ApiType, SystemApiImpl, request_in_prep::RequestInPrep};
use ic_base_types::InternalAddress;
use ic_interfaces::execution_environment::{
    Heap, HypervisorError, HypervisorResult, valid_subslice,
};
use ic_management_canister_types_private::IC_00;
use ic_types::messages::Capability;
use ic_utils::deterministic_operations::deterministic_copy_from_slice;

fn violation(error: String) -> HypervisorError {
    HypervisorError::ToolchainContractViolation { error }
}

impl SystemApiImpl {
    /// Contexts in which the c-list may be modified (mint, drop, revoke).
    fn cap_check_mutable(&self, name: &str) -> HypervisorResult<()> {
        match &self.api_type {
            ApiType::Init { .. }
            | ApiType::Update { .. }
            | ApiType::SystemTask { .. }
            | ApiType::ReplyCallback { .. }
            | ApiType::RejectCallback { .. } => Ok(()),
            _ => Err(self.error_for(name)),
        }
    }

    /// Contexts in which the capabilities of the current message are visible.
    fn cap_check_message(&self, name: &str) -> HypervisorResult<()> {
        match &self.api_type {
            ApiType::Update { .. }
            | ApiType::ReplyCallback { .. }
            | ApiType::RejectCallback { .. } => Ok(()),
            _ => Err(self.error_for(name)),
        }
    }

    fn cap_lookup(&self, name: &str, handle: u32) -> HypervisorResult<Capability> {
        self.sandbox_safe_system_state
            .cap_get(handle)
            .ok_or_else(|| violation(format!("{name}: invalid capability handle {handle}")))
    }

    /// The call under construction (only in replicated, non-composite contexts).
    fn cap_outgoing_request(&mut self, name: &str) -> HypervisorResult<&mut RequestInPrep> {
        let err = self.error_for(name);
        match &mut self.api_type {
            ApiType::Update {
                outgoing_request, ..
            }
            | ApiType::SystemTask {
                outgoing_request, ..
            }
            | ApiType::ReplyCallback {
                outgoing_request, ..
            }
            | ApiType::RejectCallback {
                outgoing_request, ..
            } => outgoing_request.as_mut().ok_or_else(|| {
                violation(format!("{name} called when no call is under construction."))
            }),
            _ => Err(err),
        }
    }

    /// `ic0.cap_mint(badge: i64) -> i32`
    ///
    /// Mints a new capability to the calling canister itself, tagged with
    /// `badge`, and returns its handle.
    pub fn ic0_cap_mint(&mut self, badge: u64) -> HypervisorResult<u32> {
        self.cap_check_mutable("ic0_cap_mint")?;
        Ok(self.sandbox_safe_system_state.cap_mint(badge))
    }

    /// `ic0.cap_drop(handle: i32)`
    ///
    /// Removes a capability from the c-list.
    pub fn ic0_cap_drop(&mut self, handle: u32) -> HypervisorResult<()> {
        self.cap_check_mutable("ic0_cap_drop")?;
        self.cap_lookup("ic0.cap_drop", handle)?;
        self.sandbox_safe_system_state.cap_drop(handle);
        Ok(())
    }

    /// `ic0.cap_revoke(badge: i64)`
    ///
    /// Revokes all capabilities to the calling canister with the given badge:
    /// requests sent through them are rejected by the system from now on.
    pub fn ic0_cap_revoke(&mut self, badge: u64) -> HypervisorResult<()> {
        self.cap_check_mutable("ic0_cap_revoke")?;
        self.sandbox_safe_system_state.cap_revoke(badge);
        Ok(())
    }

    /// `ic0.cap_valid(handle: i32) -> i32`
    ///
    /// Returns 1 if `handle` is a valid handle in the c-list, 0 otherwise.
    pub fn ic0_cap_valid(&self, handle: u32) -> HypervisorResult<i32> {
        Ok(self.sandbox_safe_system_state.cap_get(handle).is_some() as i32)
    }

    /// `ic0.cap_target_size(handle: i32) -> I`
    pub fn ic0_cap_target_size(&self, handle: u32) -> HypervisorResult<usize> {
        let cap = self.cap_lookup("ic0.cap_target_size", handle)?;
        Ok(cap.target.get_ref().as_slice().len())
    }

    /// `ic0.cap_target_copy(handle: i32, dst: I, offset: I, size: I)`
    ///
    /// Copies the principal of the capability's target (informational only:
    /// knowing the target principal does not convey any authority).
    pub fn ic0_cap_target_copy(
        &self,
        handle: u32,
        dst: usize,
        offset: usize,
        size: usize,
        heap: &mut Heap<'_>,
    ) -> HypervisorResult<()> {
        let cap = self.cap_lookup("ic0.cap_target_copy", handle)?;
        let id_bytes = cap.target.get_ref().as_slice();
        let dst_slice = heap.get_mut("ic0.cap_target_copy heap", dst, size)?;
        let slice = valid_subslice(
            "ic0.cap_target_copy id",
            InternalAddress::new(offset),
            InternalAddress::new(size),
            id_bytes,
        )?;
        deterministic_copy_from_slice(dst_slice, slice);
        Ok(())
    }

    /// `ic0.msg_cap_count() -> i32`
    ///
    /// The number of capabilities that arrived with the current message (a
    /// request in an update method, or a reply in a reply callback). They
    /// have already been installed in the c-list by the system.
    pub fn ic0_msg_cap_count(&self) -> HypervisorResult<u32> {
        self.cap_check_message("ic0_msg_cap_count")?;
        Ok(self.sandbox_safe_system_state.message_caps().len() as u32)
    }

    /// `ic0.msg_cap_get(i: i32) -> i32`
    ///
    /// The c-list handle of the `i`-th capability of the current message.
    pub fn ic0_msg_cap_get(&self, index: u32) -> HypervisorResult<u32> {
        self.cap_check_message("ic0_msg_cap_get")?;
        let caps = self.sandbox_safe_system_state.message_caps();
        caps.get(index as usize).copied().ok_or_else(|| {
            violation(format!(
                "ic0.msg_cap_get: index {index} out of bounds ({} capabilities)",
                caps.len()
            ))
        })
    }

    /// `ic0.msg_badge_present() -> i32`
    ///
    /// Returns 1 if the current request was sent through a capability (and
    /// hence carries a badge), 0 otherwise.
    pub fn ic0_msg_badge_present(&self) -> HypervisorResult<i32> {
        match &self.api_type {
            ApiType::Update { .. } => {
                Ok(self.sandbox_safe_system_state.message_badge().is_some() as i32)
            }
            _ => Err(self.error_for("ic0_msg_badge_present")),
        }
    }

    /// `ic0.msg_badge() -> i64`
    ///
    /// The badge of the capability through which the current request was sent.
    /// Traps if the request was not sent through a capability.
    pub fn ic0_msg_badge(&self) -> HypervisorResult<u64> {
        match &self.api_type {
            ApiType::Update { .. } => {
                self.sandbox_safe_system_state
                    .message_badge()
                    .ok_or_else(|| {
                        violation(
                            "ic0.msg_badge: the request was not sent through a capability".into(),
                        )
                    })
            }
            _ => Err(self.error_for("ic0_msg_badge")),
        }
    }

    /// `ic0.call_with_cap(handle: i32)`
    ///
    /// Sends the call under construction through the given capability: the
    /// callee (as given to `ic0.call_new`) is replaced by the capability's
    /// target and the target will observe the capability's badge.
    pub fn ic0_call_with_cap(&mut self, handle: u32) -> HypervisorResult<()> {
        let cap = self.cap_lookup("ic0.call_with_cap", handle)?;
        let request = self.cap_outgoing_request("ic0_call_with_cap")?;
        request.set_invoke_cap(handle, cap.target)
    }

    /// `ic0.call_attach_cap(handle: i32)`
    ///
    /// Transfers (a copy of) the given capability to the callee of the call
    /// under construction.
    pub fn ic0_call_attach_cap(&mut self, handle: u32) -> HypervisorResult<()> {
        self.cap_lookup("ic0.call_attach_cap", handle)?;
        let request = self.cap_outgoing_request("ic0_call_attach_cap")?;
        if request.callee() == IC_00.get() {
            return Err(violation(
                "ic0.call_attach_cap: capabilities cannot be sent to the management canister"
                    .into(),
            ));
        }
        request.attach_cap(handle);
        Ok(())
    }

    /// `ic0.call_suppress_caller()`
    ///
    /// The callee of the call under construction will observe the anonymous
    /// principal as `ic0.msg_caller`, so that the call carries no ambient
    /// authority of the calling canister, only the capabilities it uses.
    pub fn ic0_call_suppress_caller(&mut self) -> HypervisorResult<()> {
        let request = self.cap_outgoing_request("ic0_call_suppress_caller")?;
        if request.callee() == IC_00.get() {
            return Err(violation(
                "ic0.call_suppress_caller: not supported for calls to the management canister"
                    .into(),
            ));
        }
        request.suppress_caller();
        Ok(())
    }

    /// `ic0.msg_reply_attach_cap(handle: i32)`
    ///
    /// Transfers (a copy of) the given capability to the caller, along with
    /// the reply produced by this execution (if it produces one).
    pub fn ic0_msg_reply_attach_cap(&mut self, handle: u32) -> HypervisorResult<()> {
        self.cap_check_message("ic0_msg_reply_attach_cap")?;
        self.cap_lookup("ic0.msg_reply_attach_cap", handle)?;
        self.sandbox_safe_system_state.reply_attach_cap(handle);
        Ok(())
    }
}
