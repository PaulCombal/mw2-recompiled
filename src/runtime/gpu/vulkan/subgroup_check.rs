// MW2_SUBGROUP_CHECK: whether a subgroup of pixel invocations ever holds two draws, on
// the device the renderer draws on, looked at once at initialise (diagnostics builds).
//
// The translated pixel shaders read their draw's record through a flat input made
// uniform again with OpGroupNonUniformBroadcastFirst (docs/shaders.md, "Finding the
// record"): right only if no subgroup holds the invocations of two draws. Vulkan does not
// promise it. The check draws 10^6 tiny adjacent triangles, each its own draw, made as
// the renderer makes a run of draws (renderer_draw.rs's make_run: vkCmdDrawMultiEXT and
// vkCmdDrawMultiIndexedEXT runs of fewer than maxMultiDrawCount, at most 2047, the record
// in BaseVertex; one vkCmdDraw or vkCmdDrawIndexed a draw without VK_EXT_multi_draw or
// under MW2_NO_MULTI_DRAW), with a pixel shader that writes
// broadcastFirst(record) != record into an R32_UINT attachment, which is read back. The
// record is written above that bit, and every pixel is held to the triangle that covers
// it, so that a check whose draws did not reach the pixels as laid out gives no verdict;
// so does a device without the basic and ballot subgroup operations in the fragment stage,
// where the pixel shader cannot run ("could not run").
// The control follows a clean check: the same triangles in one draw, each handing on
// its own first vertex as the record, which shows whether the device packs several
// triangles into one subgroup at all, and so whether the check could have seen a failure;
// the check passes only if it could ("no verdict" where the control saw no subgroup hold
// two triangles). MW2_SUBGROUP_CHECK=2 runs the control alone.
//
// Its runs are the renderer's, after the multi-draw check (multi_draw_check.rs) has had
// its say. Unsafe by nature: every call
// is Vulkan's, on the renderer's device, before anything else records on it, through
// draw_check.rs.
#![deny(unsafe_op_in_unsafe_fn)]

use super::device::Vk;
use super::draw_check::{self, Drawing, UNDRAWN};
use super::renderer_draw::longest_run;
use super::spirv_builtin::{grid_vertex_shader, subgroup_check_pixel_shader};
use crate::log::{log_info, log_warn};
use ash::vk;
use std::ffi::CStr;

const TRIANGLES: u32 = 1_000_000;
// Two triangles a cell of 2x2 pixels, the top-left and the bottom-right half, which
// share the cell's diagonal (each one to three pixels), 1024 cells a row.
const COLUMNS: u32 = 1024;
const CELL: u32 = 2;
const WIDTH: u32 = COLUMNS * CELL;
const HEIGHT: u32 = 1024;
const CELLS: u32 = TRIANGLES / 2;
const PIXELS: u64 = CELLS as u64 * (CELL * CELL) as u64;
const _: () = assert!(TRIANGLES.is_multiple_of(2) && CELLS.div_ceil(COLUMNS) * CELL <= HEIGHT);

/// MW2_SUBGROUP_CHECK: 0 off, 1 the check (and its control after a clean one), 2 the
/// control alone.
fn mode() -> u64 {
    crate::env::number(c"MW2_SUBGROUP_CHECK", 0)
}

/// Runs the check when MW2_SUBGROUP_CHECK asks for it, and says what it found.
///
/// # Safety
/// `vk` is the renderer's live device, of `physical`, with `queue` of `queue_family`;
/// nothing else records on the device yet.
pub unsafe fn run(
    vk: &Vk,
    physical: vk::PhysicalDevice,
    queue: vk::Queue,
    queue_family: u32,
    memory: &vk::PhysicalDeviceMemoryProperties,
) {
    let mode = mode();
    if mode == 0 {
        return;
    }
    if mode == 2 {
        // SAFETY: the caller's.
        unsafe { attempt(vk, physical, queue, queue_family, memory, true) };
        return;
    }
    // SAFETY (both attempts): the caller's; the first has destroyed its objects, or left
    // them to a lost device.
    match unsafe { attempt(vk, physical, queue, queue_family, memory, false) } {
        Some(Outcome::Shared(pixels)) => log_warn!(
            "renderer: subgroup check FAILED: subgroups held two draws (%llu pixels), so a pixel shader can read another draw's record",
            pixels
        ),
        Some(Outcome::Clean) => match unsafe { attempt(vk, physical, queue, queue_family, memory, true) } {
            Some(Outcome::Shared(_)) => log_info!(
                "renderer: subgroup check passed: no subgroup held two draws, where the control's held several triangles of one draw"
            ),
            Some(Outcome::Clean) => log_info!(
                "renderer: subgroup check: no subgroup held two draws, but the control's never held two triangles of one draw either, so the check could not fail on this device; no verdict"
            ),
            Some(Outcome::NoVerdict) | None => {
                log_warn!(
                    "renderer: subgroup check: no subgroup held two draws, but the control gave nothing; no verdict"
                )
            }
        },
        Some(Outcome::NoVerdict) | None => {}
    }
}

