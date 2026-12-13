use std::io;

// Convert Julia project compat notation to the inclusive registry ranges that
// the provider already uses. Each comma-delimited clause contributes a union.
pub(super) fn project_ranges(spec: &str) -> io::Result<Vec<String>> {
    clauses(spec).map(|ranges| ranges.iter().map(Clause::registry).collect())
}

pub(super) enum Clause {
    Single(Vec<u32>),
    Range(Vec<u32>, Vec<u32>),
    LessThan(Vec<u32>),
}

impl Clause {
    fn registry(&self) -> String {
        match self {
            Self::Single(v) => label(v),
            Self::Range(lo, hi) => format!("{}-{}", label(lo), label(hi)),
            Self::LessThan(hi) => format!("0-{}", label(hi)),
        }
    }
}

pub(super) fn clauses(spec: &str) -> io::Result<Vec<Clause>> {
    spec.split(',')
        .map(|clause| {
            parse_clause(clause.trim()).ok_or_else(|| {
                io::Error::other(format!(
                    "invalid Julia project compatibility range {spec:?}"
                ))
            })
        })
        .collect()
}

fn digits(s: &str) -> Option<Vec<u32>> {
    let result = s
        .strip_prefix('v')
        .unwrap_or(s)
        .split('.')
        .map(|p| {
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                None
            } else {
                p.parse().ok()
            }
        })
        .collect::<Option<Vec<_>>>()?;
    (result.len() <= 3).then_some(result)
}
pub(super) fn label(numbers: &[u32]) -> String {
    if numbers.is_empty() {
        return "*".into();
    }
    numbers
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(".")
}
fn parse_clause(s: &str) -> Option<Clause> {
    let words: Vec<_> = s.split_whitespace().collect();
    if let [lo, "-", hi] = words.as_slice() {
        return Some(Clause::Range(digits(lo)?, digits(hi)?));
    }
    let op = [">=", "≥", "<", "=", "^", "~"]
        .into_iter()
        .find(|op| s.starts_with(op))
        .unwrap_or("");
    let tail = &s[op.len()..];
    let input = if ["^", "~", ""].contains(&op) {
        tail
    } else {
        tail.trim_start()
    };
    let parts = digits(input)?;
    let mut lower = [0; 3];
    lower[..parts.len()].copy_from_slice(&parts);
    if parts.len() == 3 && lower == [0; 3] {
        return None;
    }
    match op {
        "=" => Some(Clause::Single(lower.to_vec())),
        "≥" | ">=" => Some(Clause::Range(lower.to_vec(), Vec::new())),
        "<" => {
            let i = lower.iter().rposition(|v| *v != 0)?;
            lower[i] -= 1;
            Some(Clause::LessThan(lower[..=i].to_vec()))
        }
        _ => {
            let precision = if op == "~" {
                parts.len().min(2)
            } else {
                parts
                    .iter()
                    .position(|v| *v != 0)
                    .map_or(parts.len(), |i| i + 1)
            };
            let upper = lower[..precision].to_vec();
            if lower[precision..].iter().all(|v| *v == 0) {
                Some(Clause::Single(upper))
            } else {
                Some(Clause::Range(lower.to_vec(), upper))
            }
        }
    }
}
