//! Who looks on while the print runs: the picture that grows, the progress, and the wish to stop. The clock here decides
//! only what is shown and when, never what is simulated.

use std::time::{Duration, Instant};

use layerlens_beads::Bead;
use layerlens_toolpath::{Cancel, Progress};

use crate::run::Laying;

/// Time between two looks at a layer in progress.
const LOOK: Duration = Duration::from_millis(45);
/// Time between two reports of the progress.
const REPORT: Duration = Duration::from_millis(200);

pub(crate) struct Watch<'a> {
    cancel: &'a Cancel,
    progress: &'a dyn Progress,
    show: &'a mut dyn FnMut(Laying),
    start: Instant,
    last: Instant,
    told: Option<Instant>,
    /// Where the print is.
    pub layer: usize,
    pub nozzle: [f32; 3],
    pub time_s: f64,
    /// How many layers there are, and the time the whole print takes on the printer, s.
    layers: usize,
    whole_s: f64,
    /// Work done and in all, in lines.
    pub done: f64,
    pub all: f64,
}

impl<'a> Watch<'a> {
    pub fn new(cancel: &'a Cancel, progress: &'a dyn Progress, show: &'a mut dyn FnMut(Laying), layers: usize, whole_s: f64) -> Self {
        let now = Instant::now();
        Watch {
            cancel,
            progress,
            show,
            start: now,
            last: now,
            told: None,
            layer: 0,
            nozzle: [0.0; 3],
            time_s: 0.0,
            layers,
            whole_s,
            done: 0.0,
            all: 1.0,
        }
    }

    pub fn stopped(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Whether it is time for another look at the layer in progress. Tells the progress on the way.
    pub fn due(&mut self) -> bool {
        self.tell(false);
        self.last.elapsed() >= LOOK
    }

    /// Shows the layer: `beads` are laid, `loose` still move.
    pub fn look(&mut self, beads: &[Bead], loose: &[Bead], complete: bool) {
        let time_s = self.time_s;
        (self.show)(Laying { layer: self.layer, beads, loose, complete, nozzle: self.nozzle, time_s });
        self.last = Instant::now();
    }

    /// Says how far it is, but not too often.
    pub fn tell(&mut self, now: bool) {
        if !now && self.told.is_some_and(|t| t.elapsed() < REPORT) {
            return;
        }
        self.told = Some(Instant::now());
        let done = (self.done / self.all.max(1.0)).clamp(0.0, 1.0);
        let mut text = format!("PRINTING LAYER {}/{}", self.layer + 1, self.layers);
        text += &format!(" · {} OF {} ON THE PRINTER", clock(self.time_s), clock(self.whole_s));
        let spent = self.start.elapsed().as_secs_f64();
        if spent > 2.0 && done > 0.02 {
            text += &format!(" · {} LEFT ·", clock((spent * (1.0 - done) / done).max(1.0)));
        }
        self.progress.report(&text, done as f32);
    }
}

/// A time in words: `45 S`, `12 MIN`, `3 H 20 MIN`.
fn clock(s: f64) -> String {
    let s = s.max(0.0).round() as u64;
    match s {
        0..=99 => format!("{s} S"),
        100..=3599 => format!("{} MIN", (s + 30) / 60),
        _ => format!("{} H {:02} MIN", s / 3600, s % 3600 / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::clock;

    #[test]
    fn times_read_well() {
        assert_eq!([clock(44.6), clock(600.0), clock(12_000.0)], ["45 S", "10 MIN", "3 H 20 MIN"]);
    }
}
