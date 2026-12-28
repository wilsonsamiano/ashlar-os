//! Finds a face in a picture of the infrared camera, and tells whose it is.
//!
//! YuNet finds the face, its eyes, nose and mouth. SFace makes 128 numbers of it, which point in nearly the same
//! direction for pictures of the same person.

use crate::neural::{Network, Result, Tensor};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const MODELS: &str = "/usr/share/keyboardpop/face";
/// Only root can write there, so that no program can put in somebody else's face.
pub const FACES: &str = "/etc/keyboardpop/face";

/// How sure it must be that there is a face
const SURE: f32 = 0.7;
/// From here on, no other direction needs a look. Faces on their side reach 0.89, upright ones have 0.93 and more.
const UPRIGHT: f32 = 0.91;
/// Narrower ones are too far away to trust.
const NARROWEST: f32 = 80.0;
/// How similar two faces must be. OpenCV suggests 0.363 for ordinary light. In infrared, faces of the same person are
/// less similar to each other, but much less to anyone else's.
pub const MATCH: f32 = 0.42;
/// Numbers for one face
const NUMBERS: usize = 128;
/// SFace wants its pictures this wide and high, with the eyes, nose and corners of the mouth in these places.
const CROP: usize = 112;
const PLACES: [[f32; 2]; 5] = [[38.2946, 51.6963], [73.5318, 51.5014], [56.0252, 71.7366], [41.5493, 92.3655], [70.7299, 92.2041]];

#[derive(Clone, Debug, PartialEq)]
pub struct Gray {
    pub width: usize,
    pub height: usize,
    pub points: Vec<u8>,
}

impl Gray {
    /// Turned clockwise by this many quarters
    fn turned(&self, quarters: usize) -> Gray {
        let (width, height) = (self.width, self.height);
        let at = |x: usize, y: usize| self.points[y * width + x];
        let (wide, high) = if quarters % 2 == 1 { (height, width) } else { (width, height) };
        let point = |x: usize, y: usize| match quarters {
            0 => at(x, y),
            1 => at(y, height - 1 - x),
            2 => at(width - 1 - x, height - 1 - y),
            _ => at(width - 1 - y, x),
        };
        let points = (0..high).flat_map(|y| (0..wide).map(move |x| (x, y))).map(|(x, y)| point(x, y)).collect();
        Gray { width: wide, height: high, points }
    }

    pub fn mean(&self) -> f32 {
        self.points.iter().map(|point| f32::from(*point)).sum::<f32>() / self.points.len().max(1) as f32
    }

    /// The same three times, as both networks expect colors
    fn tensor(&self) -> Tensor {
        let points = self.points.iter().map(|point| f32::from(*point));
        Tensor::new(&[1, 3, self.height, self.width], points.clone().chain(points.clone()).chain(points).collect())
    }
}

#[derive(Debug)]
struct Found {
    score: f32,
    width: f32,
    /// Eyes, nose and corners of the mouth
    places: [[f32; 2]; 5],
}

/// The upright face with the best score, if there is one
fn find(network: &Network, picture: &Gray) -> Result<Option<Found>> {
    // YuNet halves the picture five times.
    if picture.width % 32 != 0 || picture.height % 32 != 0 {
        return Err(format!("a picture of {}×{} does not work", picture.width, picture.height));
    }
    let seen = network.run(picture.tensor())?;
    let mut best: Option<Found> = None;
    for step in [8, 16, 32] {
        let across = picture.width / step;
        let all = across * (picture.height / step);
        let get = |name: &str, each: usize| {
            let numbers = seen.get(&format!("{name}_{step}")).map(|tensor| &tensor.data);
            numbers.filter(|numbers| numbers.len() == all * each).ok_or("the network for finding faces is a different one")
        };
        let (class, object, frame, points) = (get("cls", 1)?, get("obj", 1)?, get("bbox", 4)?, get("kps", 10)?);
        for at in 0..all {
            let score = (class[at].clamp(0.0, 1.0) * object[at].clamp(0.0, 1.0)).sqrt();
            if score < SURE || best.as_ref().is_some_and(|best| best.score >= score) {
                continue;
            }
            let step = step as f32;
            let corner = [(at % across) as f32, (at / across) as f32];
            let places = std::array::from_fn(|place| std::array::from_fn(|side| (points[at * 10 + place * 2 + side] + corner[side]) * step));
            best = Some(Found { score, width: frame[at * 4 + 2].exp() * step, places });
        }
    }
    Ok(best)
}

