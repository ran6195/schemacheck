//! CLI entrypoint for `schemacheck`.

use std::process::ExitCode;

use clap::Parser;
use tracing_subscriber::EnvFilter;

use schemacheck::cli::{AuditConfig, CliArgs, Command, DiffArgs, OutputFormat};
use schemacheck::{diff, fix, report, run_audit, should_fail};

#[tokio::main]
async fn main() -> ExitCode {
    let args = CliArgs::parse();

    let default_level = if args.verbose { "debug" } else { "warn" };
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_level));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    if let Some(Command::Diff(diff_args)) = &args.command {
        return run_diff_cli(diff_args);
    }

    let config = match AuditConfig::from_cli(&args) {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
    };

    match run_audit(&config).await {
        Ok(audit_report) => {
            if !config.quiet {
                match config.output_format {
                    OutputFormat::Text => {
                        if let Some(cfg_path) = &config.loaded_config_path {
                            println!("Config: {}", cfg_path.display());
                        }
                        if let Some(copy_dst) = &config.copy_to
                            && !config.fix.dry_run
                        {
                            println!("Copied workspace to: {}", copy_dst.display());
                        }
                        if let Some(fix_sum) = &audit_report.fix_summary {
                            fix::print_fix_summary(fix_sum);
                            println!();
                        }
                        let show_details = config.output_report_dir.is_none() || config.verbose;
                        report::print_terminal_summary(&audit_report, show_details);
                        let suggested_pages: Vec<_> = audit_report
                            .pages
                            .iter()
                            .filter_map(|p| p.suggested_jsonld.as_ref().map(|s| (p, s)))
                            .collect();
                        if let Some(dir) = &audit_report.suggestions_dir {
                            println!(
                                "\nJSON-LD suggestions written to: {} ({} files)",
                                dir,
                                suggested_pages.len()
                            );
                        } else if !suggested_pages.is_empty() {
                            println!(
                                "\nJSON-LD suggestions generated for {} page(s):",
                                suggested_pages.len()
                            );
                            if suggested_pages.len() == 1 {
                                let (page, sug) = suggested_pages[0];
                                println!("\n--- Suggested JSON-LD for {} ---", page.url);
                                for c in &sug.changes {
                                    println!("  • {c}");
                                }
                                for n in &sug.manual_notes {
                                    println!("  ! {n}");
                                }
                                println!("\n{}", sug.html_snippet);
                            } else {
                                println!(
                                    "  (use `--suggest-dir <DIR>` or `-o <DIR>` to export per-page .jsonld.html files)"
                                );
                            }
                        }
                        if let Some(dir) = &config.output_report_dir {
                            println!(
                                "\nReports written to: {}/schema-report.json and {}/schema-report.html",
                                dir.display(),
                                dir.display()
                            );
                        }
                    }
                    OutputFormat::Json => match serde_json::to_string_pretty(&audit_report) {
                        Ok(json) => println!("{json}"),
                        Err(err) => {
                            eprintln!("error: failed to serialize JSON report: {err}");
                            return ExitCode::from(2);
                        }
                    },
                }
            }
            if should_fail(&audit_report, config.fail_on) {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::from(2)
        }
    }
}

fn run_diff_cli(args: &DiffArgs) -> ExitCode {
    let before = match diff::load_report_file(&args.before) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
    };
    let after = match diff::load_report_file(&args.after) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
    };

    let result = diff::diff_reports(&before, &after);

    match args.format {
        OutputFormat::Text => diff::print_diff_summary(&result),
        OutputFormat::Json => match serde_json::to_string_pretty(&result) {
            Ok(json) => println!("{json}"),
            Err(err) => {
                eprintln!("error: failed to serialize diff JSON: {err}");
                return ExitCode::from(2);
            }
        },
    }

    if diff::should_fail_diff(&result, args.fail_on) {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}
