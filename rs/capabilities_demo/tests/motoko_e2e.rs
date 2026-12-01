//! Capabilities prototype: end-to-end test with canisters written in Motoko.
//!
//! The canisters are the samples `Bucket.mo`, `Transcoder.mo` and `Alice.mo`
//! from `samples/capabilities/` of the Motoko repository (branch
//! `caps-prototype`), compiled with
//!
//! ```text
//! moc --experimental-capabilities Bucket.mo -o Bucket.wasm   # etc.
//! ```
//!
//! Set `MOTOKO_CAPS_WASM_DIR` to the directory containing `Bucket.wasm`,
//! `Transcoder.wasm` and `Alice.wasm`. Without it the test is skipped (with a
//! message), as building the Wasm requires the Motoko toolchain.

use candid::{Decode, Encode, Principal};
use pocket_ic::{PocketIc, PocketIcBuilder};
use std::path::{Path, PathBuf};

const ENV_WASM_DIR: &str = "MOTOKO_CAPS_WASM_DIR";

fn wasm_dir() -> Option<PathBuf> {
    match std::env::var_os(ENV_WASM_DIR) {
        Some(dir) => Some(PathBuf::from(dir)),
        None => {
            eprintln!("{ENV_WASM_DIR} not set: skipping the Motoko end-to-end test");
            None
        }
    }
}

fn install(pic: &PocketIc, subnet: Option<Principal>, dir: &Path, name: &str) -> Principal {
    let path = dir.join(format!("{name}.wasm"));
    let wasm = std::fs::read(&path).unwrap_or_else(|e| panic!("cannot read {path:?}: {e}"));
    let id = match subnet {
        Some(subnet) => pic.create_canister_on_subnet(None, None, subnet),
        None => pic.create_canister(),
    };
    pic.add_cycles(id, 10_000_000_000_000);
    pic.install_canister(id, wasm, Encode!().unwrap(), None);
    id
}

fn user() -> Principal {
    Principal::from_slice(&[0xAB; 29])
}

fn run_scenario(pic: &PocketIc, bucket: Principal, transcoder: Principal, alice: Principal) {
    // Without a capability, the bucket's folder methods trap: an ingress
    // message is not sent through a capability, so there is no badge.
    let err = pic
        .update_call(
            bucket,
            user(),
            "put",
            Encode!(&"holiday.mov", &b"forged".to_vec()).unwrap(),
        )
        .unwrap_err();
    assert!(
        err.reject_message
            .contains("this method requires a folder capability"),
        "{err:?}"
    );
    let err = pic
        .update_call(bucket, user(), "get", Encode!(&"holiday.mov").unwrap())
        .unwrap_err();
    assert!(
        err.reject_message
            .contains("this method requires a folder capability"),
        "{err:?}"
    );
    println!(
        "put/get without capability rejected: {}",
        err.reject_message
    );

    // Alice opens a folder (gets its root capability) and uploads a file.
    let r = pic
        .update_call(alice, user(), "setup", Encode!(&bucket).unwrap())
        .unwrap();
    Decode!(&r, ()).unwrap();

    // The transcoder has not been given anything yet.
    let r = pic
        .update_call(transcoder, user(), "probeLease", Encode!().unwrap())
        .unwrap();
    assert_eq!(Decode!(&r, String).unwrap(), "no lease");

    // Calling the transcoder directly, without capabilities, does not work.
    let err = pic
        .update_call(
            transcoder,
            user(),
            "transcode",
            Encode!(&"holiday.mov", &"holiday.mp4").unwrap(),
        )
        .unwrap_err();
    assert!(
        err.reject_message
            .contains("expected two folder capabilities"),
        "{err:?}"
    );

    // Alice delegates the job: a read-only view and a revocable output lease.
    let r = pic
        .update_call(alice, user(), "runJob", Encode!(&transcoder).unwrap())
        .unwrap();
    let out = Decode!(&r, Option<Vec<u8>>).unwrap();
    let out = out.expect("transcoded file not found in Alice's folder");
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "transcoded(raw video bytes)"
    );
    println!("runJob result: transcoded(raw video bytes)");

    // The transcoder kept its copy of the output lease, but Alice revoked the
    // lease after the job: writing through it is rejected by the replica.
    let r = pic
        .update_call(transcoder, user(), "probeLease", Encode!().unwrap())
        .unwrap();
    let msg = Decode!(&r, String).unwrap();
    assert!(
        msg.contains("has been revoked"),
        "lease still usable: {msg}"
    );
    println!("transcoder's retained lease: {msg}");

    // Alice's own root capability still works (a second job succeeds).
    let r = pic
        .update_call(alice, user(), "runJob", Encode!(&transcoder).unwrap())
        .unwrap();
    assert!(Decode!(&r, Option<Vec<u8>>).unwrap().is_some());
}

#[test]
fn motoko_capabilities_single_subnet() {
    let Some(dir) = wasm_dir() else { return };
    let pic = PocketIcBuilder::new().with_application_subnet().build();
    let bucket = install(&pic, None, &dir, "Bucket");
    let transcoder = install(&pic, None, &dir, "Transcoder");
    let alice = install(&pic, None, &dir, "Alice");
    run_scenario(&pic, bucket, transcoder, alice);
}

#[test]
fn motoko_capabilities_across_subnets() {
    let Some(dir) = wasm_dir() else { return };
    let pic = PocketIcBuilder::new()
        .with_application_subnet()
        .with_application_subnet()
        .with_application_subnet()
        .build();
    let subnets = pic.topology().get_app_subnets();
    let bucket = install(&pic, Some(subnets[0]), &dir, "Bucket");
    let transcoder = install(&pic, Some(subnets[1]), &dir, "Transcoder");
    let alice = install(&pic, Some(subnets[2]), &dir, "Alice");
    run_scenario(&pic, bucket, transcoder, alice);
}
