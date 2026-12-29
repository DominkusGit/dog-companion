use std::{
    error::Error,
    fs::{self, File},
    io::BufReader,
    path::Path,
};

pub const BOX: usize = 96;
pub const WIDTH: usize = 144;
pub const HEIGHT: usize = 130;
pub const DOG_X: usize = WIDTH - BOX;
pub const DOG_Y: usize = HEIGHT - BOX;
pub type Pixel = [u8; 4];
pub type Frame = Vec<Pixel>;
pub type Pack = [Vec<Frame>; 7];
pub const IDLE: usize = 0;
pub const DANCE: usize = 1;
pub const PET: usize = 2;
pub const WALK: usize = 3;
pub const SLEEP: usize = 4;
pub const CLIMB: usize = 5;
pub const SIT: usize = 6;

pub fn load(path: &Path) -> Result<Pack, String> {
    let mut pack = Pack::default();
    for (name, animation) in ["idle", "dance", "pet", "walk", "sleep", "climb"]
        .into_iter()
        .zip(&mut pack)
    {
        let directory = path.join(name);
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error)
                if matches!(name, "walk" | "sleep" | "climb")
                    && error.kind() == std::io::ErrorKind::NotFound =>
            {
                continue;
            }
            Err(error) => return Err(format!("{}: {error}", directory.display())),
        };
        let mut frames = Vec::new();
        for entry in entries {
            let path = entry
                .map_err(|error| format!("{}: {error}", directory.display()))?
                .path();
            if !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
            {
                continue;
            }
            let index = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .and_then(|stem| stem.parse::<usize>().ok())
                .filter(|index| path.file_name().unwrap() == format!("{index:03}.png").as_str())
                .ok_or_else(|| format!("{}: expected a numbered PNG", path.display()))?;
            frames.push((index, path));
        }
        frames.sort_unstable_by_key(|(index, _)| *index);
        if frames.is_empty() {
            return Err(format!("{}: missing 000.png", directory.display()));
        }
        for (expected, (index, path)) in frames.into_iter().enumerate() {
            if index != expected {
                return Err(format!(
                    "{}: missing {expected:03}.png before this frame",
                    path.display()
                ));
            }
            animation.push(decode(&path).map_err(|error| format!("{}: {error}", path.display()))?);
        }
    }
    if pack[WALK].is_empty() {
        pack[WALK] = pack[IDLE].clone();
    }
    if pack[SLEEP].is_empty() {
        pack[SLEEP] = sleep_frames();
    }
    if pack[CLIMB].is_empty() {
        pack[CLIMB] = rotated_walk(&pack[WALK]);
    }
    pack[SIT] = pack[IDLE].clone();
    Ok(pack)
}

fn decode(path: &Path) -> Result<Frame, Box<dyn Error>> {
    let mut decoder = png::Decoder::new(BufReader::new(File::open(path)?));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info()?;
    let size = reader
        .output_buffer_size()
        .filter(|&size| size <= 32 * 1024 * 1024)
        .ok_or("PNG exceeds the decoded size limit")?;
    let mut bytes = vec![0; size];
    let info = reader.next_frame(&mut bytes)?;
    let channels = match info.color_type {
        png::ColorType::Rgba => 4,
        png::ColorType::GrayscaleAlpha => 2,
        _ => return Err("PNG requires transparency".into()),
    };
    let bytes = &bytes[..info.buffer_size()];
    if !bytes
        .chunks_exact(channels)
        .any(|pixel| pixel[channels - 1] < 255)
    {
        return Err("PNG requires transparent pixels".into());
    }
    let (width, height) = (info.width as usize, info.height as usize);
    let extent = width.max(height);
    let fitted_width = (width * BOX / extent).max(1);
    let fitted_height = (height * BOX / extent).max(1);
    let mut frame = vec![[0; 4]; BOX * BOX];
    for y in 0..fitted_height {
        for x in 0..fitted_width {
            let source = (y * height / fitted_height * width + x * width / fitted_width) * channels;
            let pixel = if channels == 4 {
                bytes[source..source + 4].try_into()?
            } else {
                [
                    bytes[source],
                    bytes[source],
                    bytes[source],
                    bytes[source + 1],
                ]
            };
            frame[(y + BOX - fitted_height) * BOX + x + (BOX - fitted_width) / 2] = pixel;
        }
    }
    Ok(frame)
}

