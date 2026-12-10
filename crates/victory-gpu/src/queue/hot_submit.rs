//! Hot module: the submit thread's work
//! for each job of the line ([`behind`]) and the present-time decision whether
//! a present runs what queues still hold. Compiled into victory-gpu, and in
//! the hot build also into victory_hot.dll; it reaches the rest of the crate
//! through `gpu` alone and defines no statics.

#[cfg(not(victory_hot_image))]
use crate as gpu;
#[cfg(victory_hot_image)]
use victory_runtime::{tracing, victory_gpu as gpu};

use gpu::queue::behind::{self, BUSY, FORCED, Job, QUEUED, STATS};
use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;

gpu::reloadable! {
    /// Whether a present runs what queues still hold ([`gpu::queue::force_switch`]).
    pub fn forces() -> bool {

        gpu::queue::force_switch()
    }
}

gpu::reloadable! {
    /// Does one job the line took out; `forced`: a present passes a wait of
    /// it that was not met.
    pub fn go(job: Job, forced: bool) {

        let began = Instant::now();
        let _doing = gpu::timeline::span(match job {
            Job::Run(..) => "the line: a submission",
            Job::Joined(..) => "the line: submissions joined",
            Job::Present(..) => "the line: a present",
            Job::Signal(..) => "the line: a signal",
            _ => "the line: a wait that is met",
        });
        if forced {
            STATS[FORCED].fetch_add(1, Relaxed);
            #[cfg(feature = "diagnostics")]
            gpu::copystat::add(gpu::copystat::C::Forced, 1);
            behind::FORCED_ONCE.call_once(|| tracing::warn!("a queue still stood at a wait at a present: it was not met"));
        }

        match job {
            // (A folded one is unfolded, never done.)
            Job::Wait(..) | Job::Lists(..) => {}
            Job::Value(queue, wait) => {
                if !forced {
                    gpu::host::two_queues::value_passed(queue, &wait);
                }
            }
            Job::Run(queue, lists, order) => {
                #[cfg(feature = "diagnostics")]
                gpu::capture::op(queue, || format!("RUN submission of {} lists (its thread's)", order.len()));
                let after = gpu::host::two_queues::take_after(queue);
                gpu::host::two_queues::for_title(gpu::queue::kind_of(queue), after, || match gpu::host::host() {
                    Some(host) => host.execute_late(lists, order),
                    None => drop(lists),
                });
                QUEUED.fetch_sub(1, Relaxed);
            }
            Job::Joined(queue, lists, order, parts, signals) => {
                #[cfg(feature = "diagnostics")]
                gpu::capture::op(queue, || {
                    format!("RUN {} parts of submissions in one, {} lists (its thread's)", 1 + parts.len(), order.len())
                });
                let after = gpu::host::two_queues::take_after(queue);
                gpu::host::two_queues::for_title(gpu::queue::kind_of(queue), after, || match gpu::host::host() {
                    Some(host) => host.execute_parts(lists, order, &parts),
                    None => drop(lists),
                });
                // (A part that had no list is one all the same.)
                QUEUED.fetch_sub(1 + parts.len() as u64, Relaxed);
                for (fence, value) in signals {
                    if !gpu::host::late_signal(fence, value) {
                        gpu::fence::set(fence as _, value, gpu::fence::PublicationSource::BehindJoined, queue);
                    }
                }
            }
            Job::Signal(fence, value) => {
                if !gpu::host::late_signal(fence, value) {
                    gpu::fence::set(fence as _, value, gpu::fence::PublicationSource::BehindWorker, 0);
                }
            }
            Job::Present(texture, overlay, shown) => {
                if let Some((texture, state)) = texture {
                    // (Where its lists were not translated when the title
                    // presented: the state they left it in.)
                    let state = if state == u32::MAX { texture.state.load(Relaxed) } else { state };
                    let over = overlay.as_ref().map(|(ov, ov_state)| {
                        let st = if *ov_state == u32::MAX { ov.state.load(Relaxed) } else { *ov_state };
                        (&ov.texture, st)
                    });
                    gpu::queue::show_planes(&texture.texture, state, over, shown);
                }
                QUEUED.fetch_sub(1, Relaxed);
            }
        }

        // (The mark was this submission's alone.)
        gpu::heap_marks::set_mark(0);
        STATS[BUSY].fetch_add(began.elapsed().as_micros() as u64, Relaxed);
    }
}
