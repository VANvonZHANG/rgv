use std::any::Any;
use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{HashMap, hash_map::Entry};
use std::fmt::{self, Display};
use std::io;

use ::resolvo::{
    Candidates, Condition, ConditionId, Dependencies, DependencyProvider, Interner,
    KnownDependencies, NameId, Problem, SolvableId, Solver, SolverCache, StringId,
    UnsolvableOrCancelled, VersionSetId, VersionSetUnionId,
    utils::{Pool, VersionSet},
};

use super::{LockKind, Requirements, SolveGraph, SolveTask, Version};

#[derive(Debug)]
pub(super) enum SolveError {
    Conflict(String),
    Metadata(io::Error),
}

impl Display for SolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict(message) => f.write_str(message),
            Self::Metadata(error) => error.fmt(f),
        }
    }
}

#[derive(Clone, Eq, Hash, PartialEq)]
struct Allowed {
    ranges: Vec<[usize; 2]>,
    compat: String,
}

impl VersionSet for Allowed {
    type V = Version;
}

struct Domain {
    name: String,
    candidates: Candidates,
}

enum Attempt {
    Preserve,
    Favor,
}

struct JuliaProvider<'a> {
    task: &'a SolveTask,
    attempt: Attempt,
    pool: Pool<Allowed>,
    domains: RefCell<HashMap<NameId, Domain>>,
    failure: RefCell<Option<io::Error>>,
}

impl<'a> JuliaProvider<'a> {
    fn new(task: &'a SolveTask, attempt: Attempt) -> Self {
        Self {
            task,
            attempt,
            pool: Pool::new(),
            domains: RefCell::default(),
            failure: RefCell::default(),
        }
    }

    fn requirements(&self, input: &Requirements) -> io::Result<KnownDependencies> {
        let mut result = KnownDependencies::default();
        for edge in &input.edges {
            let uuid = &edge.package.uuid;
            let name = self.pool.intern_package_name(uuid);
            if let Entry::Vacant(entry) = self.domains.borrow_mut().entry(name) {
                let releases = self.task.registry.borrow_mut().versions(uuid)?;
                let candidates = releases
                    .versions
                    .into_iter()
                    .enumerate()
                    .map(|(i, label)| {
                        self.pool.intern_solvable(
                            name,
                            Version {
                                ordinal: i + 1,
                                label,
                            },
                        )
                    })
                    .collect();
                let mut candidates = Candidates {
                    candidates,
                    ..Default::default()
                };
                let mut display = edge.package.name.clone();
                if let Some(lock) = self.task.preferred_lock(&edge.package) {
                    let version = &lock.version;
                    let prior = candidates
                        .candidates
                        .iter()
                        .copied()
                        .find(|&id| &self.pool.resolve_solvable(id).record.label == version);
                    if let LockKind::Pinned { tree } = &lock.kind {
                        display = format!("{display} [{uuid}] (pinned to {version})");
                        let pinned = prior.filter(|&id| {
                            tree.as_ref().is_none_or(|expected| {
                                self.task
                                    .registry
                                    .borrow()
                                    .tree(uuid, self.ordinal(id))
                                    .is_some_and(|actual| actual.eq_ignore_ascii_case(expected))
                            })
                        });
                        if pinned.is_none() {
                            display.push_str(if prior.is_none() {
                                " (release unavailable)"
                            } else {
                                " (pinned git-tree-sha1 unavailable)"
                            });
                            candidates.candidates.clear();
                        }
                        candidates.locked = pinned;
                    } else {
                        match self.attempt {
                            Attempt::Preserve if prior.is_none() => candidates.candidates.clear(),
                            Attempt::Preserve => candidates.locked = prior,
                            Attempt::Favor => candidates.favored = prior,
                        }
                    }
                }
                entry.insert(Domain {
                    name: display,
                    candidates,
                });
            }
            let allowed = Allowed {
                ranges: edge.ranges.clone(),
                compat: edge.compat.clone(),
            };
            let set = self.pool.intern_version_set(name, allowed);
            if edge.optional {
                result.constrains.push(set);
            } else {
                result.requirements.push(set.into());
            }
        }
        Ok(result)
    }

    fn dependencies(&self, id: SolvableId) -> io::Result<KnownDependencies> {
        let candidate = self.pool.resolve_solvable(id);
        let uuid = self.pool.resolve_package_name(candidate.name);
        let input = self
            .task
            .registry
            .borrow_mut()
            .dependencies(uuid, candidate.record.ordinal)?;
        self.requirements(&input)
    }

    fn ordinal(&self, id: SolvableId) -> usize {
        self.pool.resolve_solvable(id).record.ordinal
    }
}

impl Interner for JuliaProvider<'_> {
    type NameId = NameId;
    type SolvableId = SolvableId;

    fn display_solvable(&self, id: SolvableId) -> impl Display + '_ {
        &self.pool.resolve_solvable(id).record
    }

    fn display_name(&self, name: NameId) -> impl Display + '_ {
        let domains = self.domains.borrow();
        let label = &domains[&name].name;
        if domains
            .iter()
            .any(|(&other, domain)| other != name && domain.name == *label)
        {
            format!("{label} [{}]", self.pool.resolve_package_name(name))
        } else {
            label.clone()
        }
    }

    fn display_version_set(&self, id: VersionSetId) -> impl Display + '_ {
        &self.pool.resolve_version_set(id).compat
    }

    fn display_string(&self, id: StringId) -> impl Display + '_ {
        self.pool.resolve_string(id)
    }

    fn version_set_name(&self, id: VersionSetId) -> NameId {
        self.pool.resolve_version_set_package_name(id)
    }

    fn solvable_name(&self, id: SolvableId) -> NameId {
        self.pool.resolve_solvable(id).name
    }

    fn version_sets_in_union(&self, id: VersionSetUnionId) -> impl Iterator<Item = VersionSetId> {
        self.pool.resolve_version_set_union(id)
    }

    fn resolve_condition(&self, id: ConditionId) -> Condition {
        self.pool.resolve_condition(id).clone()
    }
}

