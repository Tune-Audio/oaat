//! Drift servo decision, kept apart from the playback loop so it can be
//! tested without an audio device.
//!
//! Requirement: OUTSIDE A GROUP, NO synchronization path drops, repeats or
//! shifts a sample. This is guaranteed by structure, not by a threshold:
//! - a receiver loop never calls `set_correction` itself: only this module
//!   drives the output's correction, through [`CorrectableOutput`];
//! - this module hands it a non-zero value only from [`DriftServo::step`],
//!   and only inside a group;
//! - leaving a group, a new zone assignment, a new connection, a
//!   disconnection or a `ZoneRelease` clear any pending correction.
//!
//! Who is in a group: a controller drives a single zone over a plain
//! connection, without `ZoneAssign` or `ZoneUpdate`. A multi-endpoint zone
//! (`oaat_controller::Zone`) sends `ZoneAssign`, then the member list
//! (`ZoneUpdate`, protocol v1, unchanged) on every add or remove. The
//! receiver is in a group when the list for ITS zone holds at least two
//! distinct members, itself included. Without such a declaration it plays
//! alone, and it plays alone again on every new connection.
//!
//! Why: the measured position (`frames_played`) only moves by whole audio
//! callbacks (often 256 to 1024 frames, about 5 to 21 ms), far coarser than
//! the 0.5 ms tolerance. On a zone playing alone the servo used to "correct"
//! this quantization noise dozens of times per second, with no real drift
//! to compensate.

/// What receives the correction: the receiver's audio output.
pub trait CorrectableOutput {
    /// Frames to skip (positive) or to repeat (negative); 0: none.
    fn correct(&self, frames: i64);
}

#[cfg(feature = "audio-output")]
impl CorrectableOutput for crate::CpalOutput {
    fn correct(&self, frames: i64) {
        self.set_correction(frames);
    }
}

#[cfg(target_os = "linux")]
impl CorrectableOutput for crate::AlsaDirectOutput {
    fn correct(&self, frames: i64) {
        self.set_correction(frames);
    }
}

/// What a servo step did, for the loop (logging, timeline). The correction
/// has already been handed to the output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServoAction {
    /// No sample edit.
    Hold,
    /// Stalled catch-up (group only): the loop moves its timeline forward
    /// by `shift_ns`; no sample edit.
    Rebase { shift_ns: u64 },
    /// Group only: `frames` handed to the output.
    Corrected { frames: i64 },
}

/// Servo state of a receiver: zone, group membership and last drift.
#[derive(Debug, Default, Clone)]
pub struct DriftServo {
    zone: Option<String>,
    in_group: bool,
    last_drift: i64,
}

impl DriftServo {
    /// New connection, disconnection, `ZoneRelease`: the receiver plays
    /// alone again, any pending correction is cleared.
    pub fn alone(&mut self, output: &impl CorrectableOutput) {
        self.zone = None;
        self.in_group = false;
        self.last_drift = 0;
        output.correct(0);
    }

    /// `ZoneAssign`: new zone, alone until its members are declared.
    pub fn zone_assigned(&mut self, zone_id: &str, output: &impl CorrectableOutput) {
        self.alone(output);
        self.zone = Some(zone_id.to_owned());
    }

    /// `ZoneUpdate`: `members` of zone `zone_id`; `me` is this receiver's
    /// endpoint id. Only the assigned zone (`ZoneAssign`) counts: an update
    /// for another zone, or with no assignment (before `ZoneAssign`, after
    /// `ZoneRelease`), is ignored.
    pub fn zone_updated(
        &mut self,
        zone_id: &str,
        members: &[String],
        me: &str,
        output: &impl CorrectableOutput,
    ) {
        if self.zone.as_deref() != Some(zone_id) {
            return;
        }
        let mut distinct: Vec<&str> = members.iter().map(String::as_str).collect();
        distinct.sort_unstable();
        distinct.dedup();
        let in_group = distinct.len() > 1 && distinct.contains(&me);
        if in_group != self.in_group {
            self.last_drift = 0;
            if !in_group {
                output.correct(0);
            }
        }
        self.in_group = in_group;
    }

    /// New stream (format, stop, release): measurement starts over.
    pub fn new_stream(&mut self) {
        self.last_drift = 0;
    }

    /// Pause, seek: any pending correction is cleared.
    pub fn cancel(&self, output: &impl CorrectableOutput) {
        output.correct(0);
    }

    /// The controller has declared a group this receiver belongs to.
    pub fn in_group(&self) -> bool {
        self.in_group
    }

