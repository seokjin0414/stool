//! System readings. None of them need root.

use std::{
    ffi::{CStr, CString, c_int, c_void},
    mem, ptr,
    sync::OnceLock,
};

use objc2::{rc::Retained, runtime::AnyObject};
use objc2_foundation::{
    NSDictionary, NSNumber, NSString, NSURL, NSURLResourceKey,
    NSURLVolumeAvailableCapacityForImportantUsageKey, NSURLVolumeTotalCapacityKey,
};

const ROOT_VOLUME: &str = "/";
const GLOBAL_IPV4_KEY: &str = "State:/Network/Global/IPv4";
const PRIMARY_INTERFACE_KEY: &str = "PrimaryInterface";
const SYSCTL_SLACK_BYTES: usize = 4096;

#[link(name = "SystemConfiguration", kind = "framework")]
unsafe extern "C" {
    fn SCDynamicStoreCopyValue(store: *const c_void, key: *const c_void) -> *mut c_void;
}

/// Memory in bytes, counted as in Activity Monitor.
#[derive(Clone, Copy)]
pub struct Memory {
    pub used: u64,
    pub total: u64,
    pub wired: u64,
    pub compressed: u64,
}

fn host() -> libc::mach_port_t {
    // Every mach_host_self() call adds a port reference, so keep one.
    static HOST: OnceLock<libc::mach_port_t> = OnceLock::new();
    #[allow(deprecated)]
    *HOST.get_or_init(|| unsafe { libc::mach_host_self() })
}

fn sysctl_by_name<T: Copy>(name: &CStr) -> Option<T> {
    unsafe {
        let mut value = mem::zeroed::<T>();
        let mut size = mem::size_of::<T>();
        let rc = libc::sysctlbyname(
            name.as_ptr(),
            (&raw mut value).cast(),
            &mut size,
            ptr::null_mut(),
            0,
        );
        (rc == 0).then_some(value)
    }
}

/// Returns CPU ticks since boot as `(busy, total)`.
pub fn cpu_ticks() -> Option<(u32, u32)> {
    unsafe {
        let mut info = mem::zeroed::<libc::host_cpu_load_info>();
        let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
        let rc = libc::host_statistics64(
            host(),
            libc::HOST_CPU_LOAD_INFO,
            (&raw mut info).cast(),
            &mut count,
        );
        if rc != libc::KERN_SUCCESS {
            return None;
        }
        let total = info.cpu_ticks.iter().fold(0u32, |a, t| a.wrapping_add(*t));
        let idle = info.cpu_ticks[libc::CPU_STATE_IDLE as usize];
        Some((total.wrapping_sub(idle), total))
    }
}

/// Returns CPU usage in percent between two [`cpu_ticks`] readings.
pub fn cpu_percent(prev: (u32, u32), now: (u32, u32)) -> Option<f64> {
    let busy = now.0.wrapping_sub(prev.0);
    let total = now.1.wrapping_sub(prev.1);
    (total > 0).then(|| f64::from(busy) / f64::from(total) * 100.0)
}

/// Returns the memory in use, where `used` is "Memory Used" in Activity Monitor.
pub fn memory() -> Option<Memory> {
    let total: u64 = sysctl_by_name(c"hw.memsize")?;
    unsafe {
        let mut vm = mem::zeroed::<libc::vm_statistics64>();
        let mut count = libc::HOST_VM_INFO64_COUNT;
        let rc = libc::host_statistics64(
            host(),
            libc::HOST_VM_INFO64,
            (&raw mut vm).cast(),
            &mut count,
        );
        if rc != libc::KERN_SUCCESS {
            return None;
        }
        let pages = (u64::from(vm.active_count)
            + u64::from(vm.inactive_count)
            + u64::from(vm.speculative_count)
            + u64::from(vm.wire_count)
            + u64::from(vm.compressor_page_count))
        .saturating_sub(u64::from(vm.purgeable_count) + u64::from(vm.external_page_count));
        let page_size = libc::sysconf(libc::_SC_PAGESIZE) as u64;
        Some(Memory {
            used: pages * page_size,
            total,
            wired: u64::from(vm.wire_count) * page_size,
            compressed: u64::from(vm.compressor_page_count) * page_size,
        })
    }
}

/// Returns the swap space in use, in bytes.
pub fn swap_used() -> Option<u64> {
    sysctl_by_name::<libc::xsw_usage>(c"vm.swapusage").map(|swap| swap.xsu_used)
}

