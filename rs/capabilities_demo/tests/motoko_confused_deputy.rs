//! Capabilities prototype: the confused deputy, side by side.
//!
//! The same transcoding service is built twice, from samples in
//! `samples/capabilities/` of the Motoko repository (branch `caps-prototype`):
//!
//! - ACL world: `AclBucket.mo` (checks the caller's principal per folder) and
//!   `AclTranscoder.mo` (names files by path, acts with its own authority);
//! - capability world: `Bucket.mo` (no caller checks) and `Transcoder.mo` (acts
//!   only through the capabilities it is handed), with `Alice.mo` as customer.
//!
//! `Mallory.mo`, an ordinary customer, runs the same two attacks in both:
//! stealing Alice's file through the transcoder, and overwriting the
//! transcoder's invoice log. Both succeed with ACLs and fail with capabilities.
//!
//! Compile each with `moc --experimental-capabilities X.mo -o X.wasm` into the
//! directory given by `MOTOKO_CAPS_WASM_DIR` (skipped if unset).

use candid::{Decode, Encode, Principal};
use pocket_ic::{PocketIc, PocketIcBuilder};
use std::path::{Path, PathBuf};

const ENV_WASM_DIR: &str = "MOTOKO_CAPS_WASM_DIR";

fn alice_user() -> Principal {
    Principal::from_slice(&[0xA1; 29])
}

fn install(pic: &PocketIc, dir: &Path, name: &str) -> Principal {
    let path = dir.join(format!("{name}.wasm"));
    let wasm = std::fs::read(&path).unwrap_or_else(|e| panic!("cannot read {path:?}: {e}"));
    let id = pic.create_canister();
    pic.add_cycles(id, 10_000_000_000_000);
    pic.install_canister(id, wasm, Encode!().unwrap(), None);
    id
}

fn update(
    pic: &PocketIc,
    canister: Principal,
    sender: Principal,
    method: &str,
    arg: Vec<u8>,
) -> Vec<u8> {
    pic.update_call(canister, sender, method, arg)
        .unwrap_or_else(|e| panic!("{method}: {e:?}"))
}

fn text(pic: &PocketIc, canister: Principal, method: &str, arg: Vec<u8>) -> String {
    Decode!(&update(pic, canister, alice_user(), method, arg), String).unwrap()
}