    /// One servo step (every second), from the measured drift in frames
    /// (positive: playback is behind).
    pub fn step(
        &mut self,
        drift: i64,
        sample_rate: u32,
        output: &impl CorrectableOutput,
    ) -> ServoAction {
        // Outside a group: no skip, no repeat, no rebase. Playback follows
        // the audio device clock, as it already does on ALSA, where the
        // correction is a no-op.
        if !self.in_group {
            self.last_drift = 0;
            output.correct(0);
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
            output.correct(0);
            ServoAction::Rebase {
                shift_ns: drift as u64 * 1_000_000_000 / sample_rate.max(1) as u64,
            }
        } else if drift.abs() > deadband {
            self.last_drift = drift;
            // Cap at 1 s of frames.
            let frames = drift.clamp(-(sample_rate as i64), sample_rate as i64);
            output.correct(frames);
            ServoAction::Corrected { frames }
        } else {
            self.last_drift = drift;
            output.correct(0);
            ServoAction::Hold
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    /// An output that keeps the last correction received, and all of them.
    #[derive(Default)]
    struct Probe {
        last: Cell<i64>,
        received: RefCell<Vec<i64>>,
    }

    impl CorrectableOutput for Probe {
        fn correct(&self, frames: i64) {
            self.last.set(frames);
            self.received.borrow_mut().push(frames);
        }
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// The sample edit of `CpalOutput::write_audio`, reproduced: full jump
    /// beyond 1200 frames, otherwise at most 2 frames skipped or repeated
    /// per packet.
    #[derive(Default)]
    struct SimulatedOutput {
        pending: Cell<i64>,
        net_adjust: i64,
        edited: u64,
    }

    impl CorrectableOutput for SimulatedOutput {
        fn correct(&self, frames: i64) {
            self.pending.set(frames);
        }
    }

    impl SimulatedOutput {
        fn write(&mut self, frames: i64) {
            const MAX_PER_WRITE: i64 = 2;
            const JUMP_THRESHOLD: i64 = 1200;
            let p = self.pending.get();
            let n = if p > JUMP_THRESHOLD && frames > 0 {
                p.min(frames)
            } else if p > 0 && frames > 1 {
                p.min(MAX_PER_WRITE).min(frames - 1)
            } else if p < 0 && frames > 0 {
                -((-p).min(MAX_PER_WRITE))
            } else {
                0
            };
            self.pending.set(p - n);
            self.net_adjust += n;
            self.edited += n.unsigned_abs();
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
        let mut out = SimulatedOutput::default();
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
                if let ServoAction::Rebase { shift_ns } = servo.step(drift, rate, &out) {
                    start_ns += shift_ns;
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

    fn grouped() -> DriftServo {
        let mut s = DriftServo::default();
        let p = Probe::default();
        s.zone_assigned("z", &p);
        s.zone_updated("z", &ids(&["me", "other"]), "me", &p);
        assert!(s.in_group());
        s
    }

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
        let p = Probe::default();
        assert_eq!(
            s.step(48_000, 48_000, &p),
            ServoAction::Hold,
            "1 s late start"
        );
        assert_eq!(s.step(-48_000, 48_000, &p), ServoAction::Hold);
        assert!(p.received.borrow().iter().all(|&c| c == 0));
    }

    /// Counter-check: in a group, with a real drift (device 200 ppm slow:
    /// 576 frames behind after 60 s at 48 kHz), the correction still acts
    /// and brings playback back onto the timeline.
    #[test]
    fn in_group_correction_still_acts() {
        for b in BLOCKS {
            let mut s = grouped();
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

    /// Leaving the group clears the PENDING correction, and nothing is
    /// corrected afterwards.
    #[test]
    fn leaving_the_group_clears_the_pending_correction() {
        let p = Probe::default();
        let mut s = grouped();
        assert_eq!(
            s.step(500, 48_000, &p),
            ServoAction::Corrected { frames: 500 }
        );
        assert_eq!(p.last.get(), 500);
        s.zone_updated("z", &ids(&["me"]), "me", &p);
        assert!(!s.in_group());
        assert_eq!(p.last.get(), 0, "pending correction not cleared");
        assert_eq!(s.step(500, 48_000, &p), ServoAction::Hold);
        assert_eq!(p.last.get(), 0);
    }

    /// Every return to "alone" clears the pending correction too.
    #[test]
    fn alone_and_reassignment_clear_the_correction() {
        let p = Probe::default();
        let mut s = grouped();
        s.step(500, 48_000, &p);
        s.alone(&p);
        assert_eq!(p.last.get(), 0);
        assert!(!s.in_group());

        let mut s = grouped();
        s.step(500, 48_000, &p);
        s.zone_assigned("z2", &p);
        assert_eq!(p.last.get(), 0);
        assert!(!s.in_group(), "new assignment: alone");
    }

    #[test]
    fn group_membership() {
        let p = Probe::default();
        let mut s = DriftServo::default();
        assert!(!s.in_group(), "alone until something is declared");
        s.zone_updated("z", &ids(&["me", "b"]), "me", &p);
        assert!(!s.in_group(), "before ZoneAssign: ignored");
        s.zone_assigned("z", &p);
        s.zone_updated("z", &ids(&["me"]), "me", &p);
        assert!(!s.in_group(), "one member: alone");
        s.zone_updated("z", &ids(&["me", "me"]), "me", &p);
        assert!(!s.in_group(), "duplicate: one distinct member");
        s.zone_updated("z", &ids(&["a", "b"]), "me", &p);
        assert!(!s.in_group(), "list without this receiver");
        s.zone_updated("other", &ids(&["me", "b"]), "me", &p);
        assert!(!s.in_group(), "another zone: ignored");
        s.zone_updated("z", &ids(&["me", "b", "c"]), "me", &p);
        assert!(s.in_group());
        s.zone_updated("other", &ids(&["me"]), "me", &p);
        assert!(s.in_group(), "update for another zone: ignored");
        s.alone(&p);
        s.zone_updated("z", &ids(&["me", "b"]), "me", &p);
        assert!(!s.in_group(), "after ZoneRelease: ignored");
    }
}