impl DependencyProvider for JuliaProvider<'_> {
    async fn get_candidates(&self, name: NameId) -> Option<Candidates> {
        Some(self.domains.borrow().get(&name)?.candidates.clone())
    }

    async fn filter_candidates(
        &self,
        candidates: &[SolvableId],
        set: VersionSetId,
        inverse: bool,
    ) -> Vec<SolvableId> {
        let allowed = self.pool.resolve_version_set(set);
        candidates
            .iter()
            .copied()
            .filter(|&id| {
                let ordinal = self.ordinal(id);
                let matches = allowed
                    .ranges
                    .iter()
                    .any(|&[first, last]| (first..=last).contains(&ordinal));
                matches != inverse
            })
            .collect()
    }

    async fn sort_candidates(&self, _: &SolverCache<Self>, ids: &mut [SolvableId]) {
        ids.sort_by_key(|&id| Reverse(self.ordinal(id)));
    }

    async fn get_dependencies(&self, id: SolvableId) -> Dependencies {
        match self.dependencies(id) {
            Ok(dependencies) => Dependencies::Known(dependencies),
            Err(error) => {
                let package = self.display_merged_solvables(&[id]);
                let error = io::Error::new(error.kind(), format!("{package}: {error}"));
                let reason = self.pool.intern_string(error.to_string());
                self.failure.borrow_mut().get_or_insert(error);
                Dependencies::Unknown(reason)
            }
        }
    }

    fn should_cancel_with_value(&self) -> Option<Box<dyn Any>> {
        self.failure
            .borrow()
            .as_ref()
            .map(|_| Box::new(()) as Box<dyn Any>)
    }
}

impl SolveTask {
    pub(super) fn solve_resolvo(&self) -> Result<SolveGraph, SolveError> {
        if self
            .locked
            .iter()
            .any(|lock| lock.kind == LockKind::Ordinary)
        {
            match self.resolvo_attempt(Attempt::Preserve) {
                Err(SolveError::Conflict(_)) => {}
                result => return result,
            }
        }
        self.resolvo_attempt(Attempt::Favor)
    }

    fn resolvo_attempt(&self, attempt: Attempt) -> Result<SolveGraph, SolveError> {
        let provider = JuliaProvider::new(self, attempt);
        let roots = provider
            .requirements(&self.dependencies)
            .map_err(SolveError::Metadata)?;
        let problem = Problem::new()
            .requirements(roots.requirements)
            .constraints(roots.constrains);
        let mut solver = Solver::new(provider);
        let result = solver.solve(problem);
        let provider = solver.provider();
        // A failing callback can end the search before the next cancellation check.
        if let Some(error) = provider.failure.take() {
            return Err(SolveError::Metadata(error));
        }
        let ids = match result {
            Ok(ids) => ids,
            Err(UnsolvableOrCancelled::Unsolvable(conflict)) => {
                return Err(SolveError::Conflict(format!(
                    "no compatible dependency resolution for Julia {}\n{}",
                    self.julia,
                    conflict.display_user_friendly(&solver)
                )));
            }
            Err(UnsolvableOrCancelled::Cancelled(_)) => {
                unreachable!("only metadata failures cancel")
            }
        };
        let selected = ids
            .into_iter()
            .map(|id| {
                let uuid = provider
                    .pool
                    .resolve_package_name(provider.solvable_name(id));
                (uuid.clone(), provider.ordinal(id))
            })
            .collect();
        self.graph(selected).map_err(SolveError::Metadata)
    }
}

#[test]
fn stable_candidates_partition_by_julia_compat() -> io::Result<()> {
    use super::{
        environment,
        tests::{CORE, fixture},
        versions::Release,
    };
    use ::resolvo::{
        Requirement,
        runtime::{AsyncRuntime, NowOrNeverRuntime},
    };
    let dir = tempfile::tempdir()?;
    let registry = fixture(dir.path())?;
    std::fs::write(dir.path().join("Project.toml"), "[deps]\n")?;
    let task = environment::load(
        dir.path(),
        &Release::parse("1.13.2")?,
        registry,
        Some("CoreLib@1"),
        None,
    )?;
    let provider = JuliaProvider::new(&task, Attempt::Favor);
    let roots = provider.requirements(&task.dependencies)?;
    let name = provider.pool.intern_package_name(CORE);
    let set = roots
        .requirements
        .iter()
        .find_map(|root| match root.requirement {
            Requirement::Single(set) if provider.version_set_name(set) == name => Some(set),
            _ => None,
        })
        .unwrap();
    let candidates = || {
        NowOrNeverRuntime
            .block_on(provider.get_candidates(name))
            .unwrap()
            .candidates
    };
    let ids = candidates();
    provider.requirements(&task.dependencies)?;
    assert_eq!(candidates(), ids);
    let filtered = |inverse| {
        NowOrNeverRuntime
            .block_on(provider.filter_candidates(&ids, set, inverse))
            .into_iter()
            .map(|id| provider.display_merged_solvables(&[id]).to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(filtered(false), ["CoreLib 1.0.0", "CoreLib 1.1.0"]);
    assert_eq!(filtered(true), ["CoreLib 2.0.0"]);
    Ok(())
}
