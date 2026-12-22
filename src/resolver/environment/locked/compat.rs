use super::Release;
use crate::resolver::compat::{Clause, clauses, label};
use std::io;

struct Range {
    lo: Vec<u32>,
    hi: Vec<u32>,
}

fn padded(bound: &[u32], fill: u32) -> [u32; 3] {
    let mut value = [fill; 3];
    value[..bound.len()].copy_from_slice(bound);
    value
}

impl Range {
    fn new(clause: Clause) -> Self {
        let (mut lo, hi) = match clause {
            Clause::Single(v) => (v.clone(), v),
            Clause::LessThan(hi) => (vec![0, 0, 0], hi),
            Clause::Range(lo, hi) => (lo, hi),
        };
        if padded(&lo, 0) == padded(&hi, 0) {
            lo.clone_from(&hi);
        }
        Self { lo, hi }
    }

    fn joins(&self, next: &Self) -> bool {
        if padded(&self.hi, u32::MAX) >= padded(&next.lo, 0) {
            return true;
        }
        // Pkg joins adjacent endpoints only at the same precision.
        match (self.hi.split_last(), next.lo.split_last()) {
            (Some((a, prefix)), Some((b, other))) => {
                prefix == other && a.checked_add(1) == Some(*b)
            }
            _ => false,
        }
    }

    fn render(&self) -> String {
        if padded(&self.lo, 0) == padded(&self.hi, 0) {
            label(&self.hi)
        } else if self.hi.is_empty() {
            format!("{} - *", label(&padded(&self.lo, 0)))
        } else {
            format!("{} - {}", label(&self.lo), label(&self.hi))
        }
    }
}

pub(super) struct VersionSpec(Vec<Range>);

impl VersionSpec {
    pub(super) fn parse(spec: &str) -> io::Result<Self> {
        Ok(Self::normalize(
            clauses(spec)?.into_iter().map(Range::new).collect(),
        ))
    }

    pub(super) fn intersect(&mut self, other: &Self) {
        let mut ranges = Vec::new();
        for a in &self.0 {
            for b in &other.0 {
                let lo = (&a.lo).max(&b.lo);
                let hi = [&a.hi, &b.hi]
                    .into_iter()
                    .min_by_key(|bound| padded(bound, u32::MAX))
                    .unwrap();
                ranges.push(Range::new(Clause::Range(lo.clone(), hi.clone())));
            }
        }
        *self = Self::normalize(ranges);
    }

    fn normalize(mut ranges: Vec<Range>) -> Self {
        ranges.sort_by(|a, b| a.lo.cmp(&b.lo));
        let mut merged: Vec<Range> = Vec::new();
        for range in ranges {
            if padded(&range.lo, 0) > padded(&range.hi, u32::MAX) {
                continue;
            }
            if let Some(last) = merged.last_mut().filter(|last| last.joins(&range)) {
                if padded(&last.hi, u32::MAX) < padded(&range.hi, u32::MAX) {
                    last.hi = range.hi;
                }
            } else {
                merged.push(range);
            }
        }
        Self(merged)
    }

    pub(super) fn check(&self, name: &str, version: &Release) -> io::Result<()> {
        if self
            .0
            .iter()
            .any(|r| padded(&r.lo, 0) <= version.core && version.core <= padded(&r.hi, u32::MAX))
        {
            return Ok(());
        }
        Err(io::Error::other(format!(
            "{name} {version} does not satisfy [compat] {}",
            self.canonical()
        )))
    }

    pub(super) fn canonical(&self) -> String {
        match self.0.as_slice() {
            [] => "∅".into(),
            [one] => one.render(),
            many => format!(
                "[{}]",
                many.iter()
                    .map(Range::render)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }
}

pub(in crate::resolver) fn narrow_compat(
    name: &str,
    old: &str,
    requested: &str,
) -> io::Result<bool> {
    let mut shared = VersionSpec::parse(old)?;
    let prior = shared.canonical();
    let requested = VersionSpec::parse(requested)?;
    shared.intersect(&requested);
    let overlap = shared.canonical();
    if overlap == prior {
        Ok(false)
    } else if overlap == requested.canonical() && !shared.0.is_empty() {
        Ok(true)
    } else {
        Err(io::Error::other(format!(
            "{name}: requested range conflicts with existing [compat] {old:?}"
        )))
    }
}
