//! The JNI surface the Expo module's Kotlin (`app.refab.link.RefabLinkNative`,
//! apps/mobile/modules/refab-link) calls: plain JNI through the `jni` crate
//! (ADR-0056). One link per process, held here.
//!
//! Keys and `S` come in as byte arrays (Kotlin zeroes its copies after the
//! call); the copies made here are zeroized. Nothing returns a secret except
//! `generateKey`, whose seed goes straight to secure storage, and `start`,
//! whose per-start link token stays in the app's memory. A panic never
//! crosses into the JVM: each entry point catches it and answers a failure.

// `#[unsafe(no_mangle)]` is what makes these functions JNI entry points; it
// is the only unsafe construct in this crate, allowed function by function.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{jboolean, jbyteArray, jint, jstring};
use refab_remote_link::LinkSecret;
use zeroize::Zeroizing;

use crate::keys::wipe;
use crate::{DhtRendezvous, Link, LinkConfig, LinkKey, LinkState, Options};

static LINK: Mutex<Option<Link>> = Mutex::new(None);

fn with_link<T>(f: impl FnOnce(&mut Option<Link>) -> T) -> T {
    let mut guard = LINK.lock().unwrap_or_else(|p| p.into_inner());
    f(&mut guard)
}

/// Exactly 32 bytes out of a Java byte array; the intermediate copy is wiped.
fn bytes32(env: &mut JNIEnv<'_>, array: &JByteArray<'_>) -> Option<[u8; 32]> {
    let mut v = env.convert_byte_array(array).ok()?;
    let out = <[u8; 32]>::try_from(v.as_slice()).ok();
    wipe(&mut v);
    out
}

fn start(
    env: &mut JNIEnv<'_>,
    pc: &JByteArray<'_>,
    seed: &JByteArray<'_>,
    secret: &JByteArray<'_>,
    stun: &JString<'_>,
) -> Option<Zeroizing<Vec<u8>>> {
    let pc_link_key = bytes32(env, pc)?;
    let mut seed = bytes32(env, seed)?;
    let mut s = bytes32(env, secret)?;
    let phone_key = LinkKey::from_seed(seed);
    let secret = LinkSecret::new(s);
    wipe(&mut seed);
    wipe(&mut s);
    let stun: String = env.get_string(stun).ok()?.into();
    let stun_servers = stun
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    let config = LinkConfig {
        pc_link_key,
        phone_key,
        secret,
        stun_servers,
    };
    with_link(|slot| {
        if let Some(old) = slot.take() {
            old.stop();
        }
        // pkarr's client needs the runtime the link makes, so the link
        // builds it: a DHT-only client, no relays.
        let link = Link::start_with(config, |rendezvous_runtime| {
            let _entered = rendezvous_runtime.enter();
            DhtRendezvous::new().ok().map(|r| Options::new(Arc::new(r)))
        })
        .ok()?;
        let mut out = Zeroizing::new(Vec::with_capacity(34));
        out.extend_from_slice(&link.port().to_be_bytes());
        out.extend_from_slice(link.token().bytes());
        *slot = Some(link);
        Some(out)
    })
}

/// `start(pcLinkKey, phoneSeed, linkSecret, stunServers) -> ByteArray`: 34
/// bytes, the loopback port (2, big-endian) then this start's link token
/// (32), or null when the link could not start. Every connection to the port
/// must send the token first. `stunServers` is one `host:port` per line.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_refab_link_RefabLinkNative_start<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    pc_link_key: JByteArray<'l>,
    phone_seed: JByteArray<'l>,
    link_secret: JByteArray<'l>,
    stun_servers: JString<'l>,
) -> jbyteArray {
    let started = catch_unwind(AssertUnwindSafe(|| {
        start(
            &mut env,
            &pc_link_key,
            &phone_seed,
            &link_secret,
            &stun_servers,
        )
    }))
    .ok()
    .flatten();
    started.map_or(std::ptr::null_mut(), |bytes| {
        env.byte_array_from_slice(&bytes)
            .map_or(std::ptr::null_mut(), |a| a.into_raw())
    })
}

