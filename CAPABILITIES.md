# Kernel-held capabilities for IC canisters

Design document · prototype · 2026-11-30

## Summary

The prototype adds object capabilities to Internet Computer canisters as an opt-in extension of the existing actor model, and it works end to end in the replica, PocketIC and Motoko.

- **What it adds:** each canister has a capability list (c-list) held by the replica. A capability is an unforgeable reference `(target canister, badge)`. Canister code only sees `u32` handles into its own c-list.
- **What capabilities do:** a canister can mint capabilities to itself, send calls through them, pass copies along with requests and replies, and revoke them by badge.
- **Why:** authority travels with the request instead of being looked up from the caller's principal, which removes the confused-deputy problem for code that uses it.
- **Status:** a research prototype. It is tested on single- and multi-subnet PocketIC setups, with hand-written Wasm canisters and Motoko canisters. It is not hardened against a compromised subnet (see Limitations).

| Component | Repository and branch | Main entry points |
| --- | --- | --- |
| Replica, PocketIC tests | [research-ag/ic](https://github.com/research-ag/ic/tree/caps-prototype), `caps-prototype` | [`rs/capabilities_demo/`](rs/capabilities_demo/) (README, tests, `cap_canister.wat`) |
| Motoko compiler | [research-ag/motoko](https://github.com/research-ag/motoko/tree/caps-prototype), `caps-prototype` | `samples/capabilities/`, flag `--experimental-capabilities` |

## Motivation

Today a canister decides what a call may do by looking at `msg_caller`, so every deputy that acts for others carries all of its own authority into every call it makes.

Take a transcoding canister that reads a user's video from a storage bucket and writes the result back. With access control lists (ACLs), the bucket must grant the transcoder read and write access, and the transcoder must be told which folders to use. A malicious user can then name someone else's folder, and the transcoder, which has access, writes there for them. This is the confused-deputy problem: the deputy cannot tell its own authority apart from its customer's.

With capabilities the user hands the transcoder exactly two capabilities with the request: read on the source folder and a revocable lease on the output folder. The transcoder calls through those and nothing else, and suppresses its own caller identity so it carries no ambient authority. It cannot be confused into touching another folder, because it never holds a reference to one. When the job ends the user revokes the lease, and the transcoder's copy stops working, wherever it is held.

The Motoko samples `Bucket.mo`, `Transcoder.mo` and `Alice.mo` implement this scenario and run in the end-to-end tests. The next section runs the attack itself against an ACL version and the capability version side by side.

## Confused-deputy demo

The demo builds the transcoding service twice, once with ACLs and once with capabilities, and runs the same two attacks against both. The attacker, Mallory, is an ordinary customer in both versions: she has her own folder and may use the transcoder.

- **ACL version:** `AclBucket.mo` checks the caller's principal against a member list per folder. `AclTranscoder.mo` takes source and destination as paths and accesses both with its own principal, which also covers the folder holding its invoice log.
- **Capability version:** `Bucket.mo` has no caller checks. `Transcoder.mo` takes two folder capabilities plus a file name in each, and keeps its invoice log in a folder of its own, reached through a capability it holds.
- **Attacker:** `Mallory.mo` runs both attacks against both versions. The test is `motoko_confused_deputy.rs`.

| Attack | ACL version | Capability version |
| --- | --- | --- |
| Read Alice's private file through the transcoder | **Succeeds.** Mallory asks for `alice/holiday.mov` to be written to `mallory/loot` and receives the transcoded file, although reading it herself is denied. | **Fails** with "no such file". The only folder capability she can hand over is her own, so the name is looked up there. |
| Overwrite the transcoder's invoice log | **Succeeds.** Mallory names `transcoder/invoices` as the destination, and Alice's invoice entry is lost. | **Has no effect on the log.** The call succeeds, but the file named `invoices` is written to Mallory's own folder; the transcoder's log is untouched and records both jobs. |

Output of `motoko_confused_deputy.rs` (PocketIC, Linux). In the invoice logs, `xp3jw-…` is Mallory, `xu6vt-…` is Alice's canister.

```text
ACL, Mallory reads Alice's file directly: rejected: IC0503: Error from Canister xi2pc-dl777-77777-aaaaq-cai: Canister called `ic0.trap` with message: 'access denied'.
ACL, attack 1 (steal via transcoder): got: transcoded(raw video bytes)
ACL, attack 2 (overwrite invoices): Alice's invoice is gone: "transcoded(mallory's song)job for xp3jw-ot777-77777-aaaaa-cai\n"
capabilities, attack 1 (steal via transcoder): rejected: IC0503: Error from Canister xt7th-zt777-77777-aaaca-cai: Canister called `ic0.trap` with message: 'no such file'.
capabilities, attack 2 (overwrite invoices): log intact: "job for xu6vt-ul777-77777-aaacq-cai\njob for xp3jw-ot777-77777-aaaaa-cai\n"
```

The difference is where the authority for each access comes from. In the ACL version the customer supplies only names, and the transcoder supplies the authority, from its own principal, for any name it is given. In the capability version every name arrives together with the capability it refers to, so the transcoder can reach only what the customer could reach. Its own folder is a capability it never pairs with a name chosen by a customer.

```motoko
// ACL: names only; the authority is the transcoder's own principal.
let ?input = await bucket.get(src) else Prim.trap("no such file");
await bucket.put(dst, transform(input));

// Capabilities: each name comes with the folder capability it refers to.
let ?input = await (with capability = srcCap) folderOf(srcCap).get(src) else Prim.trap("no such file");
await (with capability = dstCap; anonymous = true) folderOf(dstCap).put(dst, transform(input));
```

Neither version needs typed capabilities: the protection comes from how authority travels, not from the type system.

**How Mallory gets her first capability.** No capability is needed to receive one. A plain call to `Bucket.open()` mints a root capability for a new folder and attaches it to the reply. Alice hands capabilities to the transcoder the same way, by attaching them to an ordinary call. A canister that mints capabilities can check identity before it does so, for example against an allowlist, a payment or a controller. After that, authority is passed only as capabilities.

## Model

A capability is the pair `(target, badge)`: `target` is a canister ID, and `badge` is a `u64` chosen by the target when it mints the capability. The replica keeps every capability a canister holds in that canister's c-list, so canister code can never construct, copy or alter one directly.

- **Handles.** Code refers to capabilities through `u32` handles, numbered per canister. A handle that is not in the c-list traps the execution as a contract violation, so handles cannot be forged.
- **Minting.** A canister can mint capabilities only to itself. The badge is its own label for what the holder may do (for example 1 = read-only, 2 = output lease).
- **Invoking.** A call sent through a capability goes to the capability's target, whatever callee the code named. A capability is not tied to a method: a call through it can go to any method of the target. The target reads the badge with `msg_badge` and decides, method by method, what that badge allows. A target that wants a capability for a single method mints a badge with that meaning and enforces it itself. A plain call carries no badge.
- **Transferring.** A capability can be attached to a request or a reply. The receiver gets its own copy, installed in its c-list before its code runs, and finds the new handles with `msg_cap_count` and `msg_cap_get`. The receiver can attach it again to its own calls, so a capability can travel any number of hops. Invoking a capability passes its authority for that one call only: the callee sees the badge but does not receive the capability. Passing authority on is always an explicit attach.
- **Suppressing the caller.** A call can be sent with the caller hidden: the callee sees the anonymous principal, so the call carries only the authority of the capability. The sender is still recorded for routing and the reply.
- **Revocation.** The target revokes by badge. Every capability to it with that badge stops working everywhere, including copies passed on to third parties. A call through a revoked capability is rejected before it reaches the target's code.
- **Dropping.** A holder can remove a capability from its own c-list. This affects only that holder's copy.

Capabilities are an addition, not a replacement. `msg_caller` still works, so a canister can combine both: an ACL for who may obtain a capability, and capabilities for what each request may do.

**Why not Wasm's `externref`?** An `externref` is unforgeable, but it cannot be stored in linear memory and does not survive beyond one execution, so it cannot persist across messages, checkpoints or upgrades. Motoko and Rust keep their data in linear memory and would fall back to table indices, which are integer handles again. Integer handles into a kernel-held table are the standard design: Unix file descriptors, seL4 capability pointers, and the Wasm component model's resource handles. They already grant nothing a canister does not hold.

The transcoder scenario in four steps:

1. Alice calls `Bucket.open()`; the bucket mints a root capability for a new folder and attaches it to the reply.
2. Through the root capability, Alice asks the bucket for a read-only view and a revocable output lease; each arrives as a newly minted capability in a reply.
3. Alice attaches copies of both to `Transcoder.transcode`. The transcoder reads through the first and writes through the second, with its caller suppressed.
4. When the job is done, Alice revokes the lease through the bucket; the transcoder's retained copy stops working.

## System API

Fourteen new `ic0` functions expose the model; `I` is `i32` or `i64` depending on the memory width, as elsewhere in the System API.

| Function | Signature | Allowed in | Effect |
| --- | --- | --- | --- |
| `cap_mint` | `(badge: i64) -> i32` | init, update, system task, reply and reject callbacks | Mint a capability to this canister; returns its handle. |
| `cap_drop` | `(h: i32)` | same as `cap_mint` | Remove a capability from the c-list. |
| `cap_revoke` | `(badge: i64)` | same as `cap_mint` | Revoke every capability to this canister with this badge. |
| `cap_valid` | `(h: i32) -> i32` | any context, queries included | 1 if `h` is in the c-list. |
| `cap_target_size`, `cap_target_copy` | `(h: i32) -> I`, `(h: i32, dst: I, off: I, size: I)` | any context, queries included | The target principal. Information only; it grants no authority. |
| `msg_cap_count`, `msg_cap_get` | `() -> i32`, `(i: i32) -> i32` | update, reply and reject callbacks | Handles of the capabilities that arrived with the current request or reply. |
| `msg_badge_present`, `msg_badge` | `() -> i32`, `() -> i64` | update | The badge the current request was sent through, if any. |
| `call_with_cap` | `(h: i32)` | between `call_new` and `call_perform` | Send the call through `h`: the callee becomes the capability's target. At most once per call. |
| `call_attach_cap` | `(h: i32)` | same as `call_with_cap` | Attach a copy of `h` to the request. |
| `call_suppress_caller` | `()` | same as `call_with_cap` | The callee sees the anonymous principal as caller. |
| `msg_reply_attach_cap` | `(h: i32)` | update, reply and reject callbacks | Attach a copy of `h` to the reply produced by this execution. |

- **Not available:** capabilities are not usable in composite queries, and `call_attach_cap` and `call_suppress_caller` are rejected on calls to the management canister.
- **Cost:** each capability operation is charged 500 instructions, as is `cap_target_copy`. Storage of c-list entries is not charged yet.

## Replica changes

The sandboxed Wasm code never touches the c-list. It reports operations on handles, and the replica resolves them against the real c-list when it applies the execution's changes. A compromised sandbox can therefore only misuse handles its canister already holds.

**Messages.** `Request` gains an optional boxed `RequestCaps` (`invoked_badge`, `attached`, `suppress_caller`). `Response` gains `caps`, the capabilities attached to a reply. Both default to empty, and messages without capabilities are unchanged.

**Encoding.** The new fields are added to the protobuf queue messages (`Request.caps = 11`, `Response.caps = 9`) and as trailing fields of the canonical XNet encoding, written only when non-empty. The existing encoding-compatibility tests still pass, which shows that messages without capabilities encode exactly as before, so there is no `CertificationVersion` bump.

**State.** `SystemState` gains a `CapabilityState`: the c-list (`handle → (target, badge)`), the next handle, the set of revoked badges, and the per-execution context (incoming handles, the invoked badge, reply capabilities). It is persisted in checkpoints as `CanisterStateBits.capabilities = 74`.

**Execution flow.**

1. **Incoming request or reply:** before the code runs, the attached capabilities are installed in the receiver's c-list and the badge is recorded (`begin_message`). In a request, the caller is reported as anonymous when `suppress_caller` is set.
2. **During execution:** the system calls record mints, drops, revokes, and the handles chosen for each outgoing call and the reply. These records are passed across the sandbox boundary (`SystemStateModifications`).
3. **Applying changes:** the replica applies mints, resolves each outgoing call's handles into `RequestCaps` (an invoked capability must target the call's receiver), resolves reply capabilities, applies drops and revokes, then enqueues the requests.
4. **At the target:** before a request through a capability is executed, its badge is checked against the target's revoked set; a revoked one is answered with a `CanisterReject`.

**Deterministic time slicing.** When a long execution is paused, the saved clean state has the incoming capabilities removed again (`undo_begin_message`), and each resume installs them anew. Because the c-list cannot change while the canister is paused, they get the same handles in every slice, and an abort and restart cannot install them twice.

## Motoko surface

The usual way to use a capability in Motoko is a parenthetical on the call, next to `cycles` and `timeout`:

```motoko
let ?input = await (with capability = srcCap) folderOf(srcCap).get(src) else Prim.trap("no such file");
await (with capability = dstCap; anonymous = true) folderOf(dstCap).put(dst, output);
await (with attach = [ro, out]) transcoder.transcode("holiday.mov", "holiday.mp4");
```

- **Flag.** Everything is behind `moc --experimental-capabilities` and only applies when compiling for the IC. Without the flag, no imports or globals are emitted, and the three attribute names stay unrecognised (error M0212 by default).
- **Parenthetical attributes.** `capability : Nat32` invokes, `attach : [Nat32]` transfers copies, and `anonymous : Bool` hides the caller. They are applied after the callee and the arguments are evaluated, immediately before the call, so an `await` in the arguments does not consume them. They are only allowed on calls to actor methods (error M0280 on local `async` functions and `async` blocks, which are self-calls).
- **Typed target check.** `capability` traps unless the capability targets the actor the call is made on, so the call keeps that actor's type and can never be rerouted to a different canister.
- **Raw calls.** `Prim.callRawWithCaps(invoke, attach, suppressCaller, p, m, a) : async (Blob, [Nat32])` takes the same settings as arguments and returns the reply with the handles of the capabilities that came back with it.
- **Other primitives.** `Prim.capMint`, `capDrop`, `capRevoke`, `capValid`, `capTarget`, `msgCaps`, `msgBadge` and `replyAttachCap` map directly onto the System API.
- **No positional staging.** Earlier versions had `Prim.capStage*` functions that set the modifiers for whichever call came next. They were removed, following the precedent of `timeout`, which has no staging function: the parenthetical covers typed calls and `callRawWithCaps` covers raw calls, and staging was the only way user code could leave a modifier behind for an unrelated call. The compiler still clears staged state at the start of every message and callback, as defence in depth.

### Sketch: a typed `Cap<T>` wrapper

Not implemented. A plain Motoko library over the `Nat32` handle, with no compiler or Candid change, could give typed capabilities inside a canister. `T` is an actor type: the interface the holder expects the capability's target to have.

```motoko
type Reader = actor { get : shared Text -> async ?Blob };
type Writer = actor { put : shared (Text, Blob) -> async () };

// T appears in a field, so Cap<Reader> and Cap<Writer> are different types.
// (A bare alias `type Cap<T> = Nat32` would make them all the same type.)
type Cap<T> = { handle : Nat32; target : T };

// The one unchecked step: claim that the target implements T.
func cap<T>(h : Nat32) : Cap<T> =
  { handle = h; target = Prim.actorOfPrincipal<T>(Prim.capTarget(h)) };

// Receiving: still positional, but typed from here on.
let src = cap<Reader>(Prim.msgCaps()[0]);
let dst = cap<Writer>(Prim.msgCaps()[1]);

// Calling: the actor and the handle can no longer be mixed up.
let ?input = await (with capability = src.handle) src.target.get(name) else Prim.trap("no such file");
```

- **What it gives.** A `Cap<Reader>` cannot be passed where a `Cap<Writer>` is expected, and calling a method the target type lacks does not compile. Because the actor comes from the capability, the runtime check "does not target the callee" can no longer fail. Facets come for free: by subtyping, `Cap<actor { get; put }>` is a subtype of `Cap<actor { get }>`, although the target still enforces the rights through the badge.
- **Limits.** `T` is a claim, checked once in `cap<T>`, as with `actorOfPrincipal` today. Received capabilities are still found by position in `msgCaps()`. A call still needs the pattern `(with capability = c.handle) c.target.m(...)`; writing `c.m(...)` directly would need compiler support. Other canisters see nothing of it, because their Candid interface is unchanged.

## Compatibility and opt-in

Existing canisters, tools and messages are unaffected: capabilities are new System API imports, and a canister that does not import them behaves exactly as before.

- **Canisters opt in** by importing the new functions; there is no global switch. A canister with capabilities can call one without, and the other way round: plain calls carry no badge, and a callee that never reads `msg_cap_count` simply ignores attached capabilities.
- **`msg_caller` is unchanged** except when the sender asks for suppression, in which case the callee sees the anonymous principal, as for an anonymous ingress message.
- **Wire format** for messages without capabilities is byte-for-byte unchanged in both the protobuf and the canonical encoding.
- **Subnets.** In the prototype every subnet runs the new code. A production rollout would need a replica version that understands the new fields on all subnets before any canister sends them, as with any message-format change.
- **Motoko** programs compiled without the flag produce the same Wasm as before.

## Testing

Every behaviour in this document is covered by a test that passes on the current branches; the PocketIC tests run against a `pocket-ic-server` built from the prototype.

| Test | Canisters | What it shows |
| --- | --- | --- |
| `capabilities.rs`: single subnet, across three subnets | `cap_canister.wat` (hand-written Wasm) | Mint and return with a reply; invoke with badge; suppressed caller; delegation to a third canister; forged handle traps; revocation reaches delegated copies; another badge survives; drop. Across subnets the capabilities travel through certified XNet streams. |
| `capabilities.rs`: `badge_requires_capability` | `cap_canister.wat` | An ingress call carries no badge and no capabilities. |
| `motoko_e2e.rs`: single subnet, across subnets | `Bucket.mo`, `Transcoder.mo`, `Alice.mo` | The transcoder scenario: a read-only capability and a revocable output lease; after revocation the transcoder's retained lease is rejected. |
| `motoko_confused_deputy.rs` | `AclBucket.mo`, `AclTranscoder.mo`, `Mallory.mo`, `Bucket.mo`, `Transcoder.mo`, `Alice.mo` | The confused-deputy demo: both of Mallory's attacks succeed against the ACL version and fail against the capability version. |
| `motoko_parenthetical.rs` | `Parenthetical.mo`, `Whoami.mo` | An `await` in the arguments does not consume the attributes; `anonymous` works; a capability for another canister traps; nothing leaks into a later call. |
| `motoko_raw_caps.rs` | `RawCaller.mo`, `cap_canister.wat` | `callRawWithCaps`: reply capabilities, invoke with a bogus callee, suppression, attach. |
| `dts_abort_installs_{request,reply}_capabilities_once` | WAT, unit tests in `execution_environment` | Pausing, aborting and restarting twice installs each incoming capability once, with stable handles. Fails without the fix. |
| `moc` tests `caps-par-local`, `caps-par-noflag` | Motoko | M0280 on self-calls, type errors on attribute values, and unchanged behaviour without the flag. |
| Canonical encoding compatibility (91 tests) | none | Messages without capabilities encode exactly as before. |

## Limitations and open questions

The largest gap is cross-subnet trust: a compromised subnet can forge any capability in the system, which this prototype deliberately leaves open.

**Limitations**

- **Cross-subnet forgery.** A capability travels as a plain `(target, badge)` value, and the receiving subnet has nothing to check it against. A compromised subnet can send calls with any badge to any canister on any subnet, and attach forged capabilities to any message; only the sender must be one of its own canisters. Today such a subnet can only act as its own canisters, so this widens what one bad subnet can do.
- **No storage charge.** C-list entries are not charged for, so a canister can grow its c-list, or another canister's by attaching capabilities, without paying.
- **No queries.** Capabilities cannot be used in composite queries, and a query cannot read the badge.
- **Reply capabilities** must be attached in the same execution that produces the reply.
- **Silent revocation.** A holder learns that a capability was revoked only when a call through it is rejected. This is by design, as in classic capability systems.
- **Untyped handles in Motoko.** A received capability is a `Nat32` found by position in `msgCaps()`. Nothing ties it to a method argument or to the interface of its target. A typed wrapper inside a canister is sketched under Motoko surface. This costs convenience and lets mistakes in the holder's own code compile, but it is not a security gap: the target enforces the rights through the badge.

**Open questions**

- **Unforgeable identities.** The simplest fix is a random 128-bit ID per minted capability, stored with the target and checked on every invocation. A compromised subnet could then only misuse capabilities it has seen. Holder binding would close that gap too, but needs transfer bookkeeping at the target. Which is worth its cost?
- **Who pays for c-list storage**, and should incoming capabilities count against the receiver's memory?
- **Capabilities in Candid.** Should a capability be a Candid value inside the arguments, so a method signature can say what it expects? Since a capability covers every method of its target, it would in effect be Candid's existing `service` reference type with authority attached, possibly narrowed to the methods the target honours for that badge (a facet). A `func` reference (principal plus method) matches only the special case of a badge the target restricts to one method. It would also give Motoko a typed `Cap<actor {…}>`. Such a type describes only the target's interface. It cannot tell apart two canisters with the same interface (a ckBTC and a ckETH ledger, or a real and a fake one), it cannot express the rights carried by the badge, and the replica cannot check that the target really implements it. The gain is convenience and catching mistakes in the holder's own code, not security.

## Next steps

The next step is review of this design, before more features are built on it.

1. Share this document for feedback with people who know the replica and the Motoko compiler.
2. Choose a fix for cross-subnet forgery, and a storage charge for c-list entries.
3. Design typed capabilities: a Candid representation and a Motoko `Cap<actor {…}>` type. This improves convenience, not security, so it comes after the forgery fix and the storage charge.
4. Draft the System API additions in the style of the IC interface specification.
