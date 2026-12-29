//! Deterministic discrete-event priority queue — byte-for-byte the ordering
//! contract of Phase 0 `js/core/events.js`: strictly ordered by
//! `(time, insertion sequence)` so identical diagrams always produce
//! identical runs (time is an integer tick, 1 tick = 1 ps nominal).

use crate::value::LogicValue;
use std::cmp::Reverse;

/// Scheduled work: deliver a value to a block input, or fire a scheduled
/// source callback (clock toggles).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventPayload {
    Input {
        block_id: String,
        port_id: String,
        value: LogicValue,
    },
    /// Source callback (clock toggle) — emits `value` on `block_id.port_id`
    /// with zero additional delay at fire time.
    Callback {
        block_id: String,
        port_id: String,
        value: LogicValue,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Node {
    time: u64,
    seq: u64,
    payload: EventPayload,
}

impl Ord for Node {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.time, self.seq).cmp(&(other.time, other.seq))
    }
}

impl PartialOrd for Node {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Min-heap on `(time, seq)` — the Phase 0 ordering contract.
#[derive(Debug, Default)]
pub struct EventQueue {
    heap: std::collections::BinaryHeap<std::cmp::Reverse<Node>>,
    seq: u64,
}

impl EventQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Schedule `payload` at integer tick `time` (insertion sequence assigned
    /// here — the tie-breaker that makes runs reproducible).
    pub fn push(&mut self, time: u64, payload: EventPayload) {
        self.seq += 1;
        self.heap.push(Reverse(Node {
            time,
            seq: self.seq,
            payload,
        }));
    }

    /// Pop the earliest `(time, seq)` event, or `None` when empty.
    pub fn pop(&mut self) -> Option<(u64, EventPayload)> {
        self.heap
            .pop()
            .map(|Reverse(node)| (node.time, node.payload))
    }

    /// Pending event count.
    pub fn len(&self) -> usize {
        self.heap.len()
    }

    /// `true` when no events are pending.
    pub fn is_empty(&self) -> bool {
        self.heap.is_empty()
    }
}

/// IEEE 1364 / IEEE 1800 stratified event regions within a single simulation timestamp.
///
/// Strict execution priority within every picosecond tick:
/// `Active -> Inactive -> Nba -> Monitor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EventRegion {
    Active = 0,
    Inactive = 1,
    Nba = 2,
    Monitor = 3,
}

const WHEEL_SLOTS: usize = 256;
const WHEEL_MASK: u64 = (WHEEL_SLOTS as u64) - 1;

/// Default hard cap on zero-delay delta cycles at a single timestamp (`TODO V3-037`).
pub const DEFAULT_MAX_DELTAS_PER_TICK: u32 = 10_000;

/// Deterministic `(time_ps, region, seq)` event popped from `StratifiedTimingWheel`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WheelEvent<T> {
    pub time_ps: u64,
    pub region: EventRegion,
    pub seq: u64,
    pub payload: T,
}

/// High-speed hierarchical timing-wheel (`u64` picosecond ticks) with IEEE stratified
/// regions (`Active -> Inactive -> Nba -> Monitor`) and delta-cycle starvation guard.
#[derive(Debug)]
pub struct StratifiedTimingWheel<T> {
    current_time_ps: u64,
    delta_count_at_tick: u32,
    max_deltas_per_tick: u32,
    seq: u64,
    /// Stratified FIFO queues for the current timestamp (`[Active, Inactive, Nba, Monitor]`).
    current_regions: [std::collections::VecDeque<(u64, T)>; 4],
    /// O(1) near-future timing wheel (next `WHEEL_SLOTS` picosecond ticks).
    near_wheel: Vec<Vec<(EventRegion, u64, T)>>,
    /// Count of queued events inside `near_wheel` for fast empty skip.
    near_count: usize,
    /// Far-future events (`time_ps >= current_time_ps + WHEEL_SLOTS`).
    far_events: std::collections::BTreeMap<u64, Vec<(EventRegion, u64, T)>>,
    total_len: usize,
}

impl<T> Default for StratifiedTimingWheel<T> {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_DELTAS_PER_TICK)
    }
}

impl<T> StratifiedTimingWheel<T> {
    #[must_use]
    pub fn new(max_deltas_per_tick: u32) -> Self {
        let mut near_wheel = Vec::with_capacity(WHEEL_SLOTS);
        for _ in 0..WHEEL_SLOTS {
            near_wheel.push(Vec::new());
        }
        Self {
            current_time_ps: 0,
            delta_count_at_tick: 0,
            max_deltas_per_tick: max_deltas_per_tick.max(1),
            seq: 0,
            current_regions: [
                std::collections::VecDeque::new(),
                std::collections::VecDeque::new(),
                std::collections::VecDeque::new(),
                std::collections::VecDeque::new(),
            ],
            near_wheel,
            near_count: 0,
            far_events: std::collections::BTreeMap::new(),
            total_len: 0,
        }
    }

    #[inline]
    #[must_use]
    pub const fn current_time_ps(&self) -> u64 {
        self.current_time_ps
    }

    #[inline]
    #[must_use]
    pub const fn len(&self) -> usize {
        self.total_len
    }

