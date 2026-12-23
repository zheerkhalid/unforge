#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use std::path::PathBuf;
use unforge::ui::{self, Options};

const USAGE: &str = "UnForge

  UnForge.exe                      open the program
  UnForge.exe --demo               show invented data; nothing on this PC is changed
  UnForge.exe --screenshot <png>   render the window to a PNG and exit
        [--view programs|details|selection|store|startup|broken|history|settings|about|
                wizard|wizard-prepare|wizard-done|wizard-failed] [--light]
        (the view can also be set with the UNFORGE_VIEW environment variable)
  UnForge.exe --selftest [--recycle]
                                   install a fake program in a temp folder and a throwaway
                                   registry key, uninstall it, verify, clean up
  UnForge.exe --dry-run <name> [--depth safe|moderate|deep]
                                   list what the leftover scan would propose for an installed
                                   program; nothing is run and nothing is deleted
  UnForge.exe --selftest-ui        the same idea, but through the window: the wizard is driven
                                   automatically against the fake program";

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };

    if has("--help") || has("-h") || has("/?") {
        println!("{USAGE}");
        return Ok(());
    }
    if has("--selftest") {
        match unforge::selftest::run(has("--recycle")) {
            Ok(log) => {
                for line in log {
                    println!("{line}");
                }
                println!("SELFTEST PASSED");
                std::process::exit(0);
            }
            Err(e) => {
                println!("{e}");
                println!("SELFTEST FAILED");
                std::process::exit(1);
            }
        }
    }

    if let Some(name) = value("--dry-run") {
        let depth = match value("--depth").as_deref() {
            Some("safe") => unforge::matcher::Depth::Safe,
            Some("deep") => unforge::matcher::Depth::Deep,
            _ => unforge::matcher::Depth::Moderate,
        };
        match unforge::flow::dry_run(&unforge::env::Env::real(), &name, depth) {
            Ok(lines) => {
                for line in lines {
                    println!("{line}");
                }
                std::process::exit(0);
            }
            Err(e) => {
                println!("{e}");
                std::process::exit(1);
            }
        }
    }
    if has("--selftest-ui") {
        let result = unforge::selftest::run_ui(|env, program, log| {
            let options = Options {
                sandbox: Some(env),
                autopilot: Some((program, log)),
                ..Default::default()
            };
            ui::run(options, window_icon()).map_err(|e| e.to_string())
        });
        match result {
            Ok(log) => {
                for line in log {
                    println!("{line}");
                }
                println!("SELFTEST-UI PASSED");
                std::process::exit(0);
            }
            Err(e) => {
                println!("{e}");
                println!("SELFTEST-UI FAILED");
                std::process::exit(1);
            }
        }
    }

    let options = Options {
        demo: has("--demo"),
        screenshot: value("--screenshot").map(PathBuf::from),
        view: value("--view").or_else(|| std::env::var("UNFORGE_VIEW").ok()),
        light: has("--light"),
        ..Default::default()
    };
    ui::run(options, window_icon())
}

fn window_icon() -> egui::IconData {
    let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/icon-256.png"));
    match image::load_from_memory(bytes) {
        Ok(img) => {
            let rgba = img.into_rgba8();
            let (width, height) = rgba.dimensions();
            egui::IconData {
                rgba: rgba.into_raw(),
                width,
                height,
            }
        }
        Err(_) => egui::IconData::default(),
    }
}
