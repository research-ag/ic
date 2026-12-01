;; Capabilities prototype: a generic test canister, written directly in Wasm.
;;
;; All arguments and replies are raw bytes (no Candid). Integers are little
;; endian. Every canister in the test runs this same module, playing the role
;; of target ("bucket"), holder ("deputy") or third party.
;;
;; Methods:
;;   mint(badge: u64)       -> handle: u32
;;       Mints a capability to this canister with the given badge and attaches
;;       it to the reply (the caller receives it in its c-list).
;;   whoami()               -> [badge_present: u8][badge: u64][n: u8][handle: u32]*n[caller bytes]
;;       Reports how it was invoked: the badge (if called through a
;;       capability), the handles of the capabilities that came with the
;;       request, and the caller principal as seen by this canister.
;;   revoke(badge: u64)     -> ()
;;   drop(handle: u32)      -> ()
;;   cap_target(handle: u32)-> target principal bytes
;;   call(spec)             -> [n: u8][handle: u32]*n[reply payload of the callee]
;;       Performs an inter-canister call described by `spec`:
;;         [flags: u8][invoke_handle: u32][attach_handle: u32]
;;         [callee_len: u8][callee bytes][method_len: u8][method bytes][payload...]
;;       flags: 1 = send through capability `invoke_handle` (ic0.call_with_cap)
;;              2 = attach capability `attach_handle`     (ic0.call_attach_cap)
;;              4 = suppress caller                        (ic0.call_suppress_caller)
;;       The reply lists the capabilities that came back with the callee's
;;       reply (now in this canister's c-list). A reject is forwarded as reject.
(module
  (import "ic0" "msg_arg_data_size" (func $arg_size (result i32)))
  (import "ic0" "msg_arg_data_copy" (func $arg_copy (param i32 i32 i32)))
  (import "ic0" "msg_reply_data_append" (func $reply_append (param i32 i32)))
  (import "ic0" "msg_reply" (func $reply))
  (import "ic0" "msg_reject" (func $reject (param i32 i32)))
  (import "ic0" "msg_reject_msg_size" (func $reject_msg_size (result i32)))
  (import "ic0" "msg_reject_msg_copy" (func $reject_msg_copy (param i32 i32 i32)))
  (import "ic0" "msg_caller_size" (func $caller_size (result i32)))
  (import "ic0" "msg_caller_copy" (func $caller_copy (param i32 i32 i32)))
  (import "ic0" "call_new" (func $call_new (param i32 i32 i32 i32 i32 i32 i32 i32)))
  (import "ic0" "call_data_append" (func $call_data_append (param i32 i32)))
  (import "ic0" "call_perform" (func $call_perform (result i32)))
  (import "ic0" "trap" (func $trap (param i32 i32)))
  ;; Capabilities prototype.
  (import "ic0" "cap_mint" (func $cap_mint (param i64) (result i32)))
  (import "ic0" "cap_drop" (func $cap_drop (param i32)))
  (import "ic0" "cap_revoke" (func $cap_revoke (param i64)))
  (import "ic0" "cap_target_size" (func $cap_target_size (param i32) (result i32)))
  (import "ic0" "cap_target_copy" (func $cap_target_copy (param i32 i32 i32 i32)))
  (import "ic0" "msg_cap_count" (func $msg_cap_count (result i32)))
  (import "ic0" "msg_cap_get" (func $msg_cap_get (param i32) (result i32)))
  (import "ic0" "msg_badge_present" (func $msg_badge_present (result i32)))
  (import "ic0" "msg_badge" (func $msg_badge (result i64)))
  (import "ic0" "call_with_cap" (func $call_with_cap (param i32)))
  (import "ic0" "call_attach_cap" (func $call_attach_cap (param i32)))
  (import "ic0" "call_suppress_caller" (func $call_suppress_caller))
  (import "ic0" "msg_reply_attach_cap" (func $msg_reply_attach_cap (param i32)))

  (memory $mem 1)
  (export "memory" (memory $mem))
  (table 2 funcref)
  (elem (i32.const 0) $on_reply $on_reject)

  ;; Memory layout: 0x100 = argument buffer, 0x8000 = output buffer.

  ;; Copies the message argument to 0x100 and returns its size.
  (func $load_arg (result i32)
    (local $n i32)
    (local.set $n (call $arg_size))
    (call $arg_copy (i32.const 0x100) (i32.const 0) (local.get $n))
    (local.get $n))

  ;; Writes [n: u8][handle: u32]*n for the capabilities of the current message
  ;; at $p; returns the address after the written bytes.
  (func $write_caps (param $p i32) (result i32)
    (local $n i32) (local $i i32)
    (local.set $n (call $msg_cap_count))
    (i32.store8 (local.get $p) (local.get $n))
    (local.set $p (i32.add (local.get $p) (i32.const 1)))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (local.get $i) (local.get $n)))
        (i32.store (local.get $p) (call $msg_cap_get (local.get $i)))
        (local.set $p (i32.add (local.get $p) (i32.const 4)))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $loop)))
    (local.get $p))

  (func $reply_out (param $end i32)
    (call $reply_append (i32.const 0x8000) (i32.sub (local.get $end) (i32.const 0x8000)))
    (call $reply))

  (func (export "canister_update mint")
    (local $h i32)
    (drop (call $load_arg))
    (local.set $h (call $cap_mint (i64.load (i32.const 0x100))))
    (call $msg_reply_attach_cap (local.get $h))
    (i32.store (i32.const 0x8000) (local.get $h))
    (call $reply_out (i32.const 0x8004)))

  (func (export "canister_update whoami")
    (local $p i32) (local $cs i32)
    (i32.store8 (i32.const 0x8000) (call $msg_badge_present))
    (if (call $msg_badge_present)
      (then (i64.store (i32.const 0x8001) (call $msg_badge)))
      (else (i64.store (i32.const 0x8001) (i64.const 0))))
    (local.set $p (call $write_caps (i32.const 0x8009)))
    (local.set $cs (call $caller_size))
    (call $caller_copy (local.get $p) (i32.const 0) (local.get $cs))
    (call $reply_out (i32.add (local.get $p) (local.get $cs))))

  (func (export "canister_update revoke")
    (drop (call $load_arg))
    (call $cap_revoke (i64.load (i32.const 0x100)))
    (call $reply))

  (func (export "canister_update drop")
    (drop (call $load_arg))
    (call $cap_drop (i32.load (i32.const 0x100)))
    (call $reply))

  (func (export "canister_update cap_target")
    (local $h i32) (local $n i32)
    (drop (call $load_arg))
    (local.set $h (i32.load (i32.const 0x100)))
    (local.set $n (call $cap_target_size (local.get $h)))
    (call $cap_target_copy (local.get $h) (i32.const 0x8000) (i32.const 0) (local.get $n))
    (call $reply_out (i32.add (i32.const 0x8000) (local.get $n))))

  (func (export "canister_update call")
    (local $n i32) (local $flags i32) (local $l i32) (local $m i32)
    (local $callee i32) (local $method i32) (local $payload i32)
    (local.set $n (call $load_arg))
    (local.set $flags (i32.load8_u (i32.const 0x100)))
    (local.set $l (i32.load8_u (i32.const 0x109)))
    (local.set $callee (i32.const 0x10a))
    (local.set $m (i32.load8_u (i32.add (local.get $callee) (local.get $l))))
    (local.set $method (i32.add (i32.add (local.get $callee) (local.get $l)) (i32.const 1)))
    (local.set $payload (i32.add (local.get $method) (local.get $m)))
    (call $call_new
      (local.get $callee) (local.get $l)
      (local.get $method) (local.get $m)
      (i32.const 0) (i32.const 0)   ;; on_reply = table[0], env 0
      (i32.const 1) (i32.const 0))  ;; on_reject = table[1], env 0
    (if (i32.and (local.get $flags) (i32.const 1))
      (then (call $call_with_cap (i32.load (i32.const 0x101)))))
    (if (i32.and (local.get $flags) (i32.const 2))
      (then (call $call_attach_cap (i32.load (i32.const 0x105)))))
    (if (i32.and (local.get $flags) (i32.const 4))
      (then (call $call_suppress_caller)))
    (call $call_data_append
      (local.get $payload)
      (i32.sub (i32.add (i32.const 0x100) (local.get $n)) (local.get $payload)))
    (if (call $call_perform)
      (then (call $trap (i32.const 0) (i32.const 0)))))

  ;; Reply callback: report the capabilities that came with the reply, then
  ;; forward the reply payload.
  (func $on_reply (param $env i32)
    (local $p i32) (local $n i32)
    (local.set $p (call $write_caps (i32.const 0x8000)))
    (local.set $n (call $arg_size))
    (call $arg_copy (local.get $p) (i32.const 0) (local.get $n))
    (call $reply_out (i32.add (local.get $p) (local.get $n))))

  ;; Reject callback: forward the reject message.
  (func $on_reject (param $env i32)
    (local $n i32)
    (local.set $n (call $reject_msg_size))
    (call $reject_msg_copy (i32.const 0x8000) (i32.const 0) (local.get $n))
    (call $reject (i32.const 0x8000) (local.get $n)))
)
