// The exe installs itself, like 1.5.2: run it from anywhere and it copies to Program Files, registers in Apps (with uninstall), adds a
// Start menu shortcut, installs the PawnIO driver if missing, and optionally a startup task.
use crate::win::*;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Com::*;
use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const NAME: &str = "TaskbarStats";
const UNINSTALL_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\TaskbarStats";
const PAWN_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO";
const PAWNIO_SETUP: &[u8] = include_bytes!("../assets/PawnIO_setup.exe");

fn known_folder(id: &GUID) -> String {
    unsafe {
        let mut p = null_mut();
        if SHGetKnownFolderPath(id, 0, null_mut(), &mut p) != 0 { return String::new(); }
        let s = from_wptr(p);
        CoTaskMemFree(p as *const c_void);
        s
    }
}
fn dir() -> String { format!(r"{}\{NAME}", known_folder(&FOLDERID_ProgramFiles)) }
fn exe() -> String { format!(r"{}\{NAME}.exe", dir()) }
fn shortcut() -> String { format!(r"{}\{NAME}.lnk", known_folder(&FOLDERID_CommonPrograms)) }

/// Where an update's setup is saved before it runs: inside the admin-only install folder.
pub fn update_file() -> String { format!(r"{}\{NAME}-Setup.exe", dir()) }
pub fn is_installed_copy() -> bool { exe_path().eq_ignore_ascii_case(&exe()) }
pub fn start_with_windows() -> bool { run_hidden("schtasks.exe", &format!("/Query /TN {NAME}")) == 0 }
pub fn set_start_with_windows(on: bool) -> Result<(), String> {
    if on { register_task() } else { run_hidden("schtasks.exe", &format!("/Delete /TN {NAME} /F")); Ok(()) }
}

pub fn version(s: &str) -> (u32, u32, u32) {
    let mut p = s.split('.').map(|x| x.trim().parse::<u32>().unwrap_or(0));
    (p.next().unwrap_or(0), p.next().unwrap_or(0), p.next().unwrap_or(0))
}

pub fn run_setup() {
    let current = env!("CARGO_PKG_VERSION");
    if let Some(installed) = reg_string(HKLM, UNINSTALL_KEY, "DisplayVersion").filter(|_| std::path::Path::new(&exe()).exists()) {
        if version(&installed) > version(current) {
            message_box(&format!("A newer version of {NAME} is already installed ({installed}). Nothing to do."), MB_OK | MB_ICONINFORMATION);
            return;
        }
        if version(&installed) == version(current) {
            if message_box(&format!("{NAME} {installed} is already installed.\n\nReinstall it?"), MB_YESNO | MB_ICONQUESTION) != IDYES { return; }
            match install(start_with_windows()) {
                Ok(()) => message_box(&format!("{NAME} {current} was reinstalled and restarted."), MB_OK | MB_ICONINFORMATION),
                Err(e) => message_box(&format!("Reinstall failed: {e}"), MB_OK | MB_ICONERROR),
            };
            return;
        }
        // older copy (C# or Rust): overwrite and restart it, keeping the user's startup choice
        match install(start_with_windows()) {
            Ok(()) => message_box(&format!("{NAME} was updated from {installed} to {current} and restarted."), MB_OK | MB_ICONINFORMATION),
            Err(e) => message_box(&format!("Update failed: {e}"), MB_OK | MB_ICONERROR),
        };
        return;
    }
    let Some(startup) = ask() else { return };
    match install(startup) {
        Ok(()) => message_box(&format!("{NAME} is installed and running.\n\nRight-click its tray icon for options. Remove it any time from Settings > Apps."), MB_OK | MB_ICONINFORMATION),
        Err(e) => message_box(&format!("Install failed: {e}"), MB_OK | MB_ICONERROR),
    };
}