fn rotated_walk(walk: &[Frame]) -> Vec<Frame> {
    // Turn the right-facing walk upward. The renderer mirrors it for the other edge.
    walk.iter()
        .map(|frame| {
            let mut rotated = vec![[0; 4]; BOX * BOX];
            for (y, row) in frame.chunks_exact(BOX).enumerate() {
                for (x, &pixel) in row.iter().enumerate() {
                    rotated[(BOX - 1 - x) * BOX + y] = pixel;
                }
            }
            rotated
        })
        .collect()
}

pub fn bundled() -> Pack {
    let walk = bundled_frames(8, walk_frame);
    let climb = rotated_walk(&walk);
    [
        bundled_frames(24, idle_frame),
        bundled_frames(16, dance_frame),
        bundled_frames(8, pet_frame),
        walk,
        sleep_frames(),
        climb,
        bundled_frames(24, sit_frame),
    ]
}

pub fn portrait() -> Frame {
    let mut dog = DogArt::new();
    for (y, row) in dog.0.as_chunks_mut::<BOX>().0.iter_mut().enumerate() {
        for (x, pixel) in row.iter_mut().enumerate() {
            let dx = x as i32 * 2 - (BOX as i32 - 1);
            let dy = y as i32 * 2 - (BOX as i32 - 1);
            let distance = dx * dx + dy * dy;
            if distance <= 92 * 92 {
                *pixel = if distance > 86 * 86 {
                    [141, 99, 69, 255]
                } else {
                    [252, 216, 163, 255]
                };
            }
        }
    }
    dog.collar(18, 33);
    dog.head(14, 14, 0, Expression::Alert);
    dog.0
}

fn sleep_frames() -> Vec<Frame> {
    bundled_frames(24, sleep_frame)
}

fn bundled_frames(count: usize, draw: fn(usize) -> Frame) -> Vec<Frame> {
    // The artwork's shared baseline ends at row 92. Shift the whole cycle
    // down together so planted paws touch the floor and jumps retain their lift.
    let padding = (BOX - 92) * BOX;
    (0..count)
        .map(|phase| {
            let mut frame = draw(phase);
            frame.copy_within(..BOX * BOX - padding, padding);
            frame[..padding].fill([0; 4]);
            frame
        })
        .collect()
}

fn fill_rect(frame: &mut [Pixel], x: usize, y: usize, w: usize, h: usize, color: Pixel) {
    for row in y..y + h {
        frame[row * BOX + x..row * BOX + x + w].fill(color);
    }
}

fn walking_legs(frame: &mut [Pixel], phase: usize, bob: usize) {
    // Draw the far legs first. The rear paw on each side leads its front paw.
    for (hip, offset, floor, paw) in [
        (29, 4, 90, RUST),
        (59, 1, 90, RUST),
        (23, 0, 92, TAN),
        (54, 5, 92, TAN),
    ] {
        let stride = (phase + offset) % 8;
        // The planted paw travels back four pixels per frame, matching the walk speed.
        let reach = [8, 4, 0, -4, -8, -6, 0, 6][stride];
        let lift = [0, 0, 0, 0, 0, 4, 7, 4][stride];
        let foot = (hip as i32 + reach) as usize;
        let knee = (hip + foot) / 2;
        let shoulder = 74 - bob;
        let ankle = floor - lift - 6;
        fill_rect(
            frame,
            hip.min(knee),
            shoulder,
            hip.abs_diff(knee) + 7,
            ankle - shoulder + 1,
            INK,
        );
        fill_rect(
            frame,
            knee.min(foot),
            ankle - 3,
            knee.abs_diff(foot) + 7,
            5,
            INK,
        );
        fill_rect(
            frame,
            knee.min(foot) + 2,
            ankle - 3,
            knee.abs_diff(foot) + 3,
            5,
            paw,
        );
        fill_rect(frame, foot, ankle, 10, 6, INK);
        fill_rect(frame, foot + 2, ankle + 1, 7, 3, paw);
    }
}

