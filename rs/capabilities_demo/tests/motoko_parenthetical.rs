//! Capabilities prototype: the Motoko parenthetical call attributes
//! `(with capability = h; attach = [...]; anonymous = b) actor.method(args)`.
//!
//! Uses `Parenthetical.mo` and `Whoami.mo` (the target) from
//! `samples/capabilities/` of the Motoko repository (branch
//! `caps-prototype`), compiled with `moc --experimental-capabilities X.mo -o
//! X.wasm` into the directory given by `MOTOKO_CAPS_WASM_DIR` (skipped if
//! unset).

use candid::{Encode, Nat, Principal};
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

type WhoAmI = (Option<u64>, Nat, Principal);

/// Calls `method(arg)` and decodes the reply. The Motoko methods return
/// tuples as Candid argument lists (several values), so `R` is decoded as one.
fn call<R: for<'a> candid::utils::ArgumentDecoder<'a>>(
    pic: &PocketIc,
    canister: Principal,
    method: &str,
    arg: Principal,
) -> Result<R, String> {
    pic.update_call(canister, user(), method, Encode!(&arg).unwrap())
        .map(|r| candid::decode_args::<R>(&r).unwrap())
        .map_err(|e| e.reject_message)
}

#[test]
fn parenthetical_capability_attributes() {
    let Some(dir) = std::env::var_os(ENV_WASM_DIR).map(PathBuf::from) else {
        eprintln!("{ENV_WASM_DIR} not set: skipping the parenthetical test");
        return;
    };
    let pic = PocketIcBuilder::new().with_application_subnet().build();
    let target = install(&pic, &dir, "Whoami");
    let other = install(&pic, &dir, "Whoami");
    let par = install(&pic, &dir, "Parenthetical");

    call::<()>(&pic, par, "getCap", target).unwrap();

    // An `await` in the arguments does not consume the attributes: the inner
    // call is plain, the annotated one carries badge 7 and one capability.
    let (inner_badge, badge, caps, caller): (Option<u64>, Option<u64>, Nat, Principal) =
        call(&pic, par, "awaitInArgs", target).unwrap();
    assert_eq!(
        inner_badge, None,
        "the inner call in the arguments must be plain"
    );
    assert_eq!(badge, Some(7));
    assert_eq!(caps, Nat::from(1_u32));
    assert_eq!(caller, par);

    // `anonymous = true`.
    let w: WhoAmI = call(&pic, par, "anonymousCall", target).unwrap();
    assert_eq!(w, (Some(7), Nat::from(0_u32), Principal::anonymous()));

    // A capability that targets another canister than the callee traps.
    let err = call::<WhoAmI>(&pic, par, "wrongTarget", other).unwrap_err();
    assert!(err.contains("does not target the callee"), "{err}");

    // Nothing leaks into a later plain call.
    let w: WhoAmI = call(&pic, par, "plainCall", target).unwrap();
    assert_eq!(w, (None, Nat::from(0_u32), par));
    println!("parenthetical capability attributes: ok");
}
