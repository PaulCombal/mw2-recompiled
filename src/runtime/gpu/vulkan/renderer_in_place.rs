// A shadow map's pass drawn in place: straight into the texture the copy after it makes,
// at the copy's place, instead of into the EDRAM surface and copied out.
//
// The title draws each sun-shadow cascade into one EDRAM depth surface, from a whole
// clear, then copies it out into its rows of the shadow map texture, clears EDRAM and
// draws the next. The copy is the GPU's time spent imitating EDRAM: at 1080p a fifth
// of the frame's depth work, bandwidth alone.
//
// Where a copy goes is in the registers only at the copy, after the draws. So the pass's
// start is queued behind a gate (recorder.rs): the recorder stops there, and the consumer
// goes on parsing. At the copy it decides. The pass is placed when, exactly, the texture's
// rectangle then holds what the copy would have put there:
//   - the surface was cleared whole to zero, by the EDRAM clear, and nothing has written
//     it since: the texture's rectangle is cleared to the same before the draws;
//   - every draw that tests or writes depth stays inside the copied rectangle, writes no
//     colour and uses no stencil; the draws that leave depth alone go to the surface in
//     a pass of their own (the title clears the surface's stencil within a cascade), and
//     the depth draws after one go on in a pass of their own, behind a gate of their own,
//     placed with the first and keeping what it drew;
//   - no other resolve, and no draw that samples any resolve's copy, came between: the
//     copy's barrier into the pass is made at the pass's start;
//   - the rectangle fits the texture and the pass's colour target.
// Anything else, and a wait for the recorder, decide it as queued: drawn into EDRAM and
// copied, as before. A shadow map's depth copy is made an attachment from the start
// (offered, make_resolve_image), so placing never makes it again and loses what earlier
// copies left outside the rectangle.
//
// Not bit-exact with the copy, in two ways, both at shadow edges alone (docs/performance.md):
// the second cascade is drawn rows further down the texture than in EDRAM, and the float
// window coordinates round differently there, so a triangle edge can move a subpixel step
// and a texel at it flip; and a depth image drawn into keeps the GPU's depth compression
// (HTILE on AMD), which a sample can round differently from the copy's plain one.
//
// Placed, the surface's depth in that rectangle is in the texture, and EDRAM keeps the
// zero of its clear. The next whole clear forgets that; anything that reads the surface
// first, or writes the texture's copy, has it copied back into the surface first
// (settle_copy_back), so the surface is what it would have been. MW2 mostly clears the
// surface before anything reads it, but not always: a player's runs copied back once every
// 5 to 13 frames, though none here does (docs/performance.md).
#![deny(unsafe_op_in_unsafe_fn)]

use super::recorder;
use super::renderer_targets::{DEPTH_ASPECTS, Frame, Targets, transitions_now};
use super::tracked::{self, TrackedImage};
use ash::vk;

/// A pass queued behind its gate, until its copy.
pub struct Pending {
    pub gate: u64,
    pub target: u32,
    pub colour: u32,
    /// The draws that test or write depth, in the title's pixels: the rectangle they cover.
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
    /// InPlace::bound_copies at the pass's start.
    pub bound_copies: u64,
    /// The gates of the passes that went on with its draws after a pass of the surface's
    /// own came between (the title's stencil clear within a cascade): placed with it, each
    /// keeping what the passes before drew.
    pub more: Vec<u64>,
}

/// A surface's depth that is in a texture's rectangle, not in the surface.
pub struct CopyBack {
    pub target: u32,
    pub image: vk::Image,
    pub from: vk::Offset3D,
    pub to: vk::Offset3D,
    pub extent: vk::Extent3D,
}

#[derive(Default)]
pub struct InPlace {
    pub pending: Option<Pending>,
    pub copy_backs: Vec<CopyBack>,
    /// Draws so far that sampled a resolve's copy.
    pub bound_copies: u64,
    // For the report.
    pub placed: u64,
    pub as_queued: u64,
    pub copied_back: u64,
}

impl InPlace {
    /// The pass waiting goes where it was queued, and is counted so, whether this sends it
    /// there or a wait for the recorder already did.
    pub fn as_queued(&mut self) {
        if self.pending.take().is_some() {
            self.as_queued += 1;
            recorder::gate_as_queued();
        }
    }
}

/// Off with MW2_IN_PLACE=0.
pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::env::number(c"MW2_IN_PLACE", 1) != 0)
}

/// Whether the passes into a surface are offered for drawing in place: `shadow` says it
/// is one of the title's shadow maps. The depth copies of such a surface are attachments
/// from their making (make_resolve_image).
pub fn offered(shadow: bool) -> bool {
    // MW2_IN_PLACE_ANY=1 (diagnostics): every single-sampled depth pass, as a replay
    // has no title to say which surfaces are shadow maps.
    #[cfg(feature = "diagnostics")]
    let shadow = shadow || crate::env::flag(c"MW2_IN_PLACE_ANY");
    shadow && enabled()
}