/// `stop()`: closes the connection and the local port.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_refab_link_RefabLinkNative_stop<'l>(
    _env: JNIEnv<'l>,
    _class: JClass<'l>,
) {
    let _ = catch_unwind(|| {
        if let Some(link) = with_link(Option::take) {
            link.stop();
        }
    });
}

/// `status() -> String`: [`LinkState::to_json`], `{"state":"stopped"}` when not started.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_refab_link_RefabLinkNative_status<'l>(
    env: JNIEnv<'l>,
    _class: JClass<'l>,
) -> jstring {
    let text = catch_unwind(|| with_link(|slot| slot.as_ref().map(|l| l.status().to_json())))
        .ok()
        .flatten()
        .unwrap_or_else(|| r#"{"state":"stopped"}"#.into());
    env.new_string(text)
        .map_or(std::ptr::null_mut(), |s| s.into_raw())
}

/// `awaitSettled(timeoutMs) -> String`: blocks (on the module's background
/// thread) until the link is connected or unreachable, then its status.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_refab_link_RefabLinkNative_awaitSettled<'l>(
    env: JNIEnv<'l>,
    _class: JClass<'l>,
    timeout_ms: jint,
) -> jstring {
    let wait = std::time::Duration::from_millis(u64::try_from(timeout_ms).unwrap_or(0));
    // Not under the lock while waiting: stop() must stay possible.
    let state = catch_unwind(|| {
        let handle = with_link(|slot| slot.as_ref().map(Link::watcher))?;
        Some(handle.wait(wait, |s| {
            matches!(s, LinkState::Connected(_) | LinkState::Unreachable)
        }))
    })
    .ok()
    .flatten();
    let text = state.map_or_else(|| r#"{"state":"stopped"}"#.into(), LinkState::to_json);
    env.new_string(text)
        .map_or(std::ptr::null_mut(), |s| s.into_raw())
}

/// `networkChanged()`: a new socket, QUIC migrates, STUN again.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_refab_link_RefabLinkNative_networkChanged<'l>(
    _env: JNIEnv<'l>,
    _class: JClass<'l>,
) {
    let _ = catch_unwind(|| with_link(|slot| slot.as_ref().map(Link::network_changed)));
}

/// `generateKey() -> ByteArray`: a new link key's 32-byte seed, for the
/// app's secure storage.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_refab_link_RefabLinkNative_generateKey<'l>(
    env: JNIEnv<'l>,
    _class: JClass<'l>,
) -> jbyteArray {
    let Ok(key) = catch_unwind(LinkKey::generate) else {
        return std::ptr::null_mut();
    };
    env.byte_array_from_slice(key.seed())
        .map_or(std::ptr::null_mut(), |a| a.into_raw())
}

/// `publicKey(seed) -> ByteArray`: the 32-byte public key of a seed, or null.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_refab_link_RefabLinkNative_publicKey<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    seed: JByteArray<'l>,
) -> jbyteArray {
    let Some(mut s) = bytes32(&mut env, &seed) else {
        return std::ptr::null_mut();
    };
    let public = catch_unwind(|| LinkKey::from_seed(s).public());
    wipe(&mut s);
    match public {
        Ok(p) => env
            .byte_array_from_slice(&p)
            .map_or(std::ptr::null_mut(), |a| a.into_raw()),
        Err(_) => std::ptr::null_mut(),
    }
}

/// `isRunning() -> Boolean`.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_refab_link_RefabLinkNative_isRunning<'l>(
    _env: JNIEnv<'l>,
    _class: JClass<'l>,
) -> jboolean {
    let running = catch_unwind(|| with_link(|slot| slot.is_some())).unwrap_or(false);
    jboolean::from(running)
}
