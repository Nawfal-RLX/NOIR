// A release build on Windows is a window program: without this, Windows opens a console beside it.
#![cfg_attr(all(not(debug_assertions), windows), windows_subsystem = "windows")]

fn main() {
    noir_lib::run();
}
