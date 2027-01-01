//! The way of the Player's sound to PipeWire (`engine.rs` fills it), and with that the clock for its films: what can be heard at
//! this moment says which picture has to be seen. PipeWire's library is looked for when it is needed (dlopen). Without it, or
//! without a PipeWire that runs, everything goes on without sound, as fast as it would with it.

use crate::png::from_library;
use std::ffi::{CString, c_char, c_int, c_void};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering::*};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

type Any = *mut c_void;

/// Samples per second and channel. PipeWire works with it as well, unless somebody has changed that.
pub const RATE: u32 = 48_000;
/// How many frames (a left and a right sample) wait at most: about 11 seconds
const ROOM: u64 = 1 << 19;
/// So long it gets quiet or loud again, as it would click otherwise
const FADE: f32 = RATE as f32 / 125.0;

/// What waits to be heard. One thread puts it in, another one takes it out. Frames are counted from the start of the program.
pub struct Ring {
    samples: Vec<AtomicU32>,
    written: AtomicU64,
    read: AtomicU64,
    /// Everything before this frame is not wanted anymore.
    skip_to: AtomicU64,
    plays: AtomicBool,
    /// It has to play, but nothing is there.
    dry: AtomicBool,
    /// The frame that could be heard at `since`, which is a time in nanoseconds. `turn` is odd while they change.
    turn: AtomicU32,
    heard: AtomicI64,
    since: AtomicI64,
    /// How loud it is, as the bits of an f32. Only the thread that takes it out uses it.
    level: AtomicU32,
    /// What was taken out, for the tests of the engine
    #[cfg(test)]
    pub(crate) tap: std::sync::Mutex<Vec<f32>>,
}

impl Ring {
    fn new() -> Self {
        Self {
            samples: (0..ROOM * 2).map(|_| AtomicU32::new(0)).collect(),
            written: AtomicU64::new(0),
            read: AtomicU64::new(0),
            skip_to: AtomicU64::new(0),
            plays: AtomicBool::new(false),
            dry: AtomicBool::new(false),
            turn: AtomicU32::new(0),
            heard: AtomicI64::new(0),
            since: AtomicI64::new(0),
            level: AtomicU32::new(0),
            #[cfg(test)]
            tap: std::sync::Mutex::default(),
        }
    }

    /// The next frame that is taken out
    fn next(&self) -> u64 {
        self.read.load(Acquire).max(self.skip_to.load(Acquire))
    }

    pub fn written(&self) -> u64 {
        self.written.load(Acquire)
    }

    /// How many frames wait
    pub fn waits(&self) -> u64 {
        self.written().saturating_sub(self.next())
    }

    /// Returns how many of these samples had room.
    pub fn put(&self, samples: &[f32]) -> usize {
        let written = self.written();
        let frames = (ROOM - self.waits().min(ROOM)).min(samples.len() as u64 / 2);
        for (at, sample) in samples[..frames as usize * 2].iter().enumerate() {
            self.samples[((written * 2 + at as u64) % (ROOM * 2)) as usize].store(sample.to_bits(), Relaxed);
        }
        self.written.store(written + frames, Release);
        frames as usize * 2
    }

    /// Throws away all that waits.
    pub fn clear(&self) {
        self.skip_to.store(self.written(), Release);
    }

    /// Takes back what was put in from this frame on. Not when it may be heard in a moment.
    pub fn take_back(&self, from: u64) -> bool {
        let possible = from > self.next() + u64::from(RATE) / 4;
        if possible {
            self.written.store(from.min(self.written()), Release);
        }
        possible
    }

