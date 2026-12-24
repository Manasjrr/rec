//! `rec` : agent d'enregistrement.
//!
//! - sans option : lance l'agent si besoin et ouvre l'interface ;
//! - `--agent` : agent seul (démarrage de Windows) ;
//! - `--save`, `--short`, `--film`, `--pause`, `--quit` : pilote l'agent déjà lancé.
#![windows_subsystem = "windows"]
use rec::{agent, ipc, win};

fn main() {
    let arg = std::env::args().nth(1).unwrap_or_default();
    let ok = match arg.as_str() {
        "--save" => ipc::send(ipc::SAVE),
        "--short" => ipc::send(ipc::SHORT),
        "--pause" => ipc::send(ipc::TOGGLE_PAUSE),
        "--film" => ipc::send(ipc::FILM),
        "--quit" => ipc::send(ipc::QUIT),
        _ => {
            if arg != "--agent" {
                agent::open_ui(&[]);
            }
            agent::run().map_err(|e| win::log(format!("démarrage impossible : {e}"))).is_ok()
        }
    };
    std::process::exit(if ok { 0 } else { 1 });
}
