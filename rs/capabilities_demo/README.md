# Capabilities prototype

Kernel-held capabilities for canisters. Each canister has a capability list
(c-list) kept by the replica. Canister code only sees `u32` handles into it.
A capability is `(target canister, badge)`. The badge is chosen by the target
when it mints the capability.

## System API (`ic0`)

| Function | Description |
|---|---|
| `cap_mint(badge: i64) -> i32` | Mint a capability to *this* canister. |
| `cap_drop(h: i32)` | Remove a capability from the c-list. |
| `cap_revoke(badge: i64)` | Revoke every capability to this canister that has this badge. |
| `cap_valid(h: i32) -> i32` | Returns whether `h` is a valid handle. |
| `cap_target_size(h: i32) -> I` / `cap_target_copy(h, dst, off, size)` | The target principal. This is information only and grants no authority. |
| `msg_cap_count() -> i32` / `msg_cap_get(i: i32) -> i32` | Capabilities that arrived with the current request or reply. The system has already installed them in the c-list. |
| `msg_badge_present() -> i32` / `msg_badge() -> i64` | The badge the current request was sent through (update methods only). |
| `call_with_cap(h)` | Send the call under construction through a capability. The callee is replaced by the capability's target. |
| `call_attach_cap(h)` | Transfer a copy of a capability to the callee. |
| `call_suppress_caller()` | The callee sees the anonymous principal as `msg_caller`. |
| `msg_reply_attach_cap(h)` | Transfer a copy of a capability to the caller along with the reply. |

## Run the tests

```bash
cd ../..   # repository root (ic-caps)
MAINNET_ROUTING_TABLE=$PWD/mainnet-routing-table.json CARGO_PROFILE_RELEASE_DEBUG=false \
  cargo build --release -p pocket-ic-server
POCKET_IC_BIN=$PWD/target/release/pocket-ic-server CARGO_PROFILE_RELEASE_DEBUG=false \
  cargo test --release -p ic-capabilities-demo -- --nocapture --test-threads=1
```

You must set `MAINNET_ROUTING_TABLE`. Otherwise the cargo build embeds an
empty placeholder and the server panics on startup. If you built without it,
run `touch rs/pocket_ic_server/build.rs` and rebuild.

The test canister is [`cap_canister.wat`](cap_canister.wat), written by hand.

Two unit tests in `rs/execution_environment` check that incoming capabilities
are installed exactly once when a deterministic time slicing (DTS) execution
is paused, aborted and restarted (`dts_abort_installs_request_capabilities_once`
and `dts_abort_installs_reply_capabilities_once`):

```bash
cargo test --release -p ic-execution-environment --lib -- installs_
```

### Motoko end-to-end test

[`tests/motoko_e2e.rs`](tests/motoko_e2e.rs) runs the samples `Bucket.mo`,
`Transcoder.mo` and `Alice.mo` from `samples/capabilities/` of the Motoko
repository (research-ag/motoko, branch `caps-prototype`). Compile them with
that branch's `moc --experimental-capabilities X.mo -o X.wasm` and point
`MOTOKO_CAPS_WASM_DIR` at the directory holding the three `.wasm` files.
Without it the test is skipped.

[`tests/motoko_stale_stage.rs`](tests/motoko_stale_stage.rs) is a regression
test for stale call staging. It needs `StaleStage.wasm` and `Whoami.wasm` (the
target; from the same samples directory) in `MOTOKO_CAPS_WASM_DIR`.
It stages a capability, returns (or traps) without calling, and checks that the
next message's call carries no badge, no capabilities and the real caller.

[`tests/motoko_parenthetical.rs`](tests/motoko_parenthetical.rs) tests the
call attributes `(with capability = h; attach = [...]; anonymous = b)` with
`Parenthetical.wasm` and `Whoami.wasm`: an `await` in the arguments does not
consume them, `anonymous` hides the caller, and a capability that does not
target the callee traps.

[`tests/motoko_raw_caps.rs`](tests/motoko_raw_caps.rs) tests raw calls with
capabilities (`Prim.callRawWithCaps`) with `RawCaller.wasm`, against
`cap_canister.wat`.

[`tests/motoko_confused_deputy.rs`](tests/motoko_confused_deputy.rs) runs the
confused-deputy demo: the transcoding service once with ACLs (`AclBucket.wasm`,
`AclTranscoder.wasm`) and once with capabilities (`Bucket.wasm`,
`Transcoder.wasm`, `Alice.wasm`), and the attacker `Mallory.wasm` against both.
Stealing Alice's file through the transcoder and overwriting the transcoder's
invoice log succeed with ACLs and fail with capabilities.

All Motoko `.wasm` files can live in the same `MOTOKO_CAPS_WASM_DIR`.

Building `pocket-ic-server` also needs `protoc`, `libunwind-dev` and a `moc`
on `PATH` (for the NNS lifeline canister).

## Prototype limitations

- **Cross-subnet trust.** A capability is a plain `(target, badge)` value
  inside certified streams. A compromised subnet could forge capabilities to
  any target. A production design would add a secret capability ID or holder
  binding.
- **Message encoding.** The new message fields are encoded only when present,
  so the encoding of existing messages is unchanged. There is no
  `CertificationVersion` bump.
- **No cycles charge for c-list storage.** Composite queries and replicated
  queries cannot use capabilities.
- **Reply capabilities.** `msg_reply_attach_cap` must be called in the same
  execution that produces the reply.
