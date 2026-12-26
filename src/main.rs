//! `rec` : un seul programme, deux processus. L'agent enregistre en permanence ; la fenêtre est
//! lancée à part, et rend toute sa mémoire une fois fermée.
//!
//! - sans option : lance l'agent si besoin et ouvre la fenêtre ;
//! - `--agent` : agent seul (démarrage de Windows) ;
//! - `--ui` : fenêtre seule, sur les réglages avec `--settings` ;
//! - `--save`, `--short`, `--film`, `--pause`, `--quit` : pilote l'agent déjà lancé.
#![windows_subsystem = "windows"]
mod ui;

use rec::{agent, ipc, update, win};

fn main() {
    if update::hand_over() {
        return;
    }
    let arg = std::env::args().nth(1).unwrap_or_default();
    let ok = match arg.as_str() {
        "--save" => ipc::send(ipc::SAVE),
        "--short" => ipc::send(ipc::SHORT),
        "--pause" => ipc::send(ipc::TOGGLE_PAUSE),
        "--film" => ipc::send(ipc::FILM),
        "--quit" => ipc::send(ipc::QUIT),
        agent::UI => ui::run().map_err(|e| win::log(format!("fenêtre impossible : {e}"))).is_ok(),
        _ => {
            if arg != "--agent" && !agent::open() {
                return;
            }
            agent::run().map_err(|e| win::log(format!("démarrage impossible : {e}"))).is_ok()
        }
    };
    std::process::exit(if ok { 0 } else { 1 });
}