    /// Fills `out` at the time `now`. What is put out first is heard `delay` frames later.
    fn take(&self, out: &mut [f32], now: i64, delay: i64) {
        let (next, written) = (self.next(), self.written());
        let plays = self.plays.load(Relaxed);
        let mut level = f32::from_bits(self.level.load(Relaxed));
        if next != self.read.load(Relaxed) {
            level = 0.0;
        }
        let mut at = next;
        for frame in out.chunks_exact_mut(2) {
            level = (level + if plays { 1.0 / FADE } else { -1.0 / FADE }).clamp(0.0, 1.0);
            if level > 0.0 && at < written {
                for (side, sample) in frame.iter_mut().enumerate() {
                    *sample = f32::from_bits(self.samples[((at * 2 + side as u64) % (ROOM * 2)) as usize].load(Relaxed)) * level;
                }
                at += 1;
            } else {
                frame.fill(0.0);
            }
        }
        self.dry.store(plays && at == written, Relaxed);
        self.level.store(level.to_bits(), Relaxed);
        #[cfg(test)]
        self.tap.lock().unwrap().extend_from_slice(&out[..(at - next) as usize * 2]);
        // While nothing is taken out, the clock stands still.
        let moves = at > next && plays;
        self.turn.fetch_add(1, AcqRel);
        self.heard.store(if moves { next as i64 - delay } else { at as i64 }, Relaxed);
        self.since.store(if moves { now } else { 0 }, Relaxed);
        self.turn.fetch_add(1, Release);
        self.read.store(at, Release);
    }

    /// The frame that can be heard at this time
    fn heard(&self, now: i64) -> u64 {
        let (heard, since) = loop {
            let turn = self.turn.load(Acquire);
            let both = (self.heard.load(Relaxed), self.since.load(Relaxed));
            std::sync::atomic::fence(Acquire);
            if turn % 2 == 0 && turn == self.turn.load(Relaxed) {
                break both;
            }
            std::hint::spin_loop();
        };
        // Never more than a second, should the sound have stopped
        let passed = if since == 0 { 0 } else { (now - since).clamp(0, 1_000_000_000) * i64::from(RATE) / 1_000_000_000 };
        ((heard + passed).max(0) as u64).clamp(self.skip_to.load(Acquire).min(self.next()), self.next())
    }
}

// ---- PipeWire

macro_rules! library {
    ($($name:ident: fn($($kind:ty),*) $(-> $answer:ty)?;)*) => {
        struct Library { $($name: unsafe extern "C" fn($($kind),*) $(-> $answer)?,)* }

        impl Library {
            fn open() -> Option<Self> {
                Some(Self {
                    $($name: {
                        let found = from_library(c"libpipewire-0.3.so.0", &CString::new(stringify!($name)).ok()?)?;
                        // SAFETY: the types are those of PipeWire's headers.
                        unsafe { std::mem::transmute::<Any, unsafe extern "C" fn($($kind),*) $(-> $answer)?>(found) }
                    },)*
                })
            }
        }
    };
}

library! {
    pw_init: fn(Any, Any);
    pw_thread_loop_new: fn(*const c_char, Any) -> Any;
    pw_thread_loop_get_loop: fn(Any) -> Any;
    pw_thread_loop_start: fn(Any) -> c_int;
    pw_thread_loop_stop: fn(Any);
    pw_thread_loop_lock: fn(Any);
    pw_thread_loop_unlock: fn(Any);
    pw_thread_loop_destroy: fn(Any);
    pw_properties_new_string: fn(*const c_char) -> Any;
    pw_stream_new_simple: fn(Any, *const c_char, Any, *const Events, Any) -> Any;
    pw_stream_connect: fn(Any, c_int, u32, c_int, *const Any, u32) -> c_int;
    pw_stream_destroy: fn(Any);
    pw_stream_set_active: fn(Any, bool) -> c_int;
    pw_stream_dequeue_buffer: fn(Any) -> *mut Buffer;
    pw_stream_queue_buffer: fn(Any, *mut Buffer) -> c_int;
    pw_stream_get_time_n: fn(Any, *mut Time, usize) -> c_int;
}

/// pw_stream_events
#[repr(C)]
struct Events {
    version: u32,
    destroy: Any,
    state_changed: Option<unsafe extern "C" fn(Any, c_int, c_int, *const c_char)>,
    others: [Any; 5],
    process: Option<unsafe extern "C" fn(Any)>,
    more: [Any; 3],
}

/// pw_buffer
#[repr(C)]
struct Buffer {
    buffer: *mut SpaBuffer,
    user: Any,
    size: u64,
    requested: u64,
    time: u64,
}

#[repr(C)]
struct SpaBuffer {
    metas: u32,
    count: u32,
    meta: Any,
    data: *mut Data,
}