/// The face, cut out so that its eyes, nose and mouth are where SFace expects them
fn cut_out(picture: &Gray, places: &[[f32; 2]; 5]) -> Gray {
    // The turn, size and shift that bring the places closest to where they belong (least squares)
    let middle = |places: &[[f32; 2]; 5]| [0, 1].map(|side| places.iter().map(|place| place[side]).sum::<f32>() / 5.0);
    let (here, there) = (middle(places), middle(&PLACES));
    let (mut along, mut turned, mut spread) = (0.0, 0.0, 0.0);
    for (from, to) in places.iter().zip(&PLACES) {
        let (x, y) = (from[0] - here[0], from[1] - here[1]);
        let (u, v) = (to[0] - there[0], to[1] - there[1]);
        along += x * u + y * v;
        turned += x * v - y * u;
        spread += x * x + y * y;
    }
    // Backwards, as each point of the result is looked up in the picture
    let size = (along * along + turned * turned).max(f32::MIN_POSITIVE);
    let (cosine, sine) = (along * spread / size, turned * spread / size);
    let mut points = Vec::with_capacity(CROP * CROP);
    for at in 0..CROP * CROP {
        let (u, v) = ((at % CROP) as f32 - there[0], (at / CROP) as f32 - there[1]);
        let (x, y) = (cosine * u + sine * v + here[0], cosine * v - sine * u + here[1]);
        let (left, top) = (x.floor(), y.floor());
        let point = |x: f32, y: f32| {
            let inside = x >= 0.0 && y >= 0.0 && x < picture.width as f32 && y < picture.height as f32;
            if inside { f32::from(picture.points[y as usize * picture.width + x as usize]) } else { 0.0 }
        };
        let row = |y: f32| point(left, y) * (1.0 - (x - left)) + point(left + 1.0, y) * (x - left);
        points.push((row(top) * (1.0 - (y - top)) + row(top + 1.0) * (y - top)).round() as u8);
    }
    Gray { width: CROP, height: CROP, points }
}

pub struct Faces {
    finder: Network,
    reader: Network,
    /// How the picture had to be turned last time. The camera is mounted for landscape, so a face is on its side while
    /// the tablet is upright, and only upright faces are found.
    turn: usize,
}

impl Faces {
    pub fn new(models: &Path) -> Result<Faces> {
        let read = |name: &str| {
            let file = models.join(name);
            let bytes = fs::read(&file).map_err(|error| format!("{}: {error}", file.display()))?;
            Network::read(&bytes).map_err(|error| format!("{}: {error}", file.display()))
        };
        // The second one is large.
        let (finder, reader) = std::thread::scope(|scope| {
            let finder = scope.spawn(|| read("yunet.onnx"));
            let reader = read("sface.onnx");
            (finder.join(), reader)
        });
        Ok(Faces { finder: finder.map_err(|_| "yunet.onnx is damaged")??, reader: reader?, turn: 0 })
    }

    /// The numbers of the face in the picture, or None when no clear one is there
    pub fn read(&mut self, picture: &Gray) -> Result<Option<Vec<f32>>> {
        let mut best: Option<(usize, Gray, Found)> = None;
        for turn in [self.turn].into_iter().chain((0..4).filter(|turn| *turn != self.turn)) {
            let turned = picture.turned(turn);
            // One on its side often passes for an upright one, but its numbers are then nobody's.
            let Some(face) = find(&self.finder, &turned)? else { continue };
            if best.as_ref().is_none_or(|(.., best)| best.score < face.score) {
                let sure = face.score >= UPRIGHT;
                best = Some((turn, turned, face));
                if sure {
                    break;
                }
            }
        }
        let Some((turn, turned, face)) = best else { return Ok(None) };
        if face.width < NARROWEST {
            return Ok(None);
        }
        self.turn = turn;
        let numbers = self.reader.run(cut_out(&turned, &face.places).tensor())?;
        let numbers = numbers.into_values().next().map(|tensor| tensor.data).unwrap_or_default();
        if numbers.len() != NUMBERS {
            return Err("the network for comparing faces is a different one".into());
        }
        Ok(Some(numbers))
    }
}

/// 1 when both point in the same direction, about 0 for different people. Never a number when one of them is damaged,
/// and no comparison with that is true.
pub fn similarity(one: &[f32], other: &[f32]) -> f32 {
    let times = |one: &[f32], other: &[f32]| one.iter().zip(other).map(|(one, other)| one * other).sum::<f32>();
    times(one, other) / (times(one, one) * times(other, other)).sqrt()
}

// ---- The saved faces, as numpy writes them --------------------------------------------------------------------------

