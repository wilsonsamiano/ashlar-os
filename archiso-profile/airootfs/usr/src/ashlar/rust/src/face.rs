//! Finds a face in a picture of the infrared camera, and tells whose it is.
//!
//! YuNet finds the face, its eyes, nose and mouth. SFace makes 128 numbers of it, which point in nearly the same
//! direction for pictures of the same person.

use crate::device::Device;
use crate::neural::{Network, Result, Tensor};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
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
    /// The part of it that is all white
    fn white(&self) -> f32 {
        self.points.iter().filter(|point| **point > 245).count() as f32 / self.points.len().max(1) as f32
    }

    pub fn turned(&self, quarters: usize) -> Gray {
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

fn middle(places: &[[f32; 2]; 5]) -> [f32; 2] {
    [0, 1].map(|side| places.iter().map(|place| place[side]).sum::<f32>() / 5.0)
}

/// How bright a face is: the skin between the eyes and the mouth, not what is behind it
fn brightness(picture: &Gray, [x, y]: [f32; 2], width: f32) -> f32 {
    let around = |at: f32, end: usize| ((at - width * 0.35).max(0.0) as usize).min(end)..((at + width * 0.35).max(0.0) as usize).min(end);
    let columns = around(x, picture.width);
    let (mut sum, mut count) = (0.0, 0.0);
    for row in around(y, picture.height) {
        for point in &picture.points[row * picture.width..][columns.clone()] {
            sum += f32::from(*point);
            count += 1.0;
        }
    }
    if count > 0.0 { sum / count } else { 0.0 }
}

/// The face, cut out so that its eyes, nose and mouth are where SFace expects them
fn cut_out(picture: &Gray, places: &[[f32; 2]; 5]) -> Gray {
    // The turn, size and shift that bring the places closest to where they belong (least squares)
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

/// A face in a picture
pub struct Seen {
    /// Its middle and width, in parts of the picture's width, after the picture was turned this many quarters
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub turn: usize,
    /// How bright it is, 0 to 255
    pub light: f32,
    /// None when it is too far away
    pub numbers: Option<Vec<f32>>,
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

    /// The face in the picture, or None when no clear one is there
    pub fn read(&mut self, picture: &Gray) -> Result<Option<Seen>> {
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
        self.turn = turn;
        let [x, y] = middle(&face.places);
        let wide = turned.width as f32;
        let mut seen = Seen { x: x / wide, y: y / wide, width: face.width / wide, turn, light: brightness(&turned, [x, y], face.width), numbers: None };
        if face.width >= NARROWEST {
            let numbers = self.reader.run(cut_out(&turned, &face.places).tensor())?;
            let numbers = numbers.into_values().next().map(|tensor| tensor.data).unwrap_or_default();
            if numbers.len() != NUMBERS {
                return Err("the network for comparing faces is a different one".into());
            }
            seen.numbers = Some(numbers);
        }
        Ok(Some(seen))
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
/// Built-in USB cameras that were tried, with maker and product. They set the exposure themselves, and light up every
/// other picture: 04f2:b58e is in the HP EliteBook x360 1030 G2.
const USB: [(&str, &str); 1] = [("04f2", "b58e")];
const VIDEOS: &str = "/sys/class/video4linux";
const LIGHT: &str = "/sys/class/leds/tps68470::ir_illuminator/brightness";
/// Of 7. Enough at arm's length, and it stays cool.
const BRIGHT: u8 = 3;

/// The infrared light of the Surface, on until this is dropped. That of a USB camera comes on by itself: None
pub struct Light(Option<Instant>);

impl Light {
    pub fn on() -> Light {
        let is_ours = Path::new(LIGHT).exists();
        if is_ours {
            Self::set(BRIGHT);
        }
        Light(is_ours.then(Instant::now))
    }

    /// Lights it again when it is time, and says so: its chip turns it off by itself, after a second or two when the
    /// camera slept in between. Do not put a new `Light` in the place of the old one for it: dropping the old one turned
    /// the new one off.
    pub fn keep(&mut self) -> bool {
        let is_due = self.0.is_some_and(|since| since.elapsed() > Duration::from_millis(1500));
        if is_due {
            Self::set(BRIGHT);
            self.0 = Some(Instant::now());
        }
        is_due
    }

    fn set(level: u8) {
        if let Err(error) = fs::write(LIGHT, level.to_string()) {
            log(&format!("infrared light: {error}"));
        }
    }
}

impl Drop for Light {
    fn drop(&mut self) {
        if self.0.is_some() {
            Self::set(0);
        }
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

/// How the bytes of a picture are laid out
#[derive(Clone, Copy, PartialEq)]
enum Layout {
    Surface,
    /// Brightness and color by turns, the brightness from 16 to 235
    Usb,
}

impl Layout {
    /// Bytes in a line
    fn line(self) -> usize {
        match self {
            Layout::Surface => LINE,
            Layout::Usb => WIDTH * 2,
        }
    }

    /// Every point of every line, or only every second one of both
    fn read(self, bytes: &[u8], step: usize) -> Gray {
        let mut points = Vec::with_capacity(WIDTH * HEIGHT / step / step);
        for line in bytes.chunks_exact(self.line()).step_by(step) {
            match self {
                Layout::Surface => points.extend(unpack(line).take(WIDTH).step_by(step)),
                Layout::Usb => points.extend(line.iter().step_by(2 * step).map(|point| (u32::from(point.saturating_sub(16)) * 255 / 219).min(255) as u8)),
            }
        }
        Gray { width: WIDTH / step, height: HEIGHT / step, points }
    }

    /// About how bright it is on the whole, only for comparing pictures with each other
    fn sum(self, bytes: &[u8]) -> u64 {
        bytes.iter().step_by(16).map(|point| u64::from(*point)).sum()
    }
}

/// The USB camera for faces in this folder of the system, such as "video2". Only one that is wired to the board: anybody
/// could plug in a device that says it is this camera, and sends pictures of the right face. "removable" is not enough
/// for that, as it says "fixed" for what is inside of a dock, too.
fn usb_camera(videos: &Path) -> Option<String> {
    let mut names: Vec<_> = fs::read_dir(videos).ok()?.flatten().map(|entry| entry.file_name()).collect();
    names.sort();
    names.into_iter().find_map(|name| {
        let video = videos.join(&name);
        let read = |path: &Path| fs::read_to_string(path).unwrap_or_default().trim().to_string();
        // Its second one has no pictures, only notes about them.
        let device = fs::canonicalize(video.join("device")).ok()?;
        let usb = device.parent()?;
        let is_known = USB.contains(&(&read(&usb.join("idVendor")), &read(&usb.join("idProduct"))));
        let is_ours = is_known && read(&video.join("index")) == "0" && read(&usb.join("port/connect_type")) == "hardwired";
        is_ours.then(|| name.to_str().map(String::from)).flatten()
    })
}

/// Whether this device has an infrared camera that faces can be seen with
pub fn has_camera() -> bool {
    Device::this().is_surface() || usb_camera(Path::new(VIDEOS)).is_some()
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
    layout: Layout,
    /// This and the next two are empty for a USB camera.
    media: String,
    name: String,
    sensor: String,
    video: String,
    gain_control: Option<&'static str>,
    lighting: Lighting,
}

impl Camera {
    pub fn open() -> Result<Camera> {
        if let Some(name) = usb_camera(Path::new(VIDEOS)) {
            let video = format!("/dev/{name}");
            let format = format!("--set-fmt-video=width={WIDTH},height={HEIGHT},pixelformat=YUYV");
            ask(&["/usr/bin/v4l2-ctl", "-d", &video, &format])?;
            let (media, name, sensor) = Default::default();
            return Ok(Camera { layout: Layout::Usb, media, name, sensor, video, gain_control: None, lighting: Lighting::default() });
        }
        let found = (0..8).map(|number| format!("/dev/media{number}")).filter(|media| Path::new(media).exists()).find_map(|media| {
            let about = ask(&["/usr/bin/media-ctl", "-d", &media, "-p"]).ok()?;
            let (name, device) = sensor(&String::from_utf8_lossy(&about))?;
            Some((media, name, device))
        });
        let (media, name, sensor) = found.ok_or("there is no infrared camera that works with it")?;
        // From here on, dropping it disconnects the sensor again.
        let mut camera = Camera { layout: Layout::Surface, media, name, sensor, video: String::new(), gain_control: None, lighting: Lighting::default() };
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
        let (exposure, gain) = self.lighting.values();
        let gain = self.gain_control.map(|name| format!(",{name}={gain}")).unwrap_or_default();
        let values = format!("exposure={exposure}{gain}");
        ask(&["/usr/bin/v4l2-ctl", "-d", &self.sensor, "-c", &values]).map(drop)
    }

    /// Pictures, one after the other, until it is dropped. The camera must not stop in between: it then goes to sleep, and
    /// the light goes out with it.
    pub fn start(&self) -> Result<Stream> {
        let words = ["-d", &self.video, "--stream-mmap", "--stream-to=-"];
        let started = Command::new("/usr/bin/v4l2-ctl").args(words).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
        let mut program = started.map_err(|error| format!("v4l2-ctl: {error}"))?;
        let mut from = program.stdout.take().ok_or("v4l2-ctl says nothing")?;
        let newest = Arc::new((Mutex::new(Newest::default()), Condvar::new()));
        let shared = newest.clone();
        let layout = self.layout;
        std::thread::spawn(move || {
            let mut bytes = vec![0; layout.line() * HEIGHT];
            let mut before = None;
            loop {
                let is_there = from.read_exact(&mut bytes).is_ok();
                // Only those with the light on: the brighter one of two
                if is_there && layout == Layout::Usb {
                    let sum = layout.sum(&bytes);
                    if before.replace(sum).is_none_or(|before| sum < before) {
                        continue;
                    }
                }
                let Ok(mut newest) = shared.0.lock() else { return };
                newest.number += 1;
                newest.ended = !is_there;
                newest.bytes.clone_from(&bytes);
                shared.1.notify_all();
                if !is_there {
                    return;
                }
            }
        });
        Ok(Stream { program, layout, newest, after: 0 })
    }

    /// Makes the next pictures brighter or darker, for a face this bright or when none was found in this one. Whether it did
    pub fn adjust(&mut self, face: Option<f32>, picture: &Gray) -> Result<bool> {
        if self.layout == Layout::Usb {
            return Ok(false);
        }
        let before = self.lighting.values();
        self.lighting.next(face, picture.white());
        let changed = self.lighting.values() != before;
        if changed {
            self.apply()?;
        }
        Ok(changed)
    }
}

#[derive(Default)]
struct Newest {
    number: usize,
    bytes: Vec<u8>,
    ended: bool,
}

/// What the camera sees, as it runs
pub struct Stream {
    program: Child,
    layout: Layout,
    newest: Arc<(Mutex<Newest>, Condvar)>,
    /// Pictures up to this one are old.
    after: usize,
}

/// For showing the pictures elsewhere at the same time
#[derive(Clone)]
pub struct Newer(Layout, Arc<(Mutex<Newest>, Condvar)>);

impl Newer {
    /// The newest picture, half as wide and high
    pub fn small(&self) -> Option<Gray> {
        let bytes = self.1.0.lock().ok()?.bytes.clone();
        (!bytes.is_empty()).then(|| self.0.read(&bytes, 2))
    }
}

impl Stream {
    pub fn newer(&self) -> Newer {
        Newer(self.layout, self.newest.clone())
    }

    /// The light or the camera's settings changed: that takes a few pictures to be seen.
    pub fn skip(&mut self) {
        let number = self.newest.0.lock().map(|newest| newest.number).unwrap_or_default();
        self.after = self.after.max(number + 3);
    }

    pub fn next(&mut self) -> Result<Gray> {
        let none = "the infrared camera sends no pictures";
        let newest = self.newest.0.lock().map_err(|_| none)?;
        let waits = |newest: &mut Newest| newest.number <= self.after && !newest.ended;
        let (newest, _) = self.newest.1.wait_timeout_while(newest, Duration::from_secs(4), waits).map_err(|_| none)?;
        if newest.ended || newest.number <= self.after {
            return Err(none.into());
        }
        self.after = newest.number;
        Ok(self.layout.read(&newest.bytes, 1))
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.program.kill();
        let _ = self.program.wait();
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        if self.layout == Layout::Surface {
            let _ = self.media(&["-l", &format!("\"{}\":0 -> \"{RECEIVER}\":0[0]", self.name)]);
        }
    }
}

/// How the camera is set, in steps of 1.6 from what suits a face at arm's length in the infrared light. Only the face
/// counts: in a dark room, a picture that is bright enough on the whole has a face that is all white, and none is found.
#[derive(Default)]
struct Lighting {
    step: i32,
    /// Where a face was seen last, and how many pictures had none since
    good: i32,
    without: usize,
}

impl Lighting {
    /// Without a face, these are tried one after the other.
    const TRIES: [i32; 9] = [-1, 1, -2, 2, -3, 3, -4, 4, 0];

    fn next(&mut self, face: Option<f32>, white: f32) {
        let Some(light) = face else {
            self.without += 1;
            // A face close to the light is all white. Not again and again: it may be a lamp behind a dark face.
            if white > 0.06 && self.without <= 3 {
                self.step = (self.step - 2).max(-6);
                self.good = self.step;
                return;
            }
            // Somebody may just have moved.
            if self.without >= 2 {
                self.step = (self.good + Self::TRIES[(self.without - 2) % Self::TRIES.len()]).clamp(-6, 5);
            }
            return;
        };
        self.without = 0;
        self.step = match light {
            ..90.0 => (self.step + 1).min(5),
            245.0.. => (self.step - 2).max(-6),
            215.0.. => (self.step - 1).max(-6),
            _ => self.step,
        };
        self.good = self.step;
    }

    /// Exposure and gain
    fn values(&self) -> (u32, u32) {
        let all = 800.0 * 1.6f32.powi(self.step);
        let exposure = all.clamp(50.0, 1600.0);
        (exposure as u32, (200.0 * all / exposure).round().clamp(16.0, 1023.0) as u32)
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
    fn the_light_follows_the_face() {
        let mut lighting = Lighting::default();
        assert_eq!(lighting.values(), (800, 200));
        // In a dark room, a face that is right stays as it is.
        lighting.next(Some(189.0), 0.0);
        assert_eq!(lighting.values(), (800, 200));
        lighting.next(Some(230.0), 0.2);
        assert_eq!(lighting.values(), (500, 200));
        lighting.next(Some(60.0), 0.0);
        lighting.next(Some(60.0), 0.0);
        assert_eq!(lighting.values(), (1280, 200));
        // Without one it looks around where the last one was, and comes back.
        let tried: Vec<_> = (0..12).map(|_| { lighting.next(None, 0.0); lighting.step }).collect();
        assert_eq!(tried, [1, 0, 2, -1, 3, -2, 4, -3, 5, 1, 0, 2]);
        let mut lighting = Lighting::default();
        let tried: Vec<_> = (0..5).map(|_| { lighting.next(None, 0.3); lighting.step }).collect();
        assert_eq!(tried, [-2, -4, -6, -6, -4]);
        for step in -6..=5 {
            let (exposure, gain) = Lighting { step, ..Lighting::default() }.values();
            assert!((40..=1600).contains(&exposure) && (16..=1023).contains(&gain));
        }
    }

    #[test]
    fn only_the_face_counts_for_its_light() {
        let mut picture = Gray { width: 100, height: 80, points: vec![0; 8000] };
        (30..50).for_each(|y| picture.points[y * 100 + 40..][..20].fill(200));
        assert_eq!(brightness(&picture, [50.0, 40.0], 20.0), 200.0);
        assert_eq!(brightness(&picture, [-90.0, 40.0], 20.0), 0.0);
        assert!(brightness(&picture, [99.0, 79.0], 60.0) < 200.0);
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
    fn pictures_of_both_cameras_are_read() {
        let mut bytes = vec![128; WIDTH * 2 * HEIGHT];
        bytes.iter_mut().step_by(2).enumerate().for_each(|(at, point)| *point = [16, 235, 125, 0][at % 4]);
        let picture = Layout::Usb.read(&bytes, 1);
        assert_eq!((picture.width, picture.height, picture.points.len()), (WIDTH, HEIGHT, WIDTH * HEIGHT));
        assert_eq!(picture.points[..5], [0, 255, 126, 0, 0]);
        let small = Layout::Usb.read(&bytes, 2);
        assert_eq!((small.width, small.points.len(), &small.points[..3]), (WIDTH / 2, WIDTH * HEIGHT / 4, &[0, 126, 0][..]));
        let picture = Layout::Surface.read(&vec![255; LINE * HEIGHT], 2);
        assert_eq!(picture, Gray { width: WIDTH / 2, height: HEIGHT / 2, points: vec![255; WIDTH * HEIGHT / 4] });
    }

    #[test]
    fn only_the_built_in_camera_counts() {
        let folder = std::env::temp_dir().join(format!("ashlar-cameras-{}", std::process::id()));
        let videos = folder.join("class");
        let camera = |video: &str, index: &str, port: &str, product: &str, wired: &str| {
            let (usb, video) = (folder.join(port), videos.join(video));
            fs::create_dir_all(usb.join("interface")).unwrap();
            fs::create_dir_all(usb.join("port")).unwrap();
            fs::create_dir_all(&video).unwrap();
            for (file, text) in [("idVendor", "04f2"), ("idProduct", product), ("removable", "fixed"), ("port/connect_type", wired)] {
                fs::write(usb.join(file), format!("{text}\n")).unwrap();
            }
            fs::write(video.join("index"), format!("{index}\n")).unwrap();
            std::os::unix::fs::symlink(usb.join("interface"), video.join("device")).unwrap();
        };
        assert_eq!(usb_camera(&videos), None);
        camera("video0", "0", "1-7", "b58f", "hardwired");
        camera("video1", "0", "3-1.3", "b58e", "unknown");
        camera("video2", "0", "3-2", "b58e", "hotplug");
        assert_eq!(usb_camera(&videos), None);
        camera("video3", "1", "1-8", "b58e", "hardwired");
        assert_eq!(usb_camera(&videos), None);
        fs::remove_dir_all(videos.join("video3")).unwrap();
        camera("video4", "0", "1-9", "b58e", "hardwired");
        assert_eq!(usb_camera(&videos).as_deref(), Some("video4"));
        fs::remove_dir_all(folder).unwrap();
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
}
