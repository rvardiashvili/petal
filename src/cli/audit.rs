use clap::Args as ClapArgs;
use crate::audit;

#[derive(ClapArgs)]
pub struct Args {
    /// Filter by action (e.g. install, remove, update, graft, fence, snapshot, lock)
    #[arg(long, short)]
    pub action: Option<String>,
    /// Filter by package name (substring match)
    #[arg(long, short)]
    pub package: Option<String>,
    /// Filter by soil name (substring match)
    #[arg(long, short)]
    pub soil: Option<String>,
    /// Show entries since this date (ISO-8601 prefix, e.g. 2026-04-16)
    #[arg(long)]
    pub since: Option<String>,
    /// Show only the last N entries
    #[arg(long, short = 'n')]
    pub last: Option<usize>,
}

pub fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let all = audit::read_all();
    if all.is_empty() {
        println!("audit log is empty");
        return Ok(());
    }

    let filtered = audit::filter(
        &all,
        args.action.as_deref(),
        args.package.as_deref(),
        args.soil.as_deref(),
        args.since.as_deref(),
        args.last,
    );

    if filtered.is_empty() {
        println!("no matching entries");
        return Ok(());
    }

    println!("{:<22} {:<20} {:<25} {:<12} {}",
        "TIMESTAMP", "ACTION", "PACKAGE", "SOIL", "NOTE");
    println!("{}", "─".repeat(90));

    for e in &filtered {
        println!("{:<22} {:<20} {:<25} {:<12} {}",
            e.timestamp, e.action,
            truncate(&e.package, 24),
            truncate(&e.soil, 11),
            e.note);
    }

    println!("\n{} entries", filtered.len());
    Ok(())
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        format!("{}…", &s[..max - 1])
    }
}
