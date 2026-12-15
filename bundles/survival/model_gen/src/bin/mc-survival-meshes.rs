//! Writes Survival's models as its bundle's meshes: `mc-survival-meshes OUT_DIR` writes
//! `OUT_DIR/survival.mcmesh` (71 models, four stage groups), reads it back as the game
//! would, and prints what it holds.

use std::path::Path;
use std::process::ExitCode;

const HELP: &str = "\
usage: mc-survival-meshes OUT_DIR

Writes Survival's models (bundles/survival/model_gen) as OUT_DIR/survival.mcmesh: the
Replication Engine, the Shapers' stages and their bases, with their named anchors.
Prints its models, vertices, indices, bytes and packed (zstd) bytes.

  -h, --help   this text";

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let out_dir = match (args.next().as_deref(), args.next()) {
        (Some("-h" | "--help"), _) => {
            println!("{HELP}");
            return Ok(());
        }
        (Some(dir), None) if !dir.starts_with('-') => dir.to_owned(),
        _ => return Err(HELP.to_owned()),
    };
    let out_dir = Path::new(&out_dir);
    std::fs::create_dir_all(out_dir).map_err(|e| format!("{}: {e}", out_dir.display()))?;
    let bundle = mc_survival_models::survival_bundle().map_err(|e| e.to_string())?;
    let file = mc_mesh::encode(&bundle).map_err(|e| e.to_string())?;
    // What is written is what the game reads: read it back before it is kept.
    let read = mc_mesh::decode_and_validate(&file, None).map_err(|e| e.to_string())?;
    if read.models.len() != bundle.models.len() {
        return Err(format!("read back {} models", read.models.len()));
    }
    let stats = mc_mesh::export::stats(&bundle, &file).map_err(|e| e.to_string())?;
    let path = out_dir.join("survival.mcmesh");
    std::fs::write(&path, &file).map_err(|e| format!("{}: {e}", path.display()))?;
    println!(
        "{}\tmodels {}\tstage groups {}\tanchors {}\tvertices {}\tindices {}\tbytes {}\tzstd {}",
        path.display(),
        stats.models,
        stats.stage_groups,
        stats.anchors,
        stats.vertices,
        stats.indices,
        stats.bytes,
        stats.packed
    );
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("mc-survival-meshes: {e}");
            ExitCode::FAILURE
        }
    }
}
