// Download / upload speed over the adapters that have a gateway (real internet links, so virtual adapters don't double count).
// The adapter list is cached and refreshed only when Windows reports an interface change (60 s backstop), as in 1.5.2.
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::NetworkManagement::IpHelper::*;
use windows_sys::Win32::NetworkManagement::Ndis::{IfOperStatusUp, NET_LUID_LH};
use windows_sys::Win32::Networking::WinSock::AF_UNSPEC;

static STALE: AtomicBool = AtomicBool::new(true);

unsafe extern "system" fn interface_changed(_: *const c_void, _: *const MIB_IPINTERFACE_ROW, _: MIB_NOTIFICATION_TYPE) {
    STALE.store(true, Ordering::Relaxed);
}

pub struct Net { luids: Vec<NET_LUID_LH>, rx: u64, tx: u64, at: u64, ticks: u32, pub down: f64, pub up: f64, _notify: HANDLE }

impl Net {
    pub fn new() -> Net {
        let mut h: HANDLE = null_mut();
        unsafe { NotifyIpInterfaceChange(AF_UNSPEC, Some(interface_changed), null(), 0, &mut h); }
        Net { luids: Vec::new(), rx: 0, tx: 0, at: 0, ticks: 0, down: 0.0, up: 0.0, _notify: h }
    }

    fn refresh(&mut self) {
        self.luids.clear();
        let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        let mut size = 16 * 1024u32;
        for _ in 0..3 {
            let mut buf = vec![0u64; size as usize / 8 + 1];
            let r = unsafe { GetAdaptersAddresses(AF_UNSPEC as u32, flags, null(), buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH, &mut size) };
            if r == 111 { continue; } // ERROR_BUFFER_OVERFLOW: size now holds what is needed
            if r != 0 { return; }
            let mut p = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
            while !p.is_null() {
                let a = unsafe { &*p };
                if a.OperStatus == IfOperStatusUp && !a.FirstGatewayAddress.is_null() { self.luids.push(a.Luid); }
                p = a.Next;
            }
            return;
        }
    }

    pub fn update(&mut self) {
        if STALE.swap(false, Ordering::Relaxed) || self.ticks % 60 == 0 {
            self.refresh();
            self.at = 0; // a different adapter set makes the old counters meaningless: skip one sample
        }
        self.ticks = self.ticks.wrapping_add(1);
        let (mut r, mut s) = (0u64, 0u64);
        for luid in &self.luids {
            let mut row: MIB_IF_ROW2 = unsafe { std::mem::zeroed() };
            row.InterfaceLuid = *luid;
            if unsafe { GetIfEntry2(&mut row) } == 0 { r += row.InOctets; s += row.OutOctets; }
        }
        let now = crate::win::now_ms();
        if self.at != 0 && now > self.at {
            let dt = (now - self.at) as f64 / 1000.0;
            self.down = (r.saturating_sub(self.rx)) as f64 / dt;
            self.up = (s.saturating_sub(self.tx)) as f64 / dt;
        }
        self.rx = r; self.tx = s; self.at = now;
    }
}
