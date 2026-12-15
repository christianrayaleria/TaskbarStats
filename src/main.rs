// TaskbarStats in Rust: the same features as the C# 1.5.2, without the .NET runtime.
#![windows_subsystem = "windows"]
mod bar;
mod batteries;
mod fmt;
mod fps;
mod gpu;
mod installer;
mod layout;
mod net;
mod panel;
mod pawnio;
mod render;
mod selftest;
mod sensors;
mod settings;
mod update;
mod win;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |s: &str| args.iter().any(|a| a == s);
    if has("--selftest") { selftest::run(); return; }
    if has("--layouttest") { selftest::layout_test(); return; }
    if has("--fpstest") { selftest::fps_test(&args); return; }
    if has("--uninstall") { installer::uninstall(); return; }
    // any copy outside Program Files acts as the setup program (--run skips that for development)
    if !installer::is_installed_copy() && !has("--run") { installer::run_setup(); return; }
    // one instance at a time, shared with the C# version (same name)
    let Some(_single) = win::single_instance(r"Global\TaskbarStats") else { return };
    bar::run();
}