    #[inline]
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.total_len == 0
    }

    /// Schedule an event at `time_ps` in `region`. Rejects backward timestamps cleanly.
    pub fn schedule(
        &mut self,
        time_ps: u64,
        region: EventRegion,
        payload: T,
    ) -> Result<u64, String> {
        if time_ps < self.current_time_ps {
            return Err(format!(
                "cannot schedule event in the past ({time_ps} ps < current {} ps)",
                self.current_time_ps
            ));
        }
        self.seq += 1;
        let seq = self.seq;
        self.total_len += 1;

        if time_ps == self.current_time_ps {
            self.current_regions[region as usize].push_back((seq, payload));
        } else {
            let delta = time_ps - self.current_time_ps;
            if delta < WHEEL_SLOTS as u64 {
                let slot = (time_ps & WHEEL_MASK) as usize;
                self.near_wheel[slot].push((region, seq, payload));
                self.near_count += 1;
            } else {
                self.far_events
                    .entry(time_ps)
                    .or_default()
                    .push((region, seq, payload));
            }
        }
        Ok(seq)
    }

    /// Advance to the next event in strict `(time_ps, EventRegion, seq)` order.
    ///
    /// Fails closed with `DELTA_CYCLE_STARVATION` if zero-delay events at a single timestamp
    /// exceed `max_deltas_per_tick`.
    pub fn pop_next(&mut self) -> Result<Option<WheelEvent<T>>, String> {
        // 1. Drain current timestamp in strict IEEE stratified order: Active -> Inactive -> Nba -> Monitor
        for r_idx in 0..4 {
            if let Some((seq, payload)) = self.current_regions[r_idx].pop_front() {
                self.total_len -= 1;
                self.delta_count_at_tick += 1;
                if self.delta_count_at_tick > self.max_deltas_per_tick {
                    return Err(format!(
                        "DELTA_CYCLE_STARVATION: exceeded {} delta events at t={} ps",
                        self.max_deltas_per_tick, self.current_time_ps
                    ));
                }
                let region = match r_idx {
                    0 => EventRegion::Active,
                    1 => EventRegion::Inactive,
                    2 => EventRegion::Nba,
                    _ => EventRegion::Monitor,
                };
                return Ok(Some(WheelEvent {
                    time_ps: self.current_time_ps,
                    region,
                    seq,
                    payload,
                }));
            }
        }

        if self.total_len == 0 {
            return Ok(None);
        }

        // 2. Find earliest future timestamp across near_wheel and far_events
        let mut next_near: Option<u64> = None;
        if self.near_count > 0 {
            for offset in 1..=(WHEEL_SLOTS as u64) {
                let t = self.current_time_ps.saturating_add(offset);
                let slot = (t & WHEEL_MASK) as usize;
                if !self.near_wheel[slot].is_empty() {
                    next_near = Some(t);
                    break;
                }
            }
        }
        let next_far = self.far_events.keys().next().copied();

        let target_time = match (next_near, next_far) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => return Ok(None),
        };

        self.current_time_ps = target_time;
        self.delta_count_at_tick = 0;

        // Collect all events due at `target_time` (from near wheel + far map) and sort by (region, seq)
        let mut due: Vec<(EventRegion, u64, T)> = Vec::new();
        if next_near == Some(target_time) {
            let slot = (target_time & WHEEL_MASK) as usize;
            let bucket = std::mem::take(&mut self.near_wheel[slot]);
            self.near_count -= bucket.len();
            due.extend(bucket);
        }
        if let Some(far_bucket) = self.far_events.remove(&target_time) {
            due.extend(far_bucket);
        }

        // Promote any far_events that now fall within the near wheel window
        let window_end = self.current_time_ps.saturating_add(WHEEL_SLOTS as u64);
        let promote_times: Vec<u64> = self
            .far_events
            .range(..window_end)
            .map(|(&t, _)| t)
            .collect();
        for pt in promote_times {
            if let Some(bucket) = self.far_events.remove(&pt) {
                let slot = (pt & WHEEL_MASK) as usize;
                self.near_count += bucket.len();
                self.near_wheel[slot].extend(bucket);
            }
        }

        due.sort_by_key(|(reg, seq, _)| (*reg, *seq));
        for (reg, seq, payload) in due {
            self.current_regions[reg as usize].push_back((seq, payload));
        }

        self.pop_next()
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn input(block: &str, port: &str, value: u8) -> EventPayload {
        EventPayload::Input {
            block_id: block.to_string(),
            port_id: port.to_string(),
            value: LogicValue::Digit(value),
        }
    }

    #[test]
    fn ordering_is_time_then_insertion_sequence() {
        let mut q = EventQueue::new();
        q.push(10, input("a", "x", 1));
        q.push(5, input("b", "x", 2));
        q.push(10, input("c", "x", 3));
        q.push(5, input("d", "x", 4));
        // time ascending; equal times in insertion order (c pushed before d).
        assert_eq!(q.pop(), Some((5, input("b", "x", 2))));
        assert_eq!(q.pop(), Some((5, input("d", "x", 4))));
        assert_eq!(q.pop(), Some((10, input("a", "x", 1))));
        assert_eq!(q.pop(), Some((10, input("c", "x", 3))));
        assert!(q.is_empty());
    }
}
