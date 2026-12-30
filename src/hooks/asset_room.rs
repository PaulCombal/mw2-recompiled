// Room for the assets and the scripts of a custom map, in the multiplayer.
//
// The title keeps each type of asset in a pool of a fixed count, and stops on "Exceeded
// limit of %d '%s' assets" when the files loaded hold more. A map made for the PC, where
// IW4x has larger pools, can hold more sounds and effects than the console's have left
// beside the game's own files. Both pools are made larger here, before the title makes
// their free lists.
//
// Only these two: nothing reaches them but through the table of the pools' addresses. A
// picture's and a model's place in their pools are numbers the title uses elsewhere, in
// arrays of the pools' own counts (the texture streaming's), so those pools stay.
//
// A script is parsed into a tree in memory reserved for one script at a time, 1 MB, and
// "Hunk_UserAlloc: out of memory for 'Scr_InitAllocNode'" stops a larger one. The scripts
// IW4x's maps from MW3 bring have one of 367 KB of text that needs more. What is reserved
// is only given memory as a script fills it.
//
// The client reads the map's effects from its script maps/createfx/<map>_fx.gsc with a
// parser of its own, out of a buffer of 96 KB, and a longer script stops the map ("exceeded
// max size"). Such a script is read here into memory of its own size: the title's buffer is
// part of 576 KB that nothing checks the end of.

use crate::guest::{Register, guest_hook, preserving};
use crate::log::log_warn;
use crate::runtime::kernel::{allocate_guest, free_guest};
use crate::title::{
    T_CG_ParseClientEffects, T_CG_ParseEffectsText, T_DATA_AssetPoolSizes, T_DATA_AssetPools, T_DATA_ScriptNodeMemory,
    T_DB_FindXAssetHeader, T_DB_InitXAssets, T_DB_ReadRawFile, T_Hunk_UserCreate, T_STR_ScriptNodeMemory,
};

// The asset type, the title's own count, the count here (mapport's POOLS has the same),
// and an asset's size.
const POOLS: [(u32, u32, u32, u32); 2] = [
    (11, 1350, 2700, 160), // loaded_sound
    (28, 600, 1200, 32),   // fx
];

const SCRIPT_NODES: u32 = 4 << 20;
// The title's own buffer for the effects' text, and the type of a raw file.
const EFFECTS_TEXT: u32 = 0x18000;
const RAW_FILE: u32 = 34;

guest_hook!(T_DB_InitXAssets, |ctx, memory| {
    for (asset_type, own, count, size) in POOLS {
        let count_at = T_DATA_AssetPoolSizes + 4 * asset_type;
        if memory.u32_at(count_at) != own {
            continue; // larger already
        }
        // A pool starts with the head of its free list.
        let pool = allocate_guest(4 + count * size, 16);
        if pool == 0 {
            log_warn!("no memory for a larger pool of assets of type %u", asset_type);
            continue;
        }
        memory.store_u32(T_DATA_AssetPools + 4 * asset_type, pool);
        memory.store_u32(count_at, count);
    }
    T_DB_InitXAssets.original(ctx, memory);
});

guest_hook!(T_Scr_CreateNodeMemory, |ctx, memory| {
    ctx.r3.u64 = u64::from(SCRIPT_NODES);
    ctx.r4.u64 = u64::from(T_STR_ScriptNodeMemory);
    ctx.r5.u64 = 1;
    ctx.r6.u64 = 7;
    T_Hunk_UserCreate.call(ctx, memory);
    memory.store_u32(T_DATA_ScriptNodeMemory, ctx.r3.as_u32());
});

guest_hook!(T_CG_ParseClientEffects, |ctx, memory| {
    let (entries, name) = (ctx.r3.as_u32(), ctx.r4.as_u32());
    let handled = preserving(ctx, |ctx| {
        ctx.r3.u64 = u64::from(RAW_FILE);
        ctx.r4.u64 = u64::from(name);
        T_DB_FindXAssetHeader.call(ctx, memory);
        let file = ctx.r3.as_u32();
        if file == 0 {
            return false;
        }
        let size = memory.u32_at(file + 8).saturating_add(1); // with its final 0
        if size <= EFFECTS_TEXT {
            return false;
        }
        let buffer = allocate_guest(size, 16);
        if buffer == 0 {
            return false;
        }
        ctx.r3.u64 = u64::from(name);
        ctx.r4.u64 = u64::from(buffer);
        ctx.r5.u64 = u64::from(size);
        T_DB_ReadRawFile.call(ctx, memory);
        if ctx.r3.as_u32() != 0 {
            ctx.r3.u64 = u64::from(entries);
            ctx.r4.u64 = u64::from(buffer);
            T_CG_ParseEffectsText.call(ctx, memory);
        }
        free_guest(buffer);
        true
    });
    if !handled {
        T_CG_ParseClientEffects.original(ctx, memory);
    }
});
