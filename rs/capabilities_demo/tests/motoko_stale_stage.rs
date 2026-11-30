//! Capabilities prototype: regression test for stale call staging in Motoko.
//!
//! Wasm globals persist between messages, so call modifiers staged with
//! `Prim.capStage*` but never consumed must be discarded by the compiler at the
//! start of every message. Otherwise a forgotten capability would be attached
//! to an unrelated later call (a confused-deputy hole).
//!
//! Uses `StaleStage.mo` from `samples/capabilities/` of the Motoko repository
//! (branch `caps-prototype`), compiled with
//! `moc --experimental-capabilities StaleStage.mo -o StaleStage.wasm` into the
//! directory given by `MOTOKO_CAPS_WASM_DIR` (skipped if unset). The target is
//! `Whoami.mo` from the same directory (compiled the same way): typed calls
//! are needed, because `Prim.call_raw` is itself an `async` function (a
//! self-call) and would consume the stage itself.

use candid::{Decode, Encode, Principal};
use pocket_ic::{PocketIc, PocketIcBuilder};
use std::path::{Path, PathBuf};

const ENV_WASM_DIR: &str = "MOTOKO_CAPS_WASM_DIR";

fn user() -> Principal {
    Principal::from_slice(&[0xAB; 29])
}

fn install(pic: &PocketIc, dir: &Path, name: &str) -> Principal {
    let path = dir.join(format!("{name}.wasm"));
    let wasm = std::fs::read(&path).unwrap_or_else(|e| panic!("cannot read {path:?}: {e}"));
    let id = pic.create_canister();
    pic.add_cycles(id, 10_000_000_000_000);
    pic.install_canister(id, wasm, Encode!().unwrap(), None);
    id
}

/// Decoded reply of `StaleStage.mo`'s methods (a tuple relayed from `Whoami.mo`'s `whoami`).
#[derive(Debug, PartialEq)]
struct WhoAmI {
    badge: Option<u64>,
    caps: usize,
    caller: Principal,
}

fn decode_whoami(bytes: &[u8]) -> WhoAmI {
    let (badge, caps, caller) = Decode!(bytes, (Option<u64>, candid::Nat, Principal)).unwrap();
    WhoAmI {
        badge,
        caps: caps.0.try_into().unwrap(),
        caller,
    }
}

fn call_blob(pic: &PocketIc, canister: Principal, method: &str, target: Principal) -> WhoAmI {
    let r = pic
        .update_call(canister, user(), method, Encode!(&target).unwrap())
        .unwrap_or_else(|e| panic!("{method}: {e:?}"));
    decode_whoami(&r)
}

fn call_unit(pic: &PocketIc, canister: Principal, method: &str) -> Result<(), String> {
    pic.update_call(canister, user(), method, Encode!().unwrap())
        .map(|r| Decode!(&r, ()).unwrap())
        .map_err(|e| e.reject_message)
}

#[test]
fn stale_staging_does_not_leak_into_later_messages() {
    let Some(dir) = std::env::var_os(ENV_WASM_DIR).map(PathBuf::from) else {
        eprintln!("{ENV_WASM_DIR} not set: skipping the stale-staging test");
        return;
    };
    let pic = PocketIcBuilder::new().with_application_subnet().build();

    let target = install(&pic, &dir, "Whoami");
    let stale = install(&pic, &dir, "StaleStage");

    let plain = WhoAmI {
        badge: None,
        caps: 0,
        caller: stale,
    };

    // Obtain a capability (badge 7) to the target.
    pic.update_call(stale, user(), "getCap", Encode!(&target).unwrap())
        .unwrap();

    // Control: staging right before a call applies to that call.
    let w = call_blob(&pic, stale, "stagedWhoami", target);
    assert_eq!(w.badge, Some(7), "control: staged invoke must apply");
    assert_eq!(w.caps, 1, "control: staged attach must apply");
    assert_eq!(w.caller, stale);

    // Stage (invoke + attach + suppress caller), return without calling...
    call_unit(&pic, stale, "stageAndReturn").unwrap();
    // ... the next message's plain call must carry nothing.
    let w = call_blob(&pic, stale, "plainWhoami", target);
    assert_eq!(w, plain, "modifiers staged in an earlier message leaked");

    // Same after a trap with modifiers staged (globals are rolled back by the
    // trap, but the entry reset must hold regardless).
    let err = call_unit(&pic, stale, "stageAndTrap").unwrap_err();
    assert!(err.contains("trapping with modifiers staged"), "{err}");
    let w = call_blob(&pic, stale, "plainWhoami", target);
    assert_eq!(w, plain);

    // A call made in a reply callback starts with nothing staged.
    let w = call_blob(&pic, stale, "stageAwaitThenPlain", target);
    assert_eq!(w, plain);
    println!("stale staging: no leak into later messages");
}