/// spa_data
#[repr(C)]
struct Data {
    kind: u32,
    flags: u32,
    fd: i64,
    offset: u32,
    size: u32,
    data: *mut f32,
    chunk: *mut Chunk,
}

/// spa_chunk
#[repr(C)]
struct Chunk {
    offset: u32,
    size: u32,
    stride: i32,
    flags: i32,
}

/// pw_time
#[repr(C)]
#[derive(Default)]
struct Time {
    now: i64,
    rate: [u32; 2],
    ticks: u64,
    delay: i64,
    queued: u64,
    buffered: u64,
    buffers: [u32; 2],
    size: u64,
}

/// A spa_pod: 32-bit floats, 48000 a second, left and right (spa_format_audio_raw_build)
static FORMAT: [u32; 42] = [
    0xa0, 0xf, 0x40003, 3, 1, 0, 4, 3, 1, 0, 2, 0, 4, 3, 1, 0, 0x10001, 0, 4, 3, 0x11b, 0, 0x10003, 0, 4, 4, RATE, 0, 0x10004, 0, 4, 4, 2, 0, 0x10005, 0,
    0x10, 0xd, 4, 3, 3, 4,
];

struct Stream {
    library: &'static Library,
    main: Any,
    stream: Any,
    called: *mut Called,
}

/// What PipeWire's threads get
struct Called {
    ring: Arc<Ring>,
    library: &'static Library,
    stream: AtomicI64,
    lost: AtomicBool,
}

extern "C" fn changed(called: Any, _before: c_int, now: c_int, _error: *const c_char) {
    // SAFETY: `Stream` frees it after the stream. -1 is an error, 0 is without a connection.
    if now <= 0 {
        unsafe { &*called.cast::<Called>() }.lost.store(true, Relaxed);
    }
}

extern "C" fn process(called: Any) {
    // SAFETY: as above, and a buffer belongs to us until it is queued.
    unsafe {
        let called = &*called.cast::<Called>();
        let stream = called.stream.load(Acquire) as Any;
        if stream.is_null() {
            return;
        }
        let buffer = (called.library.pw_stream_dequeue_buffer)(stream);
        let Some(one) = buffer.as_mut() else { return };
        let Some(data) = (*one.buffer).data.as_mut().filter(|data| !data.data.is_null()) else {
            (called.library.pw_stream_queue_buffer)(stream, buffer);
            return;
        };
        let room = u64::from(data.size) / 8;
        let frames = if one.requested > 0 { room.min(one.requested) } else { room };
        let mut time = Time::default();
        (called.library.pw_stream_get_time_n)(stream, &mut time, size_of::<Time>());
        let [above, below] = time.rate.map(i64::from);
        let on_the_way = if below > 0 { time.delay * above * i64::from(RATE) / below } else { 0 };
        let delay = on_the_way + (time.queued + time.buffered) as i64;
        called.ring.take(std::slice::from_raw_parts_mut(data.data, frames as usize * 2), if time.now > 0 { time.now } else { now() }, delay);
        *data.chunk = Chunk { offset: 0, size: frames as u32 * 8, stride: 8, flags: 0 };
        one.size = frames;
        (called.library.pw_stream_queue_buffer)(stream, buffer);
    }
}

/// CLOCK_MONOTONIC in nanoseconds, as PipeWire has it
fn now() -> i64 {
    unsafe extern "C" {
        fn clock_gettime(clock: c_int, time: *mut [i64; 2]) -> c_int;
    }
    let mut time = [0; 2];
    unsafe { clock_gettime(1, &mut time) };
    time[0] * 1_000_000_000 + time[1]
}

