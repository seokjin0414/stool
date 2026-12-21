//! Readings shared by the menu bar and the terminal, and their text form.

use std::time::Instant;

use crate::{
    smc::Thermometer,
    sys::{self, Memory},
};

pub const REFRESH_SECS: f64 = 1.0;
const TICKS_PER_DISK_READ: u32 = 30;
const TICKS_PER_TEMP_READ: u32 = 5;
pub const MISSING: &str = "--";
/// Larger jumps come from counter resets when an interface reconnects.
const MAX_BYTES_PER_SEC: f64 = 12.5e9;

/// Values at one refresh. A missing value is shown as "--".
pub struct Reading {
    pub cpu: Option<f64>,
    pub mem: Option<Memory>,
    /// Available and total bytes.
    pub disk: Option<(u64, u64)>,
    pub temp: Option<f64>,
    pub down: Option<f64>,
    pub up: Option<f64>,
}

/// Text of a reading: CPU, memory, disk and temperature, then download and upload.
#[derive(PartialEq, Debug)]
pub struct Texts {
    pub columns: [String; 4],
    pub down: String,
    pub up: String,
}

impl Reading {
    pub fn mem_percent(&self) -> Option<f64> {
        self.mem.and_then(|mem| ratio(mem.used, mem.total))
    }

    pub fn disk_percent(&self) -> Option<f64> {
        self.disk
            .and_then(|(available, total)| ratio(total.saturating_sub(available), total))
    }

    pub fn texts(&self) -> Texts {
        Texts {
            columns: [
                percent(self.cpu),
                percent(self.mem_percent()),
                percent(self.disk_percent()),
                format!("{}°", whole(self.temp)),
            ],
            down: rate(self.down),
            up: rate(self.up),
        }
    }
}

fn whole(value: Option<f64>) -> String {
    value.map_or_else(|| MISSING.to_owned(), |v| (v.round() as i64).to_string())
}

fn percent(value: Option<f64>) -> String {
    format!("{}%", whole(value))
}

/// Formats bytes per second in at most four characters, such as "120K", "1.2M" or "35M".
fn rate(bytes_per_sec: Option<f64>) -> String {
    let Some(bytes) = bytes_per_sec else {
        return MISSING.to_owned();
    };
    let kilo = bytes / 1e3;
    let mega = bytes / 1e6;
    if kilo < 999.5 {
        format!("{}K", kilo.round() as u64)
    } else if mega < 9.95 {
        format!("{mega:.1}M")
    } else if mega < 999.5 {
        format!("{}M", mega.round() as u64)
    } else {
        format!("{:.1}G", bytes / 1e9)
    }
}

fn ratio(part: u64, whole: u64) -> Option<f64> {
    (whole > 0).then(|| part as f64 / whole as f64 * 100.0)
}

fn per_sec(before: u64, after: u64, secs: f64) -> Option<f64> {
    if secs <= 0.0 {
        return None;
    }
    let rate = after.saturating_sub(before) as f64 / secs;
    Some(if rate > MAX_BYTES_PER_SEC { 0.0 } else { rate })
}

struct NetSample {
    interface: String,
    bytes: (u64, u64),
    at: Instant,
}

/// Takes a reading at every refresh.
///
/// CPU and network are rates since the previous reading. Temperature and disk
/// change slowly, so they are read only every few refreshes.
pub struct Sampler {
    cpu_ticks: Option<(u32, u32)>,
    disk: Option<(u64, u64)>,
    thermometer: Option<Thermometer>,
    temp: Option<f64>,
    net: Option<NetSample>,
    tick: u32,
}

impl Sampler {
    /// Opens the temperature sensors and starts with no previous reading.
    pub fn open() -> Self {
        Self {
            cpu_ticks: None,
            disk: None,
            thermometer: Thermometer::open(),
            temp: None,
            net: None,
            tick: 0,
        }
    }

    pub fn next(&mut self) -> Reading {
        let ticks = sys::cpu_ticks();
        let cpu = self
            .cpu_ticks
            .zip(ticks)
            .and_then(|(prev, now)| sys::cpu_percent(prev, now));
        self.cpu_ticks = ticks;
        if self.tick.is_multiple_of(TICKS_PER_DISK_READ) {
            self.disk = sys::disk();
        }
        if self.tick.is_multiple_of(TICKS_PER_TEMP_READ) {
            self.temp = self.thermometer.as_ref().and_then(Thermometer::celsius);
        }
        self.tick = self.tick.wrapping_add(1);
        let (down, up) = self.net_rates();

        Reading {
            cpu,
            mem: sys::memory(),
            disk: self.disk,
            temp: self.temp,
            down,
            up,
        }
    }

    /// Returns the name of the interface that the network rates come from.
    pub fn interface(&self) -> Option<&str> {
        self.net.as_ref().map(|net| net.interface.as_str())
    }

    /// Returns download and upload speed since the last call, in bytes per second.
    fn net_rates(&mut self) -> (Option<f64>, Option<f64>) {
        let sample = sys::primary_interface().and_then(|interface| {
            let bytes = sys::net_bytes(&interface)?;
            Some(NetSample {
                interface,
                bytes,
                at: Instant::now(),
            })
        });
        let rates = match (&self.net, &sample) {
            (Some(prev), Some(now)) if prev.interface == now.interface => {
                let secs = now.at.duration_since(prev.at).as_secs_f64();
                (
                    per_sec(prev.bytes.0, now.bytes.0, secs),
                    per_sec(prev.bytes.1, now.bytes.1, secs),
                )
            }
            _ => (None, None),
        };
        self.net = sample;
        rates
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_rounded_and_missing_ones_are_marked() {
        let reading = Reading {
            cpu: Some(6.4),
            mem: Some(Memory {
                used: 606,
                total: 1000,
                wired: 0,
                compressed: 0,
            }),
            disk: Some((79, 100)),
            temp: None,
            down: Some(1_260_000.0),
            up: None,
        };
        assert_eq!(
            reading.texts(),
            Texts {
                columns: [
                    "6%".to_owned(),
                    "61%".to_owned(),
                    "21%".to_owned(),
                    "--°".to_owned(),
                ],
                down: "1.3M".to_owned(),
                up: "--".to_owned(),
            }
        );
    }

    #[test]
    fn rates_switch_units_at_1000() {
        assert_eq!(rate(Some(0.0)), "0K");
        assert_eq!(rate(Some(120_000.0)), "120K");
        assert_eq!(rate(Some(999_400.0)), "999K");
        assert_eq!(rate(Some(999_600.0)), "1.0M");
        assert_eq!(rate(Some(1_000_000.0)), "1.0M");
        assert_eq!(rate(Some(35_000_000.0)), "35M");
        assert_eq!(rate(Some(999_400_000.0)), "999M");
        assert_eq!(rate(Some(1_000_000_000.0)), "1.0G");
        assert_eq!(rate(Some(2_500_000_000.0)), "2.5G");
        assert_eq!(rate(None), "--");
    }

    #[test]
    fn counter_resets_are_not_shown_as_traffic() {
        assert_eq!(per_sec(100, 300, 2.0), Some(100.0));
        assert_eq!(per_sec(300, 100, 2.0), Some(0.0));
        assert_eq!(per_sec(0, u64::MAX, 2.0), Some(0.0));
        assert_eq!(per_sec(0, 100, 0.0), None);
    }
}
