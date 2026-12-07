// The multi-draw check: whether the device's VK_EXT_multi_draw draws what it is given, made
// as the renderer makes its runs, looked at once at every start before anything else
// records. Where either kind (vkCmdDrawMultiEXT, vkCmdDrawMultiIndexedEXT) does not,
// every draw is made with a call of its own (Vk::stop_multi_draw), as on a device without
// the extension: the kind that drew right has not been seen drawing right in play there.
// On Intel's Windows driver for its Gen9 chips (UHD 620, 101.2145), MW2_SUBGROUP_CHECK's
// multi-draw runs, both kinds, left half of its pixels undrawn, the kind not told
// apart, and the device was lost in the first level; with a call a draw it played.
//
// Each kind draws three runs: one of as many draws as the renderer's longest run, then
// another as long and one of four, these two with their records 2^26 up, 256 MB into the
// arena, as far as the records of the renderer's later frame slots go. Each draw is one
// triangle, the record its first vertex or vertex offset, as the renderer's
// (renderer_draw.rs's join); the indexed draws take their three indices from 64 places in
// the index buffer, 16-bit, and a fourth indexed run as long as the first takes them as
// 32-bit indices, which the renderer binds for a draw whose indices are. The triangles are
// halves of 2x2 cells (spirv_builtin.rs's grid_vertex_shader), the pixel shader writes
// the record into an R32_UINT target, and each triangle's own pixel must hold its record,
// the two its cell's triangles share one of theirs; a pixel holding another draw's
// record fails that draw too. An indexed draw's record is 2^25 above a plain one's, so a
// pixel holding a record no draw was given still says the kind that failed, for the log.
// A check that could not run stops the multi-draws as one that failed.
//
// Unsafe by nature: every call is Vulkan's, through draw_check.rs.
#![deny(unsafe_op_in_unsafe_fn)]

use super::device::Vk;
use super::draw_check::{self, Drawing, UNDRAWN};
use super::renderer_draw::longest_run;
use super::spirv_builtin::{GRID_VERTEX_MASK, grid_vertex_shader, record_pixel_shader};
use crate::log::{log_info, log_warn};
use ash::vk;

const COLUMNS: u32 = 64;
const CELL: u32 = 2;
const WIDTH: u32 = COLUMNS * CELL;
// The records of the high runs start here, and an indexed draw's are this far above a
// plain one's, so that a record no draw was given still says its kind: bits above the
// ones grid_vertex_shader keeps.
const HIGH: u32 = 1 << 26;
const INDEXED_BIT: u32 = 1 << 25;
const _: () = assert!((HIGH | INDEXED_BIT) & GRID_VERTEX_MASK == 0 && HIGH < i32::MAX as u32 / 2);
const SHORT_RUN: u32 = 4;
// The indexed draws' places in the index buffer: a triangle's indices, this many times.
const INDEX_PLACES: u32 = 64;
// Where the 32-bit indices start in the index buffer: after the 16-bit ones, at a
// multiple of 4 bytes as a 32-bit binding's offset must be.
const WIDE_AT: u64 = INDEX_PLACES as u64 * 3 * 2;
const _: () = assert!(WIDE_AT.is_multiple_of(4));

/// One run: its kind, whether its indices are 32-bit, its draws, where its records start.
struct Run {
    indexed: bool,
    wide: bool,
    draws: u32,
    base: u32,
}

