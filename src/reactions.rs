use crate::sprites::{BOX, DOG_X, DOG_Y, HEIGHT, Pixel, WIDTH};
use std::{
    f64::consts::TAU,
    time::{Duration, Instant},
};

pub const HARD_THROW: f64 = 1_300.0;
pub const HARD_IMPACT: f64 = 650.0;
const SQUASH_TIME: Duration = Duration::from_millis(150);
const DUST_TIME: Duration = Duration::from_millis(260);
pub const DIZZY_TIME: Duration = Duration::from_millis(2_500);
pub const SETTLE_TIME: Duration = Duration::from_millis(220);

pub fn ease(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn fade_window(phase: f64) -> f64 {
    ease(phase * 5.0) * ease((1.0 - phase) * 3.0)
}

pub fn hop(phase: f64, height: f64) -> usize {
    (height * (std::f64::consts::PI * phase.clamp(0.0, 1.0)).sin().powi(2)).round() as usize
}

pub fn hop_shape(phase: f64) -> f64 {
    let pulse = |center, width| ease(1.0 - f64::abs(phase - center) / width);
    0.075 * pulse(0.33, 0.23) - 0.085 * pulse(0.87, 0.13) - 0.06 * pulse(0.10, 0.10)
}

#[derive(Default)]
pub struct Impact {
    squash: Option<(Instant, f64)>,
    dizzy: Option<Instant>,
}

impl Impact {
    pub fn hit_floor(&mut self, now: Instant, speed: f64) {
        if speed >= 105.0 {
            self.squash = Some((now, (speed / HARD_IMPACT).clamp(0.24, 1.0)));
        }
    }

    pub fn land(&mut self, now: Instant) {
        self.dizzy = Some(now);
    }

    pub fn dizzy(&self, now: Instant) -> Option<Duration> {
        self.dizzy
            .map(|start| now - start)
            .filter(|age| *age < DIZZY_TIME)
    }

    pub fn dust(&self, now: Instant) -> Option<f64> {
        let (start, power) = self.squash?;
        let age = now - start;
        (power >= 0.6 && age < DUST_TIME).then(|| age.as_secs_f64() / DUST_TIME.as_secs_f64())
    }

    pub fn deformation(&self, now: Instant, fall_speed: f64) -> (f64, f64) {
        if let Some((age, power)) = self
            .squash
            .map(|(start, power)| (now - start, power))
            .filter(|(age, _)| *age < SQUASH_TIME)
        {
            let phase = age.as_secs_f64() / SQUASH_TIME.as_secs_f64();
            let compression = power * ease(1.0 - phase) * (0.72 + 0.28 * ease(phase * 5.0));
            let recoil = 0.035 * power * ease(1.0 - (phase - 0.72).abs() / 0.28);
            (
                1.0 + 0.15 * compression - recoil,
                1.0 - 0.20 * compression + recoil,
            )
        } else {
            let strength = ease((fall_speed - 380.0) / 950.0);
            (1.0 - 0.08 * strength, 1.0 + 0.14 * strength)
        }
    }
}

#[derive(Clone, Copy)]
pub enum Music {
    Hop(Instant),
    Paused(Instant),
}

impl Music {
    pub fn hop_phase(self, now: Instant) -> Option<f64> {
        match self {
            Self::Hop(start) => Some((now - start).as_secs_f64() / 0.40),
            Self::Paused(_) => None,
        }
    }

    pub fn visual(self, now: Instant) -> Option<(&'static str, usize, Duration)> {
        match self {
            Self::Hop(start) => {
                let age = now - start;
                let phase = age.as_secs_f64() / 0.40;
                (age < Duration::from_millis(650)).then(|| ("♪", hop(phase, 12.0), age))
            }
            Self::Paused(start) => {
                let age = now - start;
                (age < Duration::from_millis(900)).then_some(("?", 0, age))
            }
        }
    }
}

pub enum Particles {
    Hearts(usize),
    Sparkles(usize),
    Burst(usize),
}

pub fn bubble_motion(symbol: &str, age: Duration) -> (usize, usize, f64) {
    let seconds = age.as_secs_f64();
    let phase = match symbol {
        "Zzz" => (seconds / 2.8).fract(),
        "♪" => seconds / 0.65,
        "?" => seconds / 0.90,
        "!" => seconds / 0.42,
        "woof!" | "bork!" => seconds / 0.60,
        _ => return (0, 0, 1.0),
    };
    let drift = (6.0 * (TAU * phase / 2.0).sin()).round() as usize;
    (
        drift,
        (7.0 * (1.0 - ease(phase))).round() as usize,
        fade_window(phase),
    )
}

pub fn blend_pixel(from: Pixel, to: Pixel, amount: f64) -> Pixel {
    if from == to {
        return to;
    }
    let a = f64::from(from[3]) * (1.0 - amount);
    let b = f64::from(to[3]) * amount;
    let alpha = (a + b).round() as u8;
    if alpha == 0 {
        return [0; 4];
    }
    let channel =
        |i: usize| ((a * f64::from(from[i]) + b * f64::from(to[i])) / (a + b)).round() as u8;
    [channel(0), channel(1), channel(2), alpha]
}

pub struct DogFrames {
    pixels: Vec<Pixel>,
    outgoing: Option<(Instant, Vec<Pixel>)>,
}

impl DogFrames {
    pub fn new() -> Self {
        Self {
            pixels: vec![[0; 4]; BOX * HEIGHT],
            outgoing: None,
        }
    }

    pub fn settling(&self, now: Instant) -> bool {
        self.outgoing
            .as_ref()
            .is_some_and(|(start, _)| now - *start < SETTLE_TIME)
    }

    pub fn render(
        &mut self,
        dog: &[Pixel],
        pose: &Pose,
        flip: bool,
        now: Instant,
        settle: bool,
    ) -> &[Pixel] {
        if settle {
            self.outgoing = Some((now, self.pixels.clone()));
        } else if !self.settling(now) {
            self.outgoing = None;
        }
        let blend = self.outgoing.as_ref().map(|(start, previous)| {
            (
                ease((now - *start).as_secs_f64() / SETTLE_TIME.as_secs_f64()),
                previous,
            )
        });
        for (y, row) in self.pixels.as_chunks_mut::<BOX>().0.iter_mut().enumerate() {
            row.copy_from_slice(&pose.row(dog, y, flip));
            if let Some((amount, previous)) = blend {
                for (pixel, &from) in row.iter_mut().zip(&previous[y * BOX..][..BOX]) {
                    *pixel = blend_pixel(from, *pixel, amount);
                }
            }
        }
        &self.pixels
    }
}

pub struct Pose {
    pub scale: (f64, f64),
    pub lift: usize,
    pub dizzy: Option<(Duration, Duration)>,
    pub sweat: Option<Duration>,
    pub dust: Option<f64>,
    pub shake: isize,
    pub lean: f64,
    pub particles: Option<Particles>,
}

impl Pose {
    pub fn row(&self, dog: &[Pixel], y: usize, flip: bool) -> [Pixel; BOX] {
        let bottom = DOG_Y + BOX - 1 - self.lift;
        if y > bottom {
            return [[0; 4]; BOX];
        }
        let distance = ((bottom - y) as f64 / self.scale.1).round() as usize;
        if distance >= BOX {
            return [[0; 4]; BOX];
        }
        let row = BOX - 1 - distance;
        if self.scale.0 == 1.0 && self.shake == 0 && self.lean == 0.0 {
            let mut pixels: [Pixel; BOX] = dog[row * BOX..(row + 1) * BOX].try_into().unwrap();
            if flip {
                pixels.reverse();
            }
            return pixels;
        }
        let center = (BOX - 1) as f64 / 2.0;
        let shift = self.shake as f64 + self.lean * (bottom - y) as f64;
        std::array::from_fn(|x| {
            let x = x as f64 - shift;
            let x = if flip { (BOX - 1) as f64 - x } else { x };
            let source = ((x - center) / self.scale.0 + center).round() as isize;
            if (0..BOX as isize).contains(&source) {
                dog[row * BOX + source as usize]
            } else {
                [0; 4]
            }
        })
    }

    pub fn draw_cues(&self, pixels: &mut [Pixel], top: usize, flip: bool) {
        const STAR: &[u8] = &[4, 4, 31, 4, 4];
        const HEART: &[u8] = &[10, 31, 31, 14, 4];
        const GOLD: Pixel = [239, 167, 47, 255];
        const PINK: Pixel = [246, 122, 128, 255];
        let mut mark = |x: f64, y: f64, mask: &[u8], color: Pixel, opacity: f64| {
            let x = x.round().clamp(0.0, (WIDTH - 5) as f64) as usize;
            let y = y.round().clamp(0.0, (HEIGHT - mask.len()) as f64) as usize;
            for (dy, row) in mask.iter().enumerate() {
                for dx in 0..5 {
                    if row & (1 << dx) != 0 {
                        let pixel = &mut pixels[(y + dy) * WIDTH + x + dx];
                        *pixel = blend_pixel(*pixel, color, opacity);
                    }
                }
            }
        };
        let left = DOG_X as f64;
        let top = top as f64;
        let at = |x: f64| left + if flip { (BOX - 5) as f64 - x } else { x };
        if let Some((age, duration)) = self.dizzy {
            let angle = age.as_secs_f64() * TAU / 0.82;
            let opacity = fade_window(age.as_secs_f64() / duration.as_secs_f64());
            for angle in [angle, angle + TAU / 3.0, angle + 2.0 * TAU / 3.0] {
                let depth = (1.0 + angle.sin()) / 2.0;
                mark(
                    at(64.0 + 22.0 * angle.cos()),
                    top - 9.0 + 5.0 * angle.sin(),
                    STAR,
                    GOLD,
                    opacity * (0.5 + 0.5 * depth),
                );
            }
        }
        if let Some(age) = self.sweat {
            for offset in [0.0, 0.5] {
                let phase = (age.as_secs_f64() / 0.85 + offset).fract();
                mark(
                    at(83.0 + 6.0 * ease(phase)),
                    top + 5.0 + 16.0 * phase * phase,
                    &[4, 4, 14, 31, 31, 14],
                    [69, 169, 219, 255],
                    fade_window(phase),
                );
            }
        }
        if let Some(phase) = self.dust {
            for (x, direction) in [(25.0, -1.0), (65.0, 1.0)] {
                mark(
                    at(x + direction * 16.0 * ease(phase)),
                    (DOG_Y + BOX - 7) as f64 - 9.0 * ease(phase),
                    &[6, 31, 15, 4],
                    [217, 191, 164, 255],
                    0.85 * fade_window(phase),
                );
            }
        }
        if let Some(particles) = &self.particles {
            match *particles {
                Particles::Hearts(ms) => {
                    for (x, delay, direction) in [(64.0, 0.0, -1.0), (76.0, 80.0, 1.0)] {
                        let phase = (ms as f64 - delay) / (720.0 - delay);
                        let arc = 7.0 * (TAU * phase / 2.0).sin();
                        mark(
                            at(x + direction * arc),
                            top - 1.0 - 20.0 * ease(phase),
                            HEART,
                            PINK,
                            fade_window(phase),
                        );
                    }
                }
                Particles::Sparkles(ms) => {
                    for (x, delay) in [(16.0, 0.0), (24.0, 110.0)] {
                        let phase = (ms as f64 - delay) / (720.0 - delay);
                        mark(
                            at(x - 9.0 * ease(phase)),
                            top + 8.0 - 13.0 * ease(phase),
                            STAR,
                            GOLD,
                            fade_window(phase),
                        );
                    }
                }
                Particles::Burst(ms) => {
                    for (i, x) in [5.0, 23.0, 43.0, 61.0, 72.0, 90.0].into_iter().enumerate() {
                        let phase = (ms as f64 - 28.0 * i as f64).rem_euclid(320.0) / 320.0;
                        let drift = ease(phase);
                        let (mask, color) = if i % 2 == 0 {
                            (STAR, GOLD)
                        } else {
                            (HEART, PINK)
                        };
                        let opacity = fade_window(phase)
                            * ease((960.0 - ms as f64) / 100.0)
                            * ease(ms as f64 / 80.0);
                        mark(
                            left + 46.0 + (x - 46.0) * drift,
                            top + 11.0 - 30.0 * drift,
                            mask,
                            color,
                            opacity,
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pose_transition_retains_color_as_pixels_fade() {
        let start = Instant::now();
        let pose = Pose {
            scale: (1.0, 1.0),
            lift: 0,
            dizzy: None,
            sweat: None,
            dust: None,
            shake: 0,
            lean: 0.0,
            particles: None,
        };
        let orange = [219, 135, 69, 255];
        let old = vec![orange; BOX * BOX];
        let new = vec![[0; 4]; BOX * BOX];
        let pixel = DOG_Y * BOX;
        let mut frames = DogFrames::new();
        frames.render(&old, &pose, false, start, false);
        assert_eq!(
            frames.render(&new, &pose, false, start, true)[pixel],
            orange
        );
        let halfway = start + SETTLE_TIME / 2;
        assert_eq!(
            frames.render(&new, &pose, false, halfway, false)[pixel],
            [219, 135, 69, 128]
        );
        let end = start + SETTLE_TIME;
        assert_eq!(frames.render(&new, &pose, false, end, false)[pixel], [0; 4]);
    }

    #[test]
    fn animated_bubble_rises_and_returns_to_transparency() {
        let initial = bubble_motion("♪", Duration::ZERO);
        let middle = bubble_motion("♪", Duration::from_millis(325));
        let end = bubble_motion("♪", Duration::from_millis(650));
        assert_eq!(initial.2, 0.0);
        assert_eq!(end.2, 0.0);
        assert!(initial.1 > middle.1 && middle.1 > end.1);
        assert!(middle.0 > initial.0 && middle.2 > 0.9);
    }
}
