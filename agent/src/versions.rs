use std::cmp::Ordering;

const DEV: u8 = 0;
const BETA: u8 = 1;
const RELEASE: u8 = 2;

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Version {
    year: u64,
    month: u64,
    release: u64,
    phase: u8,
    iteration: u64,
}

fn number(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) || (text.len() > 1 && text.starts_with('0')) {
        return None;
    }
    text.parse().ok()
}

fn parse(text: &str) -> Option<Version> {
    let mut parts = text.splitn(3, '.');
    let year = parts.next()?;
    let month = parts.next()?;
    let rest = parts.next()?;
    if year.len() != 4 || month.len() > 2 {
        return None;
    }
    let (release, phase, iteration) = if let Some((release, dev)) = rest.split_once(".dev") {
        (release, DEV, number(dev)?)
    } else if let Some((release, beta)) = rest.split_once('b') {
        (release, BETA, number(beta)?)
    } else {
        (rest, RELEASE, 0)
    };
    Some(Version {
        year: number(year)?,
        month: number(month)?,
        release: number(release)?,
        phase,
        iteration,
    })
}

pub fn compare(first: &str, second: &str) -> Option<Ordering> {
    Some(parse(first)?.cmp(&parse(second)?))
}

pub fn command(arguments: &[String]) -> i32 {
    let [first, second] = arguments else {
        eprintln!("usage: wallview-agent compare-versions <a> <b>");
        return 2;
    };
    match compare(first, second) {
        Some(ordering) => {
            println!(
                "{}",
                match ordering {
                    Ordering::Less => "lt",
                    Ordering::Equal => "eq",
                    Ordering::Greater => "gt",
                }
            );
            0
        }
        None => {
            eprintln!("wallview-agent: '{first}' and '{second}' must both have the form YYYY.MM.N, YYYY.MM.NbN or YYYY.MM.N.devN");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_every_awesomeversion_vector() {
        let mut checked = 0;
        for line in include_str!("../version-vectors.txt").lines() {
            let fields: Vec<&str> = line.split(' ').collect();
            assert_eq!(fields.len(), 3, "malformed vector: {line}");
            let expected = match fields[2] {
                "lt" => Ordering::Less,
                "eq" => Ordering::Equal,
                "gt" => Ordering::Greater,
                other => panic!("unknown relation {other} in {line}"),
            };
            assert_eq!(compare(fields[0], fields[1]), Some(expected), "{line}");
            checked += 1;
        }
        assert!(checked > 1000, "only {checked} vectors");
    }

    #[test]
    fn orders_betas_of_two_digit_releases_like_every_beta() {
        assert_eq!(compare("2026.12.10b1", "2026.12.10"), Some(Ordering::Less));
        assert_eq!(compare("2026.12.10b1", "2026.12.10b2"), Some(Ordering::Less));
        assert_eq!(compare("2026.12.10.dev3", "2026.12.10b0"), Some(Ordering::Less));
    }

    #[test]
    fn refuses_other_shapes() {
        for text in [
            "",
            "2026.12",
            "2026.12.1.0",
            "2026.01.1",
            "2026.02.3",
            "2026.12.01",
            "2026.12.1.dev",
            "2026.12.1.dev03",
            "2026.12.1b",
            "2026.12.1b01",
            "2026.12.1rc1",
            "2026.12.1b1.dev1",
            "2026.12.1B1",
            "26.12.1",
            "02026.12.1",
            "2026.123.1",
            "v2026.12.1",
            "2026.12.1 ",
            "2026.12.99999999999999999999",
        ] {
            assert_eq!(compare(text, "2026.12.1"), None, "{text:?}");
            assert_eq!(compare("2026.12.1", text), None, "{text:?}");
        }
    }

    #[test]
    fn command_prints_the_relation_and_fails_on_other_shapes() {
        let arguments = |a: &str, b: &str| vec![a.to_string(), b.to_string()];
        assert_eq!(command(&arguments("2026.12.1", "2026.12.1")), 0);
        assert_eq!(command(&arguments("2026.12", "2026.12.1")), 1);
        assert_eq!(command(&[]), 2);
    }
}
