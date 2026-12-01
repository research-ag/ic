//! Capabilities prototype: raw calls with capabilities from Motoko
//! (`Prim.callRawWithCaps`).
//!
//! Uses `RawCaller.mo` from `samples/capabilities/` of the Motoko repository
//! (branch `caps-prototype`), compiled with
//! `moc --experimental-capabilities RawCaller.mo -o RawCaller.wasm` into the
//! directory given by `MOTOKO_CAPS_WASM_DIR` (skipped if unset). The target is
//! the hand-written `cap_canister.wat`, which only speaks raw bytes.

use candid::{Decode, Encode, Nat, Principal};
use pocket_ic::{PocketIc, PocketIcBuilder};
use std::path::PathBuf;

const ENV_WASM_DIR: &str = "MOTOKO_CAPS_WASM_DIR";

fn user() -> Principal {
    Principal::from_slice(&[0xAB; 29])
}

fn install(pic: &PocketIc, wasm: Vec<u8>, arg: Vec<u8>) -> Principal {
    let id = pic.create_canister();
    pic.add_cycles(id, 10_000_000_000_000);
    pic.install_canister(id, wasm, arg, None);
    id
}

/// Decoded raw reply of `cap_canister.wat`'s `whoami`.
#[derive(Debug, PartialEq)]
struct WhoAmI {
    badge: Option<u64>,
    caps: usize,
    caller: Principal,
}

fn decode_whoami(bytes: &[u8]) -> WhoAmI {
    let badge = (bytes[0] == 1).then(|| u64::from_le_bytes(bytes[1..9].try_into().unwrap()));
    let n = bytes[9] as usize;
    WhoAmI {
        badge,
        caps: n,
        caller: Principal::from_slice(&bytes[10 + 4 * n..]),
    }
}

fn whoami(pic: &PocketIc, canister: Principal, method: &str, arg: Vec<u8>) -> WhoAmI {
    let r = pic
        .update_call(canister, user(), method, arg)
        .unwrap_or_else(|e| panic!("{method}: {e:?}"));
    decode_whoami(&Decode!(&r, Vec<u8>).unwrap())
}

#[test]
fn raw_calls_with_capabilities() {
    let Some(dir) = std::env::var_os(ENV_WASM_DIR).map(PathBuf::from) else {
        eprintln!("{ENV_WASM_DIR} not set: skipping the raw-call test");
        return;
    };
    let pic = PocketIcBuilder::new().with_application_subnet().build();

    let target_wasm =
        wat::parse_file(concat!(env!("CARGO_MANIFEST_DIR"), "/cap_canister.wat")).unwrap();
    let target = install(&pic, target_wasm, vec![]);
    let path = dir.join("RawCaller.wasm");
    let wasm = std::fs::read(&path).unwrap_or_else(|e| panic!("cannot read {path:?}: {e}"));
    let caller = install(&pic, wasm, Encode!().unwrap());

    // The capability attached to the raw reply reaches the Motoko caller.
    let r = pic
        .update_call(caller, user(), "getCap", Encode!(&target).unwrap())
        .unwrap();
    assert_eq!(Decode!(&r, Nat).unwrap(), Nat::from(1_u32));

    // Invoke through the capability (callee replaced by the target).
    let w = whoami(&pic, caller, "invokeWhoami", Encode!(&false).unwrap());
    assert_eq!(
        w,
        WhoAmI {
            badge: Some(7),
            caps: 0,
            caller
        }
    );
    println!("raw invoke via capability: {w:?}");

    // Invoke with the caller suppressed.
    let w = whoami(&pic, caller, "invokeWhoami", Encode!(&true).unwrap());
    assert_eq!(w.badge, Some(7));
    assert_eq!(w.caller, Principal::anonymous());

    // Attach a copy of the capability to a plain raw call.
    let w = whoami(&pic, caller, "attachWhoami", Encode!(&target).unwrap());
    assert_eq!(
        w,
        WhoAmI {
            badge: None,
            caps: 1,
            caller
        }
    );

    // A plain `call_raw` carries nothing.
    let w = whoami(&pic, caller, "plainWhoami", Encode!(&target).unwrap());
    assert_eq!(
        w,
        WhoAmI {
            badge: None,
            caps: 0,
            caller
        }
    );
    println!("raw calls with capabilities: ok");
}
