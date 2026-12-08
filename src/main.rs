//! CLI entrypoint for `schemacheck`.

use std::process::ExitCode;

use clap::Parser;
use tracing_subscriber::EnvFilter;

use schemacheck::cli::{AuditConfig, CliArgs, OutputFormat};
use schemacheck::{report, run_audit, should_fail};

#[tokio::main]
async fn main() -> ExitCode {
    let args = CliArgs::parse();

    let default_level = if args.verbose { "debug" } else { "warn" };
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_level));
    tracing_subscriber::fmt().with_env_filter(filter).init();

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
