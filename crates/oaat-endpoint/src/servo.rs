//! Drift servo decision, kept apart from the playback loop so it can be
//! tested without an audio device.
//!
//! Requirement: OUTSIDE A GROUP, NO synchronization path drops, repeats or
//! shifts a sample. This is guaranteed by structure, not by a threshold:
//! - the only non-zero value a receiver loop can hand to `set_correction` is
//!   a [`Correction`], whose field is private to this module: only
//!   [`DriftServo::step`] builds one;
//! - [`DriftServo::step`] builds one only inside a group, i.e. when the
//!   controller has declared at least two members (`ZoneUpdate`, protocol
//!   v1, unchanged).
//!
//! Who is in a group: a controller drives a single zone over a plain
//! connection, without `ZoneAssign` or `ZoneUpdate`. A multi-endpoint zone
//! (`oaat_controller::Zone`) sends the member list (`ZoneUpdate`) on every
//! add or remove. Without such a declaration the receiver plays alone, and
//! it plays alone again on every new connection.
//!
//! Why: the measured position (`frames_played`) only moves by whole audio
//! callbacks (often 256 to 1024 frames, about 5 to 21 ms), far coarser than
//! the 0.5 ms tolerance. On a zone playing alone the servo used to "correct"
//! this quantization noise dozens of times per second, with no real drift
//! to compensate.

/// A drift correction to hand to the audio output (`set_correction`).
/// Private field: only [`DriftServo::step`], inside a group, builds one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Correction(i64);

impl Correction {
    /// Frames to skip (positive) or to repeat (negative).
    pub fn frames(self) -> i64 {
        self.0
    }
}

/// What the receiver loop must do after a measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServoAction {
    /// No sample edit: `set_correction(0)`.
    Hold,
    /// Stalled catch-up (group only): move the timeline forward by
    /// `shift_ns`, no sample edit.
    Rebase { shift_ns: u64 },
    /// Group only: `set_correction(c.frames())`.
    Correct(Correction),
}

/// Servo state of a receiver: group membership and last measured drift.
#[derive(Debug, Default, Clone)]
pub struct DriftServo {
    members: usize,
    last_drift: i64,
}

impl DriftServo {
    /// Controller `ZoneUpdate`: `members` endpoints in the zone. Returns
    /// `true` when the receiver has just LEFT a group: the loop must then
    /// clear any pending correction.
    pub fn members_declared(&mut self, members: usize) -> bool {
        let before = self.in_group();
        self.members = members;
        if before != self.in_group() {
            self.last_drift = 0;
        }
        before && !self.in_group()
    }

    /// New connection, disconnection, `ZoneRelease`: the receiver plays
    /// alone again.
    pub fn alone(&mut self) {
        self.members = 0;
        self.last_drift = 0;
    }

    /// New stream (format, stop, release): measurement starts over.
    pub fn new_stream(&mut self) {
        self.last_drift = 0;
    }

    /// The controller has declared at least two members.
    pub fn in_group(&self) -> bool {
        self.members > 1
    }

