//! The swap chain's own queue (`LARP_PRESENT_QUEUE`, on unless `0`; not
//! with Streamline's swap chain, which is made on its queue proxy).
//!
//! A present runs on the queue its swap chain was made on, behind every
//! list sent to that queue before it. On the title's graphics queue, where
//! the card is what holds a frame back, a picture frame generation shows
//! between two of the title's frames is copied and presented behind the
//! title's next frame's work: it reaches the screen when that has run, not
//! at its time, so two pictures land almost together and a long gap follows
//! (issue #173). On a queue of its own each copy and present waits only for
//! what it reads, through a fence: frame generation's pictures for the list
//! that made them (`crate::dlssfg`), the title's plain present for the
//! graphics queue's work so far ([`PresentQueue::behind`]). DXGI holds back
//! only the swap chain's own queue until a buffer is free again: the
//! graphics queue's copy into a buffer waits for this queue's last present
//! ([`PresentQueue::presented`], [`PresentQueue::before_copy`]).

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

pub(crate) struct PresentQueue {
    queue: ID3D12CommandQueue,
    /// Signalled on the graphics queue, waited for on this one.
    behind: ID3D12Fence,
    behind_sent: AtomicU64,
    /// Signalled on this queue behind each present.
    after: ID3D12Fence,
    after_sent: AtomicU64,
    /// Signalled on this queue for [`PresentQueue::idle`].
    idle: ID3D12Fence,
    idle_sent: AtomicU64,
    /// Auto-reset event for [`PresentQueue::idle`], as `usize`.
    event: usize,
}

// SAFETY: D3D12 queues and fences are free-threaded; the event is a handle.
unsafe impl Send for PresentQueue {}
// SAFETY: as above.
unsafe impl Sync for PresentQueue {}

static QUEUE: OnceLock<Option<PresentQueue>> = OnceLock::new();

fn wanted() -> bool {
    std::env::var("LARP_PRESENT_QUEUE").map_or(true, |v| v.trim() != "0")
}

/// `LARP_PRESENT_QUEUE=fallback`: the swap chain on this queue, frame
/// generation's lists on the graphics queue, as when the fence of frame
/// generation's side here cannot be made (to test that fallback).
pub(crate) fn fallback_forced() -> bool {
    static FORCED: OnceLock<bool> = OnceLock::new();
    *FORCED.get_or_init(|| std::env::var("LARP_PRESENT_QUEUE").is_ok_and(|v| v.trim() == "fallback"))
}

/// The present queue, made the first time (`None`: not wanted, or the host
/// refused it; the swap chain is then made on the graphics queue).
pub(crate) fn make(device: &ID3D12Device) -> Option<&'static PresentQueue> {
    QUEUE
        .get_or_init(|| {
            if !wanted() {
                tracing::info!("presents: on the graphics queue (LARP_PRESENT_QUEUE=0)");
                return None;
            }
            // SAFETY: plain object creation.
            let made = unsafe {
                (|| -> windows::core::Result<PresentQueue> {
                    let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                        Priority: D3D12_COMMAND_QUEUE_PRIORITY_HIGH.0,
                        ..Default::default()
                    })?;
                    let behind: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
                    let after: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
                    let idle: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
                    let event = CreateEventW(None, false, false, None)?;
                    Ok(PresentQueue {
                        queue,
                        behind,
                        behind_sent: AtomicU64::new(0),
                        after,
                        after_sent: AtomicU64::new(0),
                        idle,
                        idle_sent: AtomicU64::new(0),
                        event: event.0 as usize,
                    })
                })()
            };
            match made {
                Ok(made) => {
                    tracing::info!("presents: on a queue of their own");
                    Some(made)
                }
                Err(e) => {
                    tracing::warn!(error = %e, "presents: no queue of their own; on the graphics queue");
                    None
                }
            }
        })
        .as_ref()
}

/// The present queue, if the swap chain was made on it.
pub(crate) fn get() -> Option<&'static PresentQueue> {
    QUEUE.get().and_then(Option::as_ref)
}

impl PresentQueue {
    pub(crate) fn queue(&self) -> &ID3D12CommandQueue {
        &self.queue
    }

    /// What is sent to this queue next runs behind everything sent to
    /// `graphics` so far: the title's plain present behind its copy into
    /// the swap chain's buffer.
    pub(crate) fn behind(&self, graphics: &ID3D12CommandQueue) {
        let value = self.behind_sent.fetch_add(1, Relaxed) + 1;
        // SAFETY: live queues and our fence; the signal is sent before the wait.
        unsafe {
            let _ = graphics.Signal(&self.behind, value);
            let _ = self.queue.Wait(&self.behind, value);
        }
    }

    /// Called right after each present on this queue: what waits for it
    /// ([`Self::before_copy`]) runs once the swap chain's next buffer is free.
    pub(crate) fn presented(&self) {
        let value = self.after_sent.fetch_add(1, Relaxed) + 1;
        // SAFETY: our queue and fence.
        unsafe {
            let _ = self.queue.Signal(&self.after, value);
        }
    }

    /// What is sent to `graphics` next (the title's plain copy into the
    /// swap chain's buffer) runs behind this queue's last present.
    pub(crate) fn before_copy(&self, graphics: &ID3D12CommandQueue) {
        let value = self.after_sent.load(Relaxed);
        if value != 0 {
            // SAFETY: live queue and our fence, signalled before (or never, at 0).
            unsafe {
                let _ = graphics.Wait(&self.after, value);
            }
        }
    }

    /// Waits until everything sent to this queue so far has run (bounded:
    /// a removed device never signals).
    pub(crate) fn idle(&self) {
        let value = self.idle_sent.fetch_add(1, Relaxed) + 1;
        let event = HANDLE(self.event as *mut c_void);
        // SAFETY: our queue, fence and event; a finite wait.
        unsafe {
            if self.queue.Signal(&self.idle, value).is_ok()
                && self.idle.GetCompletedValue() < value
                && self.idle.SetEventOnCompletion(value, event).is_ok()
            {
                WaitForSingleObject(event, 2000);
            }
        }
    }
}
