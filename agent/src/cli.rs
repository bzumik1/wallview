const USAGE: &str = "usage: wallview-agent
       wallview-agent compare-versions <a> <b>
       wallview-agent radio-check
       wallview-agent redact
       wallview-agent --help | --version

Without an argument it runs the panel's Home Assistant agent, one per system.
compare-versions prints lt, eq or gt, radio-check measures the radio's flow control lines
and redact filters standard input; none of them needs the agent to run.";

#[derive(Debug, PartialEq, Eq)]
pub enum Invocation<'a> {
    Agent,
    CompareVersions(&'a [String]),
    RadioCheck(&'a [String]),
    Redact,
    Help,
    Version,
    Unknown(&'a str),
}

pub fn parse(arguments: &[String]) -> Invocation<'_> {
    let Some(first) = arguments.first() else {
        return Invocation::Agent;
    };
    let rest = &arguments[1..];
    match first.as_str() {
        "compare-versions" => Invocation::CompareVersions(rest),
        "radio-check" => Invocation::RadioCheck(rest),
        "redact" => Invocation::Redact,
        "--help" | "-h" => Invocation::Help,
        "--version" | "-V" => Invocation::Version,
        other => Invocation::Unknown(other),
    }
}

pub fn help() -> i32 {
    println!("{USAGE}");
    0
}

pub fn version() -> i32 {
    println!("wallview-agent {}", env!("CARGO_PKG_VERSION"));
    0
}

pub fn unknown(argument: &str) -> i32 {
    eprintln!("wallview-agent: unknown argument '{argument}'\n{USAGE}");
    2
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn no_argument_runs_the_agent() {
        assert_eq!(parse(&[]), Invocation::Agent);
    }

    #[test]
    fn the_subcommands_keep_their_arguments() {
        let versions = arguments(&["2026.12.2", "2026.12.1"]);
        assert_eq!(parse(&[&["compare-versions".to_string()][..], &versions].concat()), Invocation::CompareVersions(&versions));
        assert_eq!(parse(&arguments(&["radio-check"])), Invocation::RadioCheck(&[]));
        assert_eq!(parse(&arguments(&["redact"])), Invocation::Redact);
    }

    #[test]
    fn help_and_version_have_long_and_short_forms() {
        for flag in ["--help", "-h"] {
            assert_eq!(parse(&arguments(&[flag])), Invocation::Help);
        }
        for flag in ["--version", "-V"] {
            assert_eq!(parse(&arguments(&[flag])), Invocation::Version);
        }
    }

    #[test]
    fn anything_else_is_unknown() {
        for argument in ["--halp", "-x", "start", "", "Redact"] {
            assert_eq!(parse(&arguments(&[argument, "--help"])), Invocation::Unknown(argument));
        }
    }
}