#[test]
fn confused_deputy_acl_vs_capabilities() {
    let Some(dir) = std::env::var_os(ENV_WASM_DIR).map(PathBuf::from) else {
        eprintln!("{ENV_WASM_DIR} not set: skipping the confused-deputy test");
        return;
    };
    let pic = PocketIcBuilder::new().with_application_subnet().build();
    let mallory = install(&pic, &dir, "Mallory");

    // ---------------- ACL world ----------------
    let acl_bucket = install(&pic, &dir, "AclBucket");
    let acl_transcoder = install(&pic, &dir, "AclTranscoder");
    update(
        &pic,
        acl_transcoder,
        alice_user(),
        "init",
        Encode!(&acl_bucket).unwrap(),
    );

    // Alice (a user) keeps a private file and shares her folder with the
    // transcoder so it can do her job.
    let alice = alice_user();
    update(
        &pic,
        acl_bucket,
        alice,
        "createFolder",
        Encode!(&"alice").unwrap(),
    );
    update(
        &pic,
        acl_bucket,
        alice,
        "put",
        Encode!(&"alice/holiday.mov", &b"raw video bytes".to_vec()).unwrap(),
    );
    update(
        &pic,
        acl_bucket,
        alice,
        "share",
        Encode!(&"alice", &acl_transcoder).unwrap(),
    );
    update(
        &pic,
        acl_transcoder,
        alice,
        "transcode",
        Encode!(&"alice/holiday.mov", &"alice/holiday.mp4").unwrap(),
    );
    let out = Decode!(
        &update(
            &pic,
            acl_bucket,
            alice,
            "get",
            Encode!(&"alice/holiday.mp4").unwrap()
        ),
        Option<Vec<u8>>
    )
    .unwrap()
    .unwrap();
    assert_eq!(out, b"transcoded(raw video bytes)");
    let invoices = text(&pic, acl_transcoder, "invoices", Encode!().unwrap());
    assert!(invoices.contains(&alice.to_text()), "{invoices}");

    // Mallory is an ordinary customer; reading Alice's file herself is denied.
    update(
        &pic,
        mallory,
        alice,
        "aclSetup",
        Encode!(&acl_bucket, &acl_transcoder).unwrap(),
    );
    let r = text(
        &pic,
        mallory,
        "aclReadDirect",
        Encode!(&acl_bucket, &"alice/holiday.mov").unwrap(),
    );
    assert!(r.contains("access denied"), "{r}");
    println!("ACL, Mallory reads Alice's file directly: {r}");

    // Attack 1: the transcoder reads it for her, with its own authority.
    let r = text(
        &pic,
        mallory,
        "aclSteal",
        Encode!(&acl_bucket, &acl_transcoder, &"alice/holiday.mov").unwrap(),
    );
    assert_eq!(r, "got: transcoded(raw video bytes)");
    println!("ACL, attack 1 (steal via transcoder): {r}");

    // Attack 2: the transcoder overwrites its own invoice log.
    let r = text(
        &pic,
        mallory,
        "aclOverwrite",
        Encode!(&acl_transcoder).unwrap(),
    );
    assert_eq!(r, "ok");
    let invoices = text(&pic, acl_transcoder, "invoices", Encode!().unwrap());
    assert!(!invoices.contains(&alice.to_text()), "{invoices}");
    println!("ACL, attack 2 (overwrite invoices): Alice's invoice is gone: {invoices:?}");

    // ---------------- Capability world ----------------
    let bucket = install(&pic, &dir, "Bucket");
    let transcoder = install(&pic, &dir, "Transcoder");
    let alice_canister = install(&pic, &dir, "Alice");
    update(&pic, transcoder, alice, "init", Encode!(&bucket).unwrap());

    // Alice (a canister holding her folder's capability) runs the same job.
    update(
        &pic,
        alice_canister,
        alice,
        "setup",
        Encode!(&bucket).unwrap(),
    );
    let out = Decode!(
        &update(
            &pic,
            alice_canister,
            alice,
            "runJob",
            Encode!(&transcoder).unwrap()
        ),
        Option<Vec<u8>>
    )
    .unwrap()
    .unwrap();
    assert_eq!(out, b"transcoded(raw video bytes)");
    let invoices = text(&pic, transcoder, "invoices", Encode!().unwrap());
    assert!(invoices.contains(&alice_canister.to_text()), "{invoices}");

    // Mallory opens her own folder. She holds no capability for Alice's.
    update(&pic, mallory, alice, "capSetup", Encode!(&bucket).unwrap());

    // Attack 1: the only folder she can hand over is her own, so the name is
    // looked up there.
    let r = text(
        &pic,
        mallory,
        "capSteal",
        Encode!(&transcoder, &"holiday.mov").unwrap(),
    );
    assert!(
        r.starts_with("rejected") && r.contains("no such file"),
        "{r}"
    );
    println!("capabilities, attack 1 (steal via transcoder): {r}");

    // Attack 2: "succeeds", but the transcoder writes through her capability,
    // i.e. into her own folder; its invoice log is untouched.
    let r = text(&pic, mallory, "capOverwrite", Encode!(&transcoder).unwrap());
    assert_eq!(r, "ok");
    let theirs = text(&pic, mallory, "capGet", Encode!(&"invoices").unwrap());
    assert_eq!(theirs, "got: transcoded(mallory's song)");
    let invoices = text(&pic, transcoder, "invoices", Encode!().unwrap());
    assert!(invoices.contains(&alice_canister.to_text()), "{invoices}");
    assert!(invoices.contains(&mallory.to_text()), "{invoices}");
    println!("capabilities, attack 2 (overwrite invoices): log intact: {invoices:?}");
}
