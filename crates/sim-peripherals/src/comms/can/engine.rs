//! Bit-level CAN protocol engine: bit timing, stuffing, CRC, ACK, arbitration and error frames.

use super::frame::{CanError, CanFrame, Confinement, crc15};
use serde::{Deserialize, Serialize};
use sim_kernel::{Rate, SimTime, TickClock};

/// Bit time segments in time quanta. The synchronization segment is always 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BitTiming {
    /// Clock of one time quantum.
    pub quantum: Rate,
    /// Propagation segment plus phase segment 1.
    pub segment1: u32,
    /// Phase segment 2.
    pub segment2: u32,
    pub jump_width: u32,
    /// Majority of the sample point and the two quanta before it.
    pub triple_sampling: bool,
}

impl BitTiming {
    pub fn quanta(&self) -> u32 {
        1 + self.segment1 + self.segment2
    }
    pub fn bit_rate(&self) -> Option<Rate> {
        self.quantum.divided_by(u64::from(self.quanta()))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineMode {
    pub listen_only: bool,
    pub loopback: bool,
    /// Stay in bus-off until `BitEngine::allow_recovery` is called.
    pub manual_recovery: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineTimer {
    BitStart,
    Sample,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineEvent {
    /// The SOF bit was sampled. `sof` is the start of that bit.
    Started {
        transmitter: bool,
        sof: SimTime,
    },
    ArbitrationLost,
    /// A transmitted frame is valid: EOF ended without error.
    Transmitted,
    /// A received frame is valid. `move_in` is the start of the second intermission bit.
    Received {
        frame: CanFrame,
        move_in: SimTime,
    },
    Error {
        error: CanError,
        transmitter: bool,
    },
    Overload,
    BusOff,
    /// 128 sequences of 11 recessive bits were counted in bus-off.
    BusOffDone,
    /// Bus-off ended and the node is error-active again.
    Recovered,
    /// 11 recessive bits were seen after start-up: the node takes part in the bus.
    Synchronized,
    /// Intermission ended, so the bus is idle.
    Idle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Phase {
    Stopped,
    /// Waiting for 11 recessive bits.
    Integrate(u8),
    Idle,
    /// SOF to the CRC sequence.
    Frame,
    /// CRC delimiter (0), ACK slot (1), ACK delimiter (2), EOF (3 to 9).
    Tail(u8),
    /// Six dominant bits: active error flag or overload flag.
    ActiveFlag {
        left: u8,
    },
    /// Ends after six equal bits. `run` counts them.
    PassiveFlag {
        run: u8,
        last: bool,
    },
    /// Recessive after a flag, until the bus is recessive too. `dominant` counts bits.
    AfterFlag {
        dominant: u16,
    },
    /// Recessive bits seen of the 8 in the delimiter.
    Delimiter(u8),
    Intermission(u8),
    Suspend(u8),
    BusOff {
        recessive: u8,
        sequences: u16,
        held: bool,
    },
}

/// Purpose: One CAN node at bit level, driven by timers and input edges.
/// Rationale: Between frames no timer runs, so an idle bus costs nothing.
/// Assumptions: The caller keeps the two timers and calls `timer` when they expire.
/// Constraints: Input edges are seen on the time quantum grid, as in hardware.
/// Reference: Req: BOARD-012, MCU-024, plans/20261230_215228_e200-sim-parallel-build.md
/// Reference: MPC5744P Reference Manual Rev. 6, 45.4.8
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BitEngine {
    pub errors: Confinement,
    timing: Option<BitTiming>,
    mode: EngineMode,
    epoch: SimTime,
    phase: Phase,
    /// Quantum in which the current bit began.
    bit_start: u64,
    /// Quantum in which the next bit begins, valid after the sample point.
    next_start: u64,
    sampled: bool,
    /// Only one synchronization is allowed between two sample points.
    synced_this_bit: bool,
    last_sample: bool,
    /// Bus level and its last changes, oldest first, for triple sampling.
    level: bool,
    changes: Vec<(SimTime, bool)>,
    driven: bool,
    pending: Option<CanFrame>,
    /// Stuffed bits of the frame being sent; empty for a receiver.
    tx_bits: Vec<bool>,
    was_transmitter: bool,
    tx_pos: usize,
    tx_extended: bool,
    /// Destuffed bits received so far.
    rx: Vec<bool>,
    run: u8,
    run_level: bool,
    crc_ok: bool,
    overload: bool,
    /// ACK error of an error-passive transmitter, which counts only if a dominant bit follows.
    deferred_ack: bool,
    #[serde(skip)]
    events: Vec<EngineEvent>,
}

impl Default for BitEngine {
    fn default() -> Self {
        BitEngine {
            errors: Confinement::default(),
            timing: None,
            mode: EngineMode::default(),
            epoch: SimTime::ZERO,
            phase: Phase::Stopped,
            bit_start: 0,
            next_start: 0,
            sampled: true,
            synced_this_bit: false,
            last_sample: true,
            level: true,
            changes: Vec::new(),
            driven: true,
            pending: None,
            tx_bits: Vec::new(),
            was_transmitter: false,
            tx_pos: 0,
            tx_extended: false,
            rx: Vec::new(),
            run: 0,
            run_level: true,
            crc_ok: false,
            overload: false,
            deferred_ack: false,
            events: Vec::new(),
        }
    }
}

impl BitEngine {
    /// Starts bus integration. The node joins after 11 recessive bits.
    pub fn start(&mut self, now: SimTime, timing: BitTiming, mode: EngineMode) {
        let (errors, level) = (self.errors, self.level);
        *self = BitEngine {
            errors,
            level,
            timing: Some(timing),
            mode,
            epoch: now,
            phase: Phase::Integrate(0),
            ..Default::default()
        };
        if errors.bus_off {
            self.phase = self.bus_off_phase();
        }
    }

    /// Stops at once and releases the bus. Counters are kept.
    pub fn stop(&mut self) {
        let (errors, level) = (self.errors, self.level);
        *self = BitEngine {
            errors,
            level,
            ..Default::default()
        };
    }

    fn bus_off_phase(&self) -> Phase {
        Phase::BusOff {
            recessive: 0,
            sequences: 0,
            held: self.mode.manual_recovery,
        }
    }

    /// Level on the transmit pin. `true` is recessive.
    pub fn output(&self) -> bool {
        self.driven || self.mode.loopback
    }

    pub fn is_stopped(&self) -> bool {
        self.phase == Phase::Stopped
    }
    pub fn is_synchronized(&self) -> bool {
        !matches!(
            self.phase,
            Phase::Stopped | Phase::Integrate(_) | Phase::BusOff { .. }
        )
    }
    pub fn is_idle(&self) -> bool {
        self.phase == Phase::Idle
    }
    /// Between frames: idle, intermission, bus-off, or waiting to join.
    pub fn is_quiet(&self) -> bool {
        matches!(
            self.phase,
            Phase::Stopped
                | Phase::Integrate(_)
                | Phase::Idle
                | Phase::Intermission(_)
                | Phase::Suspend(_)
                | Phase::BusOff { .. }
        )
    }
    pub fn is_transmitting(&self) -> bool {
        !self.tx_bits.is_empty()
    }
    /// Sequences of 11 recessive bits counted in bus-off.
    pub fn recovery_count(&self) -> u16 {
        match self.phase {
            Phase::BusOff { sequences, .. } => sequences,
            _ => 0,
        }
    }

    /// Whether the next bus-off waits for software.
    pub fn set_manual_recovery(&mut self, manual: bool) {
        self.mode.manual_recovery = manual;
    }

    /// Releases a bus-off node that waits for software.
    pub fn allow_recovery(&mut self) {
        if let Phase::BusOff {
            sequences, held, ..
        } = &mut self.phase
        {
            *held = false;
            if *sequences >= 128 {
                self.leave_bus_off(Phase::Integrate(0));
            }
        }
    }

    /// Sets or clears the frame to send at the next opportunity.
    pub fn offer(&mut self, frame: Option<CanFrame>) {
        self.pending = frame.filter(|_| !self.mode.listen_only);
    }

    pub fn take_events(&mut self) -> Vec<EngineEvent> {
        std::mem::take(&mut self.events)
    }

    fn clock(&self) -> Option<TickClock> {
        Some(TickClock::new(self.epoch, self.timing?.quantum))
    }

    fn time_of(&self, tick: u64) -> SimTime {
        self.clock()
            .and_then(|c| c.edge(tick).ok())
            .unwrap_or(SimTime::MAX)
    }

    /// The one timer the engine waits for, if any.
    pub fn next_timer(&self) -> Option<(SimTime, EngineTimer)> {
        let t = self.timing?;
        if self.phase == Phase::Stopped {
            return None;
        }
        if !self.sampled {
            let at = self.bit_start + 1 + u64::from(t.segment1);
            return Some((self.time_of(at), EngineTimer::Sample));
        }
        // An idle bus with nothing to send needs no bit clock.
        if self.phase == Phase::Idle && self.pending.is_none() {
            return None;
        }
        Some((self.time_of(self.next_start), EngineTimer::BitStart))
    }

    /// Call after `offer` or `start` so that an idle engine begins at the next quantum.
    pub fn wake(&mut self, now: SimTime) {
        let Some(c) = self.clock() else { return };
        if self.sampled && self.phase == Phase::Idle {
            let next = c.ticks_at(now) + 1;
            self.next_start = self.next_start.max(next);
        }
    }

    /// The receive pin changed. Ignored in loopback.
    pub fn input(&mut self, now: SimTime, level: bool) {
        if level == self.level {
            return;
        }
        self.level = level;
        if self.changes.len() == 3 {
            self.changes.remove(0);
        }
        self.changes.push((now, level));
        if !level && !self.mode.loopback {
            self.synchronize(now);
        }
    }

    /// Hard synchronization and resynchronization on a recessive-to-dominant edge.
    fn synchronize(&mut self, now: SimTime) {
        let (Some(t), Some(c)) = (self.timing, self.clock()) else {
            return;
        };
        let edge = c.ticks_at(now);
        let hard = match self.phase {
            Phase::Idle => true,
            Phase::Integrate(_) | Phase::BusOff { .. } => true,
            Phase::Intermission(n) => n == 2,
            Phase::Suspend(_) => true,
            _ => false,
        };
        if hard {
            // A node that has begun its own SOF keeps its timing.
            if !(self.driven_dominant() || self.synced_this_bit && !self.sampled) {
                self.begin_bit(edge);
                self.synced_this_bit = true;
            }
            return;
        }
        if self.synced_this_bit || !self.last_sample || self.phase == Phase::Stopped {
            return;
        }
        let jump = u64::from(t.jump_width);
        if self.sampled {
            // Early edge, in phase segment 2: end this bit sooner.
            let early = self.next_start.saturating_sub(edge);
            self.next_start -= early.min(jump);
            self.next_start = self.next_start.max(edge);
            self.synced_this_bit = true;
        } else if edge > self.bit_start && !self.driven_dominant() {
            // Late edge: lengthen phase segment 1.
            self.bit_start += (edge - self.bit_start).min(jump);
            self.synced_this_bit = true;
        }
    }

    fn driven_dominant(&self) -> bool {
        !self.driven
    }

    fn begin_bit(&mut self, tick: u64) {
        self.bit_start = tick;
        self.sampled = false;
    }

    /// Handles the timer that `next_timer` announced.
    pub fn timer(&mut self, now: SimTime) {
        match self.next_timer() {
            Some((at, EngineTimer::BitStart)) if at <= now => {
                self.begin_bit(self.next_start);
                self.driven = self.next_level();
            }
            Some((at, EngineTimer::Sample)) if at <= now => {
                let bit = self.read_level(at);
                self.sampled = true;
                self.next_start = self.bit_start + u64::from(self.timing.map_or(1, |t| t.quanta()));
                self.synced_this_bit = false;
                self.sample(bit);
                self.last_sample = bit;
            }
            _ => {}
        }
    }

    fn read_level(&self, at: SimTime) -> bool {
        if self.mode.loopback {
            return self.driven;
        }
        let (Some(t), Some(c)) = (self.timing, self.clock()) else {
            return self.level;
        };
        if !t.triple_sampling {
            return self.level;
        }
        let tick = c.ticks_at(at);
        let votes = (0..3u64)
            .filter(|back| self.level_at(self.time_of(tick.saturating_sub(*back))))
            .count();
        votes >= 2
    }

    fn level_at(&self, at: SimTime) -> bool {
        let mut level = self.level;
        for (t, after) in self.changes.iter().rev() {
            if *t <= at {
                return *after;
            }
            level = !*after;
        }
        level
    }

    /// Level this node drives in the bit that begins now.
    fn next_level(&mut self) -> bool {
        match self.phase {
            Phase::Idle => match self.pending {
                Some(frame) => {
                    self.tx_bits = frame.stuffed_bits();
                    self.tx_extended = frame.extended;
                    self.tx_pos = 0;
                    false
                }
                None => true,
            },
            Phase::Frame => self.tx_bits.get(self.tx_pos).copied().unwrap_or(true),
            // ACK slot: a receiver confirms a correct CRC.
            Phase::Tail(1) => {
                self.is_transmitting() && !self.mode.loopback
                    || !self.crc_ok
                    || self.mode.listen_only
            }
            Phase::ActiveFlag { .. } => false,
            _ => true,
        }
    }

    fn sample(&mut self, bit: bool) {
        match self.phase {
            Phase::Stopped => {}
            Phase::Integrate(n) => {
                self.phase = match (bit, n) {
                    (false, _) => Phase::Integrate(0),
                    (true, 10..) => {
                        self.events.push(EngineEvent::Synchronized);
                        Phase::Idle
                    }
                    (true, n) => Phase::Integrate(n + 1),
                }
            }
            Phase::Idle => self.sample_idle(bit),
            Phase::Frame => self.sample_frame(bit),
            Phase::Tail(n) => self.sample_tail(n, bit),
            Phase::ActiveFlag { left } => {
                self.phase = if left > 1 {
                    Phase::ActiveFlag { left: left - 1 }
                } else {
                    Phase::AfterFlag { dominant: 0 }
                };
                if bit {
                    self.flag_error();
                }
            }
            Phase::PassiveFlag { run, last } => {
                if !bit && self.deferred_ack {
                    self.deferred_ack = false;
                    self.count_tx_error();
                }
                let run = if run > 0 && last == bit { run + 1 } else { 1 };
                if !matches!(self.phase, Phase::BusOff { .. }) {
                    self.phase = if run >= 6 {
                        Phase::AfterFlag { dominant: 0 }
                    } else {
                        Phase::PassiveFlag { run, last: bit }
                    };
                }
            }
            Phase::AfterFlag { dominant } => {
                if bit {
                    self.phase = Phase::Delimiter(1);
                } else {
                    let dominant = dominant.saturating_add(1);
                    self.phase = Phase::AfterFlag { dominant };
                    // First dominant bit after a receiver's flag, and every eighth one.
                    if dominant == 1 && !self.overload && !self.was_transmitter {
                        self.count_rx_error(8);
                    }
                    if dominant.is_multiple_of(8) {
                        self.flag_error();
                    }
                }
            }
            Phase::Delimiter(n) => match (bit, n) {
                (true, 7..) => self.phase = Phase::Intermission(0),
                (true, n) => self.phase = Phase::Delimiter(n + 1),
                (false, 7..) => self.start_overload(),
                (false, _) => self.fail(CanError::Form),
            },
            Phase::Intermission(n) => match (bit, n) {
                (true, 2..) => {
                    self.events.push(EngineEvent::Idle);
                    let hold = self.was_transmitter && self.errors.passive();
                    self.was_transmitter = false;
                    self.phase = if hold { Phase::Suspend(0) } else { Phase::Idle };
                }
                (true, n) => self.phase = Phase::Intermission(n + 1),
                (false, 2..) => {
                    self.was_transmitter = false;
                    self.start_of_frame(true);
                }
                (false, _) => self.start_overload(),
            },
            Phase::Suspend(n) => match (bit, n) {
                (true, 7..) => self.phase = Phase::Idle,
                (true, n) => self.phase = Phase::Suspend(n + 1),
                (false, _) => self.start_of_frame(false),
            },
            Phase::BusOff {
                recessive,
                sequences,
                held,
            } => self.sample_bus_off(bit, recessive, sequences, held),
        }
    }

    fn sample_bus_off(&mut self, bit: bool, recessive: u8, sequences: u16, held: bool) {
        let recessive = if bit { recessive + 1 } else { 0 };
        let (recessive, sequences) = if recessive == 11 {
            (0, (sequences + 1).min(128))
        } else {
            (recessive, sequences)
        };
        let done = recessive == 0 && bit && sequences == 128;
        if let Phase::BusOff { sequences: old, .. } = self.phase
            && done
            && old < 128
        {
            self.events.push(EngineEvent::BusOffDone);
        }
        self.phase = Phase::BusOff {
            recessive,
            sequences,
            held,
        };
        if done && !held {
            self.leave_bus_off(Phase::Idle);
        }
    }

    fn leave_bus_off(&mut self, next: Phase) {
        self.errors = Confinement::default();
        self.phase = next;
        self.events.push(EngineEvent::Recovered);
    }

    fn sample_idle(&mut self, bit: bool) {
        if !bit {
            let own = self.driven_dominant();
            self.start_of_frame(!own);
        } else if self.driven_dominant() {
            // The SOF did not reach the bus.
            self.begin_reception();
            self.fail(CanError::Bit0);
        }
    }

    fn begin_reception(&mut self) {
        self.rx.clear();
        self.rx.push(false);
        (self.run, self.run_level) = (1, false);
        self.crc_ok = false;
        self.overload = false;
        self.deferred_ack = false;
    }

    /// SOF was sampled. A node with a pending frame joins the arbitration when `join` is set;
    /// it then sends its first identifier bit next.
    fn start_of_frame(&mut self, join: bool) {
        if join {
            self.tx_bits = self.pending.map(|f| f.stuffed_bits()).unwrap_or_default();
            self.tx_extended = self.pending.is_some_and(|f| f.extended);
        }
        self.tx_pos = 1;
        self.was_transmitter = false;
        self.begin_reception();
        self.phase = Phase::Frame;
        self.events.push(EngineEvent::Started {
            transmitter: self.is_transmitting(),
            sof: self.time_of(self.bit_start),
        });
    }

    fn sample_frame(&mut self, bit: bool) {
        let stuff_bit = self.run == 5;
        let equal = bit == self.run_level;
        if self.is_transmitting() {
            let sent = self.tx_bits.get(self.tx_pos).copied().unwrap_or(true);
            self.tx_pos += 1;
            if sent != bit {
                let arbitrating = self.rx.len() <= CanFrame::arbitration_bits(self.tx_extended);
                if sent && arbitrating && !stuff_bit {
                    self.tx_bits.clear();
                    self.events.push(EngineEvent::ArbitrationLost);
                } else if sent && arbitrating {
                    // CAN 2.0B, rule 3 exception 2: this stuff error does not count.
                    return self.fail_uncounted(CanError::Stuff);
                } else {
                    return self.fail(if sent { CanError::Bit1 } else { CanError::Bit0 });
                }
            }
        }
        if stuff_bit {
            if equal {
                return self.fail(CanError::Stuff);
            }
            (self.run, self.run_level) = (1, bit);
        } else {
            self.run = if equal { self.run + 1 } else { 1 };
            self.run_level = bit;
            self.rx.push(bit);
        }
        if self.run != 5 && self.expected_len() == Some(self.rx.len()) {
            let (body, crc) = self.rx.split_at(self.rx.len() - 15);
            self.crc_ok = u32::from(crc15(body)) == number(crc);
            self.phase = Phase::Tail(0);
        }
    }

    /// Unstuffed length from SOF to the CRC sequence, once the header is known.
    fn expected_len(&self) -> Option<usize> {
        let extended = *self.rx.get(13)?;
        let (header, rtr) = if extended { (39, 32) } else { (19, 12) };
        let dlc = number(self.rx.get(header - 4..header)?) as usize;
        let remote = *self.rx.get(rtr)?;
        Some(header + if remote { 0 } else { 8 * dlc.min(8) } + 15)
    }

    fn received(&self) -> CanFrame {
        let field = |from: usize, to: usize| self.rx.get(from..to).map_or(0, number);
        let extended = self.rx.get(13) == Some(&true);
        let (header, rtr, id) = if extended {
            (39, 32, field(1, 12) << 18 | field(14, 32))
        } else {
            (19, 12, field(1, 12))
        };
        let mut frame = CanFrame {
            id,
            extended,
            remote: self.rx.get(rtr) == Some(&true),
            dlc: field(header - 4, header) as u8,
            ..Default::default()
        };
        for i in 0..frame.data_len() {
            frame.data[i] = field(header + 8 * i, header + 8 * i + 8) as u8;
        }
        frame
    }

    fn sample_tail(&mut self, n: u8, bit: bool) {
        let transmitter = self.is_transmitting();
        match n {
            0 | 2 if !bit => return self.fail(CanError::Form),
            1 if bit && transmitter && !self.mode.loopback => return self.fail(CanError::Ack),
            // Listen-only: an unacknowledged frame counts as a failed attempt to acknowledge.
            1 if bit && self.mode.listen_only => return self.fail(CanError::Bit0),
            1 if bit && self.crc_ok => return self.fail(CanError::Bit0),
            2 if !self.crc_ok => return self.fail(CanError::Crc),
            3..=8 if !bit => return self.fail(CanError::Form),
            9 if !bit && transmitter => return self.fail(CanError::Form),
            _ => {}
        }
        if n == 8 && (!transmitter || self.mode.loopback) || n == 9 && transmitter {
            self.complete(transmitter);
        }
        self.phase = if n < 9 {
            Phase::Tail(n + 1)
        } else {
            self.was_transmitter = transmitter;
            self.tx_bits.clear();
            if bit {
                Phase::Intermission(0)
            } else {
                return self.start_overload();
            }
        };
    }

    /// Frame validity: a receiver accepts after the sixth EOF bit, a transmitter after the last.
    fn complete(&mut self, transmitter: bool) {
        let at_last_bit = transmitter && self.phase == Phase::Tail(9);
        let bits = if at_last_bit { 2 } else { 3 };
        let quanta = u64::from(self.timing.map_or(0, |t| t.quanta()));
        let move_in = self.time_of(self.bit_start + bits * quanta);
        if at_last_bit {
            self.errors.tx_ok();
            self.events.push(EngineEvent::Transmitted);
            if self.mode.loopback {
                return;
            }
        } else if !self.mode.listen_only && !transmitter {
            self.errors.rx_ok();
        }
        self.events.push(EngineEvent::Received {
            frame: self.received(),
            move_in,
        });
    }

    fn count_tx_error(&mut self) {
        if self.errors.tx_error(8) {
            self.phase = self.bus_off_phase();
            self.tx_bits.clear();
            self.was_transmitter = false;
            self.events.push(EngineEvent::BusOff);
        }
    }

    fn count_rx_error(&mut self, by: u16) {
        if !self.mode.listen_only {
            self.errors.rx_error(by);
        }
    }

    /// Bit error in a flag, or eight more dominant bits after one.
    fn flag_error(&mut self) {
        if self.was_transmitter {
            self.count_tx_error();
        } else {
            self.count_rx_error(8);
        }
    }

    fn fail(&mut self, error: CanError) {
        let after_own = self.was_transmitter && matches!(self.phase, Phase::Delimiter(_));
        let transmitter = self.is_transmitting() || after_own;
        self.deferred_ack = transmitter && error == CanError::Ack && self.errors.passive();
        self.begin_error(error, transmitter);
        if transmitter {
            if !self.deferred_ack {
                self.count_tx_error();
            }
        } else {
            self.count_rx_error(1);
        }
    }

    fn fail_uncounted(&mut self, error: CanError) {
        self.deferred_ack = false;
        self.begin_error(error, true);
    }

    fn begin_error(&mut self, error: CanError, transmitter: bool) {
        self.events.push(EngineEvent::Error { error, transmitter });
        self.was_transmitter = transmitter;
        self.tx_bits.clear();
        self.overload = false;
        self.phase = if self.errors.passive() || self.mode.listen_only {
            Phase::PassiveFlag {
                run: 0,
                last: false,
            }
        } else {
            Phase::ActiveFlag { left: 6 }
        };
    }

    fn start_overload(&mut self) {
        self.tx_bits.clear();
        self.overload = true;
        self.events.push(EngineEvent::Overload);
        self.phase = if self.mode.listen_only {
            Phase::AfterFlag { dominant: 0 }
        } else {
            Phase::ActiveFlag { left: 6 }
        };
    }
}

fn number(bits: &[bool]) -> u32 {
    bits.iter().fold(0, |n, &b| n << 1 | u32::from(b))
}