/// What a check or a control saw, where its triangles drew as laid out.
enum Outcome {
    /// No subgroup held two draws (the control: two triangles).
    Clean,
    /// Pixels given another draw's (the control: triangle's) record.
    Shared(u64),
    /// The triangles did not draw as laid out.
    NoVerdict,
}

/// One check, or the control; None where it could not run.
///
/// # Safety
/// run's.
unsafe fn attempt(
    vk: &Vk,
    physical: vk::PhysicalDevice,
    queue: vk::Queue,
    queue_family: u32,
    memory: &vk::PhysicalDeviceMemoryProperties,
    control: bool,
) -> Option<Outcome> {
    // SAFETY: the caller's.
    match unsafe { check(vk, physical, queue, queue_family, memory, control) } {
        Ok(outcome) => Some(outcome),
        Err(what) => {
            log_warn!(
                "renderer: subgroup check%s: could not run (%s)",
                if control { c" (control)" } else { c"" },
                what
            );
            None
        }
    }
}

/// # Safety
/// run's.
unsafe fn check(
    vk: &Vk,
    physical: vk::PhysicalDevice,
    queue: vk::Queue,
    queue_family: u32,
    memory: &vk::PhysicalDeviceMemoryProperties,
    control: bool,
) -> Result<Outcome, &'static CStr> {
    let mut subgroup = vk::PhysicalDeviceSubgroupProperties::default();
    let mut properties = vk::PhysicalDeviceProperties2 {
        p_next: (&mut subgroup as *mut vk::PhysicalDeviceSubgroupProperties).cast(),
        ..Default::default()
    };
    // SAFETY: the caller's physical device; the chain lives across the call.
    unsafe { vk.get_physical_device_properties2(physical, &mut properties) };
    // The pixel shader's GroupNonUniform and GroupNonUniformBallot (OpGroupNonUniformBroadcastFirst)
    // need the basic and ballot operations in the fragment stage, which Vulkan 1.1 does not
    // require (only the basic ones, in compute): without them the pipeline is invalid usage
    // and anything it draws means nothing, so there is no verdict.
    log_info!(
        "renderer: subgroup check: subgroups of %u, operations 0x%x in stages 0x%x",
        subgroup.subgroup_size,
        subgroup.supported_operations.as_raw(),
        subgroup.supported_stages.as_raw()
    );
    if !supports_pixel_ballot(&subgroup) {
        return Err(c"no ballot subgroup operations in the pixel stage");
    }
    let vertex = grid_vertex_shader(control, COLUMNS as i32, CELL as i32, WIDTH, HEIGHT);
    let pixel = subgroup_check_pixel_shader();
    // MW2_DUMP_SHADERS: both, for spirv-val.
    super::trace::dump_builtin("subgroup_check_vertex", &vertex);
    super::trace::dump_builtin("subgroup_check_pixel", &pixel);
    // A triangle's three indices, for the indexed half.
    let drawing = Drawing { vertex: &vertex, pixel: &pixel, width: WIDTH, height: HEIGHT, indices: &[0, 1, 2] };
    let device = draw_check::Device { vk, queue, queue_family, memory };
    let mut made = None;
    // SAFETY: the caller's; record_draws records draws of the three indices at most.
    let drawn = unsafe {
        draw_check::draw(device, &drawing, |vk, c, _| made = Some(record_draws(vk, c, control)))?
    };
    let made = made.ok_or(c"draws")?;
    Ok(say(&subgroup, control, &made, &count(&drawn.texels), drawn.milliseconds))
}

/// Whether the device runs the check's pixel shader: subgroup operations in the fragment
/// stage, the basic ones and ballot's.
fn supports_pixel_ballot(subgroup: &vk::PhysicalDeviceSubgroupProperties) -> bool {
    subgroup.supported_stages.contains(vk::ShaderStageFlags::FRAGMENT)
        && subgroup.supported_operations.contains(vk::SubgroupFeatureFlags::BASIC | vk::SubgroupFeatureFlags::BALLOT)
}

/// How the draws were made, for the report line.
struct Made {
    alone: u32,
    runs: u32,
    in_runs: u32,
    longest: u32,
}

