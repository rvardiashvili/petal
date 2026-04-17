use std::process::Command;
use clap::Args as ClapArgs;
use crate::config::{load_config, resolve_soils, SoilKind, ContainerRuntime};
use crate::audit;

#[derive(ClapArgs)]
pub struct Args {
    /// Soil to pass commands to
    pub soil: String,
    /// Raw arguments to forward to the soil's package manager
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub args: Vec<String>,
}

pub fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let config = load_config()?;
    let soils = resolve_soils(&config)?;
    let soil = soils.iter().find(|s| s.name == args.soil)
        .ok_or_else(|| format!("soil '{}' not found or not enabled", args.soil))?;

    let cmd_str = args.args.join(" ");
    audit::append("stem", &cmd_str, &soil.name, "");

    // Direct passthrough — run the raw arguments inside the soil's context.
    let status = match soil.kind {
        SoilKind::Native | SoilKind::Flatpak | SoilKind::Nix => {
            if args.args.is_empty() {
                return Err("no command given — usage: petal stem <soil> <command> [args...]".into());
            }
            Command::new(&args.args[0])
                .args(&args.args[1..])
                .status()?
        }
        SoilKind::Container => {
            let runtime = soil.container_runtime.clone().unwrap_or_default();
            let container = soil.resolved_container_name();
            match runtime {
                ContainerRuntime::Distrobox => Command::new("distrobox")
                    .args(["enter", "--name", &container, "--"])
                    .args(&args.args)
                    .status()?,
                ContainerRuntime::Podman => Command::new("podman")
                    .args(["exec", "-it", &container])
                    .args(&args.args)
                    .status()?,
                ContainerRuntime::Docker => Command::new("docker")
                    .args(["exec", "-it", &container])
                    .args(&args.args)
                    .status()?,
            }
        }
    };

    std::process::exit(status.code().unwrap_or(1));
}