fn walk_frame(phase: usize) -> Frame {
    let bob = [0, 1, 2, 1, 0, 1, 2, 1][phase];
    let mut dog = DogArt::new();
    walking_legs(&mut dog.0, phase, bob * 2);
    dog.tail([28, 26, 24, 23, 24, 26, 28, 29][phase], 31 - bob);
    dog.body(10, 27 - bob, 23, 12);
    dog.collar(22, 30 - bob);
    dog.head(
        17,
        14 - [0, 0, 1, 2, 0, 0, 1, 2][phase],
        bob,
        Expression::Alert,
    );
    dog.0
}

const INK: Pixel = [14, 14, 22, 255];
const COAT: Pixel = [40, 40, 51, 255];
const SHADE: Pixel = [26, 25, 35, 255];
const GLOSS: Pixel = [66, 68, 82, 255];
const RUST: Pixel = [155, 91, 55, 255];
const TAN: Pixel = [222, 155, 94, 255];
const SILVER: Pixel = [197, 194, 185, 255];
const PINK: Pixel = [249, 121, 142, 255];

enum Expression {
    Alert,
    Closed,
    Happy,
}

// Each sprite cell covers two logical pixels.
struct DogArt(Frame);

impl DogArt {
    fn new() -> Self {
        Self(vec![[0; 4]; BOX * BOX])
    }

    fn rect(&mut self, x: usize, y: usize, w: usize, h: usize, color: Pixel) {
        fill_rect(&mut self.0, x * 2, y * 2, w * 2, h * 2, color);
    }

    fn rounded(&mut self, x: usize, y: usize, w: usize, h: usize, color: Pixel) {
        self.rect(x + 1, y, w - 2, h, color);
        self.rect(x, y + 1, w, h - 2, color);
    }

    fn tail(&mut self, tip: usize, root: usize) {
        for step in 0..10 {
            let y = root - (root - tip) * (10 - step) * (10 - step) / 100;
            let size = if step < 2 { 3 } else { 5 };
            self.rounded(2 + step, y, size, size, INK);
            self.rect(3 + step, y + 1, size - 2, size - 2, COAT);
            self.rect(3 + step, y + 1, 1, 1, GLOSS);
        }
    }

    fn paw(&mut self, x: usize, top: usize, floor: usize, color: Pixel) {
        self.rounded(x, top, 5, floor - top, INK);
        self.rect(x + 1, top + 1, 3, floor - top - 2, color);
        self.rounded(x, floor - 4, 7, 4, INK);
        self.rect(x + 1, floor - 3, 5, 2, color);
        self.rect(x + 4, floor - 2, 1, 1, INK);
    }

    fn body(&mut self, x: usize, top: usize, w: usize, h: usize) {
        self.rounded(x + 2, top, w - 4, h, INK);
        self.rounded(x, top + 2, w, h - 4, INK);
        self.rounded(x + 2, top + 1, w - 4, h - 2, COAT);
        self.rounded(x + 1, top + 3, w - 2, h - 6, COAT);
        self.rect(x + 4, top + 1, 8, 1, GLOSS);
        self.rect(x + 2, top + 2, 3, 1, GLOSS);
        self.rect(x + 5, top + h - 4, w - 8, 3, SHADE);
        self.rect(x + 7, top + h - 2, w - 11, 1, RUST);
        self.rounded(x + w - 6, top + 4, 5, h - 5, RUST);
        self.rect(x + w - 4, top + 5, 3, h - 7, TAN);
    }

    // The dog's ears fan out sideways, with one tip sitting higher than the other.
    fn ear(&mut self, base: usize, y: usize, right: bool, perk: usize) {
        let spans = [
            (0, 2),
            (0, 5),
            (0, 7),
            (1, 8),
            (1, 10),
            (2, 10),
            (2, 11),
            (3, 11),
            (4, 11),
            (5, 11),
            (7, 11),
            (9, 11),
        ];
        for (row, (start, end)) in spans.into_iter().enumerate() {
            let inset = perk * (11 - row) / 6;
            let width = end - start;
            let x = if right {
                base + 11 - end - inset
            } else {
                base + start + inset
            };
            let line = y + row - perk;
            self.rect(x, line, width, 1, INK);
            if width >= 5 {
                self.rect(x + 1, line, width - 2, 1, COAT);
                self.rect(x + 2, line, width - 4, 1, [81, 57, 61, 255]);
                self.rect(if right { x + width - 2 } else { x + 1 }, line, 1, 1, GLOSS);
            }
        }
    }