fn from_npy(file: &[u8]) -> Option<Vec<Vec<f32>>> {
    let rest = file.strip_prefix(b"\x93NUMPY\x01\x00")?;
    let (length, rest) = rest.split_first_chunk()?;
    let (about, numbers) = rest.split_at_checked(u16::from_le_bytes(*length).into())?;
    let about = std::str::from_utf8(about).ok()?;
    if !about.contains("'<f4'") || !about.contains("'fortran_order': False") || !about.contains(&format!(", {NUMBERS})")) {
        return None;
    }
    let (faces, rest) = numbers.as_chunks::<{ NUMBERS * 4 }>();
    if faces.is_empty() || !rest.is_empty() {
        return None;
    }
    Some(faces.iter().map(|face| face.as_chunks().0.iter().map(|four| f32::from_le_bytes(*four)).collect()).collect())
}

fn to_npy(faces: &[Vec<f32>]) -> Vec<u8> {
    let about = format!("{{'descr': '<f4', 'fortran_order': False, 'shape': ({}, {NUMBERS}), }}", faces.len());
    let mut file = b"\x93NUMPY\x01\x00\x76\x00".to_vec();
    file.extend(format!("{about:117}\n").bytes());
    file.extend(faces.iter().flatten().flat_map(|number| number.to_le_bytes()));
    file
}

/// None when no face was saved for this user.
pub fn saved(file: &Path) -> Result<Option<Vec<Vec<f32>>>> {
    match fs::read(file) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", file.display())),
        Ok(bytes) => from_npy(&bytes).map(Some).ok_or_else(|| format!("{} is damaged. Enroll the face again", file.display())),
    }
}

pub fn save(file: &Path, faces: &[Vec<f32>]) -> Result<()> {
    let failed = |error| format!("{}: {error}", file.display());
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder).map_err(failed)?;
    }
    // The old face stays until the new one is complete.
    let new = file.with_extension("new");
    let _ = fs::remove_file(&new);
    let mut out = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new).map_err(failed)?;
    out.write_all(&to_npy(faces)).and_then(|()| out.sync_all()).map_err(failed)?;
    // The lock screen and Settings look whether it is there.
    out.set_permissions(fs::Permissions::from_mode(0o644)).and_then(|()| fs::rename(&new, file)).map_err(failed)
}

// ---- The camera -----------------------------------------------------------------------------------------------------

const WIDTH: usize = 640;
const HEIGHT: usize = 480;
/// 25 points in every 32 bytes
const LINE: usize = 832;
const RECEIVER: &str = "ipu3-csi2 2";
const LIGHT: &str = "/sys/class/leds/tps68470::ir_illuminator/brightness";
/// Of 7. Enough at arm's length, and it stays cool.
const BRIGHT: u8 = 3;

/// The infrared light, on until this is dropped
pub struct Light(Instant);

impl Light {
    pub fn on() -> Light {
        Self::set(BRIGHT);
        Light(Instant::now())
    }

    /// Its chip turns it off after about 14 seconds, so this has to be called now and then.
    pub fn keep(&mut self) {
        if self.0.elapsed() > Duration::from_secs(8) {
            *self = Light::on();
        }
    }

    fn set(level: u8) {
        if let Err(error) = fs::write(LIGHT, level.to_string()) {
            log(&format!("infrared light: {error}"));
        }
    }
}

impl Drop for Light {
    fn drop(&mut self) {
        Self::set(0);
    }
}

pub fn log(text: &str) {
    if std::env::var_os("FACEUNLOCK_DEBUG").is_some() {
        eprintln!("faceunlock: {text}");
    }
}

/// 10 bits for each point, packed by Intel's camera chip, to 8
fn unpack(line: &[u8]) -> impl Iterator<Item = u8> {
    line.chunks_exact(32).flat_map(|block| {
        (0..25).map(|point| {
            let bit = point * 10;
            let two = u16::from_le_bytes([block[bit / 8], block[bit / 8 + 1]]);
            (two >> (bit % 8 + 2)) as u8
        })
    })
}

/// What a program prints. These are called by their whole path, as PAM starts this without a PATH.
fn ask(words: &[&str]) -> Result<Vec<u8>> {
    let done = Command::new("/usr/bin/timeout").args(["-k", "1", "10"]).args(words).stdin(Stdio::null()).stderr(Stdio::null()).output();
    match done {
        Ok(done) if done.status.success() => Ok(done.stdout),
        _ => Err(format!("the infrared camera does not answer ({})", words.join(" "))),
    }
}

