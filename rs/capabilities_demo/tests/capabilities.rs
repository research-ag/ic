//! Capabilities prototype: end-to-end tests against a PocketIC server built
//! from this branch (set `POCKET_IC_BIN` to its path).
//!
//! All canisters run the same hand-written Wasm module (`cap_canister.wat`).

use candid::Principal;
use pocket_ic::{PocketIc, PocketIcBuilder, RejectResponse};

const FLAG_INVOKE: u8 = 1;
const FLAG_ATTACH: u8 = 2;
const FLAG_SUPPRESS_CALLER: u8 = 4;

fn wasm() -> Vec<u8> {
    wat::parse_file(concat!(env!("CARGO_MANIFEST_DIR"), "/cap_canister.wat")).unwrap()
}

fn install(pic: &PocketIc, subnet: Option<candid::Principal>) -> Principal {
    let id = match subnet {
        Some(subnet) => pic.create_canister_on_subnet(None, None, subnet),
        None => pic.create_canister(),
    };
    pic.add_cycles(id, 10_000_000_000_000);
    pic.install_canister(id, wasm(), vec![], None);
    id
}

/// Encodes a `call` spec (see `cap_canister.wat`).
fn call_spec(
    flags: u8,
    invoke: u32,
    attach: u32,
    callee: Principal,
    method: &str,
    payload: &[u8],
) -> Vec<u8> {
    let mut v = vec![flags];
    v.extend(invoke.to_le_bytes());
    v.extend(attach.to_le_bytes());
    let callee = callee.as_slice();
    v.push(callee.len() as u8);
    v.extend(callee);
    v.push(method.len() as u8);
    v.extend(method.as_bytes());
    v.extend(payload);
    v
}

/// Decoded result of `call`: the capability handles that came back with the
/// reply (installed in the caller's c-list) and the callee's reply payload.
#[derive(Debug)]
struct CallResult {
    caps: Vec<u32>,
    payload: Vec<u8>,
}

fn decode_caps(bytes: &[u8]) -> (Vec<u32>, &[u8]) {
    let n = bytes[0] as usize;
    let caps = (0..n)
        .map(|i| u32::from_le_bytes(bytes[1 + 4 * i..5 + 4 * i].try_into().unwrap()))
        .collect();
    (caps, &bytes[1 + 4 * n..])
}

fn decode_call(bytes: Vec<u8>) -> CallResult {
    let (caps, payload) = decode_caps(&bytes);
    CallResult {
        caps,
        payload: payload.to_vec(),
    }
}

/// Decoded reply of `whoami`.
#[derive(Debug, PartialEq)]
struct WhoAmI {
    badge: Option<u64>,
    caps: Vec<u32>,
    caller: Principal,
}

fn decode_whoami(bytes: &[u8]) -> WhoAmI {
    let badge = (bytes[0] == 1).then(|| u64::from_le_bytes(bytes[1..9].try_into().unwrap()));
    let (caps, caller) = decode_caps(&bytes[9..]);
    WhoAmI {
        badge,
        caps,
        caller: Principal::from_slice(caller),
    }
}

fn user() -> Principal {
    Principal::from_slice(&[0xAB; 29])
}

/// Makes `from` perform an inter-canister call described by the arguments.
fn call(
    pic: &PocketIc,
    from: Principal,
    flags: u8,
    invoke: u32,
    attach: u32,
    callee: Principal,
    method: &str,
    payload: &[u8],
) -> Result<CallResult, RejectResponse> {
    pic.update_call(
        from,
        user(),
        "call",
        call_spec(flags, invoke, attach, callee, method, payload),
    )
    .map(decode_call)
}

/// Makes `from` call `whoami` through its capability `handle`. The callee
/// given to `call_new` is deliberately bogus (the anonymous principal): the
/// replica routes the call to the capability's target.
fn invoke_whoami(
    pic: &PocketIc,
    from: Principal,
    handle: u32,
    extra_flags: u8,
) -> Result<WhoAmI, RejectResponse> {
    call(
        pic,
        from,
        FLAG_INVOKE | extra_flags,
        handle,
        0,
        Principal::anonymous(),
        "whoami",
        &[],
    )
    .map(|r| decode_whoami(&r.payload))
}

/// Makes `holder` obtain a capability to `target` with the given badge (by
/// calling `target.mint`). Returns the handle in `holder`'s c-list.
fn obtain_cap(pic: &PocketIc, holder: Principal, target: Principal, badge: u64) -> u32 {
    let r = call(pic, holder, 0, 0, 0, target, "mint", &badge.to_le_bytes()).unwrap();
    assert_eq!(r.caps.len(), 1, "mint reply should carry one capability");
    r.caps[0]
}

