// Resuming a pass's surface lists must not draw a finished one again.
//
// A pass draws several lists (the world's surfaces, the models', ...) merged by key:
// T_R_DrawSurfStreams (sub_823E2470 in the multiplayer) is given the lists, whose
// streams, 32 bytes each from +120, start with a 64-bit key. At +0 is the first stream
// left, at +4 how many are. It draws from the first, puts it back in order by its next
// key, and drops it once its list is at its end.
//
// A worker draws a pass until its command buffer's limit or until the thread that needs
// the pass asks it to stop, and that thread draws the rest with a second call. The call
// sorts the streams left before it starts, but from stream 0, not from the first left.
// A dropped stream keeps the key it was last drawn with. Where the next key of one left
// is lower, the sort puts the dropped stream among those left and leaves that one out.
// The dropped list is then drawn from its end, which is only compared for equality:
// whatever follows in memory is drawn as surfaces, until one has a material without a
// vertex shader for the world ("Missing decl 'world'", ERR_FATAL), and the GPU can hang
// on what was drawn before it.
//
// So the streams left are moved to the start before the call, where the sort expects
// them. The first call of a pass has them there already.

use crate::guest::{Register, guest_hook};
use crate::title::T_R_DrawSurfStreams;

const STREAMS: u32 = 120;
const STREAM_SIZE: u32 = 32;

guest_hook!(T_R_DrawSurfStreams, |ctx, memory| {
    let lists = ctx.r4.as_u32();
    let first = memory.u32_at(lists);
    let left = memory.u32_at(lists.wrapping_add(4));
    // One stream left is not sorted.
    if first != 0 && left > 1 {
        let to = lists.wrapping_add(STREAMS);
        let from = to.wrapping_add(first.wrapping_mul(STREAM_SIZE));
        // Upwards: the two ranges can overlap.
        for at in (0..left.wrapping_mul(STREAM_SIZE)).step_by(8) {
            memory.store_u64(to.wrapping_add(at), memory.u64_at(from.wrapping_add(at)));
        }
        memory.store_u32(lists, 0);
    }
    T_R_DrawSurfStreams.original(ctx, memory);
});
