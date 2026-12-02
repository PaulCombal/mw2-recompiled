// Bots a mod's scripts drive: the test clients the title can add, given the commands a
// script sets, as CoD Xe gives them (docs/mods.md, Bots).
//
// A test client is a client of the server's with no one behind it: each server frame
// T_SV_BotUserMove makes its command -- none, or a random walk under the testClients_
// settings -- and hands it to SV_ClientThink (T_SV_CheckCommandTime), as a player's
// would come off the network. Once a script has set anything for a client with the
// methods below, its command is made of what was set instead, as the title makes its own:
// none for a client with no entity in the world, the time 200 ms behind the server's;
// until then, and for every client no script drives, the title's is.
//
//   <bot> botaction("+fire" | "-fire" | ...)    a button held or let go
//   <bot> botstop()                            nothing held, no movement, where it looks
//   <bot> botmovement(forward, right)          -127..127 each
//   <bot> botangles(pitch, yaw, roll)          where it looks, in degrees
//   <bot> botremoteangles(pitch, yaw)          a remote-controlled killstreak's
//   <bot> botmeleeparams(yaw, distance)        a melee lunge's
//   addtestclient([name])                      a test client, renamed when named
//
// A weapon switch the server makes for a driven bot (T_G_SelectWeaponIndex) is the weapon
// its command carries, an alternate mode's with the weapon it belongs to. A driven bot's
// ping is zero, its being on this machine, while the slot is a test client's. The player's use-and-activate hold skips its check of
// the use button for a bot (SV_IsClientBot); a bot a script drives is let through it, so
// that it plants and defuses as a player does.
//
// The layouts are TU6's (title.toml): a usercmd is 40 bytes, a gclient's playerState at
// its start.

use super::{SCRATCH_COMMAND, SCRATCH_SHORT, call, error, float, int, parameter_error, parameters, scratch, string};
use crate::guest::{Memory, PPCContext, Register, guest_hook};
use crate::log::{c_string, log_info};
use crate::title::{
    T_BG_GetNumWeapons, T_BG_GetWeaponCompleteDef, T_BG_PlayerHasWeapon, T_DATA_Entities, T_DATA_ServerStatic,
    T_G_SelectWeaponIndex, T_GetPlayerEntity, T_Info_SetValueForKey, T_RET_ActivateHold_IsBot, T_SV_AddTestClient,
    T_SV_BotUserMove, T_SV_CalcPings, T_SV_CheckCommandTime, T_SV_IsClientBot, T_SV_UserinfoChanged, T_Scr_AddEntity,
};
use std::sync::{Mutex, MutexGuard, PoisonError};

const CLIENTS: usize = 18;

// g_entities
const ENTITY_SIZE: u32 = 640;
const ENTITY_CLIENT: u32 = 344;
// svs and its clients
const SERVER_TIME: u32 = 0;
const SERVER_CLIENT_COUNT: u32 = 8;
const SERVER_CLIENTS: u32 = 12;
const CLIENT_SIZE: u32 = 0x97F80;
const CLIENT_DELTA_MESSAGE: u32 = 0x8;
const CLIENT_OUTGOING_SEQUENCE: u32 = 0x18;
const CLIENT_USERINFO: u32 = 0x650;
const CLIENT_GENTITY: u32 = 0x21294;
const CLIENT_PING: u32 = 0x212D4;
// The title's SV_BotUserMove stamps a test client's command this far behind the server.
const COMMAND_BEHIND: u32 = 200;
// a gclient's playerState
const PS_DELTA_ANGLES: u32 = 96;
const PS_VIEW_ANGLES: u32 = 268;
const PS_OFFHAND_INDEX: u32 = 680;
const PS_WEAPON: u32 = 692;
const PS_PRIMARY_FOR_ALT: u32 = 696;
// a usercmd
const CMD_SIZE: u32 = 0x28;
const CMD_SERVER_TIME: u32 = 0x0;
const CMD_BUTTONS: u32 = 0x4;
const CMD_ANGLES: u32 = 0x8;
const CMD_WEAPON: u32 = 0x14;
const CMD_PRIMARY_FOR_ALT: u32 = 0x16;
const CMD_OFFHAND_INDEX: u32 = 0x18;
const CMD_FORWARD: u32 = 0x1A;
const CMD_RIGHT: u32 = 0x1B;
const CMD_MELEE_YAW: u32 = 0x1C;
const CMD_MELEE_DISTANCE: u32 = 0x20;
const CMD_REMOTE_ANGLES: u32 = 0x24;
// a weapon's definitions
const WEAPON_DEF: u32 = 0x4;
const WEAPON_ALT_INDEX: u32 = 0x40;
const DEF_INVENTORY_TYPE: u32 = 0x38;
const INVENTORY_ALT_MODE: u32 = 3;

