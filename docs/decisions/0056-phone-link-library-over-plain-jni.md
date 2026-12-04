# The phone's remote-link library is reached over plain JNI, not uniffi

## Status
Accepted (2026-12-04), work package R-02, by the implementer under the orchestrator's authority for decisions like this one. Amends ADR-0055 ("the phone's Expo module `refab-link` (Rust through uniffi, built with cargo-ndk)") and the crate table of ADR-0018 (adds `refab-link-mobile`). Everything else in ADR-0055 stands.

## Context and Problem Statement
ADR-0055 and `docs/specs/remote-link.md` ("The phone") put the phone's side of the remote link in a Rust library, `apps/mobile/native/refab-link`, reached from the Expo module's Kotlin through uniffi. uniffi's Kotlin bindings call the library through JNA (`net.java.dev.jna:jna`, an AAR with its own prebuilt `libjnidispatch.so` for each ABI). JNA's POM names two licences, LGPL-2.1-or-later and Apache-2.0, as a choice. `just licenses-android` (`docs/licensing.md` item 6) checks every licence a POM names and fails on any LGPL one, so the APK build would fail; passing it would mean teaching the checker that several POM licences are a choice, for one dependency. uniffi also adds a code generator (`uniffi-bindgen`, run on a host build of the library) to the Android build, or generated Kotlin to keep in step by hand.

The library's surface is small: start, stop, status, wait until settled, network changed, make a key, a key's public half.

## Decision Drivers
- Licences: nothing LGPL in the APK, and no exception in the checker for one module (`docs/licensing.md`, ADR-0030).
- Few moving parts in the Android build (cargo-ndk is already one more).
- Secrets cross the boundary as byte arrays that both sides can wipe.

## Considered Options
1. **uniffi with JNA**, the checker taught that several POM licences are a choice.
2. **Plain JNI through the `jni` crate** (MIT OR Apache-2.0, already in the workspace through Tauri): seven `extern "system"` functions in the library, one Kotlin `object` with `external fun`s in the module.
3. **uniffi's JNI-free bindings for another language** (none exists for Kotlin).

## Decision Outcome
Chosen: option 2. `apps/mobile/native/refab-link` (crate `refab-link-mobile`, `cdylib` + `lib`) exports the JNI functions of `app.refab.link.RefabLinkNative` from `src/android.rs`; the Expo module `apps/mobile/modules/refab-link` declares them and loads `librefab_link_mobile.so`. Nothing is generated. The crate opts out of the workspace's `unsafe_code = "deny"` only on those functions (`#[unsafe(no_mangle)]` is what makes them JNI entry points). Each entry point catches a panic and answers a failure, so a panic never crosses into the JVM.

The crate may use only `refab-remote-link` of our crates (ADR-0018's table, `tools/check_boundaries.py`).

Two more choices R-02 made, recorded here so the server (R-01) can match them:
- **Raw public keys work with quinn.** rustls 0.23 supports RFC 7250 (`AlwaysResolvesClientRawPublicKeys`, `AlwaysResolvesServerRawPublicKeys`, verifiers with `requires_raw_public_keys`), and quinn carries it unchanged; the host tests connect that way. No self-signed-certificate fallback is used. `src/tls.rs` holds both halves (`client_config`, `server_config`): TLS 1.3 only, `ring`, Ed25519 only, the peer's key compared with the stored one, SubjectPublicKeyInfo DER as the "certificate".
- **Network change.** On `networkChanged()` the phone knocks from its new socket before QUIC migrates to it, since the PC lets QUIC in only from a source address that knocked; the PC's gate should also admit packets of an established connection from a migrated address (R-01).

### Consequences
- Good: no JNA, no generated code, no LGPL module, no checker change.
- Good: the boundary is seven functions, each easy to read for the security review (R-04).
- Bad: the JNI signatures are written twice (Rust and Kotlin) and only checked when the app runs; a mismatch is an `UnsatisfiedLinkError` at the first call, which the module turns into "the link could not start".
- Neutral: adds crate `refab-link-mobile` at `apps/mobile/native/refab-link` to ADR-0018's table.

## More Information
- `apps/mobile/native/refab-link` (the library and its host tests against a fake PC), `apps/mobile/modules/refab-link` (the Expo module and its Gradle task running cargo-ndk), `docs/specs/remote-link.md` ("The phone").
