// Which release this build is, and which other copies it can play with.

use std::ffi::CStr;
use std::sync::OnceLock;

/// The release tag the build is published as, "v0.8.2", or "" for a build that is
/// no release (cargo xtask's --release-tag).
pub const RELEASE: &CStr = match CStr::from_bytes_with_nul(concat!(env!("MW2_RELEASE_TAG"), "\0").as_bytes()) {
    Ok(tag) => tag,
    Err(_) => panic!("a release tag has no NUL"),
};

// The release's network number, without mods: 1 to 32767, from the tag, or from "dev"
// for every build without one. Two releases may share it, by a chance of one in 32767.
const RELEASE_NETWORK: u16 = fold(fnv(TAG.to_bytes()));
const TAG: &CStr = if RELEASE.is_empty() { c"dev" } else { RELEASE };

// FNV-1a.
const fn fnv(bytes: &[u8]) -> u32 {
    let mut hash = 2166136261u32;
    let mut i = 0;
    while i < bytes.len() {
        hash = (hash ^ bytes[i] as u32).wrapping_mul(16777619);
        i += 1;
    }
    hash
}

// Folded to 15 bits, and never 0: the title prints its protocol, which carries this,
// as a signed number.
const fn fold(hash: u32) -> u16 {
    let folded = ((hash ^ (hash >> 15) ^ (hash >> 30)) & 0x7FFF) as u16;
    if folded != 0 { folded } else { 1 }
}

/// What copies that can play together share and others do not: the release's number,
/// or with mods on (mods::fingerprint), a number of the release and the mods, so that a
/// copy plays only with copies of its release and the same mods. 1 to 32767; two may
/// share it, by a chance of one in 32767, where network_long does not.
pub fn network() -> u16 {
    static NETWORK: OnceLock<u16> = OnceLock::new();
    *NETWORK.get_or_init(|| match crate::runtime::mods::fingerprint() {
        None => RELEASE_NETWORK,
        Some(mods) => fold(fnv(&[TAG.to_bytes(), b"+", mods.as_bytes()].concat())),
    })
}

/// The same in 64 bits, where there is room for them (Steam's listing, the campaign's
/// co-op), with the disc version told from the update as well.
pub fn network_long() -> u64 {
    static LONG: OnceLock<u64> = OnceLock::new();
    *LONG.get_or_init(|| {
        let version: &[u8] = if cfg!(mw2_version_tu0) { b"tu0" } else { b"tu6" };
        let mods = crate::runtime::mods::fingerprint().unwrap_or("");
        let mut hash = 0xcbf29ce484222325u64;
        for &byte in [TAG.to_bytes(), b"+", version, b"+", mods.as_bytes()].concat().iter() {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
        }
        hash
    })
}

/// The release's name as the title shows it: its tag, or "dev".
#[cfg(T_NET_OutOfBandPrint)]
pub fn tag() -> &'static CStr {
    TAG
}