/// The name of the infrared sensor and its device, from what media-ctl says about a camera
fn sensor(about: &str) -> Option<(String, String)> {
    let mut lines = about.lines().skip_while(|line| !(line.starts_with("- entity") && line.contains("ov7251")));
    let name = lines.next()?.split_once(':')?.1.split('(').next()?.trim();
    let device = lines.take(3).find(|line| line.contains("device node name"))?.split_whitespace().last()?;
    Some((name.into(), device.into()))
}

/// What the sensor's driver calls the gain. Newer ones have another name for it.
fn gain_control(controls: &str) -> Option<&'static str> {
    let has = |name: &&str| controls.lines().any(|line| line.split_whitespace().next() == Some(*name));
    ["analogue_gain", "gain"].into_iter().find(has)
}

pub struct Camera {
    media: String,
    name: String,
    sensor: String,
    video: String,
    gain_control: Option<&'static str>,
    exposure: u32,
    gain: u32,
}

impl Camera {
    pub fn open() -> Result<Camera> {
        let found = (0..8).map(|number| format!("/dev/media{number}")).filter(|media| Path::new(media).exists()).find_map(|media| {
            let about = ask(&["/usr/bin/media-ctl", "-d", &media, "-p"]).ok()?;
            let (name, device) = sensor(&String::from_utf8_lossy(&about))?;
            Some((media, name, device))
        });
        let (media, name, sensor) = found.ok_or("there is no infrared camera (ov7251)")?;
        // From here on, dropping it disconnects the sensor again.
        let mut camera = Camera { media, name, sensor, video: String::new(), gain_control: None, exposure: 800, gain: 200 };
        camera.media(&["-l", &format!("\"{}\":0 -> \"{RECEIVER}\":0[1]", camera.name)])?;
        for side in [0, 1] {
            camera.media(&["-V", &format!("\"{RECEIVER}\":{side} [fmt:Y10_1X10/{WIDTH}x{HEIGHT}]")])?;
        }
        camera.video = String::from_utf8_lossy(&camera.media(&["-e", "ipu3-cio2 2"])?).trim().to_string();
        let format = format!("--set-fmt-video=width={WIDTH},height={HEIGHT},pixelformat=ip3y");
        ask(&["/usr/bin/v4l2-ctl", "-d", &camera.video, &format])?;
        let controls = ask(&["/usr/bin/v4l2-ctl", "-d", &camera.sensor, "--list-ctrls"])?;
        camera.gain_control = gain_control(&String::from_utf8_lossy(&controls));
        camera.apply()?;
        Ok(camera)
    }

    fn media(&self, words: &[&str]) -> Result<Vec<u8>> {
        ask(&[&["/usr/bin/media-ctl", "-d", &self.media], words].concat())
    }

    fn apply(&self) -> Result<()> {
        let gain = self.gain_control.map(|name| format!(",{name}={}", self.gain)).unwrap_or_default();
        let values = format!("exposure={}{gain}", self.exposure);
        ask(&["/usr/bin/v4l2-ctl", "-d", &self.sensor, "-c", &values]).map(drop)
    }

    pub fn pictures(&self, count: usize) -> Result<Vec<Gray>> {
        let count = format!("--stream-count={count}");
        let bytes = ask(&["/usr/bin/v4l2-ctl", "-d", &self.video, "--stream-mmap", &count, "--stream-to=-"])?;
        let picture = |frame: &[u8]| Gray {
            width: WIDTH,
            height: HEIGHT,
            points: frame.chunks_exact(LINE).flat_map(|line| unpack(line).take(WIDTH)).collect(),
        };
        Ok(bytes.chunks_exact(LINE * HEIGHT).map(picture).collect())
    }

    /// Goes towards a face that is neither too dark nor too bright.
    pub fn adjust(&mut self, picture: &Gray) -> Result<()> {
        let next = next_light(picture.mean(), self.exposure, self.gain);
        if next != (self.exposure, self.gain) {
            (self.exposure, self.gain) = next;
            self.apply()?;
        }
        Ok(())
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        let _ = self.media(&["-l", &format!("\"{}\":0 -> \"{RECEIVER}\":0[0]", self.name)]);
    }
}