impl Stream {
    fn open(ring: &Arc<Ring>) -> Option<Self> {
        static LIBRARY: OnceLock<Option<Library>> = OnceLock::new();
        static EVENTS: Shared = Shared(Events {
            version: 2,
            destroy: null_mut(),
            state_changed: Some(changed),
            others: [null_mut(); 5],
            process: Some(process),
            more: [null_mut(); 3],
        });
        struct Shared(Events);
        // SAFETY: nobody writes to it.
        unsafe impl Sync for Shared {}

        let library = LIBRARY.get_or_init(Library::open).as_ref()?;
        // SAFETY: every pointer is checked, and the loop is locked wherever its thread could be in the way.
        unsafe {
            (library.pw_init)(null_mut(), null_mut());
            let main = (library.pw_thread_loop_new)(c"player-sound".as_ptr(), null_mut());
            if main.is_null() {
                return None;
            }
            let called = Box::into_raw(Box::new(Called { ring: ring.clone(), library, stream: AtomicI64::new(0), lost: AtomicBool::new(false) }));
            let about = c"media.type=Audio media.category=Playback media.role=Music application.name=Player application.id=com.ashlar.Player application.icon-name=com.ashlar.Player node.name=ashlar-player node.latency=2048/48000";
            let stream = (library.pw_stream_new_simple)(
                (library.pw_thread_loop_get_loop)(main),
                c"Player".as_ptr(),
                (library.pw_properties_new_string)(about.as_ptr()),
                &EVENTS.0,
                called.cast(),
            );
            let this = Self { library, main, stream, called };
            if stream.is_null() {
                return None;
            }
            (*called).stream.store(stream as i64, Release);
            let format = FORMAT.as_ptr().cast_mut().cast::<c_void>();
            // Out, to whatever device is chosen: AUTOCONNECT, MAP_BUFFERS and RT_PROCESS
            let connected = (library.pw_stream_connect)(stream, 1, u32::MAX, 21, &format, 1) >= 0 && (library.pw_thread_loop_start)(main) >= 0;
            connected.then_some(this)
        }
    }

    fn is_lost(&self) -> bool {
        unsafe { &*self.called }.lost.load(Relaxed)
    }

    fn set_active(&self, active: bool) {
        unsafe {
            (self.library.pw_thread_loop_lock)(self.main);
            (self.library.pw_stream_set_active)(self.stream, active);
            (self.library.pw_thread_loop_unlock)(self.main);
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        unsafe {
            (self.library.pw_thread_loop_stop)(self.main);
            if !self.stream.is_null() {
                (self.library.pw_stream_destroy)(self.stream);
            }
            (self.library.pw_thread_loop_destroy)(self.main);
            drop(Box::from_raw(self.called));
        }
    }
}

// ---- What the engine uses

enum Way {
    PipeWire(Stream),
    /// Nobody hears it. The thread ends when this is set.
    Nowhere(Arc<AtomicBool>),
}

pub struct Out {
    pub ring: Arc<Ring>,
    way: Option<Way>,
    /// Since when it does not play
    rests: Option<Instant>,
    sleeps: bool,
    tried: Option<Instant>,
}
// SAFETY: PipeWire's loop is locked wherever it matters, and only one thread has this.
unsafe impl Send for Out {}

impl Default for Out {
    fn default() -> Self {
        Self { ring: Arc::new(Ring::new()), way: None, rests: Some(Instant::now()), sleeps: false, tried: None }
    }
}

impl Out {
    /// Looks after the connection. Call it now and then, and before something is played.
    pub fn care(&mut self) {
        let silent = std::env::var("ASHLAR_PLAYER_SOUND").is_ok_and(|sound| sound == "null");
        if matches!(&self.way, Some(Way::PipeWire(stream)) if stream.is_lost()) {
            self.way = None;
        }
        // Where there is no PipeWire, it is looked for again now and then.
        let missing = match self.way {
            None => true,
            Some(Way::Nowhere(_)) => !silent && self.tried.is_none_or(|tried| tried.elapsed() > Duration::from_secs(10)),
            Some(Way::PipeWire(_)) => false,
        };
        if missing {
            self.tried = Some(Instant::now());
            let found = if silent { None } else { Stream::open(&self.ring).map(Way::PipeWire) };
            if found.is_some() || self.way.is_none() {
                self.end();
                self.way = Some(found.unwrap_or_else(|| self.nowhere()));
            }
            self.sleeps = false;
        }
        // A device that plays silence cannot sleep, which costs power.
        if !self.sleeps && self.rests.is_some_and(|since| since.elapsed() > Duration::from_secs(1)) {
            self.sleeps = true;
            self.set_active(false);
        }
    }

