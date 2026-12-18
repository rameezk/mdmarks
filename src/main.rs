use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};

use mdmarks::add::{add, AddOutcome};
use mdmarks::alfred;
use mdmarks::config::{self, resolve_store_path, Config};
use mdmarks::import::import;
use mdmarks::json;
use mdmarks::list::{bookmarks_in_space, list, render_line};
use mdmarks::open::{open, OpenedVia, SpaceResolver, SystemLauncher};
use mdmarks::rm::rm;
use mdmarks::search::rank;
use mdmarks::spaces;
use mdmarks::store::{Store, StoredBookmark};

#[derive(Parser)]
#[command(
    name = "mdmarks",
    version,
    about = "A markdown-driven bookmark manager"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Add {
        url: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        space: Option<String>,
    },
    List {
        #[arg(long = "json")]
        as_json: bool,
        #[arg(long)]
        space: Option<String>,
    },
    Search {
        query: String,
        #[arg(long = "json")]
        as_json: bool,
        #[arg(long)]
        space: Option<String>,
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
    Spaces {
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
    Import {
        file: PathBuf,
    },
    Rm {
        url: String,
    },
    Open {
        url: String,
        #[arg(long)]
        space: Option<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Alfred,
}

const EXIT_ALREADY_SAVED: u8 = 3;

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode, String> {
    match cli.command {
        Command::Add { url, title, space } => {
            let store_path = resolve_store_path().map_err(|e| e.to_string())?;
            let store = Store::new(store_path);
            let outcome =
                add(&store, &url, title.as_deref(), space.as_deref()).map_err(|e| e.to_string())?;
            Ok(report(&outcome))
        }
        Command::List { as_json, space } => {
            let store_path = resolve_store_path().map_err(|e| e.to_string())?;
            let store = Store::new(store_path);
            let bookmarks = list(&store, space.as_deref()).map_err(|e| e.to_string())?;
            let results: Vec<&StoredBookmark> = bookmarks.iter().collect();
            render(&results, as_json);
            Ok(ExitCode::SUCCESS)
        }
        Command::Search {
            query,
            as_json,
            space,
            format,
        } => {
            let config = Config::load().map_err(|e| e.to_string())?;
            let store = Store::new(&config.store);
            match format {
                Some(Format::Alfred) => {
                    let parsed = match space.as_deref() {
                        Some(flag) => alfred::AlfredQuery {
                            space: Some(flag),
                            query: &query,
                        },
                        None => {
                            alfred::parse_query(&query, |token| config.spaces.contains_key(token))
                        }
                    };
                    let bookmarks =
                        bookmarks_in_space(&store, parsed.space).map_err(|e| e.to_string())?;
                    let results = rank(&bookmarks, parsed.query);
                    println!(
                        "{}",
                        alfred::render(&results, config.default_space.as_deref())
                    );
                }
                None => {
                    let bookmarks =
                        bookmarks_in_space(&store, space.as_deref()).map_err(|e| e.to_string())?;
                    let results = rank(&bookmarks, &query);
                    render(&results, as_json);
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Spaces { format } => {
            let config = Config::load().map_err(|e| e.to_string())?;
            match format {
                Some(Format::Alfred) => {
                    println!(
                        "{}",
                        spaces::render_alfred(&config.spaces, config.default_space.as_deref())
                    );
                }
                None => {
                    for line in spaces::render_lines(&config.spaces) {
                        println!("{line}");
                    }
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Import { file } => {
            let store_path = resolve_store_path().map_err(|e| e.to_string())?;
            let store = Store::new(store_path);
            let summary = import(&store, &file).map_err(|e| e.to_string())?;
            println!(
                "Imported {}",
                quantity(summary.imported, "bookmark", "bookmarks")
            );
            println!(
                "Skipped {} and {}",
                quantity(summary.duplicates.len(), "duplicate", "duplicates"),
                quantity(
                    summary.unparseable,
                    "unparseable entry",
                    "unparseable entries"
                ),
            );
            if !summary.duplicates.is_empty() {
                println!("Duplicates skipped:");
                for dup in &summary.duplicates {
                    println!("  {}  {}", dup.title, dup.url);
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Rm { url } => {
            let store_path = resolve_store_path().map_err(|e| e.to_string())?;
            let store = Store::new(store_path);
            let removed = rm(&store, &url).map_err(|e| e.to_string())?;
            println!("Removed \"{}\"", removed.frontmatter.display_title());
            println!("  {}", removed.frontmatter.url);
            println!("  {}", removed.path.display());
            Ok(ExitCode::SUCCESS)
        }
        Command::Open { url, space } => {
            let config = Config::load().map_err(|e| e.to_string())?;
            let app_support = config::app_support_dir().map_err(|e| e.to_string())?;
            let store = Store::new(&config.store);
            let resolver = SpaceResolver {
                override_space: space.as_deref(),
                default_space: config.default_space.as_deref(),
                spaces: &config.spaces,
                app_support: &app_support,
                reuse_tab_prefixes: &config.reuse_tab_prefixes,
            };
            let opened =
                open(&store, &url, &resolver, &SystemLauncher).map_err(|e| e.to_string())?;
            let verb = match opened.via {
                OpenedVia::ExistingTab => "Switched to",
                OpenedVia::Launch => "Opening",
            };
            println!("{verb} \"{}\"", opened.bookmark.frontmatter.display_title());
            println!("  {}", opened.bookmark.frontmatter.url);
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn quantity(n: usize, singular: &str, plural: &str) -> String {
    format!("{n} {}", if n == 1 { singular } else { plural })
}

fn render(results: &[&StoredBookmark], as_json: bool) {
    if as_json {
        println!("{}", json::render(results));
    } else {
        for bookmark in results {
            println!("{}", render_line(bookmark));
        }
    }
}

fn report(outcome: &AddOutcome) -> ExitCode {
    match outcome {
        AddOutcome::Created(b) => {
            println!("Saved ✓ {}", b.title);
            ExitCode::SUCCESS
        }
        AddOutcome::Matched(b) => {
            println!("Already saved: {}", b.title);
            ExitCode::from(EXIT_ALREADY_SAVED)
        }
    }
}