    fn head(&mut self, x: usize, y: usize, perk: usize, face: Expression) {
        self.ear(x + 16, y - 4, true, perk);
        self.ear(x - 8, y - 7, false, perk);
        // Taper the cheeks into the long dark muzzle.
        let widths = [
            (7, 18),
            (5, 20),
            (3, 21),
            (1, 24),
            (0, 24),
            (0, 25),
            (0, 25),
            (0, 25),
            (0, 25),
            (1, 25),
            (1, 25),
            (2, 25),
            (3, 28),
            (4, 28),
            (6, 28),
            (8, 27),
            (11, 26),
            (13, 25),
        ];
        for (row, (left, end)) in widths.into_iter().enumerate() {
            let start = x - 2 + left;
            let line = y + row;
            self.rect(start, line, end - left, 1, INK);
            if row > 0 && row < widths.len() - 1 {
                self.rect(start + 1, line, end - left - 2, 1, COAT);
            }
        }
        self.rect(x + 5, y + 1, 10, 1, GLOSS);
        self.rect(x + 3, y + 2, 3, 1, GLOSS);
        self.rounded(x + 2, y + 10, 7, 4, RUST);
        self.rect(x + 4, y + 12, 4, 2, TAN);
        self.rect(x + 19, y + 10, 2, 2, RUST);
        for eye in [x + 5, x + 16] {
            self.rect(eye, y + 3, 3, 2, RUST);
            self.rect(eye + 1, y + 3, 2, 1, TAN);
            match face {
                Expression::Alert => {
                    // Use single pixels here for a 11×11 iris between grid sizes.
                    let left = eye * 2 - 2;
                    let top = (y + 5) * 2 + 1;
                    let brown = [147, 86, 56, 255];
                    for (row, inset) in [3, 2, 1, 0, 0, 0, 0, 0, 1, 2, 3].into_iter().enumerate() {
                        fill_rect(
                            &mut self.0,
                            left + inset,
                            top + row,
                            11 - 2 * inset,
                            1,
                            brown,
                        );
                    }
                    self.rect(eye + 1, y + 8, 2, 2, [55, 32, 27, 255]);
                    self.rect(eye, y + 9, 1, 1, [213, 192, 170, 255]);
                    self.rect(eye + 1, y + 8, 1, 1, [255, 244, 224, 255]);
                }
                Expression::Closed => {
                    self.rect(eye - 1, y + 8, 1, 1, INK);
                    self.rect(eye + 3, y + 8, 1, 1, INK);
                    self.rect(eye, y + 9, 3, 1, INK);
                }
                Expression::Happy => {
                    self.rect(eye - 1, y + 8, 1, 2, INK);
                    self.rect(eye + 3, y + 8, 1, 2, INK);
                    self.rect(eye, y + 7, 3, 1, INK);
                }
            }
        }
        self.rounded(x + 9, y + 11, 16, 5, SHADE);
        self.rect(x + 11, y + 11, 5, 1, GLOSS);
        self.rect(x + 10, y + 14, 3, 1, GLOSS);
        self.rect(x + 13, y + 16, 9, 1, SILVER);
        self.rounded(x + 18, y + 11, 7, 4, INK);
        self.rect(x + 19, y + 12, 3, 1, [100, 103, 116, 255]);
        if matches!(face, Expression::Happy) {
            self.rounded(x + 12, y + 14, 6, 4, INK);
            self.rounded(x + 13, y + 15, 4, 4, PINK);
        }
    }

