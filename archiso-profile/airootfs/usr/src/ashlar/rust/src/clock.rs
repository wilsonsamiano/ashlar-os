//! The local time

use std::ffi::{CString, c_char, c_int, c_long};

#[repr(C)]
#[derive(Clone, Copy)]
struct Time {
    second: c_int,
    minute: c_int,
    hour: c_int,
    day: c_int,
    month: c_int,
    year: c_int,
    rest: [c_int; 3],
    offset: c_long,
    zone: *const c_char,
}

unsafe extern "C" {
    fn time(result: *mut i64) -> i64;
    fn tzset();
    fn localtime_r(seconds: *const i64, result: *mut Time) -> *mut Time;
    fn strftime(text: *mut c_char, size: usize, format: *const c_char, time: *const Time) -> usize;
}

fn now() -> Time {
    // SAFETY: a null pointer is allowed there.
    at(unsafe { time(std::ptr::null_mut()) })
}

fn at(seconds: i64) -> Time {
    // SAFETY: all fields may be zero, and localtime_r gets two valid pointers.
    unsafe {
        let mut result = std::mem::zeroed();
        tzset(); // The time zone may have been changed since the last time.
        localtime_r(&seconds, &mut result);
        result
    }
}

/// The time as `date` would write it, for example "%-I:%M %p"
pub fn text(format: &str) -> String {
    write(now(), format)
}

/// The same for another time, in seconds since 1970
pub fn text_at(seconds: i64, format: &str) -> String {
    write(at(seconds), format)
}

fn write(time: Time, format: &str) -> String {
    let format = CString::new(format).unwrap_or_default();
    let mut text = [0u8; 200];
    // SAFETY: strftime writes no more than the size it is given, and says how much that was.
    let size = unsafe { strftime(text.as_mut_ptr().cast(), text.len(), format.as_ptr(), &time) };
    String::from_utf8_lossy(&text[..size]).into_owned()
}

/// Now, in seconds since 1970
pub fn seconds() -> i64 {
    // SAFETY: a null pointer is allowed there.
    unsafe { time(std::ptr::null_mut()) }
}

/// The number of the local day at this time: the next day has the next number
pub fn day_of(seconds: i64) -> i64 {
    (seconds + at(seconds).offset).div_euclid(86_400)
}

/// Year, month and day
pub fn today() -> (i32, i32, i32) {
    let time = now();
    (time.year + 1900, time.month + 1, time.day)
}

/// How many seconds of the day are over
pub fn second_of_day() -> i64 {
    let time = now();
    i64::from(time.hour) * 3600 + i64::from(time.minute) * 60 + i64::from(time.second)
}

#[cfg(test)]
mod tests {
    #[test]
    fn writes_the_time() {
        let date = std::process::Command::new("date").arg("+%Y-%-m-%-d").output().unwrap();
        let (year, month, day) = super::today();
        assert_eq!(String::from_utf8_lossy(&date.stdout).trim(), format!("{year}-{month}-{day}"));
        assert_eq!(super::text_at(86_400 * 366, "%Y"), "1971");
        assert_eq!(super::text("%Y-%-m-%-d"), format!("{year}-{month}-{day}"));
    }
}
