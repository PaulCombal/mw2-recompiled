// Spec Ops' online co-op keeps out a partner of another release or of other mods, as
// the multiplayer does (network_version.rs, docs/mods.md).
//
// The title has a check of its own: "connect <address>" (T_CoopConnect_f) sends the
// host "coopConnect", the network protocol in one byte (27, the same in every copy),
// the player's XUID and name; the host's handler (T_CoopConnectPacket) reads the byte
// first and answers another than 27 with "coopReject COOP_WRONGPROTOCOL" ("Rejecting
// incoming player because their network protocol of %i doesn't match ours (27)").
//
// A byte has no room for a release and its mods, so the message carries them after
// what the title reads: the joining copy ends it with TAG and version::network_long,
// and the host, before its handler reads the byte, makes it 0 unless the message ends
// with its own -- a copy of an older release sends none -- so that the title refuses
// the partner as it refuses one of another protocol. The title reads the fields it
// knows and not the bytes after them, but where the host reads a bundle of messages:
// there the host steps over the tail itself (step_over_tail).
//
// The message is the title's msg_t: its data at 8, its size at 16, what it holds at 20,
// what was read at 28. The connect builds it on its stack and sends it with
// T_NET_SendMessage, once, which keeps a copy the title sends again until the host
// answers, bundled with what else it sends then.

use crate::guest::{Memory, Register, guest_hook};
use crate::log::{log_info, log_warn};
use crate::runtime::version;
use crate::title::{T_CoopConnect_f, T_CoopConnectPacket, T_NET_SendMessage};
use std::cell::Cell;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

const TAG: &[u8; 4] = b"MW2R";
const TAIL: u32 = 12; // TAG and the 64-bit network, big-endian
const PROTOCOL: u8 = 27;

const MSG_DATA: u32 = 8;
const MSG_MAXSIZE: u32 = 16;
const MSG_CURSIZE: u32 = 20;
const MSG_READCOUNT: u32 = 28;

fn tail() -> [u8; TAIL as usize] {
    let mut tail = [0u8; TAIL as usize];
    tail[..4].copy_from_slice(TAG);
    tail[4..].copy_from_slice(&version::network_long().to_be_bytes());
    tail
}

thread_local! {
    // The connect is sending its message.
    static CONNECTING: Cell<bool> = const { Cell::new(false) };
}

guest_hook!(T_CoopConnect_f, |ctx, memory| {
    CONNECTING.set(true);
    T_CoopConnect_f.original(ctx, memory);
    CONNECTING.set(false);
});

// (address, msg)
guest_hook!(T_NET_SendMessage, |ctx, memory| {
    if CONNECTING.replace(false) {
        append_tail(memory, ctx.r4.as_u32());
    }
    T_NET_SendMessage.original(ctx, memory);
});

fn append_tail(memory: Memory, msg: u32) {
    let data = memory.u32_at(msg + MSG_DATA);
    let size = memory.u32_at(msg + MSG_MAXSIZE);
    let held = memory.u32_at(msg + MSG_CURSIZE);
    if data == 0 || held.saturating_add(TAIL) > size {
        log_warn!("co-op: the connect's message has no room for this copy's release and mods");
        return;
    }
    memory.store_bytes(data + held, &tail());
    memory.store_u32(msg + MSG_CURSIZE, held + TAIL);
    log_info!("co-op: joining, with this copy's release and mods");
}

// (local client, the address in r4 and r5, msg)
guest_hook!(T_CoopConnectPacket, |ctx, memory| {
    let msg = ctx.r6.as_u32();
    let tail_at = check_partner(memory, msg);
    T_CoopConnectPacket.original(ctx, memory);
    if let Some(tail_at) = tail_at {
        step_over_tail(memory, msg, tail_at);
    }
});

// A resent "coopConnect" comes in a bundle of the joining copy's reliable messages,
// "R" and then a sequence byte and a command per message, which the host's
// connectionless handler (sub_8233C330) reads one after the other from where the
// last command's handler stopped reading. The tail is not the title's: left there, it
// is read as a message of its own ("Invalid OOB command W2R..."), the command after it
// is read as part of it and lost, and the host acknowledges a sequence byte made of
// the tail's bytes. Once the title's handler has read its fields, the reading goes on
// after the tail.
fn step_over_tail(memory: Memory, msg: u32, tail_at: u32) {
    let data = memory.u32_at(msg + MSG_DATA);
    let held = memory.u32_at(msg + MSG_CURSIZE);
    if data == 0 || memory.u32_at(msg + MSG_READCOUNT) != tail_at - data || tail_at - data + TAIL > held {
        return;
    }
    let mut tag = [0u8; 4];
    memory.load_bytes(tail_at, &mut tag);
    if &tag == TAG {
        memory.store_u32(msg + MSG_READCOUNT, tail_at - data + TAIL);
    }
}

// Where the joining copy's tail is, if it sent one.
fn check_partner(memory: Memory, msg: u32) -> Option<u32> {
    let data = memory.u32_at(msg + MSG_DATA);
    let held = memory.u32_at(msg + MSG_CURSIZE);
    let read = memory.u32_at(msg + MSG_READCOUNT);
    // A message the title refuses or cannot read anyway is left to it.
    if data == 0 || read >= held || memory.u8_at(data + read) != PROTOCOL {
        return None;
    }
    let found = theirs(memory, data + read, data + held);
    let same = found.map(|(_, tail)| tail) == Some(tail());
    // Said when it changes: the joining copy sends its "coopConnect" again with what
    // else it sends until the host acknowledges it.
    static SAID: AtomicU8 = AtomicU8::new(0);
    let verdict = if same { 1 } else { 2 };
    if SAID.swap(verdict, Relaxed) != verdict {
        if same {
            log_info!("co-op: the joining player has this copy's release and mods");
        } else {
            log_info!("co-op: refusing a player of another release or other mods");
        }
    }
    if !same {
        memory.store_u8(data + read, 0);
    }
    found.map(|(at, _)| at)
}

// The tail where the joining copy put it: right after the fields the title reads -- the
// protocol byte, the XUID, the name and its NUL -- and not at the packet's end, which
// the title's resends fill with the other messages they carry ("coopAcceptAck").
// (where it is, what it holds)
fn theirs(memory: Memory, from: u32, end: u32) -> Option<(u32, [u8; TAIL as usize])> {
    const NAME: u32 = 1 + 8; // after the protocol byte and the XUID
    const LONGEST_NAME: u32 = 32;
    let mut at = from + NAME;
    let last = (from + NAME + LONGEST_NAME).min(end);
    while at < last && memory.u8_at(at) != 0 {
        at += 1;
    }
    let tail_at = at + 1;
    if at >= last || tail_at + TAIL > end {
        return None;
    }
    let mut found = [0u8; TAIL as usize];
    memory.load_bytes(tail_at, &mut found);
    Some((tail_at, found))
}