#[derive(Clone, Copy)]
struct Bot {
    driven: bool,
    buttons: u32,
    weapon: u16,
    primary_for_alt: u16,
    moving: Option<(i8, i8)>,
    angles: Option<[f32; 3]>,
    remote_angles: Option<[i8; 2]>,
    melee_yaw: f32,
    melee_distance: u8,
}

const IDLE: Bot = Bot {
    driven: false,
    buttons: 0,
    weapon: 0,
    primary_for_alt: 0,
    moving: None,
    angles: None,
    remote_angles: None,
    melee_yaw: 0.0,
    melee_distance: 0,
};

static BOTS: Mutex<[Bot; CLIENTS]> = Mutex::new([IDLE; CLIENTS]);

fn bots() -> MutexGuard<'static, [Bot; CLIENTS]> {
    BOTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Every client's command the title's again (the VM's end).
pub(super) fn forget_all() {
    *bots() = [IDLE; CLIENTS];
}

fn driven(client: usize) -> bool {
    client < CLIENTS && bots()[client].driven
}

fn gclient(memory: Memory, client: u32) -> u32 {
    memory.u32_at(T_DATA_Entities + client * ENTITY_SIZE + ENTITY_CLIENT)
}

fn clients(memory: Memory) -> (u32, u32) {
    let count = memory.u32_at(T_DATA_ServerStatic + SERVER_CLIENT_COUNT).min(CLIENTS as u32);
    (memory.u32_at(T_DATA_ServerStatic + SERVER_CLIENTS), count)
}

// --- the commands -----------------------------------------------------------------------

// (client = r3)
guest_hook!(T_SV_BotUserMove, |ctx, memory| {
    let client = ctx.r3.as_u32();
    let (first, count) = clients(memory);
    let number = client.wrapping_sub(first) / CLIENT_SIZE;
    let bot = (client >= first && number < count && client.wrapping_sub(first) % CLIENT_SIZE == 0)
        .then(|| bots()[number as usize])
        .filter(|bot| bot.driven);
    let player = if bot.is_some() { gclient(memory, number) } else { 0 };
    let (Some(bot), true) = (bot, player != 0) else {
        T_SV_BotUserMove.original(ctx, memory);
        return;
    };
    // As the title's: a client not in the world yet, or no longer, makes no command.
    if memory.u32_at(client + CLIENT_GENTITY) == 0 {
        return;
    }

    let command = scratch() + SCRATCH_COMMAND;
    memory.zero(command, CMD_SIZE);
    let now = memory.u32_at(T_DATA_ServerStatic + SERVER_TIME);
    memory.store_u32(command + CMD_SERVER_TIME, now.wrapping_sub(COMMAND_BEHIND));
    memory.store_u32(command + CMD_BUTTONS, bot.buttons);
    let weapon = if bot.weapon != 0 { bot.weapon } else { memory.u32_at(player + PS_WEAPON) as u16 };
    let primary =
        if bot.primary_for_alt != 0 { bot.primary_for_alt } else { memory.u32_at(player + PS_PRIMARY_FOR_ALT) as u16 };
    memory.store_u16(command + CMD_WEAPON, weapon);
    memory.store_u16(command + CMD_PRIMARY_FOR_ALT, primary);
    memory.store_u16(command + CMD_OFFHAND_INDEX, memory.u32_at(player + PS_OFFHAND_INDEX) as u16);
    if let Some((forward, right)) = bot.moving {
        memory.store_u8(command + CMD_FORWARD, forward as u8);
        memory.store_u8(command + CMD_RIGHT, right as u8);
    }
    memory.store_u32(command + CMD_MELEE_YAW, bot.melee_yaw.to_bits());
    memory.store_u8(command + CMD_MELEE_DISTANCE, bot.melee_distance);
    if let Some(angles) = bot.angles {
        for (axis, angle) in angles.into_iter().enumerate() {
            let delta = f32::from_bits(memory.u32_at(player + PS_DELTA_ANGLES + axis as u32 * 4));
            memory.store_u32(command + CMD_ANGLES + axis as u32 * 4, angle_to_short(angle - delta));
        }
    }
    if let Some([pitch, yaw]) = bot.remote_angles {
        memory.store_u8(command + CMD_REMOTE_ANGLES, pitch as u8);
        memory.store_u8(command + CMD_REMOTE_ANGLES + 1, yaw as u8);
    }
    // As the title's own: the bot has every snapshot.
    let sequence = memory.u32_at(client + CLIENT_OUTGOING_SEQUENCE);
    memory.store_u32(client + CLIENT_DELTA_MESSAGE, sequence.wrapping_sub(1));
    call(ctx, memory, T_SV_CheckCommandTime, &[client, command]);
});

// ANGLE2SHORT
fn angle_to_short(degrees: f32) -> u32 {
    ((degrees * (65536.0 / 360.0)) as i32 & 0xFFFF) as u32
}

// (client = r3, weapon = r4)
guest_hook!(T_G_SelectWeaponIndex, |ctx, memory| {
    let client = ctx.r3.as_u32();
    let weapon = ctx.r4.as_u32();
    // Only a bot a mod's script drives sends it: for any other client, nothing is looked up.
    if driven(client as usize) {
        let primary = primary_for_alt(ctx, memory, client, weapon);
        let mut bots = bots();
        bots[client as usize].weapon = weapon as u16;
        bots[client as usize].primary_for_alt = primary as u16;
    }
    T_G_SelectWeaponIndex.original(ctx, memory);
});

// For an alternate mode (a grenade launcher's), the weapon of the player's it belongs to.
fn primary_for_alt(ctx: &mut PPCContext, memory: Memory, client: u32, weapon: u32) -> u32 {
    let definitions = call(ctx, memory, T_BG_GetWeaponCompleteDef, &[weapon]);
    let def = if definitions != 0 { memory.u32_at(definitions + WEAPON_DEF) } else { 0 };
    if def == 0 || memory.u32_at(def + DEF_INVENTORY_TYPE) != INVENTORY_ALT_MODE {
        return 0;
    }
    let player = gclient(memory, client);
    if player == 0 {
        return 0;
    }
    let weapons = call(ctx, memory, T_BG_GetNumWeapons, &[]);
    for other in 1..weapons {
        if call(ctx, memory, T_BG_PlayerHasWeapon, &[player, other]) & 0xFF == 0 {
            continue;
        }
        let definitions = call(ctx, memory, T_BG_GetWeaponCompleteDef, &[other]);
        if definitions != 0 && memory.u32_at(definitions + WEAPON_ALT_INDEX) == weapon {
            return other;
        }
    }
    0
}

guest_hook!(T_SV_CalcPings, |ctx, memory| {
    T_SV_CalcPings.original(ctx, memory);
    let (first, count) = clients(memory);
    let driven = bots().map(|bot| bot.driven);
    for client in 0..count {
        // A test client still: a player may have taken the slot of a bot dropped since, or
        // a script have called a bot method on a player, and keeps the ping it has.
        if driven[client as usize] && call(ctx, memory, T_SV_IsClientBot, &[client]) & 0xFF != 0 {
            memory.store_u32(first + client * CLIENT_SIZE + CLIENT_PING, 0);
        }
    }
});

// (client number = r3) -> whether it is a test client
guest_hook!(T_SV_IsClientBot, |ctx, memory| {
    let client = ctx.r3.as_u32() as usize;
    let from = ctx.lr as u32;
    T_SV_IsClientBot.original(ctx, memory);
    if from == T_RET_ActivateHold_IsBot && driven(client) {
        ctx.r3.u64 = 0;
    }
});

// --- addtestclient([name]) ----------------------------------------------------------------

const LONGEST_NAME: usize = 31;

pub(super) fn add_test_client(ctx: &mut PPCContext, memory: Memory) {
    let given = parameters(ctx, memory);
    if given > 1 {
        return error(ctx, memory, b"Usage: addtestclient(<name>);");
    }
    // A name the userinfo string can hold: no control characters, nor its separators.
    let mut name = [0u8; LONGEST_NAME + 1];
    let mut size = 0;
    if given == 1 {
        for byte in string(ctx, memory, 0, 256) {
            if size < LONGEST_NAME && byte >= 0x20 && !matches!(byte, b'\\' | b';' | b'"' | 0x7F) {
                name[size] = byte;
                size += 1;
            }
        }
        if size == 0 {
            return error(ctx, memory, b"addtestclient: name must be at least 1 character long");
        }
    }
    let entity = call(ctx, memory, T_SV_AddTestClient, &[]);
    if entity == 0 {
        return;
    }
    let number = entity.wrapping_sub(T_DATA_Entities) / ENTITY_SIZE;
    if (number as usize) < CLIENTS {
        bots()[number as usize] = IDLE;
    }
    if size != 0 {
        let (first, _) = clients(memory);
        let client = first + number * CLIENT_SIZE;
        let key = scratch() + SCRATCH_SHORT;
        let value = key + 8;
        memory.store_bytes(key, b"name\0");
        memory.store_bytes(value, &name[..=size]);
        call(ctx, memory, T_Info_SetValueForKey, &[client + CLIENT_USERINFO, key, value]);
        call(ctx, memory, T_SV_UserinfoChanged, &[client]);
    }
    log_info!("bots: test client %u added, \"%s\"", number, c_string(&name[..size]).as_c_str());
    call(ctx, memory, T_Scr_AddEntity, &[entity]);
}

// --- the methods --------------------------------------------------------------------------

// The bot a method is called on: its client number, or None after a script error the
// title's GetPlayerEntity raised for an object not a player.
fn this_bot(ctx: &mut PPCContext, memory: Memory) -> Option<usize> {
    let entref = ctx.r3.as_u32();
    let entity = call(ctx, memory, T_GetPlayerEntity, &[entref]);
    let number = (entref >> 16) as usize;
    (entity != 0 && number < CLIENTS).then_some(number)
}

fn with_bot(number: usize, change: impl FnOnce(&mut Bot)) {
    let first = {
        let mut bots = bots();
        change(&mut bots[number]);
        !std::mem::replace(&mut bots[number].driven, true)
    };
    if first {
        log_info!("bots: client %u driven by a script", number as u32);
    }
}

const BUTTON_ATTACK: u32 = 1 << 0;
const BUTTON_SPRINT: u32 = 1 << 1;
const BUTTON_MELEE: u32 = 1 << 2;
const BUTTON_ACTIVATE: u32 = 1 << 3;
const BUTTON_RELOAD: u32 = 1 << 4;
const BUTTON_USE_RELOAD: u32 = 1 << 5;
const BUTTON_LEAN_LEFT: u32 = 1 << 6;
const BUTTON_LEAN_RIGHT: u32 = 1 << 7;
const BUTTON_PRONE: u32 = 1 << 8;
const BUTTON_CROUCH: u32 = 1 << 9;
const BUTTON_UP: u32 = 1 << 10;
const BUTTON_ADS: u32 = 1 << 11;
const BUTTON_BREATH: u32 = 1 << 13;
const BUTTON_FRAG: u32 = 1 << 14;
const BUTTON_OFFHAND_SECONDARY: u32 = 1 << 15;
const BUTTON_THROW: u32 = 1 << 19;
const BUTTON_REMOTE: u32 = 1 << 20;

const ACTIONS: [(&str, u32); 21] = [
    ("gostand", BUTTON_UP),
    ("gocrouch", BUTTON_CROUCH),
    ("goprone", BUTTON_PRONE),
    ("fire", BUTTON_ATTACK),
    ("attack", BUTTON_ATTACK),
    ("melee", BUTTON_MELEE),
    ("frag", BUTTON_FRAG),
    ("smoke", BUTTON_OFFHAND_SECONDARY),
    ("reload", BUTTON_RELOAD),
    ("sprint", BUTTON_SPRINT),
    ("leanleft", BUTTON_LEAN_LEFT),
    ("leanright", BUTTON_LEAN_RIGHT),
    ("ads", BUTTON_ADS | BUTTON_THROW),
    ("speed_throw", BUTTON_ADS | BUTTON_THROW),
    ("holdbreath", BUTTON_BREATH),
    ("usereload", BUTTON_USE_RELOAD),
    ("activate", BUTTON_ACTIVATE),
    ("use", BUTTON_ACTIVATE),
    ("remote", BUTTON_REMOTE),
    ("crouch", BUTTON_CROUCH),
    ("prone", BUTTON_PRONE),
];

// <bot> botaction("+name" | "-name")
pub(super) fn action(ctx: &mut PPCContext, memory: Memory) {
    let Some(number) = this_bot(ctx, memory) else { return };
    if parameters(ctx, memory) != 1 {
        return error(ctx, memory, b"Usage: <bot> botAction(<action>);");
    }
    let text = string(ctx, memory, 0, 32);
    let press = match text.first() {
        Some(b'+') => Some(true),
        Some(b'-') => Some(false),
        _ => None,
    };
    let name = text.get(1..).unwrap_or_default();
    let button =
        ACTIONS.iter().find(|(known, _)| known.as_bytes().eq_ignore_ascii_case(name)).map(|&(_, button)| button);
    drop(text);
    let Some(press) = press else {
        return parameter_error(ctx, memory, 0, b"Sign for bot action must be '+' or '-'.");
    };
    let Some(button) = button else {
        return parameter_error(ctx, memory, 0, UNKNOWN_ACTION);
    };
    with_bot(number, |bot| {
        if press {
            bot.buttons |= button;
        } else {
            bot.buttons &= !button;
        }
    });
}

const UNKNOWN_ACTION: &[u8] = b"Unknown bot action. Must be one of: gostand gocrouch goprone fire attack melee frag \
smoke reload sprint leanleft leanright ads speed_throw holdbreath usereload activate use remote crouch prone.";

// <bot> botstop()
pub(super) fn stop(ctx: &mut PPCContext, memory: Memory) {
    let Some(number) = this_bot(ctx, memory) else { return };
    if parameters(ctx, memory) != 0 {
        return error(ctx, memory, b"Usage: <bot> botStop();");
    }
    let player = gclient(memory, number as u32);
    let read = |offset: u32| if player != 0 { memory.u32_at(player + offset) } else { 0 };
    let view = [0, 1, 2].map(|axis| f32::from_bits(read(PS_VIEW_ANGLES + axis * 4)));
    let weapon = read(PS_WEAPON) as u16;
    let primary = read(PS_PRIMARY_FOR_ALT) as u16;
    with_bot(number, |bot| {
        bot.buttons = 0;
        bot.moving = None;
        bot.remote_angles = None;
        bot.melee_yaw = 0.0;
        bot.melee_distance = 0;
        // CoD Xe keeps the angles and the weapon it reads here, and sends the angles only
        // once the script sets some.
        bot.weapon = weapon;
        bot.primary_for_alt = primary;
        if let Some(angles) = bot.angles.as_mut() {
            *angles = view;
        }
    });
}

fn clamp_move(value: i32) -> i8 {
    value.clamp(-127, 127) as i8
}

// <bot> botmovement(forward, right)
pub(super) fn movement(ctx: &mut PPCContext, memory: Memory) {
    let Some(number) = this_bot(ctx, memory) else { return };
    if parameters(ctx, memory) != 2 {
        return error(ctx, memory, b"Usage: <bot> botMovement(<forward>, <right>);");
    }
    let forward = clamp_move(int(ctx, memory, 0));
    let right = clamp_move(int(ctx, memory, 1));
    with_bot(number, |bot| bot.moving = Some((forward, right)));
}

// <bot> botmeleeparams(yaw, distance)
pub(super) fn melee_params(ctx: &mut PPCContext, memory: Memory) {
    let Some(number) = this_bot(ctx, memory) else { return };
    if parameters(ctx, memory) != 2 {
        return error(ctx, memory, b"Usage: <bot> botMeleeParams(<yaw>, <dist>);");
    }
    let yaw = float(ctx, memory, 0);
    let distance = (float(ctx, memory, 1) as i32).clamp(0, 255) as u8;
    with_bot(number, |bot| {
        bot.melee_yaw = yaw;
        bot.melee_distance = distance;
    });
}

// <bot> botremoteangles(pitch, yaw)
pub(super) fn remote_angles(ctx: &mut PPCContext, memory: Memory) {
    let Some(number) = this_bot(ctx, memory) else { return };
    if parameters(ctx, memory) != 2 {
        return error(ctx, memory, b"Usage: <bot> botRemoteAngles(<pitch>, <yaw>);");
    }
    let pitch = clamp_move(float(ctx, memory, 0) as i32);
    let yaw = clamp_move(float(ctx, memory, 1) as i32);
    with_bot(number, |bot| bot.remote_angles = Some([pitch, yaw]));
}

// <bot> botangles(pitch, yaw, roll)
pub(super) fn angles(ctx: &mut PPCContext, memory: Memory) {
    let Some(number) = this_bot(ctx, memory) else { return };
    if parameters(ctx, memory) != 3 {
        return error(ctx, memory, b"Usage: <bot> botAngles(<pitch>, <yaw>, <roll>);");
    }
    let angles = [float(ctx, memory, 0), float(ctx, memory, 1), float(ctx, memory, 2)];
    with_bot(number, |bot| bot.angles = Some(angles));
}