/// The draws: the first half without indices, the second with, each run made as
/// renderer_draw.rs's make_run makes one; the control one draw of every triangle.
///
/// # Safety
/// `c` is recording on `vk`'s device, inside the rendering instance, the pipeline and the
/// index buffer bound.
unsafe fn record_draws(vk: &Vk, c: vk::CommandBuffer, control: bool) -> Made {
    // A run makes fewer draws than maxMultiDrawCount (renderer_draw.rs's draw).
    let longest = longest_run(vk);
    let mut made = Made { alone: 0, runs: 0, in_runs: 0, longest };
    // SAFETY (every call): the caller's.
    unsafe {
        if control {
            vk.cmd_draw(c, TRIANGLES * 3, 1, 0, 0);
            made.alone = 1;
            return made;
        }
        let half = TRIANGLES / 2;
        let mut draws: Vec<vk::MultiDrawInfoEXT> = Vec::with_capacity(longest as usize);
        let mut indexed: Vec<vk::MultiDrawIndexedInfoEXT> = Vec::with_capacity(longest as usize);
        let mut k = 0;
        while k < TRIANGLES {
            let end = if k < half { half } else { TRIANGLES };
            let count = if longest >= 2 { longest.min(end - k) } else { 1 };
            if count == 1 {
                made.alone += 1;
                if k < half {
                    vk.cmd_draw(c, 3, 1, k * 3, 0);
                } else {
                    vk.cmd_draw_indexed(c, 3, 1, 0, (k * 3) as i32, 0);
                }
            } else {
                made.runs += 1;
                made.in_runs += count;
                if k < half {
                    draws.clear();
                    draws.extend((k..k + count).map(|t| vk::MultiDrawInfoEXT { first_vertex: t * 3, vertex_count: 3 }));
                    vk.cmd_draw_multi(c, &draws, 1, 0);
                } else {
                    indexed.clear();
                    indexed.extend((k..k + count).map(|t| vk::MultiDrawIndexedInfoEXT {
                        first_index: 0,
                        index_count: 3,
                        vertex_offset: (t * 3) as i32,
                    }));
                    vk.cmd_draw_multi_indexed(c, &indexed, 1, 0, None);
                }
            }
            k += count;
        }
    }
    made
}

/// What the pixels say: [the record broadcast agreed, another record broadcast, a pixel of
/// a cell left undrawn, anything else drawn: a cell's pixel by a triangle not covering it,
/// or a pixel outside the cells]. A cell's top-left pixel is its first triangle's and its
/// bottom-right its second's; the two on the shared edge either's, as Vulkan's tie-break
/// leaves to the device, so long as it is one of the cell's two. The margin outside the
/// cells, left undrawn as it should be, is counted nowhere.
fn count(texels: &[u32]) -> [u64; 4] {
    let mut counts = [0u64; 4];
    for (at, &texel) in texels.iter().enumerate() {
        let (x, y) = (at as u32 % WIDTH, at as u32 / WIDTH);
        let cell = (y / CELL) * COLUMNS + x / CELL;
        let kind = if cell >= CELLS {
            if texel == UNDRAWN {
                continue;
            }
            3
        } else if texel == UNDRAWN {
            2
        } else {
            let first = cell * 2 * 3;
            let second = first + 3;
            let (inside_x, inside_y) = (x % CELL, y % CELL);
            let record = texel >> 1;
            let laid_out = match (inside_x, inside_y) {
                (0, 0) => record == first,
                (1, 1) => record == second,
                _ => record == first || record == second,
            };
            if !laid_out { 3 } else { (texel & 1) as usize }
        };
        counts[kind] += 1;
    }
    counts
}

fn say(
    subgroup: &vk::PhysicalDeviceSubgroupProperties,
    control: bool,
    made: &Made,
    counts: &[u64; 4],
    milliseconds: f64,
) -> Outcome {
    // Every pixel laid out drawn by its own triangle, nothing else drawn.
    let drawn = counts[0] + counts[1];
    log_info!(
        "renderer: subgroup check%s: %u triangles, %u draws alone and %u in %u multi-draw runs of up to %u, subgroups of %u, the GPU %.0f ms: %llu of %llu pixels drawn, %llu given another %s's record",
        if control { c" (control: one draw, a record a triangle)" } else { c"" },
        TRIANGLES,
        made.alone,
        made.in_runs,
        made.runs,
        made.longest,
        subgroup.subgroup_size,
        milliseconds,
        drawn,
        PIXELS,
        counts[1],
        if control { c"triangle" } else { c"draw" }
    );
    if drawn != PIXELS || counts[2] != 0 || counts[3] != 0 {
        log_warn!(
            "renderer: subgroup check: the triangles did not draw as laid out (%llu pixels drawn by their own triangle, %llu left undrawn, %llu drawn wrong); no verdict",
            drawn,
            counts[2],
            counts[3]
        );
        return Outcome::NoVerdict;
    }
    if control {
        if counts[1] != 0 {
            log_info!("renderer: subgroup check (control): a subgroup holds several triangles of one draw");
        } else {
            log_info!("renderer: subgroup check (control): no subgroup held two triangles of one draw");
        }
    }
    if counts[1] == 0 { Outcome::Clean } else { Outcome::Shared(counts[1]) }
}
