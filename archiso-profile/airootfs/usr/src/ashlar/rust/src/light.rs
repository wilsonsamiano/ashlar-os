//! The light sensor, which tells how bright it is around the device. Laptops often have none.

use std::fs;
use std::path::{Path, PathBuf};

pub fn read_number(path: &Path) -> Option<f64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

pub fn entries(dir: &str) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path())
}

pub struct Sensor {
    file: PathBuf,
    /// What its number is multiplied with to get lux
    scale: f64,
}

impl Sensor {
    pub fn find() -> Option<Sensor> {
        entries("/sys/bus/iio/devices").find_map(|device| {
            let file = device.join("in_illuminance_input");
            if read_number(&file).is_some() {
                return Some(Sensor { file, scale: 1.0 });
            }
            let file = device.join("in_illuminance_raw");
            read_number(&file)?;
            let scale = read_number(&device.join("in_illuminance_scale")).filter(|scale| *scale > 0.0);
            Some(Sensor { file, scale: scale.unwrap_or(1.0) })
        })
    }

    pub fn lux(&self) -> Option<f64> {
        Some(read_number(&self.file)? * self.scale)
    }
}