/// The setup dialog: Install / Cancel with a "Start with Windows" box. Some(checked) if Install was clicked.
fn ask() -> Option<bool> {
    let (title, heading, text, verify, install) = (w(&format!("{NAME} Setup")), w(&format!("Install {NAME}?")),
        w("Shows CPU, GPU, network, RAM, FPS and mouse battery on your taskbar.\n\nAlso installs the PawnIO driver (needed to read CPU temperature and power) if it isn't already installed."),
        w("Start with Windows"), w("Install"));
    let buttons = [TASKDIALOG_BUTTON { nButtonID: 100, pszButtonText: install.as_ptr() }];
    unsafe {
        let mut cfg: TASKDIALOGCONFIG = std::mem::zeroed();
        cfg.cbSize = std::mem::size_of::<TASKDIALOGCONFIG>() as u32;
        cfg.dwFlags = TDF_VERIFICATION_FLAG_CHECKED | TDF_ALLOW_DIALOG_CANCELLATION;
        cfg.dwCommonButtons = TDCBF_CANCEL_BUTTON;
        cfg.pszWindowTitle = title.as_ptr();
        cfg.pszMainInstruction = heading.as_ptr();
        cfg.pszContent = text.as_ptr();
        cfg.cButtons = 1;
        cfg.pButtons = buttons.as_ptr();
        cfg.pszVerificationText = verify.as_ptr();
        let (mut button, mut checked) = (0, 0);
        if TaskDialogIndirect(&cfg, &mut button, null_mut(), &mut checked) != 0 || button != 100 { return None; }
        Some(checked != 0)
    }
}

fn install(startup: bool) -> Result<(), String> {
    stop_other_instances();
    std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
    std::fs::copy(exe_path(), exe()).map_err(|e| e.to_string())?;

    let mut pawn_by_us = reg_dword(HKLM, UNINSTALL_KEY, "InstalledPawnIO") == Some(1);
    if !reg_key_exists(HKLM, PAWN_KEY) { install_pawnio()?; pawn_by_us = true; }

    let size_kb = std::fs::metadata(exe()).map(|m| m.len() / 1024).unwrap_or(0) as u32;
    let k = UNINSTALL_KEY;
    reg_set_string(HKLM, k, "DisplayName", NAME);
    reg_set_string(HKLM, k, "DisplayVersion", env!("CARGO_PKG_VERSION"));
    reg_set_string(HKLM, k, "Publisher", NAME);
    reg_set_string(HKLM, k, "DisplayIcon", &exe());
    reg_set_string(HKLM, k, "InstallLocation", &dir());
    reg_set_string(HKLM, k, "UninstallString", &format!("\"{}\" --uninstall", exe()));
    reg_set_dword(HKLM, k, "NoModify", 1);
    reg_set_dword(HKLM, k, "NoRepair", 1);
    reg_set_dword(HKLM, k, "EstimatedSize", size_kb);
    reg_set_dword(HKLM, k, "InstalledPawnIO", pawn_by_us as u32);

    set_start_with_windows(startup)?;
    unsafe { make_shortcut(&exe(), &dir(), "CPU, GPU, network and RAM stats on the taskbar", &shortcut()); }
    spawn(&exe(), "", Some(&dir()), false);
    Ok(())
}

fn install_pawnio() -> Result<(), String> {
    // extracted into Program Files (admin-only), not %TEMP%, so nothing can swap it before it runs
    let setup = format!(r"{}\PawnIO_setup.exe", dir());
    std::fs::write(&setup, PAWNIO_SETUP).map_err(|e| e.to_string())?;
    let code = run_hidden(&setup, "-install -silent");
    let _ = std::fs::remove_file(&setup);
    if code != 0 && code != 3010 { return Err(format!("PawnIO driver setup failed (code {code}).")); }
    Ok(())
}