/// Returns the load averages over 1, 5 and 15 minutes.
pub fn load_averages() -> Option<[f64; 3]> {
    let mut loads = [0.0; 3];
    let count = unsafe { libc::getloadavg(loads.as_mut_ptr(), loads.len() as c_int) };
    (count == loads.len() as c_int).then_some(loads)
}

fn volume_number(url: &NSURL, key: &NSURLResourceKey) -> Option<u64> {
    let mut value: Option<Retained<AnyObject>> = None;
    unsafe { url.getResourceValue_forKey_error(&mut value, key) }.ok()?;
    let number = value?.downcast::<NSNumber>().ok()?;
    u64::try_from(number.longLongValue()).ok()
}

/// Returns the startup disk as `(available, total)` bytes.
///
/// Available space includes purgeable space, as in Finder.
pub fn disk() -> Option<(u64, u64)> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(ROOT_VOLUME));
    let available = volume_number(&url, unsafe {
        NSURLVolumeAvailableCapacityForImportantUsageKey
    })?;
    let total = volume_number(&url, unsafe { NSURLVolumeTotalCapacityKey })?;
    Some((available, total))
}

/// Returns the BSD name of the interface that carries the default route, such as `en0`.
pub fn primary_interface() -> Option<String> {
    let key = NSString::from_str(GLOBAL_IPV4_KEY);
    // CF types are toll-free bridged to Foundation; the copy is returned retained.
    let value = unsafe {
        Retained::<AnyObject>::from_raw(
            SCDynamicStoreCopyValue(ptr::null(), Retained::as_ptr(&key).cast()).cast(),
        )
    }?;
    let state = value.downcast::<NSDictionary>().ok()?;
    let name = state.objectForKey(NSString::from_str(PRIMARY_INTERFACE_KEY).as_ref())?;
    Some(name.downcast::<NSString>().ok()?.to_string())
}

/// Returns bytes since boot on one interface as `(received, sent)`.
pub fn net_bytes(interface: &str) -> Option<(u64, u64)> {
    let name = CString::new(interface).ok()?;
    let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
    if index == 0 {
        return None;
    }
    let mut mib = [
        libc::CTL_NET,
        libc::PF_ROUTE,
        0,
        0,
        libc::NET_RT_IFLIST2,
        c_int::try_from(index).ok()?,
    ];
    let mib_len = mib.len() as u32;
    unsafe {
        let mut len = 0;
        if libc::sysctl(
            mib.as_mut_ptr(),
            mib_len,
            ptr::null_mut(),
            &mut len,
            ptr::null_mut(),
            0,
        ) != 0
        {
            return None;
        }
        len += SYSCTL_SLACK_BYTES;
        let mut buf = vec![0u8; len];
        if libc::sysctl(
            mib.as_mut_ptr(),
            mib_len,
            buf.as_mut_ptr().cast(),
            &mut len,
            ptr::null_mut(),
            0,
        ) != 0
        {
            return None;
        }
        let mut at = 0;
        while at + mem::size_of::<libc::if_msghdr>() <= len {
            let head = ptr::read_unaligned(buf.as_ptr().add(at).cast::<libc::if_msghdr>());
            let size = usize::from(head.ifm_msglen);
            if size == 0 {
                break;
            }
            if i32::from(head.ifm_type) == libc::RTM_IFINFO2
                && at + mem::size_of::<libc::if_msghdr2>() <= len
            {
                let msg = ptr::read_unaligned(buf.as_ptr().add(at).cast::<libc::if_msghdr2>());
                if u32::from(msg.ifm_index) == index {
                    return Some((msg.ifm_data.ifi_ibytes, msg.ifm_data.ifi_obytes));
                }
            }
            at += size;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_percent_is_the_busy_share_of_the_interval() {
        assert_eq!(cpu_percent((100, 1000), (150, 1200)), Some(25.0));
        assert_eq!(cpu_percent((100, 1000), (100, 1000)), None);
        assert_eq!(cpu_percent((u32::MAX, u32::MAX), (49, 99)), Some(50.0));
    }

    #[test]
    fn readings_are_plausible() {
        assert!(
            matches!(memory(), Some(m) if m.wired > 0 && m.wired + m.compressed < m.used && m.used < m.total)
        );
        assert!(swap_used().is_some());
        assert!(load_averages().is_some_and(|loads| loads.iter().all(|load| *load >= 0.0)));
        assert!(matches!(disk(), Some((free, total)) if free > 0 && free < total));
        assert!(cpu_ticks().is_some());
        let interface = primary_interface();
        assert!(interface.is_some());
        assert!(interface.and_then(|name| net_bytes(&name)).is_some());
    }
}
