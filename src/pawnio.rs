// PawnIO: a signed kernel driver that runs small signed modules for hardware access (MSRs, AMD SMN). The same protocol and the same
// official modules LibreHardwareMonitor uses (modules from PawnIO.Modules 0.1.6, LGPL-2.1, see assets/pawnio). Needs admin rights.
use crate::win::w;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::IO::DeviceIoControl;

const DEVICE_TYPE: u32 = 41394 << 16;
const LOAD_BINARY: u32 = DEVICE_TYPE | (0x821 << 2);
const EXECUTE_FN: u32 = DEVICE_TYPE | (0x841 << 2);
const FN_NAME_LENGTH: usize = 32;

pub const AMD_FAMILY17: &[u8] = include_bytes!("../assets/pawnio/AMDFamily17.bin");
pub const INTEL_MSR: &[u8] = include_bytes!("../assets/pawnio/IntelMSR.bin");

pub struct Module(HANDLE);
unsafe impl Send for Module {}

impl Module {
    /// Opens the driver and loads one module into this handle; None without admin rights or without PawnIO installed.
    pub fn load(blob: &[u8]) -> Option<Module> {
        unsafe {
            let h = CreateFileW(w(r"\\?\GLOBALROOT\Device\PawnIO").as_ptr(), 3 /* read + write data */,
                                FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, null_mut());
            if h == INVALID_HANDLE_VALUE { return None; }
            if DeviceIoControl(h, LOAD_BINARY, blob.as_ptr() as _, blob.len() as u32, null_mut(), 0, null_mut(), null_mut()) == 0 {
                CloseHandle(h);
                return None;
            }
            Some(Module(h))
        }
    }

    pub fn execute(&self, name: &str, input: &[u64], out_len: usize) -> Option<Vec<u64>> {
        let mut inbuf = vec![0u8; FN_NAME_LENGTH + input.len() * 8];
        let n = name.len().min(FN_NAME_LENGTH - 1);
        inbuf[..n].copy_from_slice(&name.as_bytes()[..n]);
        for (i, v) in input.iter().enumerate() {
            inbuf[FN_NAME_LENGTH + i * 8..FN_NAME_LENGTH + i * 8 + 8].copy_from_slice(&v.to_le_bytes());
        }
        let mut out = vec![0u64; out_len];
        let mut read = 0u32;
        let ok = unsafe {
            DeviceIoControl(self.0, EXECUTE_FN, inbuf.as_ptr() as _, inbuf.len() as u32, out.as_mut_ptr() as _, (out_len * 8) as u32, &mut read, null_mut())
        };
        if ok == 0 { return None; }
        out.truncate(read as usize / 8);
        Some(out)
    }

    pub fn read_msr(&self, index: u32) -> Option<u64> { self.execute("ioctl_read_msr", &[index as u64], 1)?.first().copied() }
    pub fn read_smn(&self, offset: u32) -> Option<u32> { self.execute("ioctl_read_smn", &[offset as u64], 1)?.first().map(|v| *v as u32) }
}

impl Drop for Module {
    fn drop(&mut self) { unsafe { CloseHandle(self.0); } }
}
