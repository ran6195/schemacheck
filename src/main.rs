//! CLI entrypoint for `schemacheck`.

use std::process::ExitCode;

use clap::Parser;
use tracing_subscriber::EnvFilter;

use schemacheck::cli::{AuditConfig, CliArgs, Command, DiffArgs, OutputFormat};
use schemacheck::{diff, report, run_audit, should_fail};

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
            match config.output_format {
                OutputFormat::Text => {
                    if let Some(cfg_path) = &config.loaded_config_path {
                        println!("Config: {}", cfg_path.display());
                    }
                    report::print_terminal_summary(&audit_report);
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