    fn collar(&mut self, x: usize, y: usize) {
        self.rounded(x - 2, y - 2, 14, 5, SHADE);
        self.rect(x - 1, y, 12, 2, [177, 42, 51, 255]);
        for offset in [0, 4, 8] {
            self.rect(x + offset, y, 1, 1, [255, 174, 138, 255]);
        }
        self.rect(x + 5, y + 2, 5, 1, SILVER);
        for end in [5, 9] {
            self.rect(x + end, y + 1, 1, 3, SILVER);
        }
    }
}

fn idle_frame(phase: usize) -> Frame {
    let mut dog = DogArt::new();
    let attentive = (12..19).contains(&phase);
    let perk = usize::from(attentive);
    let tail = [25, 24, 23, 24, 25, 26, 27, 26][phase / 3];
    dog.tail(tail, 32);
    dog.paw(15, 35, 44, RUST);
    dog.paw(31, 33, 44, RUST);
    dog.paw(11, 36, 46, TAN);
    dog.paw(27 + perk, 34, if attentive { 43 } else { 46 }, TAN);
    dog.body(10, 29 - perk, 23, 12);
    let face = if matches!(phase, 7 | 20) {
        Expression::Closed
    } else {
        Expression::Alert
    };
    dog.head(18 + perk, 14 - 2 * perk, perk, face);
    dog.collar(22 + perk, 31 - 2 * perk);
    dog.0
}

fn sit_frame(phase: usize) -> Frame {
    let mut dog = DogArt::new();
    let perk = usize::from((12..19).contains(&phase));
    dog.tail(35 + phase / 8, 41);
    dog.paw(31, 32, 45, RUST);
    dog.body(13, 27, 21, 17);
    dog.rounded(10, 35, 13, 11, INK);
    dog.rounded(11, 36, 11, 9, COAT);
    dog.paw(16, 40, 46, TAN);
    dog.paw(26, 32, 46, TAN);
    dog.collar(21, 29);
    let face = if phase == 20 {
        Expression::Closed
    } else {
        Expression::Alert
    };
    dog.head(16, 12 - perk, perk, face);
    dog.0
}

fn dance_frame(phase: usize) -> Frame {
    let mut dog = DogArt::new();
    let lift = [0, 0, 3, 6, 4, 2, 0, 0, 0, 2, 5, 7, 4, 1, 0, 0][phase];
    let sway = [0, 0, 1, 2, 2, 1, 0, 0, 1, 2, 3, 2, 1, 0, 0, 0][phase];
    let reach = phase < 8;
    dog.tail(24 - lift, 31 - lift);
    dog.paw(15 + sway, 34 - lift, 45 - lift, RUST);
    dog.paw(
        30 + sway,
        33 - lift,
        if reach { 44 } else { 39 } - lift,
        RUST,
    );
    dog.paw(11 + sway, 35 - lift, 46 - lift, TAN);
    dog.paw(
        27 + sway,
        32 - lift,
        if reach { 38 } else { 46 } - lift,
        TAN,
    );
    dog.body(10 + sway, 29 - lift, 23, 12);
    dog.collar(21 + sway, 32 - lift);
    dog.head(17 + sway, 15 - lift, usize::from(reach), Expression::Happy);
    dog.0
}

fn pet_frame(phase: usize) -> Frame {
    let mut dog = DogArt::new();
    let dip = [0, 1, 3, 4, 4, 3, 1, 0][phase];
    let tail = [26, 24, 21, 22, 24, 22, 24, 26][phase];
    dog.tail(tail, 32 + dip / 2);
    dog.paw(16, 36, 44, RUST);
    dog.paw(32, 36, 44, RUST);
    dog.paw(12, 38, 46, TAN);
    dog.paw(28 + dip, 35 + dip, 46, TAN);
    dog.body(10, 29 + dip / 2, 25, 12);
    dog.collar(21 + dip / 2, 32 + dip);
    dog.head(17 + dip / 2, 15 + dip, 0, Expression::Happy);
    dog.0
}