    fn nowhere(&self) -> Way {
        let (over, ring) = (Arc::new(AtomicBool::new(false)), self.ring.clone());
        let is_over = over.clone();
        std::thread::spawn(move || {
            let (mut out, mut last) = (Vec::new(), now());
            while !is_over.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(10));
                let now = now();
                let frames = (now - last) * i64::from(RATE) / 1_000_000_000;
                last += frames * 1_000_000_000 / i64::from(RATE);
                out.resize((frames.clamp(0, 48_000) * 2) as usize, 0.0);
                ring.take(&mut out, now, 0);
            }
        });
        Way::Nowhere(over)
    }

    fn set_active(&self, active: bool) {
        if let Some(Way::PipeWire(stream)) = &self.way {
            stream.set_active(active);
        }
    }

    pub fn play(&mut self, plays: bool) {
        self.ring.plays.store(plays, Relaxed);
        if !plays {
            self.rests.get_or_insert_with(Instant::now);
        } else if self.rests.take().is_some() && std::mem::take(&mut self.sleeps) {
            self.set_active(true);
        }
    }

    /// Whether nobody has to come back soon to put it to sleep
    pub fn is_asleep(&self) -> bool {
        self.sleeps
    }

    /// Ends the connection.
    pub fn end(&mut self) {
        if let Some(Way::Nowhere(over)) = self.way.take() {
            over.store(true, Relaxed);
        }
    }
}

impl Drop for Out {
    fn drop(&mut self) {
        self.end();
    }
}

impl Ring {
    /// The frame that is heard right now
    pub fn now(&self) -> u64 {
        self.heard(now())
    }

    pub fn is_dry(&self) -> bool {
        self.dry.load(Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(from: u64, count: u64) -> Vec<f32> {
        (from..from + count).flat_map(|at| [at as f32, -(at as f32)]).collect()
    }

    #[test]
    fn what_goes_in_comes_out_in_its_order() {
        let ring = Ring::new();
        ring.plays.store(true, Relaxed);
        ring.level.store(1f32.to_bits(), Relaxed);
        let (mut put, mut got) = (0, 0);
        let mut out = vec![0.0; 2 * 1000];
        // Several times around
        for _ in 0..1200 {
            put += ring.put(&samples(put, 1000)) as u64 / 2;
            ring.take(&mut out, 1, 0);
            assert_eq!(out, samples(got, 1000));
            got += 1000;
        }
        ring.take(&mut out, 1, 0);
        assert!(ring.is_dry() && out.iter().all(|sample| *sample == 0.0));
    }

    #[test]
    fn nothing_is_lost_when_it_is_full() {
        let ring = Ring::new();
        assert_eq!(ring.put(&vec![0.5; (ROOM * 2 + 500) as usize]), (ROOM * 2) as usize);
        assert_eq!((ring.put(&[1.0; 2]), ring.waits()), (0, ROOM));
        ring.clear();
        assert_eq!((ring.waits(), ring.put(&[1.0; 2])), (0, 2));
    }

    #[test]
    fn the_clock_knows_the_delay_and_stands_still_in_a_pause() {
        let ring = Ring::new();
        ring.plays.store(true, Relaxed);
        ring.put(&vec![0.5; 48_000 * 2]);
        let mut out = vec![0.0; 2 * 4800];
        ring.take(&mut out, 5_000_000_000, 480);
        assert_eq!(ring.heard(5_000_000_000), 0, "it is still on the way");
        assert_eq!(ring.heard(5_050_000_000), 2400 - 480);
        assert_eq!(ring.heard(9_000_000_000), 4800, "never more than what was taken");
        ring.plays.store(false, Relaxed);
        ring.take(&mut out, 5_100_000_000, 480);
        let stands = ring.heard(5_200_000_000);
        assert_eq!((stands, ring.heard(8_000_000_000)), (4800 + FADE as u64 - 1, stands));
        ring.clear();
        assert_eq!(ring.heard(8_000_000_000), 48_000);
    }

    #[test]
    fn a_song_that_waits_can_be_taken_back() {
        let ring = Ring::new();
        ring.put(&vec![0.5; 48_000 * 2]);
        assert!(!ring.take_back(6_000));
        assert!(ring.take_back(40_000));
        assert_eq!(ring.waits(), 40_000);
    }
}