pub fn uninstall() {
    stop_other_instances();
    run_hidden("schtasks.exe", &format!("/Delete /TN {NAME} /F"));
    let _ = std::fs::remove_file(shortcut());
    let pawn_by_us = reg_dword(HKLM, UNINSTALL_KEY, "InstalledPawnIO") == Some(1);
    reg_delete_tree(HKLM, UNINSTALL_KEY);
    // only remove the driver if our installer put it there; other apps may rely on a PawnIO they installed
    if pawn_by_us {
        if let Some(q) = reg_string(HKLM, PAWN_KEY, "QuietUninstallString").filter(|q| q.starts_with('"')) {
            if let Some(end) = q[1..].find('"') { run_hidden(&q[1..end + 1], q[end + 2..].trim()); }
        }
    }
    // a running exe can't delete itself, so a hidden cmd removes the folder after we exit
    let tmp = std::env::temp_dir().display().to_string();
    spawn("cmd.exe", &format!("/c ping 127.0.0.1 -n 3 >nul & rmdir /s /q \"{}\"", dir()), Some(&tmp), true);
    message_box(&format!("{NAME} was removed."), MB_OK | MB_ICONINFORMATION);
}

fn xml_escape(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;") }

fn register_task() -> Result<(), String> {
    let user = xml_escape(&format!("{}\\{}", std::env::var("USERDOMAIN").unwrap_or_default(), std::env::var("USERNAME").unwrap_or_default()));
    let xml = format!(r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers><LogonTrigger><UserId>{user}</UserId><Delay>PT5S</Delay></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>"{}"</Command></Exec></Actions>
</Task>
"#, xml_escape(&exe()));
    let file = format!(r"{}\task.xml", dir());
    let mut bytes = vec![0xFF, 0xFE];
    for u in xml.encode_utf16() { bytes.extend_from_slice(&u.to_le_bytes()); }
    std::fs::write(&file, bytes).map_err(|e| e.to_string())?;
    let code = run_hidden("schtasks.exe", &format!("/Create /TN {NAME} /XML \"{file}\" /F"));
    let _ = std::fs::remove_file(&file);
    if code != 0 { return Err(format!("Could not create the startup task (code {code}).")); }
    Ok(())
}

fn stop_other_instances() {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE { return; }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let me = std::process::id();
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok {
            if e.th32ProcessID != me && from_w(&e.szExeFile).eq_ignore_ascii_case("TaskbarStats.exe") {
                let h = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, e.th32ProcessID);
                if !h.is_null() { TerminateProcess(h, 0); WaitForSingleObject(h, 3000); CloseHandle(h); }
            }
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
}

unsafe fn slot(obj: *mut c_void, i: usize) -> *const c_void { *(*(obj as *const *const *const c_void)).add(i) }
unsafe fn release(obj: *mut c_void) { if !obj.is_null() { let f: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(slot(obj, 2)); f(obj); } }

// Start menu shortcut through IShellLinkW + IPersistFile (what WScript.Shell does in the C# version)
unsafe fn make_shortcut(target: &str, workdir: &str, desc: &str, path: &str) -> bool {
    CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
    let clsid = GUID::from_u128(0x00021401_0000_0000_C000_000000000046);
    let iid_link = GUID::from_u128(0x000214F9_0000_0000_C000_000000000046);
    let iid_file = GUID::from_u128(0x0000010B_0000_0000_C000_000000000046);
    let mut link = null_mut();
    if CoCreateInstance(&clsid, null_mut(), CLSCTX_INPROC_SERVER, &iid_link, &mut link) != 0 { return false; }
    type SetStr = unsafe extern "system" fn(*mut c_void, *const u16) -> i32;
    let (t, d, s) = (w(target), w(workdir), w(desc));
    std::mem::transmute::<_, SetStr>(slot(link, 20))(link, t.as_ptr()); // SetPath
    std::mem::transmute::<_, SetStr>(slot(link, 9))(link, d.as_ptr());  // SetWorkingDirectory
    std::mem::transmute::<_, SetStr>(slot(link, 7))(link, s.as_ptr());  // SetDescription
    let qi: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32 = std::mem::transmute(slot(link, 0));
    let mut file = null_mut();
    let ok = qi(link, &iid_file, &mut file) == 0 && {
        let save: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32 = std::mem::transmute(slot(file, 6));
        save(file, w(path).as_ptr(), 1) == 0
    };
    release(file);
    release(link);
    ok
}
