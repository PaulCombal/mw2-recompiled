// The runtime's functions under C names: those the guest code calls (PPC_QueryTimebase,
// mw2_xma_register_store) and those other Rust calls through an extern declaration
// (renderer_frame.rs). Each converts between C and a safe module's types and nothing else.

#[cfg(feature = "diagnostics")]
mod diagnostics {
    use crate::runtime::{clock, pacing_trace, stutters};
    use std::sync::Once;

    fn now_us() -> i64 {
        pacing_trace::microseconds(clock::nanoseconds())
    }

    #[unsafe(no_mangle)]
    extern "C" fn mw2_stutters_finished(_serial: u64, world: bool) {
        static WATCHING: Once = Once::new();
        stutters::finished(now_us(), world, || {
            WATCHING.call_once(|| {
                std::thread::spawn(stutters::watch_for_stalls);
            });
        });
    }
}

// The kernel, as the recompiled code declares it.
mod kernel_exports {
    use crate::runtime::kernel;

    /// The guest's timebase, which every mftb reads (ppc_rt declares it).
    #[unsafe(no_mangle)]
    extern "C" fn PPC_QueryTimebase() -> u64 {
        kernel::misc::timebase()
    }

    /// What the recompiled code's stw would write; the hardware reads its registers
    /// little-endian, so the title wrote them with stwbrx. The guest's stores into the XMA
    /// decoder's register window (kernel/xma.rs) come here through config/mw2_hooks.rs.
    #[unsafe(no_mangle)]
    extern "C" fn mw2_xma_register_store(address: u32, value: u32) {
        kernel::xma::register_store(address, value.swap_bytes());
    }
}