/// Checks both kinds of multi-draw and stops making multi-draws where either did not draw
/// as laid out.
///
/// # Safety
/// `vk` is the renderer's live device, with `queue` of `queue_family`; nothing else
/// records on the device yet (the recorder starts after).
pub unsafe fn run(vk: &Vk, queue: vk::Queue, queue_family: u32, memory: &vk::PhysicalDeviceMemoryProperties) {
    // The longest run, as renderer_draw.rs makes it: fewer draws than the device's limit
    // and LONGEST_RUN; under two it makes none.
    let longest = longest_run(vk);
    if longest < 2 {
        return;
    }
    let runs: Vec<Run> = [false, true]
        .into_iter()
        .flat_map(|indexed| {
            let kind = if indexed { INDEXED_BIT } else { 0 };
            let narrow = |draws, base| Run { indexed, wide: false, draws, base };
            let mut runs = vec![narrow(longest, kind), narrow(longest, HIGH | kind), narrow(SHORT_RUN, HIGH | kind)];
            if indexed {
                runs.push(Run { indexed, wide: true, draws: longest, base: kind });
            }
            runs
        })
        .collect();
    // Each triangle's record and kind, in the order drawn; a kind whose triangles are odd
    // in number gets one undrawn after them, so that no cell holds two kinds.
    let mut triangles: Vec<(u32, bool)> = Vec::new();
    let mut first_of_run = Vec::with_capacity(runs.len());
    for (at, run) in runs.iter().enumerate() {
        let first = triangles.len() as u32;
        first_of_run.push(first);
        triangles.extend((first..first + run.draws).map(|t| (run.base + t * 3, run.indexed)));
        let kind_ends = runs.get(at + 1).is_none_or(|next| next.indexed != run.indexed);
        if kind_ends && !triangles.len().is_multiple_of(2) {
            triangles.push((UNDRAWN, run.indexed));
        }
    }
    let cells = triangles.len() as u32 / 2;
    let height = cells.div_ceil(COLUMNS) * CELL;
    let vertex = grid_vertex_shader(false, COLUMNS as i32, CELL as i32, WIDTH, height);
    let pixel = record_pixel_shader();
    // MW2_DUMP_SHADERS: both, for spirv-val.
    #[cfg(feature = "diagnostics")]
    {
        super::trace::dump_builtin("multi_draw_check_vertex", &vertex);
        super::trace::dump_builtin("multi_draw_check_pixel", &pixel);
    }
    // The 16-bit indices, then the same as 32-bit ones from WIDE_AT on, as pairs of 16 bits.
    let indices: Vec<u16> = (0..INDEX_PLACES)
        .flat_map(|_| [0u16, 1, 2])
        .chain((0..INDEX_PLACES).flat_map(|_| [0u16, 0, 1, 0, 2, 0]))
        .collect();
    let drawing = Drawing { vertex: &vertex, pixel: &pixel, width: WIDTH, height, indices: &indices };
    let device = draw_check::Device { vk, queue, queue_family, memory };
    let record = |vk: &Vk, c: vk::CommandBuffer, index_buffer: vk::Buffer| {
        let mut plain = Vec::new();
        let mut indexed = Vec::new();
        for (run, &first) in runs.iter().zip(&first_of_run) {
            let records = (first..first + run.draws).map(|t| run.base + t * 3);
            // SAFETY: draw's: inside its rendering instance, the pipeline bound, the index
            // buffer of INDEX_PLACES triangles of each width bound here; the kind's limit is
            // at least 2.
            unsafe {
                if run.indexed {
                    if run.wide {
                        vk.cmd_bind_index_buffer(c, index_buffer, WIDE_AT, vk::IndexType::UINT32);
                    } else {
                        vk.cmd_bind_index_buffer(c, index_buffer, 0, vk::IndexType::UINT16);
                    }
                    indexed.clear();
                    indexed.extend(records.zip(first..).map(|(record, t)| vk::MultiDrawIndexedInfoEXT {
                        first_index: (t % INDEX_PLACES) * 3,
                        index_count: 3,
                        vertex_offset: record as i32,
                    }));
                    vk.cmd_draw_multi_indexed(c, &indexed, 1, 0, None);
                } else {
                    plain.clear();
                    plain.extend(records.map(|record| vk::MultiDrawInfoEXT { first_vertex: record, vertex_count: 3 }));
                    vk.cmd_draw_multi(c, &plain, 1, 0);
                }
            }
        }
    };
    // SAFETY: the caller's; the draws read no more indices than the buffer holds.
    let drawn = match unsafe { draw_check::draw(device, &drawing, record) } {
        Ok(drawn) => drawn,
        Err(what) => {
            log_warn!("renderer: multi-draw check could not run (%s); every draw is made with a call of its own", what);
            vk.stop_multi_draw();
            return;
        }
    };
    let verdict = judge(&drawn.texels, height, &triangles);
    if verdict.wrong == [0; 2] && verdict.astray == [0; 2] && verdict.unknown == 0 {
        log_info!(
            "renderer: multi-draw check: runs of up to %u draws, without indices and with 16- and 32-bit ones, drew as laid out (%.1f ms)",
            longest,
            drawn.milliseconds
        );
        return;
    }
    // Either kind failing stops both: a device seen failing one has not been seen drawing
    // the other right in play.
    for indexed in [false, true] {
        let kind = usize::from(indexed);
        let made: u32 = runs.iter().filter(|run| run.indexed == indexed).map(|run| run.draws).sum();
        log_warn!(
            "renderer: multi-draw check: of %u draws made in %s runs, %u did not draw as laid out, and %u pixels hold a record none of them was given",
            made,
            if indexed { c"vkCmdDrawMultiIndexedEXT" } else { c"vkCmdDrawMultiEXT" },
            verdict.wrong[kind],
            verdict.astray[kind]
        );
    }
    log_warn!(
        "renderer: multi-draw check: %u pixels hold a value no draw was given; every draw is made with a call of its own",
        verdict.unknown
    );
    vk.stop_multi_draw();
}

