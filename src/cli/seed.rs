use clap::Args as ClapArgs;
use crate::config::{load_config, resolve_soils, TrustLevel};
use crate::adapter::{Adapter, SearchResult};

#[derive(ClapArgs)]
pub struct Args {
    /// Search query
    pub query: String,
    /// Scope search to one soil
    #[arg(long)]
    pub soil: Option<String>,
    /// Filter by trust level (high, medium, low)
    #[arg(long)]
    pub trust: Option<String>,
    /// Max results to show per soil (default: 10; 0 = unlimited)
    #[arg(long, default_value = "10")]
    pub limit: usize,
    /// Also search package descriptions (more results, less relevant)
    #[arg(long)]
    pub desc: bool,
}

pub fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let config = load_config()?;
    let mut soils = resolve_soils(&config)?;

    if soils.is_empty() {
        return Err("no soils are configured — run `petal sync` to detect your system".into());
    }

    if let Some(ref soil_name) = args.soil {
        soils.retain(|s| &s.name == soil_name);
        if soils.is_empty() {
            return Err(format!("soil '{soil_name}' not found or not enabled").into());
        }
    }

    if let Some(ref trust_str) = args.trust {
        let trust = parse_trust(trust_str)?;
        soils.retain(|s| s.trust == trust);
        if soils.is_empty() {
            return Err(format!("no soils match trust level '{trust_str}'").into());
        }
    }

    let mut found_any = false;

    for soil in &soils {
        let adapter = Adapter::new(soil);
        match adapter.search(&args.query) {
            Ok(mut results) => {
                // By default keep only name matches; --desc opts in to description hits.
                if !args.desc {
                    let q = args.query.to_lowercase();
                    results.retain(|r| r.name.to_lowercase().contains(&q));
                }

                // Sort by relevance: exact > prefix > contains > description-only.
                results.sort_by_key(|r| relevance_score(r, &args.query));

                // Cap per-soil output (0 means unlimited).
                let shown: &[SearchResult] = if args.limit == 0 {
                    &results
                } else {
                    &results[..results.len().min(args.limit)]
                };

                if shown.is_empty() {
                    continue;
                }

                found_any = true;
                let truncated = args.limit > 0 && results.len() > args.limit;
                println!("\n[{}]", soil.name);
                for r in shown {
                    match (&r.version, &r.description) {
                        (Some(v), Some(d)) => println!("  {} {} — {}", r.name, v, d),
                        (Some(v), None)    => println!("  {} {}", r.name, v),
                        (None,    Some(d)) => println!("  {} — {}", r.name, d),
                        (None,    None)    => println!("  {}", r.name),
                    }
                }
                if truncated {
                    println!("  … {} more (use --limit 0 to see all)", results.len() - args.limit);
                }
            }
            Err(e) => {
                eprintln!("[{}] search error: {e}", soil.name);
            }
        }
    }

    if !found_any {
        println!("No results for '{}'.", args.query);
    }

    Ok(())
}

/// Lower score = more relevant.
///
/// 0 — exact name match            ("code")
/// 1 — name starts with query      ("codeberg-cli")
/// 2 — query is a whole word in    ("source-code-pro" → word "code")
///     the hyphen/dot-split name
/// 3 — query appears as a sub-     ("geocode", "amd-ucode", "decoder")
///     string anywhere in the name
/// 4 — description-only match
fn relevance_score(result: &SearchResult, query: &str) -> u8 {
    let name = result.name.to_lowercase();
    let q = query.to_lowercase();
    if name == q {
        0
    } else if name.starts_with(&q) {
        1
    } else if name_has_word_starting_with(&name, &q) {
        2
    } else if name.contains(&q) {
        3
    } else {
        4
    }
}

/// True if any hyphen/dot/underscore-separated token in `name` starts with `prefix`.
/// E.g. "source-code-pro" has token "code" which starts with "code".
fn name_has_word_starting_with(name: &str, prefix: &str) -> bool {
    name.split(|c: char| !c.is_alphanumeric())
        .any(|token| token.starts_with(prefix.as_ref() as &str))
}

fn parse_trust(s: &str) -> Result<TrustLevel, Box<dyn std::error::Error>> {
    match s {
        "high"   => Ok(TrustLevel::High),
        "medium" => Ok(TrustLevel::Medium),
        "low"    => Ok(TrustLevel::Low),
        other    => Err(format!("unknown trust level '{other}' (use: high, medium, low)").into()),
    }
}
