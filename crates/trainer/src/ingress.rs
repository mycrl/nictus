//! Bounded, thread-safe ingress for source-pushed frame pairs.

use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

use parking_lot::{Condvar, Mutex};
use thiserror::Error;

use crate::frame::{DifferenceFrame, FrameKey, LumaFrame, PairValidationError, SupervisedFrame};

/// Non-blocking push operations suitable for trait objects and source adapters.
///
/// [`TrainingIngress`] also provides blocking and timeout variants as inherent
/// methods. Separate frame and difference pushes are paired by [`FrameKey`].
pub trait FramePush: Send + Sync {
    /// Enqueues an observed luminance frame without waiting.
    fn try_push_frame(&self, frame: LumaFrame) -> Result<(), PushError>;

    /// Enqueues a target-difference frame without waiting.
    fn try_push_difference(&self, difference: DifferenceFrame) -> Result<(), PushError>;

    /// Atomically enqueues a validated input/difference pair without waiting.
    fn try_push_pair(&self, frame: LumaFrame, difference: DifferenceFrame)
    -> Result<(), PushError>;
}

/// Cloneable source-side handle backed by a bounded in-memory queue.
pub struct TrainingIngress {
    shared: Arc<Shared>,
}

/// Trainer-side receiver for source-pushed supervised frames.
pub struct FrameReceiver {
    shared: Arc<Shared>,
}

struct Shared {
    state: Mutex<State>,
    available: Condvar,
    space: Condvar,
}

struct State {
    capacity: usize,
    completed: VecDeque<SupervisedFrame>,
    pending_frames: HashMap<FrameKey, LumaFrame>,
    pending_differences: HashMap<FrameKey, DifferenceFrame>,
    senders: usize,
    closed: bool,
    stats: IngressStats,
}

/// Cumulative counters useful for source backpressure and diagnostics.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct IngressStats {
    /// Frames currently waiting for a matching difference.
    pub pending_frames: usize,
    /// Differences currently waiting for a matching frame.
    pub pending_differences: usize,
    /// Complete pairs buffered for the trainer.
    pub queued_samples: usize,
    /// Frames accepted into pending storage.
    pub accepted_frames: u64,
    /// Differences accepted into pending storage.
    pub accepted_differences: u64,
    /// Complete pairs accepted atomically or by matching two pushes.
    pub accepted_samples: u64,
    /// Samples returned to the trainer.
    pub dequeued_samples: u64,
    /// Push attempts rejected because their destination was full.
    pub rejected_full: u64,
}

/// A source could not enqueue data.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum PushError {
    /// The receiver closed the ingress or all pushed data was already closed.
    #[error("training ingress is closed")]
    Closed,
    /// Non-blocking or timeout push found no capacity.
    #[error("training ingress is full")]
    Full,
    /// A timed push expired before capacity became available.
    #[error("training ingress push timed out")]
    Timeout,
    /// The same frame is already waiting for its difference.
    #[error("frame {0} is already pending")]
    DuplicateFrame(FrameKey),
    /// The same difference is already waiting for its frame.
    #[error("difference {0} is already pending")]
    DuplicateDifference(FrameKey),
    /// Paired data failed geometry or reconstructed-range validation.
    #[error("invalid frame pair: {0}")]
    InvalidPair(#[from] PairValidationError),
}