/// What the target says, of each kind (plain, indexed): the triangles not drawn as laid
/// out and the pixels holding a record of the kind no draw was given; and the pixels
/// holding a value no draw of either kind could have been given.
struct Verdict {
    wrong: [u32; 2],
    astray: [u32; 2],
    unknown: u32,
}

/// A cell's top-left pixel is its first triangle's and its bottom-right its second's; the
/// two on the shared edge either's, as Vulkan's tie-break leaves to the device. A pixel
/// holding another record fails the cell's triangle or triangles it should hold and the
/// draw whose record it holds, which is how a pixel drawn outside every cell fails its
/// draw too; one holding a record no draw was given fails the kind its bits say, and
/// anything else both kinds.
fn judge(texels: &[u32], height: u32, triangles: &[(u32, bool)]) -> Verdict {
    let mut verdict = Verdict { wrong: [0; 2], astray: [0; 2], unknown: 0 };
    let cells = triangles.len() / 2;
    let drawn_by: std::collections::HashMap<u32, usize> = triangles
        .iter()
        .enumerate()
        .filter(|(_, (record, _))| *record != UNDRAWN)
        .map(|(t, &(record, _))| (record, t))
        .collect();
    let mut failed = vec![false; triangles.len()];
    for y in 0..height {
        for x in 0..WIDTH {
            let texel = texels[(y * WIDTH + x) as usize];
            let cell = ((y / CELL) * COLUMNS + x / CELL) as usize;
            let expected: &[usize] = if cell >= cells {
                &[]
            } else {
                match (x % CELL, y % CELL) {
                    (0, 0) => &[2 * cell],
                    (1, 1) => &[2 * cell + 1],
                    _ => &[2 * cell, 2 * cell + 1],
                }
            };
            if expected.iter().any(|&t| triangles[t].0 == texel) || (expected.is_empty() && texel == UNDRAWN) {
                continue;
            }
            for &t in expected {
                failed[t] = true;
            }
            match drawn_by.get(&texel) {
                Some(&t) => failed[t] = true,
                None if texel == UNDRAWN => {}
                // A record no draw was given, of the kind its bits say.
                None if texel & !(GRID_VERTEX_MASK | HIGH | INDEXED_BIT) == 0 => {
                    verdict.astray[usize::from(texel & INDEXED_BIT != 0)] += 1;
                }
                None => verdict.unknown += 1,
            }
        }
    }
    for (&(record, indexed), &failed) in triangles.iter().zip(&failed) {
        // The padding triangle, drawn by no one, is not judged.
        if failed && record != UNDRAWN {
            verdict.wrong[usize::from(indexed)] += 1;
        }
    }
    verdict
}