fn run_scenario(pic: &PocketIc, target: Principal, holder: Principal, third: Principal) {
    // 1. The holder obtains a capability to the target (returned with a reply).
    let h = obtain_cap(pic, holder, target, 7);
    println!("holder got capability handle {h} to {target} (badge 7)");

    // The capability's target can be inspected (informational only).
    let t = pic
        .update_call(holder, user(), "cap_target", h.to_le_bytes().to_vec())
        .unwrap();
    assert_eq!(Principal::from_slice(&t), target);

    // 2. Invoking through the capability: the target sees the badge.
    let w = invoke_whoami(pic, holder, h, 0).unwrap();
    assert_eq!(w.badge, Some(7));
    assert_eq!(w.caller, holder);
    println!("invoke via capability: {w:?}");

    // A plain call by principal carries no badge.
    let r = call(pic, holder, 0, 0, 0, target, "whoami", &[]).unwrap();
    assert_eq!(decode_whoami(&r.payload).badge, None);

    // 3. Suppressing the caller: the target sees the anonymous principal, so
    // the call carries only the authority of the capability.
    let w = invoke_whoami(pic, holder, h, FLAG_SUPPRESS_CALLER).unwrap();
    assert_eq!(w.badge, Some(7));
    assert_eq!(w.caller, Principal::anonymous());
    println!("invoke with suppressed caller: {w:?}");

    // 4. Delegation: the holder passes the capability to a third canister,
    // which has never heard of the target, and which can then use it.
    let r = call(pic, holder, FLAG_ATTACH, 0, h, third, "whoami", &[]).unwrap();
    let w = decode_whoami(&r.payload);
    assert_eq!(w.caps.len(), 1);
    let h3 = w.caps[0];
    println!("third party received capability handle {h3}");
    let w = invoke_whoami(pic, third, h3, 0).unwrap();
    assert_eq!(w.badge, Some(7));
    assert_eq!(w.caller, third);

    // 5. Capabilities cannot be forged: an unknown handle traps.
    let err = invoke_whoami(pic, third, h3 + 1000, 0).unwrap_err();
    assert!(
        err.reject_message.contains("invalid capability handle"),
        "{err:?}"
    );
    println!("forged handle rejected: {}", err.reject_message);

    // 6. A second, independently revocable capability.
    let h_other = obtain_cap(pic, holder, target, 8);

    // 7. Revocation (by the target): all capabilities with badge 7 stop
    // working, everywhere, including the delegated copy.
    pic.update_call(target, user(), "revoke", 7_u64.to_le_bytes().to_vec())
        .unwrap();
    let err = invoke_whoami(pic, holder, h, 0).unwrap_err();
    assert!(err.reject_message.contains("revoked"), "{err:?}");
    let err = invoke_whoami(pic, third, h3, 0).unwrap_err();
    assert!(err.reject_message.contains("revoked"), "{err:?}");
    println!("after revocation: {}", err.reject_message);
    // ... but badge 8 still works.
    assert_eq!(
        invoke_whoami(pic, holder, h_other, 0).unwrap().badge,
        Some(8)
    );

    // 8. Dropping a capability removes it from the c-list.
    pic.update_call(holder, user(), "drop", h_other.to_le_bytes().to_vec())
        .unwrap();
    let err = invoke_whoami(pic, holder, h_other, 0).unwrap_err();
    assert!(
        err.reject_message.contains("invalid capability handle"),
        "{err:?}"
    );
}

#[test]
fn capabilities_single_subnet() {
    let pic = PocketIcBuilder::new().with_application_subnet().build();
    let target = install(&pic, None);
    let holder = install(&pic, None);
    let third = install(&pic, None);
    run_scenario(&pic, target, holder, third);
}

#[test]
fn capabilities_across_subnets() {
    let pic = PocketIcBuilder::new()
        .with_application_subnet()
        .with_application_subnet()
        .with_application_subnet()
        .build();
    let subnets = pic.topology().get_app_subnets();
    // Target, holder and third party each on their own subnet: capabilities
    // travel through certified XNet streams.
    let target = install(&pic, Some(subnets[0]));
    let holder = install(&pic, Some(subnets[1]));
    let third = install(&pic, Some(subnets[2]));
    run_scenario(&pic, target, holder, third);
}

#[test]
fn badge_requires_capability() {
    let pic = PocketIcBuilder::new().with_application_subnet().build();
    let canister = install(&pic, None);
    // An ingress message is not sent through a capability.
    let w = decode_whoami(&pic.update_call(canister, user(), "whoami", vec![]).unwrap());
    assert_eq!(
        w,
        WhoAmI {
            badge: None,
            caps: vec![],
            caller: user()
        }
    );
}
