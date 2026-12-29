use crate::reactions::{Particles, ease, hop, hop_shape};
use std::{
    hash::{BuildHasher, RandomState},
    time::{Duration, Instant},
};

const COMBO_GAP: Duration = Duration::from_millis(360);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reaction {
    Hearts,
    Wiggle,
    Wag,
    Bark(&'static str),
    Zoomies,
    Dizzy,
    Wake,
}

#[derive(Default)]
pub struct Clicks {
    last: Option<Instant>,
    count: u8,
    reaction: Option<(Instant, Reaction)>,
}

impl Clicks {
    pub fn click(&mut self, now: Instant, sleeping: bool) {
        let roll = RandomState::new().hash_one(now) % 100;
        self.record(now, sleeping, roll);
    }

    fn record(&mut self, now: Instant, sleeping: bool, roll: u64) {
        self.count = if !sleeping && self.last.is_some_and(|last| now - last <= COMBO_GAP) {
            self.count.saturating_add(1)
        } else {
            1
        };
        self.last = Some(now);
        let reaction = match self.count {
            8.. => return,
            7 => Reaction::Dizzy,
            3..=6 => Reaction::Zoomies,
            _ if sleeping => Reaction::Wake,
            _ => match roll {
                0..=34 => Reaction::Hearts,
                35..=59 => Reaction::Wiggle,
                60..=84 => Reaction::Wag,
                85..=92 => Reaction::Bark("woof!"),
                _ => Reaction::Bark("bork!"),
            },
        };
        self.reaction = Some((now, reaction));
    }

    pub fn active(&self, now: Instant) -> Option<(Instant, Reaction)> {
        self.reaction
            .filter(|(start, reaction)| now - *start < reaction.duration())
    }
}

#[derive(Default)]
pub struct Visual {
    pub lift: usize,
    pub shake: isize,
    pub stretch: f64,
    pub flip: bool,
    pub bubble: Option<&'static str>,
    pub particles: Option<Particles>,
}

impl Visual {
    fn hop(&mut self, phase: f64, height: f64) {
        self.lift = hop(phase, height);
        self.stretch = hop_shape(phase);
    }
}

impl Reaction {
    pub fn duration(self) -> Duration {
        Duration::from_millis(match self {
            Self::Hearts | Self::Wag => 720,
            Self::Wiggle | Self::Bark(_) => 600,
            Self::Zoomies => 960,
            Self::Dizzy => 1250,
            Self::Wake => 800,
        })
    }

    pub fn visual(self, age: Duration) -> Visual {
        let ms = age.as_millis() as usize;
        let seconds = age.as_secs_f64();
        let wave = (4.0
            * (seconds * std::f64::consts::TAU / 0.36).sin()
            * ease((self.duration().as_secs_f64() - seconds) / 0.13))
        .round() as isize;
        let mut visual = Visual::default();
        match self {
            Self::Hearts => {
                visual.hop(seconds / 0.44, 13.0);
                visual.particles = Some(Particles::Hearts(ms));
            }
            Self::Wiggle => {
                visual.shake = 2 * wave;
                visual.flip = (145..335).contains(&ms);
                visual.stretch = -0.07 * (1.0 - ease((ms as f64 - 125.0).abs() / 120.0));
            }
            Self::Wag => {
                visual.shake = wave;
                visual.stretch = 0.025
                    * (seconds * std::f64::consts::TAU / 0.18).sin()
                    * ease(seconds / 0.10)
                    * ease((0.72 - seconds) / 0.12);
                visual.particles = Some(Particles::Sparkles(ms));
            }
            Self::Bark(text) => {
                visual.bubble = Some(text);
                visual.hop(seconds / 0.22, 7.0);
                visual.shake = (5.0 * (1.0 - ease((seconds - 0.12).abs() / 0.12))).round() as isize;
            }
            Self::Zoomies => {
                visual.shake = 2 * wave;
                visual.hop((seconds / 0.32).fract(), if ms < 640 { 16.0 } else { 9.0 });
                visual.flip = ms / 320 % 2 == 1;
                visual.particles = Some(Particles::Burst(ms));
            }
            Self::Dizzy => {
                visual.bubble = Some("?");
                visual.shake = (5.0
                    * (seconds * std::f64::consts::TAU / 0.48).sin()
                    * ease(seconds / 0.12)
                    * ease((1.25 - seconds) / 0.30))
                .round() as isize;
            }
            Self::Wake => {
                visual.bubble = (ms < 420).then_some("!");
                visual.hop(seconds / 0.38, 15.0);
            }
        }
        visual
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_clicks_escalate_then_reset_after_a_gap() {
        let start = Instant::now();
        let mut clicks = Clicks::default();
        for (index, expected) in [
            Reaction::Hearts,
            Reaction::Wiggle,
            Reaction::Zoomies,
            Reaction::Zoomies,
            Reaction::Zoomies,
            Reaction::Zoomies,
            Reaction::Dizzy,
            Reaction::Dizzy,
        ]
        .into_iter()
        .enumerate()
        {
            let now = start + Duration::from_millis(index as u64 * 100);
            clicks.record(now, false, if index == 1 { 35 } else { 0 });
            assert_eq!(clicks.active(now).unwrap().1, expected);
        }
        let later = start + Duration::from_secs(2);
        assert!(clicks.active(later).is_none());
        clicks.record(later, false, 85);
        assert_eq!(clicks.active(later), Some((later, Reaction::Bark("woof!"))));
        clicks.record(later, true, 0);
        assert_eq!(clicks.active(later), Some((later, Reaction::Wake)));
    }
}