    /// One servo step (every second), from the measured drift in frames
    /// (positive: playback is behind).
    pub fn step(&mut self, drift: i64, sample_rate: u32) -> ServoAction {
        // Outside a group: no skip, no repeat, no rebase. Playback follows
        // the audio device clock, as it already does on ALSA, where
        // `set_correction` is a no-op.
        if !self.in_group() {
            self.last_drift = 0;
            return ServoAction::Hold;
        }
        // Inside a group: unchanged behavior. Deadband of 0.5 ms (below one
        // audio callback: to revisit with an interpolated position).
        let deadband = (sample_rate / 2000).max(4) as i64;
        // Stalled catch-up: more than 0.5 s behind and the drift barely
        // moved since the last tick — the content needed to catch up was
        // lost, it will never arrive. Accept the residual latency by
        // rebasing the timeline.
        let progress = self.last_drift - drift;
        let stalled = drift > (sample_rate / 2) as i64
            && self.last_drift != 0
            && progress < (sample_rate / 10) as i64;
        if stalled {
            self.last_drift = 0;
            ServoAction::Rebase {
                shift_ns: drift as u64 * 1_000_000_000 / sample_rate.max(1) as u64,
            }
        } else if drift.abs() > deadband {
            self.last_drift = drift;
            // Cap at 1 s of frames.
            ServoAction::Correct(Correction(
                drift.clamp(-(sample_rate as i64), sample_rate as i64),
            ))
        } else {
            self.last_drift = drift;
            ServoAction::Hold
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sample edit of `CpalOutput::write_audio`, reproduced: full jump
    /// beyond 1200 frames, otherwise at most 2 frames skipped or repeated
    /// per packet.
    struct SimulatedOutput {
        pending: i64,
        net_adjust: i64,
        edited: u64,
    }

    impl SimulatedOutput {
        fn write(&mut self, frames: i64) {
            const MAX_PER_WRITE: i64 = 2;
            const JUMP_THRESHOLD: i64 = 1200;
            let p = self.pending;
            if p > JUMP_THRESHOLD && frames > 0 {
                let n = p.min(frames);
                self.pending -= n;
                self.net_adjust += n;
                self.edited += n as u64;
            } else if p > 0 && frames > 1 {
                let n = p.min(MAX_PER_WRITE).min(frames - 1);
                self.pending -= n;
                self.net_adjust += n;
                self.edited += n as u64;
            } else if p < 0 && frames > 0 {
                let n = (-p).min(MAX_PER_WRITE);
                self.pending += n;
                self.net_adjust -= n;
                self.edited += n as u64;
            }
        }
    }

    struct Outcome {
        edited: u64,
        net_adjust: i64,
        final_drift: i64,
    }

    /// Simulated playback for `secs`: 480-frame packets written 0.5 s ahead,
    /// the device consumes `block`-frame callbacks (the measured position
    /// only moves by whole blocks, like `frames_played`), device clock off
    /// by `ppm` from the controller's, one servo step per second with a
    /// phase and a small (deterministic) jitter.
    fn playback(servo: &mut DriftServo, rate: u32, block: u64, ppm: f64, secs: u64) -> Outcome {
        const PACKET: i64 = 480;
        const MS: u64 = 1_000_000;
        let mut out = SimulatedOutput {
            pending: 0,
            net_adjust: 0,
            edited: 0,
        };
        let mut start_ns: u64 = 0;
        let mut written: u64 = 0;
        let mut next_step = 1_000 * MS + 3_300_000;
        let mut rng: u64 = 0x2545_f491_4f6c_dd1d;
        let mut drift = 0;
        let end = secs * 1_000 * MS;
        let mut t: u64 = 0;
        while t < end {
            while written * PACKET as u64 * 1_000_000_000 / rate as u64 <= t + 500 * MS {
                out.write(PACKET);
                written += 1;
            }
            if t >= next_step {
                let device_frames = (t as f64 * rate as f64 * (1.0 + ppm * 1e-6) / 1e9) as u64;
                let played = device_frames / block * block;
                let position = played as i64 + out.net_adjust;
                let expected =
                    (t.saturating_sub(start_ns) as u128 * rate as u128 / 1_000_000_000) as i64;
                drift = expected - position;
                match servo.step(drift, rate) {
                    ServoAction::Hold => out.pending = 0,
                    ServoAction::Rebase { shift_ns } => {
                        start_ns += shift_ns;
                        out.pending = 0;
                    }
                    ServoAction::Correct(c) => out.pending = c.frames(),
                }
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                next_step += 1_000 * MS + (rng % (2 * MS)) - MS;
            }
            t += 250_000;
        }
        Outcome {
            edited: out.edited,
            net_adjust: out.net_adjust,
            final_drift: drift,
        }
    }

    const BLOCKS: [u64; 5] = [64, 256, 480, 512, 1024];
    const RATES: [u32; 2] = [44_100, 48_000];

    /// Zone playing alone, no real drift, 60 s: NO frame edited, whatever
    /// the callback size.
    #[test]
    fn alone_without_drift_no_sample_edit_in_60_s() {
        let mut faults = Vec::new();
        for r in RATES {
            for b in BLOCKS {
                let mut s = DriftServo::default();
                let o = playback(&mut s, r, b, 0.0, 60);
                if o.edited != 0 {
                    faults.push(format!("{r} Hz, block {b}: {} frames edited", o.edited));
                }
            }
        }
        assert!(faults.is_empty(), "{faults:#?}");
    }

    /// Alone, even with a real clock drift or a late start: nothing is
    /// edited (playback follows the device).
    #[test]
    fn alone_with_real_drift_no_sample_edit() {
        for b in BLOCKS {
            let mut s = DriftServo::default();
            let o = playback(&mut s, 48_000, b, -200.0, 60);
            assert_eq!(o.edited, 0, "block {b}");
        }
        let mut s = DriftServo::default();
        assert_eq!(s.step(48_000, 48_000), ServoAction::Hold, "1 s late start");
        assert_eq!(s.step(-48_000, 48_000), ServoAction::Hold);
    }

    /// Counter-check: in a group, with a real drift (device 200 ppm slow:
    /// 576 frames behind after 60 s at 48 kHz), the correction still acts
    /// and brings playback back onto the timeline.
    #[test]
    fn in_group_correction_still_acts() {
        for b in BLOCKS {
            let mut s = DriftServo::default();
            s.members_declared(2);
            let o = playback(&mut s, 48_000, b, -200.0, 60);
            assert!(o.edited > 0, "block {b}: no correction in a group");
            assert!(
                o.net_adjust > 300,
                "block {b}: net skips {} (expected ~576)",
                o.net_adjust
            );
            assert!(
                o.final_drift.abs() <= b as i64 + 200,
                "block {b}: final drift {}",
                o.final_drift
            );
        }
    }

    #[test]
    fn group_membership() {
        let mut s = DriftServo::default();
        assert!(!s.in_group(), "alone until something is declared");
        assert!(!s.members_declared(1), "one member: alone");
        assert!(!s.in_group());
        assert!(!s.members_declared(3));
        assert!(s.in_group());
        assert!(matches!(s.step(500, 48_000), ServoAction::Correct(c) if c.frames() == 500));
        assert!(s.members_declared(1), "leaving the group is reported");
        assert_eq!(s.step(500, 48_000), ServoAction::Hold);
        s.members_declared(2);
        s.alone();
        assert!(!s.in_group(), "new connection: alone");
        assert_eq!(s.step(500, 48_000), ServoAction::Hold);
    }
}
