//! `aex-probe <plugin.aex> [--ae]`: loads one plug-in, runs GLOBAL_SETUP and PARAMS_SETUP, and
//! prints what it asked of the host. Run it once per plug-in: a crash ends only that probe.
use aex_host::host::{HostApp, Plugin};
use after_effects_sys as ae;

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next() else {
        eprintln!("usage: aex-probe <plugin.aex> [--ae]");
        std::process::exit(2);
    };
    let host = if args.any(|a| a == "--ae") { HostApp::AfterEffects } else { HostApp::Premiere };
    let mut p = match Plugin::load(std::path::Path::new(&path), host) {
        Ok(p) => p,
        Err(e) => {
            println!("LOAD_FAILED {e}");
            std::process::exit(3);
        }
    };
    println!("PIPL name={:?} category={:?} match={:?} kind={:?} entry={:?}", p.pipl.name, p.pipl.category, p.pipl.match_name, p.pipl.kind, p.pipl.entry_point);
    let err = p.command(ae::PF_Cmd_GLOBAL_SETUP as ae::PF_Cmd);
    println!("GLOBAL_SETUP err={err} version={:#x} out_flags={:#x} out_flags2={:#x}", p.out_data.my_version, p.out_data.out_flags, p.out_data.out_flags2);
    if err != 0 {
        std::process::exit(4);
    }
    let err = p.command(ae::PF_Cmd_PARAMS_SETUP as ae::PF_Cmd);
    println!("PARAMS_SETUP err={err} num_params={}", p.out_data.num_params);
    std::process::exit(if err == 0 { 0 } else { 5 });
}
