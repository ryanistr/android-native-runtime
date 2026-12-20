use crate::error::CliError;

#[derive(Debug, Clone)]
pub struct ParsedArgs {
    pub json: bool,
    pub positionals: Vec<String>,
    pub raw_after_dash_dash: Vec<String>,
}

/// Extracts `--json` from anywhere before `--` and returns remaining arguments.
pub fn preprocess_args<I>(args: I) -> ParsedArgs
where
    I: IntoIterator<Item = String>,
{
    let mut json = false;
    let mut positionals = Vec::new();
    let mut raw_after_dash_dash = Vec::new();
    let mut seen_dash_dash = false;

    for arg in args {
        if seen_dash_dash {
            raw_after_dash_dash.push(arg);
            continue;
        }
        if arg == "--" {
            seen_dash_dash = true;
            continue;
        }
        if arg == "--json" {
            json = true;
            continue;
        }
        positionals.push(arg);
    }

    ParsedArgs {
        json,
        positionals,
        raw_after_dash_dash,
    }
}

pub fn require_flag_value(args: &[String], idx: &mut usize, flag: &str) -> Result<String, CliError> {
    *idx += 1;
    args.get(*idx)
        .cloned()
        .ok_or_else(|| CliError::Validation(format!("missing value for {flag}")))
}