impl Targets {
    /// A draw into the targets `depth` and `colour`, before its pass is chosen: what it
    /// does to the pass waiting. `f` is the frame it is drawn in.
    #[allow(clippy::too_many_arguments)]
    pub fn in_place_draw<F: Frame>(
        &mut self,
        f: &mut F,
        depth: u32,
        colour: u32,
        touches_depth: bool,
        writes_colour: bool,
        stencil: bool,
        scissor: vk::Rect2D,
    ) {
        let Some(pending) = self.in_place.pending.as_mut() else { return };
        if depth != pending.target {
            return;
        }
        if touches_depth {
            if colour != pending.colour || writes_colour || stencil {
                self.in_place.as_queued();
                return;
            }
            pending.x0 = pending.x0.min(scissor.offset.x);
            pending.y0 = pending.y0.min(scissor.offset.y);
            pending.x1 = pending.x1.max(scissor.offset.x + scissor.extent.width as i32);
            pending.y1 = pending.y1.max(scissor.offset.y + scissor.extent.height as i32);
            // After a pass of the surface's own: a pass of its own, which goes where the
            // waiting one goes (in_place_gate).
            if !f.in_place_open() {
                f.end_pass();
            }
        } else if !writes_colour {
            // Into the surface itself, in a pass of its own: its stencil is not the copy's.
            if f.in_place_open() {
                f.end_pass();
            }
        } else {
            self.in_place.as_queued();
        }
    }

    /// Whether the pass a draw opens into `depth` waits for its copy: a gate for it, or
    /// None. `shadow` says the surface is a shadow map's.
    pub fn in_place_gate(
        &mut self,
        depth: u32,
        colour: u32,
        shadow: bool,
        depth_only: bool,
        scissor: vk::Rect2D,
    ) -> Option<u64> {
        // One a wait sent where it was queued, whose copy never came: nothing waits for it.
        if self.in_place.pending.as_ref().is_some_and(|pending| !recorder::gate_is_open(pending.gate)) {
            self.in_place.as_queued();
        }
        if let Some(pending) = self.in_place.pending.as_mut() {
            // The waiting pass's draws going on after a pass of the surface's own.
            if depth != pending.target || colour != pending.colour || !depth_only {
                return None;
            }
            let gate = recorder::gate_open()?;
            pending.more.push(gate);
            return Some(gate);
        }
        if !depth_only || !offered(shadow) {
            return None;
        }
        let target = self.get(depth);
        if !target.zeroed || target.samples != vk::SampleCountFlags::TYPE_1 {
            return None;
        }
        let gate = recorder::gate_open()?;
        self.in_place.pending = Some(Pending {
            gate,
            target: depth,
            colour,
            // The draw opening it.
            x0: scissor.offset.x,
            y0: scissor.offset.y,
            x1: scissor.offset.x + scissor.extent.width as i32,
            y1: scissor.offset.y + scissor.extent.height as i32,
            bound_copies: self.in_place.bound_copies,
            more: Vec::new(),
        });
        Some(gate)
    }

    /// The surface `id` is about to be read, or written in part: its depth back from the
    /// texture first.
    pub fn settle_copy_back<F: Frame>(&mut self, f: &mut F, id: u32) {
        if self.in_place.copy_backs.iter().any(|back| back.target == id) {
            self.copy_back(f, |back| back.target == id);
        }
    }

    /// The texture `image` is about to be written, or destroyed: every surface's depth in
    /// it back first.
    pub fn settle_copy_backs_from<F: Frame>(&mut self, f: &mut F, image: vk::Image) {
        if image != vk::Image::null() && self.in_place.copy_backs.iter().any(|back| back.image == image) {
            self.copy_back(f, |back| back.image == image);
        }
    }

    /// The surface `id` was cleared whole, or is gone: what was in the texture is no longer
    /// its.
    pub fn forget_copy_back(&mut self, id: u32) {
        self.in_place.copy_backs.retain(|back| back.target != id);
    }

    fn copy_back<F: Frame>(&mut self, f: &mut F, which: impl Fn(&CopyBack) -> bool) {
        f.end_pass();
        let mut kept = Vec::new();
        for back in std::mem::take(&mut self.in_place.copy_backs) {
            if !which(&back) {
                kept.push(back);
                continue;
            }
            self.in_place.copied_back += 1;
            let target = self.get_mut(back.target);
            target.zeroed = false;
            super::renderer_targets::record_use(target.image, DEPTH_ASPECTS, &mut target.track, tracked::COPIED_TO, true);
            let into = target.image;
            // The texture is in its sampled use whenever a copy back is waiting: anything
            // that would take it out of that settles first. Out of it and back by barriers
            // of its own, so its own record still holds.
            let mut use_now: TrackedImage = tracked::SAMPLED;
            let out = use_now.enter(tracked::COPIED_FROM, true);
            let back_in = use_now.enter(tracked::SAMPLED, true);
            let (from, image) = (back.from, back.image);
            let (to, extent) = (back.to, back.extent);
            recorder::command(move |c| {
                let depth = vk::ImageSubresourceLayers {
                    aspect_mask: vk::ImageAspectFlags::DEPTH,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                };
                let region =
                    vk::ImageCopy { src_subresource: depth, src_offset: from, dst_subresource: depth, dst_offset: to, extent };
                // SAFETY: the recorder's command buffer; both images live until a retire, and
                // the texture's until every copy back from it is made (settle_copy_backs_from).
                unsafe {
                    transitions_now(c, [out.map(|t| (image, DEPTH_ASPECTS, t)), None]);
                    c.vk.cmd_copy_image(
                        c.into,
                        image,
                        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                        into,
                        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                        &[region],
                    );
                    transitions_now(c, [back_in.map(|t| (image, DEPTH_ASPECTS, t)), None]);
                }
            });
        }
        self.in_place.copy_backs = kept;
    }
}
