use regex::Regex;
use std::{fmt, io, sync::LazyLock};

fn invalid(value: &str) -> io::Error {
    io::Error::other(format!(
        "invalid Julia version or registry range: {value:?}"
    ))
}

// Julia compares numeric build identifiers numerically (notably JLL +2 and +10).
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Identifier {
    Empty,
    Number(u64),
    Text(String),
}

impl fmt::Display for Identifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => Ok(()),
            Self::Number(n) => write!(f, "{n}"),
            Self::Text(s) => f.write_str(s),
        }
    }
}

fn identifiers(input: Option<&str>) -> io::Result<Vec<Identifier>> {
    let Some(input) = input else {
        return Ok(Vec::new());
    };
    input
        .split('.')
        .map(|part| {
            if part.is_empty() {
                Ok(Identifier::Empty)
            } else if part.bytes().all(|b| b.is_ascii_digit()) {
                part.parse()
                    .map(Identifier::Number)
                    .map_err(|_| invalid(input))
            } else {
                Ok(Identifier::Text(part.into()))
            }
        })
        .collect()
}

// Field order mirrors Base.isless(::VersionNumber, ::VersionNumber).
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Release {
    pub core: [u32; 3],
    stable: bool,
    pre: Vec<Identifier>,
    upper_build: bool,
    build: Vec<Identifier>,
}

impl Release {
    pub fn parse_exact(raw: &str) -> io::Result<Self> {
        let version = Self::parse(raw)?;
        let [major, minor, patch] = version.core;
        if raw != format!("{major}.{minor}.{patch}") {
            return Err(io::Error::other(format!(
                "expected an exact stable version such as 1.12.7, got {raw:?}"
            )));
        }
        Ok(version)
    }

    pub fn parse(s: &str) -> io::Result<Self> {
        static FORMAT: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
            r"(?i)^v?([0-9]+)(?:\.([0-9]+))?(?:\.([0-9]+))?(?:(-)|-?([a-z][0-9a-z-]*(?:\.[0-9a-z-]+)*)|-([0-9a-z-]+(?:\.[0-9a-z-]+)*))?(?:\+([0-9a-z-]*(?:\.[0-9a-z-]+)*))?$"
        ).unwrap()
        });
        let m = FORMAT.captures(s).ok_or_else(|| invalid(s))?;
        let mut core = [0; 3];
        for (i, v) in core.iter_mut().enumerate() {
            if let Some(n) = m.get(i + 1) {
                *v = n.as_str().parse().map_err(|_| invalid(s))?;
            }
        }
        let pre = identifiers(if m.get(4).is_some() {
            Some("")
        } else {
            m.get(5).or(m.get(6)).map(|v| v.as_str())
        })?;
        let build = identifiers(m.get(7).map(|v| v.as_str()))?;
        Ok(Self {
            core,
            stable: pre.is_empty(),
            pre,
            upper_build: build == [Identifier::Empty],
            build,
        })
    }
}

impl fmt::Display for Release {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c] = self.core;
        write!(f, "{a}.{b}.{c}")?;
        for (prefix, ids) in [('-', &self.pre), ('+', &self.build)] {
            for (i, id) in ids.iter().enumerate() {
                write!(f, "{}{id}", if i == 0 { prefix } else { '.' })?;
            }
        }
        Ok(())
    }
}

// Registry bounds use inclusive, precision-aware prefixes. They differ from
// project [compat], whose shorthand is expanded by the compat module.
#[derive(Clone, Debug)]
pub(super) struct Interval {
    lower: [u32; 3],
    upper: [u32; 3],
}

impl Interval {
    pub fn parse(s: &str) -> io::Result<Self> {
        fn bound(value: &str, pad: u32) -> io::Result<[u32; 3]> {
            let value = value.trim();
            let mut result = [pad; 3];
            if value != "*" {
                for (i, part) in value.trim_start_matches('v').split('.').enumerate() {
                    *result.get_mut(i).ok_or_else(|| invalid(value))? =
                        part.parse().map_err(|_| invalid(value))?;
                }
            }
            Ok(result)
        }
        let (lo, hi) = s.split_once('-').unwrap_or((s, s));
        Ok(Self {
            lower: bound(lo, 0)?,
            upper: bound(hi, u32::MAX)?,
        })
    }

    pub fn contains(&self, v: &Release) -> bool {
        self.lower <= v.core && v.core <= self.upper
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_bounds_use_the_precision_of_each_endpoint() {
        let range = Interval::parse("0.2.3 - 1.4").unwrap();
        for (v, allowed) in [
            ("0.2.2", false),
            ("0.2.3", true),
            ("1.4.99+10", true),
            ("1.5.0", false),
        ] {
            assert_eq!(range.contains(&Release::parse(v).unwrap()), allowed);
        }
        let exact = Interval::parse("0.2.3").unwrap();
        assert!(!exact.contains(&Release::parse("0.2.4").unwrap()));
    }

    #[test]
    fn julia_orders_prereleases_and_jll_builds() {
        let sorted = [
            "1.0.0-",
            "1.0.0-rc.2",
            "1.0.0-rc.10",
            "1.0.0",
            "1.0.0+2",
            "1.0.0+10",
            "1.0.0+",
        ];
        let releases: Vec<_> = sorted.iter().map(|v| Release::parse(v).unwrap()).collect();
        assert!(releases.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(
            Release::parse("v1.0rc.1").unwrap().to_string(),
            "1.0.0-rc.1"
        );
    }
}
