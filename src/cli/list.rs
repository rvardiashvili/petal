//! `petal list` — enumerate installed plants from petal's database.
//!
//! Emits a whitespace-columnar table compatible with the same parser
//! bloom-garden uses for `petal soil list`. Column widths flex with
//! content, and every row is guaranteed to produce the same token count
//! when split on whitespace (description is the last column and gets the
//! rest of the line).

use clap::Args as ClapArgs;
use crate::db;

#[derive(ClapArgs)]
pub struct Args {
    /// Only list plants from this soil
    #[arg(long)]
    pub soil: Option<String>,
    /// Only list explicitly installed plants (hide dependencies)
    #[arg(long)]
    pub explicit: bool,
    /// Limit the number of rows shown (0 = unlimited)
    #[arg(long, default_value = "0")]
    pub limit: usize,
}

pub fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let conn = match db::open() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: could not open petal.db ({e})");
            eprintln!("hint: run `petal sync` to populate the database");
            std::process::exit(1);
        }
    };

    let mut plants = db::list_plants(&conn, args.soil.as_deref())?;
    if args.explicit {
        plants.retain(|p| p.explicit);
    }
    if args.limit > 0 && plants.len() > args.limit {
        plants.truncate(args.limit);
    }

    if plants.is_empty() {
        println!("0 plant(s)");
        return Ok(());
    }

    // Compute per-column widths from the data so output lines up without
    // needing a box-drawing library.
    let headers = ["NAME", "VERSION", "SOIL", "TYPE", "DESCRIPTION"];
    let mut w = [
        headers[0].len(),
        headers[1].len(),
        headers[2].len(),
        headers[3].len(),
        headers[4].len(),
    ];
    for p in &plants {
        w[0] = w[0].max(p.name.len());
        w[1] = w[1].max(p.version.len());
        w[2] = w[2].max(p.soil.len());
        w[3] = w[3].max(if p.explicit { "explicit" } else { "dependency" }.len());
    }

    // Header + divider.
    println!("{:<w0$}  {:<w1$}  {:<w2$}  {:<w3$}  {}",
        headers[0], headers[1], headers[2], headers[3], headers[4],
        w0 = w[0], w1 = w[1], w2 = w[2], w3 = w[3]);
    let total_w = w[0] + w[1] + w[2] + w[3] + w[4] + 8;
    println!("{}", "─".repeat(total_w.min(100)));

    for p in &plants {
        let kind = if p.explicit { "explicit" } else { "dependency" };
        // Description gets replace-all whitespace so it doesn't break the
        // whitespace-tokeniser downstream. Empty descriptions print as a
        // single em-dash so every row has exactly 5 tokens.
        let desc = p.description.as_deref()
            .map(|d| d.replace(['\n', '\t', '\r'], " "))
            .filter(|d| !d.trim().is_empty())
            .unwrap_or_else(|| "—".to_string());
        println!("{:<w0$}  {:<w1$}  {:<w2$}  {:<w3$}  {}",
            p.name, p.version, p.soil, kind, desc,
            w0 = w[0], w1 = w[1], w2 = w[2], w3 = w[3]);
    }

    println!();
    println!("{} plant(s)", plants.len());
    Ok(())
}