impl TrainingIngress {
    /// Creates a bounded ingress and its single trainer-side receiver.
    ///
    /// `capacity` bounds each of the three storage areas independently: queued
    /// complete pairs, unmatched frames, and unmatched differences. The
    /// minimum value is one.
    pub fn new(capacity: usize) -> (Self, FrameReceiver) {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                capacity: capacity.max(1),
                completed: VecDeque::new(),
                pending_frames: HashMap::new(),
                pending_differences: HashMap::new(),
                senders: 1,
                closed: false,
                stats: IngressStats::default(),
            }),
            available: Condvar::new(),
            space: Condvar::new(),
        });

        (
            Self {
                shared: Arc::clone(&shared),
            },
            FrameReceiver { shared },
        )
    }

    /// Blocks until an unmatched frame can be queued or paired with an
    /// already-pending difference.
    pub fn push_frame(&self, frame: LumaFrame) -> Result<(), PushError> {
        self.push_frame_inner(frame, None)
    }

    /// Blocks for at most `timeout` while queuing a frame.
    pub fn push_frame_timeout(&self, frame: LumaFrame, timeout: Duration) -> Result<(), PushError> {
        self.push_frame_inner(frame, Some(timeout))
    }

    /// Blocks until an unmatched difference can be queued or paired with an
    /// already-pending frame.
    pub fn push_difference(&self, difference: DifferenceFrame) -> Result<(), PushError> {
        self.push_difference_inner(difference, None)
    }

    /// Blocks for at most `timeout` while queuing a difference.
    pub fn push_difference_timeout(
        &self,
        difference: DifferenceFrame,
        timeout: Duration,
    ) -> Result<(), PushError> {
        self.push_difference_inner(difference, Some(timeout))
    }

    /// Blocks until a complete input/difference pair can be queued atomically.
    pub fn push_pair(
        &self,
        frame: LumaFrame,
        difference: DifferenceFrame,
    ) -> Result<(), PushError> {
        self.push_pair_inner(frame, difference, None)
    }

    /// Blocks for at most `timeout` while queuing a complete pair atomically.
    pub fn push_pair_timeout(
        &self,
        frame: LumaFrame,
        difference: DifferenceFrame,
        timeout: Duration,
    ) -> Result<(), PushError> {
        self.push_pair_inner(frame, difference, Some(timeout))
    }

    /// Rejects further pushes and wakes all blocked senders and the receiver.
    ///
    /// Complete pairs already queued remain available to the receiver.
    pub fn close(&self) {
        let mut state = self.shared.state.lock();

        state.closed = true;

        self.shared.available.notify_all();
        self.shared.space.notify_all();
    }

    /// Returns whether the ingress has been closed.
    pub fn is_closed(&self) -> bool {
        self.shared.state.lock().closed
    }

    /// Captures queue occupancy and cumulative counters.
    pub fn stats(&self) -> IngressStats {
        let state = self.shared.state.lock();
        IngressStats {
            pending_frames: state.pending_frames.len(),
            pending_differences: state.pending_differences.len(),
            queued_samples: state.completed.len(),
            ..state.stats
        }
    }

    fn push_frame_inner(
        &self,
        frame: LumaFrame,
        timeout: Option<Duration>,
    ) -> Result<(), PushError> {
        let mut state = self.shared.state.lock();
        let deadline = timeout.map(|duration| Instant::now() + duration);

        loop {
            match state.enqueue_frame(frame.clone()) {
                Ok(()) => {
                    self.shared.available.notify_one();

                    return Ok(());
                }
                Err(PushError::Full) if !state.closed => {
                    wait_for_space(&self.shared, &mut state, deadline)?;
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn push_difference_inner(
        &self,
        difference: DifferenceFrame,
        timeout: Option<Duration>,
    ) -> Result<(), PushError> {
        let mut state = self.shared.state.lock();
        let deadline = timeout.map(|duration| Instant::now() + duration);

        loop {
            match state.enqueue_difference(difference.clone()) {
                Ok(()) => {
                    self.shared.available.notify_one();

                    return Ok(());
                }
                Err(PushError::Full) if !state.closed => {
                    wait_for_space(&self.shared, &mut state, deadline)?;
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn push_pair_inner(
        &self,
        frame: LumaFrame,
        difference: DifferenceFrame,
        timeout: Option<Duration>,
    ) -> Result<(), PushError> {
        let mut state = self.shared.state.lock();
        let pair = SupervisedFrame::new(frame, difference)?;
        let deadline = timeout.map(|duration| Instant::now() + duration);

        loop {
            if state.closed {
                return Err(PushError::Closed);
            }

            if state.completed.len() < state.capacity {
                state.completed.push_back(pair.clone());
                state.stats.accepted_samples = state.stats.accepted_samples.saturating_add(1);
                self.shared.available.notify_one();

                return Ok(());
            }

            state.stats.rejected_full = state.stats.rejected_full.saturating_add(1);
            wait_for_space(&self.shared, &mut state, deadline)?;
        }
    }
}

impl FramePush for TrainingIngress {
    fn try_push_frame(&self, frame: LumaFrame) -> Result<(), PushError> {
        let mut state = self.shared.state.lock();
        let result = state.enqueue_frame(frame);

        if result.is_ok() {
            self.shared.available.notify_one();
        }

        result
    }

    fn try_push_difference(&self, difference: DifferenceFrame) -> Result<(), PushError> {
        let mut state = self.shared.state.lock();
        let result = state.enqueue_difference(difference);

        if result.is_ok() {
            self.shared.available.notify_one();
        }

        result
    }

    fn try_push_pair(
        &self,
        frame: LumaFrame,
        difference: DifferenceFrame,
    ) -> Result<(), PushError> {
        match self.push_pair_timeout(frame, difference, Duration::ZERO) {
            Err(PushError::Timeout) => Err(PushError::Full),
            result => result,
        }
    }
}

impl Drop for TrainingIngress {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock();
        state.senders = state.senders.saturating_sub(1);

        if state.senders == 0 {
            state.closed = true;
            self.shared.available.notify_all();
            self.shared.space.notify_all();
        }
    }
}

impl Clone for TrainingIngress {
    fn clone(&self) -> Self {
        self.shared.state.lock().senders += 1;

        Self {
            shared: Arc::clone(&self.shared),
        }
    }
}

impl FrameReceiver {
    /// Waits for one complete pair, or returns `None` once closed and empty.
    pub fn recv(&self) -> Option<SupervisedFrame> {
        let mut state = self.shared.state.lock();

        loop {
            if let Some(frame) = state.completed.pop_front() {
                state.stats.dequeued_samples = state.stats.dequeued_samples.saturating_add(1);
                self.shared.space.notify_one();

                return Some(frame);
            }

            if state.closed {
                return None;
            }

            self.shared.available.wait(&mut state);
        }
    }

    /// Returns one complete pair without waiting.
    pub fn try_recv(&self) -> Option<SupervisedFrame> {
        let mut state = self.shared.state.lock();
        let frame = state.completed.pop_front()?;
        state.stats.dequeued_samples = state.stats.dequeued_samples.saturating_add(1);
        self.shared.space.notify_one();

        Some(frame)
    }

    /// Waits until `batch_size` pairs are queued.
    ///
    /// After closure, a final partial batch may be returned. `None` means the
    /// ingress was closed and no samples remain.
    pub fn recv_batch(&self, batch_size: usize) -> Option<Vec<SupervisedFrame>> {
        assert!(batch_size > 0, "batch_size must be positive");
        let mut state = self.shared.state.lock();

        while state.completed.len() < batch_size && !state.closed {
            self.shared.available.wait(&mut state);
        }

        if state.completed.is_empty() {
            return None;
        }

        let count = state.completed.len().min(batch_size);
        let batch = state.completed.drain(..count).collect();
        state.stats.dequeued_samples = state.stats.dequeued_samples.saturating_add(count as u64);
        self.shared.space.notify_all();

        Some(batch)
    }

    /// Drains up to `maximum` currently available pairs without waiting.
    pub fn try_recv_batch(&self, maximum: usize) -> Vec<SupervisedFrame> {
        if maximum == 0 {
            return Vec::new();
        }

        let mut state = self.shared.state.lock();
        let count = state.completed.len().min(maximum);
        let batch = state.completed.drain(..count).collect();
        state.stats.dequeued_samples = state.stats.dequeued_samples.saturating_add(count as u64);

        if count > 0 {
            self.shared.space.notify_all();
        }

        batch
    }

    /// Returns whether the ingress is closed.
    pub fn is_closed(&self) -> bool {
        self.shared.state.lock().closed
    }
}

impl Drop for FrameReceiver {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock();
        state.closed = true;
        self.shared.available.notify_all();
        self.shared.space.notify_all();
    }
}

impl State {
    fn enqueue_frame(&mut self, frame: LumaFrame) -> Result<(), PushError> {
        if self.closed {
            return Err(PushError::Closed);
        }

        let key = frame.key();

        if let Some(difference) = self.pending_differences.remove(&key) {
            match SupervisedFrame::new(frame.clone(), difference.clone()) {
                Ok(pair) => {
                    if self.completed.len() >= self.capacity {
                        self.pending_differences.insert(key, difference);
                        self.stats.rejected_full = self.stats.rejected_full.saturating_add(1);

                        return Err(PushError::Full);
                    }

                    self.completed.push_back(pair);
                    self.stats.accepted_samples = self.stats.accepted_samples.saturating_add(1);

                    return Ok(());
                }
                Err(error) => {
                    return Err(error.into());
                }
            }
        }

        if self.pending_frames.contains_key(&key) {
            return Err(PushError::DuplicateFrame(key));
        }

        if self.pending_frames.len() >= self.capacity {
            self.stats.rejected_full = self.stats.rejected_full.saturating_add(1);

            return Err(PushError::Full);
        }

        self.pending_frames.insert(key, frame);
        self.stats.accepted_frames = self.stats.accepted_frames.saturating_add(1);

        Ok(())
    }

    fn enqueue_difference(&mut self, difference: DifferenceFrame) -> Result<(), PushError> {
        if self.closed {
            return Err(PushError::Closed);
        }

        let key = difference.key();

        if let Some(frame) = self.pending_frames.remove(&key) {
            match SupervisedFrame::new(frame.clone(), difference.clone()) {
                Ok(pair) => {
                    if self.completed.len() >= self.capacity {
                        self.pending_frames.insert(key, frame);
                        self.stats.rejected_full = self.stats.rejected_full.saturating_add(1);

                        return Err(PushError::Full);
                    }

                    self.completed.push_back(pair);
                    self.stats.accepted_samples = self.stats.accepted_samples.saturating_add(1);

                    return Ok(());
                }
                Err(error) => {
                    return Err(error.into());
                }
            }
        }

        if self.pending_differences.contains_key(&key) {
            return Err(PushError::DuplicateDifference(key));
        }

        if self.pending_differences.len() >= self.capacity {
            self.stats.rejected_full = self.stats.rejected_full.saturating_add(1);

            return Err(PushError::Full);
        }

        self.pending_differences.insert(key, difference);
        self.stats.accepted_differences = self.stats.accepted_differences.saturating_add(1);

        Ok(())
    }
}

fn wait_for_space(
    shared: &Shared,
    state: &mut parking_lot::MutexGuard<'_, State>,
    deadline: Option<Instant>,
) -> Result<(), PushError> {
    if state.closed {
        return Err(PushError::Closed);
    }

    let Some(deadline) = deadline else {
        shared.space.wait(state);

        return Ok(());
    };
    let now = Instant::now();

    if now >= deadline {
        return Err(PushError::Timeout);
    }

    if shared.space.wait_for(state, deadline - now).timed_out() {
        return Err(PushError::Timeout);
    }

    Ok(())
}
