//! CPU temperature from the System Management Controller (SMC).
//!
//! Apple does not document the SMC. The request layout and the choice of
//! CPU sensor keys follow macmon (MIT): https://github.com/vladkens/macmon

use std::{
    ffi::{CStr, c_char, c_void},
    mem,
};

const SERVICE_NAME: &CStr = c"AppleSMC";
const ENDPOINT_NAME: &[u8] = b"AppleSMCKeysEndpoint";
const IO_NAME_SIZE: usize = 128;
const SELECTOR_HANDLE_EVENT: u32 = 2;
const CMD_READ_BYTES: u8 = 5;
const CMD_KEY_AT_INDEX: u8 = 8;
const CMD_KEY_INFO: u8 = 9;
const KEY_COUNT: u32 = u32::from_be_bytes(*b"#KEY");
const TYPE_FLOAT: u32 = u32::from_be_bytes(*b"flt ");
const MIN_CELSIUS: f32 = 10.0;
const MAX_CELSIUS: f32 = 150.0;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    fn IOServiceGetMatchingServices(main_port: u32, matching: *mut c_void, iter: *mut u32) -> i32;
    fn IOIteratorNext(iter: u32) -> u32;
    fn IORegistryEntryGetName(entry: u32, name: *mut c_char) -> i32;
    fn IOServiceOpen(service: u32, task: u32, kind: u32, connect: *mut u32) -> i32;
    fn IOServiceClose(connect: u32) -> i32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IOConnectCallStructMethod(
        connect: u32,
        selector: u32,
        input: *const c_void,
        input_size: usize,
        output: *mut c_void,
        output_size: *mut usize,
    ) -> i32;
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Version {
    major: u8,
    minor: u8,
    build: u8,
    reserved: u8,
    release: u16,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct PowerLimit {
    version: u16,
    length: u16,
    cpu: u32,
    gpu: u32,
    mem: u32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct KeyInfo {
    size: u32,
    kind: u32,
    attributes: u8,
}

/// Request and reply of one SMC call (`SMCKeyData_t`, 80 bytes).
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct KeyData {
    key: u32,
    version: Version,
    power_limit: PowerLimit,
    info: KeyInfo,
    result: u8,
    status: u8,
    command: u8,
    index: u32,
    bytes: [u8; 32],
}

struct Smc {
    connect: u32,
}

impl Smc {
    fn open() -> Option<Self> {
        let mut iter = 0;
        let rc = unsafe {
            IOServiceGetMatchingServices(0, IOServiceMatching(SERVICE_NAME.as_ptr()), &mut iter)
        };
        if rc != 0 {
            return None;
        }
        let mut connect = 0;
        loop {
            let service = unsafe { IOIteratorNext(iter) };
            if service == 0 {
                break;
            }
            let mut name = [0 as c_char; IO_NAME_SIZE];
            let named = unsafe { IORegistryEntryGetName(service, name.as_mut_ptr()) } == 0;
            if connect == 0
                && named
                && unsafe { CStr::from_ptr(name.as_ptr()) }.to_bytes() == ENDPOINT_NAME
            {
                #[allow(deprecated)]
                let task = unsafe { libc::mach_task_self() };
                if unsafe { IOServiceOpen(service, task, 0, &mut connect) } != 0 {
                    connect = 0;
                }
            }
            unsafe { IOObjectRelease(service) };
        }
        unsafe { IOObjectRelease(iter) };
        (connect != 0).then_some(Self { connect })
    }

    fn call(&self, input: &KeyData) -> Option<KeyData> {
        let mut output = KeyData::default();
        let mut size = mem::size_of::<KeyData>();
        let rc = unsafe {
            IOConnectCallStructMethod(
                self.connect,
                SELECTOR_HANDLE_EVENT,
                (input as *const KeyData).cast(),
                mem::size_of::<KeyData>(),
                (&raw mut output).cast(),
                &mut size,
            )
        };
        (rc == 0 && output.result == 0).then_some(output)
    }

    fn info(&self, key: u32) -> Option<KeyInfo> {
        self.call(&KeyData {
            key,
            command: CMD_KEY_INFO,
            ..KeyData::default()
        })
        .map(|out| out.info)
    }

    fn read(&self, key: u32, info: KeyInfo) -> Option<[u8; 32]> {
        self.call(&KeyData {
            key,
            info,
            command: CMD_READ_BYTES,
            ..KeyData::default()
        })
        .map(|out| out.bytes)
    }

    fn key_at(&self, index: u32) -> Option<u32> {
        self.call(&KeyData {
            index,
            command: CMD_KEY_AT_INDEX,
            ..KeyData::default()
        })
        .map(|out| out.key)
    }

    fn key_count(&self) -> Option<u32> {
        let bytes = self.read(KEY_COUNT, self.info(KEY_COUNT)?)?;
        Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn celsius(&self, key: u32, info: KeyInfo) -> Option<f32> {
        let bytes = self.read(key, info)?;
        let value = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        (value > MIN_CELSIUS && value <= MAX_CELSIUS).then_some(value)
    }
}

impl Drop for Smc {
    fn drop(&mut self) {
        unsafe { IOServiceClose(self.connect) };
    }
}

/// Returns true for the keys macmon reads as CPU temperature.
fn is_cpu_sensor(key: &[u8; 4]) -> bool {
    key.starts_with(b"Tp") || key.starts_with(b"Te") || (key.starts_with(b"Ts") && key[3] != b'P')
}

/// CPU temperature sensors of this Mac.
pub struct Thermometer {
    smc: Smc,
    sensors: Vec<(u32, KeyInfo)>,
}

impl Thermometer {
    /// Opens the SMC and finds the CPU sensors. Returns None if there are none.
    pub fn open() -> Option<Self> {
        let smc = Smc::open()?;
        let sensors: Vec<(u32, KeyInfo)> = (0..smc.key_count()?)
            .filter_map(|index| smc.key_at(index))
            .filter(|key| is_cpu_sensor(&key.to_be_bytes()))
            .filter_map(|key| Some((key, smc.info(key)?)))
            .filter(|(_, info)| info.kind == TYPE_FLOAT && info.size == 4)
            .filter(|(key, info)| smc.celsius(*key, *info).is_some())
            .collect();
        (!sensors.is_empty()).then_some(Self { smc, sensors })
    }

    /// Returns the average CPU temperature in Celsius.
    pub fn celsius(&self) -> Option<f64> {
        let values: Vec<f64> = self
            .sensors
            .iter()
            .filter_map(|(key, info)| self.smc.celsius(*key, *info))
            .map(f64::from)
            .collect();
        (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_matches_the_smc_layout() {
        assert_eq!(mem::size_of::<KeyData>(), 80);
    }

    #[test]
    fn cpu_sensor_keys_follow_macmon() {
        assert!(is_cpu_sensor(b"Tp01"));
        assert!(is_cpu_sensor(b"Te05"));
        assert!(is_cpu_sensor(b"Ts0S"));
        assert!(!is_cpu_sensor(b"Ts0P"));
        assert!(!is_cpu_sensor(b"Tg0f"));
    }
}