/// The next exposure and gain for a picture that is this bright
fn next_light(mean: f32, exposure: u32, gain: u32) -> (u32, u32) {
    let (more, less) = (|value: u32| value * 8 / 5, |value: u32| value * 5 / 8);
    if mean < 60.0 {
        if exposure < 1600 { (more(exposure).min(1600), gain) } else { (exposure, more(gain).min(1023)) }
    } else if mean > 170.0 {
        if gain > 16 { (exposure, less(gain).max(16)) } else { (less(exposure).max(50), gain) }
    } else {
        (exposure, gain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_turned() {
        let picture = Gray { width: 3, height: 2, points: vec![1, 2, 3, 4, 5, 6] };
        assert_eq!(picture.turned(1), Gray { width: 2, height: 3, points: vec![4, 1, 5, 2, 6, 3] });
        assert_eq!(picture.turned(2).points, [6, 5, 4, 3, 2, 1]);
        assert_eq!(picture.turned(3).points, [3, 6, 2, 5, 1, 4]);
        assert_eq!(picture.turned(1).turned(3), picture.turned(0));
    }

    #[test]
    fn points_of_the_camera_are_unpacked() {
        // 25 points with the values 0, 41, 82, …
        let mut block = [0u8; 32];
        for bit in 0..250 {
            block[bit / 8] |= (((bit / 10 * 41) >> (bit % 10) & 1) as u8) << (bit % 8);
        }
        assert_eq!(unpack(&block).collect::<Vec<_>>(), (0..25).map(|point| (point * 41 / 4) as u8).collect::<Vec<_>>());
    }

    #[test]
    fn a_face_in_the_right_place_is_cut_out_as_it_is() {
        let points = (0..CROP * CROP).map(|at| (at * 7 % 251) as u8).collect();
        let picture = Gray { width: CROP, height: CROP, points };
        assert_eq!(cut_out(&picture, &PLACES), picture);
        // Twice as large and turned: the place of the nose is still the nose.
        let mut large = Gray { width: 300, height: 300, points: vec![0; 90_000] };
        let places = PLACES.map(|[x, y]| [250.0 - y * 2.0, x * 2.0]);
        let nose = places[2];
        (0..90_000).filter(|at| ((at % 300) as f32 - nose[0]).hypot((at / 300) as f32 - nose[1]) < 6.0).for_each(|at| large.points[at] = 200);
        let small = cut_out(&large, &places);
        assert_eq!(small.points[72 * CROP + 56], 200);
        assert_eq!(small.points[52 * CROP + 38], 0);
    }

    #[test]
    fn faces_are_saved_as_before() {
        let folder = std::env::temp_dir().join(format!("ashlar-face-{}", std::process::id()));
        let file = folder.join("x.npy");
        let faces = vec![vec![0.5; NUMBERS], (0..NUMBERS).map(|number| number as f32).collect()];
        assert_eq!(saved(&file), Ok(None));
        save(&file, &faces).unwrap();
        assert_eq!(saved(&file), Ok(Some(faces)));
        let bytes = fs::read(&file).unwrap();
        assert_eq!((bytes.len(), bytes[127]), (128 + 2 * NUMBERS * 4, b'\n')); // the same as numpy's
        for damaged in [&bytes[..100], &bytes[..700], &bytes[..128], b""] {
            fs::write(&file, damaged).unwrap();
            assert!(saved(&file).is_err());
        }
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn only_similar_faces_match() {
        let face: Vec<f32> = (0..NUMBERS).map(|number| (number as f32).sin()).collect();
        let louder: Vec<f32> = face.iter().map(|number| number * 3.0).collect();
        assert!((similarity(&face, &louder) - 1.0).abs() < 1e-5);
        assert!(!(similarity(&face, &[0.0; NUMBERS]) >= MATCH));
        assert!(!(similarity(&face, &[f32::NAN; NUMBERS]) >= MATCH));
    }

    #[test]
    fn finds_the_sensor_and_the_right_light() {
        let about = "- entity 1: ipu3-csi2 0 (2 pads)\n- entity 53: ov7251 3-0060 (1 pad, 1 link)\n             type V4L2 subdev\n             device node name /dev/v4l-subdev7\n";
        assert_eq!(sensor(about), Some(("ov7251 3-0060".into(), "/dev/v4l-subdev7".into())));
        assert_eq!(sensor("- entity 1: ov5693 (1 pad)"), None);
        let new = "  exposure 0x00980911 (int) : min=1\n  analogue_gain 0x009e0903 (int) : min=16\n";
        assert_eq!((gain_control(new), gain_control("  gain 0x00980913 (int)"), gain_control("")), (Some("analogue_gain"), Some("gain"), None));
        assert_eq!(next_light(100.0, 800, 200), (800, 200));
        assert_eq!((next_light(20.0, 800, 200), next_light(20.0, 1600, 200), next_light(20.0, 1600, 1023)), ((1280, 200), (1600, 320), (1600, 1023)));
        assert_eq!((next_light(200.0, 800, 200), next_light(200.0, 800, 16), next_light(200.0, 50, 16)), ((800, 125), (500, 16), (50, 16)));
    }
}