fn sleep_frame(phase: usize) -> Frame {
    let mut dog = DogArt::new();
    let breath = [0, 0, 1, 1, 2, 2, 2, 1, 1, 0, 0, 0][phase / 2];
    dog.body(8, 32 - breath, 27, 14 + breath);
    // Blend the thigh into the flank, keeping the folded paw planted.
    let hip = 35 - breath / 2;
    dog.rounded(6, hip + 2, 10, 43 - hip, INK);
    dog.rounded(7, hip + 1, 9, 43 - hip, COAT);
    dog.rounded(8, hip, 7, 42 - hip, COAT);
    dog.rect(9, hip + 1, 4, 1, GLOSS);
    dog.rect(14, hip + 3, 1, 3, SHADE);
    dog.rounded(9, 41, 11, 5, INK);
    dog.rect(9, 41, 5, 2, COAT);
    dog.rect(10, 43, 9, 2, RUST);
    dog.rect(14, 42, 4, 2, TAN);
    dog.rect(17, 44, 1, 1, INK);
    // The braided rope sits between the front paws.
    dog.rounded(21, 42, 24, 5, INK);
    for knot in 0..10 {
        let x = 22 + knot * 2;
        dog.rect(x, 43, 2, 3, [44, 153, 170, 255]);
        dog.rect(x + 1, 43 + knot % 2, 2, 2, [221, 234, 224, 255]);
    }
    dog.paw(20, 40, 46, TAN);
    dog.paw(39, 40, 46, TAN);
    dog.head(18, 26, 0, Expression::Closed);
    dog.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walk_cycle_keeps_a_paw_on_the_floor() {
        let walk = &bundled()[WALK];
        for (phase, frame) in walk.iter().enumerate() {
            assert!(frame[(BOX - 1) * BOX..].iter().any(|pixel| pixel[3] != 0));
            assert_ne!(frame, &walk[(phase + 1) % walk.len()]);
        }
    }

    #[test]
    fn climbing_rotates_each_walk_frame_upward() {
        let pack = bundled();
        assert_eq!(pack[CLIMB].len(), pack[WALK].len());
        for (walk, climb) in pack[WALK].iter().zip(&pack[CLIMB]) {
            for (y, row) in climb.chunks_exact(BOX).enumerate() {
                assert_eq!(row[BOX - 1], walk[BOX * BOX - 1 - y]);
            }
        }
    }

    #[test]
    fn valid_and_invalid_pack() {
        let root = std::env::temp_dir().join(format!("dog-companion-test-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        for name in ["idle", "dance", "pet"] {
            fs::create_dir(root.join(name)).unwrap();
            let mut encoder =
                png::Encoder::new(File::create(root.join(name).join("000.png")).unwrap(), 2, 1);
            encoder.set_color(png::ColorType::Rgba);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&[255, 0, 0, 255, 0, 0, 0, 0])
                .unwrap();
        }
        let pack = load(&root).unwrap();
        assert_eq!(pack[IDLE][0][(BOX / 2) * BOX], [255, 0, 0, 255]);
        assert_eq!(pack[DANCE][0][0], [0; 4]);
        assert_eq!(pack[WALK], pack[IDLE]);
        assert_eq!(pack[SLEEP], sleep_frames());
        assert_eq!(pack[CLIMB], rotated_walk(&pack[WALK]));
        fs::create_dir(root.join("walk")).unwrap();
        fs::copy(root.join("dance/000.png"), root.join("walk/000.png")).unwrap();
        assert_eq!(load(&root).unwrap()[WALK], pack[DANCE]);
        assert_eq!(load(&root).unwrap()[CLIMB], rotated_walk(&pack[DANCE]));
        fs::create_dir(root.join("climb")).unwrap();
        fs::copy(root.join("pet/000.png"), root.join("climb/000.png")).unwrap();
        assert_eq!(load(&root).unwrap()[CLIMB], pack[PET]);
        fs::create_dir(root.join("sleep")).unwrap();
        fs::copy(root.join("idle/000.png"), root.join("sleep/000.png")).unwrap();
        assert_eq!(load(&root).unwrap()[SLEEP], pack[IDLE]);
        assert_eq!(pack[PET][0][BOX * BOX - 1], [0; 4]);
        fs::write(root.join("idle/001.png"), b"broken").unwrap();
        assert!(load(&root).unwrap_err().contains("idle/001.png"));
        fs::rename(root.join("idle/001.png"), root.join("idle/002.png")).unwrap();
        assert!(load(&root).unwrap_err().contains("missing 001.png"));
    }
}
