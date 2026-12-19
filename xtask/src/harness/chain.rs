//! The installed-disk chain cut into independent segments (CI, 18.12).
//!
//! On one runner the piece «`iso-install` + everything that boots its disk»
//! (about 136 scenarios) does not fit into GitHub's 6 hours (cloud run
//! 50159771223: 35 done, the rest never ran). Here it is split three ways:
//!
//! - **base** (`--segment base`): the scenarios that make the disk every
//!   segment starts from - the installer and what has to happen on the disk
//!   once (`base` lines of the groups file). CI packs the disk after them
//!   (`build/target-<arch>-<profile>.img`) into an artifact.
//! - **segments** (`--segment K/N`): the rest of the piece, N parts, each run
//!   on its own runner from a fresh copy of that disk. Scenarios that need
//!   the state an earlier one left (`persist` after `write`, the `update-*`
//!   sequence, ...) or share a heavy package installed once are kept
//!   together by `group` lines; groups and the remaining single scenarios go,
//!   longest first, to the least loaded segment (seconds from `--durations`).
//!   Inside a segment the runs keep the declaration order, so a segment is
//!   always a subsequence of the old chain.
//! - **the rest** (`--shard K/N` with `--chain-groups`): the plan without that
//!   piece, sharded as before.
//!
//! The groups file (`.github/ci/chain-groups.txt`):
//!
//! ```text
//! # comment
//! base iso-install iso-installed-pkgs
//! group write persist
//! + more names of the same group (continuation)
//! apart a b c          # pairwise: never in one segment
//! apart a b | c d e    # a and b each apart from each of c, d, e
//! noafter a b | c d e  # c, d, e never after a or b in one segment
//! ```
//!
//! `apart` is for scenarios that would break each other on one disk although
//! neither needs the other (`update-ui` finds no offer after `update-net`,
//! `proton-prefix` wants Proton absent). It is kept while a segment without
//! the conflict exists; otherwise the least loaded one wins and the plan says
//! so.
//!
//! The split depends only on the plan, the file, the durations and N, so
//! every runner computes the same segments.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result, bail};

use super::scenarios::{self, Target};
use super::{Run, UNKNOWN_SECONDS, Unit};
use crate::arch::Arch;

/// What the runner plays (`--segment`).
#[derive(Clone, Copy, Debug)]
pub enum Segment {
    /// The base: the installer and the scenarios before the disk is packed.
    Base,
    /// Segment K of N of the rest, K from 1.
    Part(usize, usize),
}

/// `--segment base` or `--segment K/N`.
pub fn parse_segment(text: &str) -> Result<Segment> {
    if text.trim() == "base" {
        return Ok(Segment::Base);
    }
    let (k, n) = super::parse_shard(text).with_context(|| format!("--segment {text}: expected base or K/N"))?;
    Ok(Segment::Part(k, n))
}

/// The groups file.
pub struct Groups {
    /// Scenarios of the base, in any order (the plan keeps its own).
    pub base: Vec<String>,
    /// Scenarios that must share a segment.
    pub groups: Vec<Vec<String>>,
    /// Pairs of scenarios that must not share a segment.
    pub apart: Vec<(String, String)>,
    /// `(a, c)`: `c` must not run after `a` in one segment (`noafter`):
    /// `a` leaves the disk in a state `c` cannot start from.
    pub noafter: Vec<(String, String)>,
}

pub fn read(path: &Path) -> Result<Groups> {
    let text = std::fs::read_to_string(path).with_context(|| format!("не удалось прочитать {}", path.display()))?;
    let mut base = Vec::new();
    let mut groups: Vec<Vec<String>> = Vec::new();
    let mut apart = Vec::new();
    let mut noafter = Vec::new();
    let mut last_base = false;
    let mut seen = HashSet::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim_start_matches('\u{feff}');
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut words = line.split_whitespace();
        let head = words.next().unwrap_or("");
        let names: Vec<String> = words.map(str::to_string).collect();
        if head == "apart" || head == "noafter" {
            last_base = false;
            // A name not (or no longer) in the list only loses its
            // constraint: the file may run ahead of a branch's scenarios.
            let names: Vec<String> = names
                .into_iter()
                .filter(|n| {
                    let known = n == "|" || scenarios::ALL.iter().any(|s| s.name == n.as_str());
                    if !known {
                        say!("стенд: {}:{}: нет сценария {n}, в {head} пропущен", path.display(), number + 1);
                    }
                    known
                })
                .collect();
            let (left, right): (Vec<&String>, Vec<&String>) = match names.iter().position(|n| n == "|") {
                Some(bar) => (names[..bar].iter().collect(), names[bar + 1..].iter().collect()),
                None => (names.iter().collect(), Vec::new()),
            };
            if head == "noafter" {
                if right.is_empty() {
                    bail!("{}:{}: noafter A.. | B..", path.display(), number + 1);
                }
                for a in &left {
                    for b in &right {
                        if a != b {
                            noafter.push(((*a).clone(), (*b).clone()));
                        }
                    }
                }
            } else if right.is_empty() {
                for (i, a) in left.iter().enumerate() {
                    for b in &left[i + 1..] {
                        apart.push(((*a).clone(), (*b).clone()));
                    }
                }
            } else {
                for a in &left {
                    for b in &right {
                        apart.push(((*a).clone(), (*b).clone()));
                    }
                }
            }
            continue;
        }
        let into: &mut Vec<String> = match head {
            "base" => {
                last_base = true;
                &mut base
            }
            "group" => {
                last_base = false;
                groups.push(Vec::new());
                groups.last_mut().unwrap()
            }
            "+" if last_base => &mut base,
            "+" if !groups.is_empty() => groups.last_mut().unwrap(),
            _ => bail!("{}:{}: строка начинается с base, group, apart, noafter или +", path.display(), number + 1),
        };
        for name in names {
            if !scenarios::ALL.iter().any(|s| s.name == name) {
                bail!("{}:{}: нет сценария {name}", path.display(), number + 1);
            }
            if !seen.insert(name.clone()) {
                bail!("{}:{}: {name} уже назван выше (сценарий - в одной группе)", path.display(), number + 1);
            }
            into.push(name);
        }
    }
    if base.is_empty() {
        bail!("{}: нет строки base", path.display());
    }
    Ok(Groups { base, groups, apart, noafter })
}

/// Names of the tail: by the declaration order of `scenarios::ALL`, the
/// installed-disk scenarios after the first base scenario up to the next one
/// that installs onto a blank disk (where `shard` cuts the chain), minus the
/// base. Static, not by the plan: a `-s` filter without the base still
/// knows which scenarios belong to the segments.
fn tail_names(groups: &Groups, arch: Arch) -> Result<HashSet<&'static str>> {
    let is_base = |name: &str| groups.base.iter().any(|b| b == name);
    // The chain of this architecture, as `schedule` builds it.
    // (the 4K-sector ones moved to the end, as `schedule` does).
    let mut chain: Vec<&'static scenarios::Scenario> = scenarios::ALL
        .iter()
        .filter(|s| s.runs_on(arch) && s.target.shares_target_disk())
        .collect();
    chain.sort_by_key(|s| s.disk_bus.sector_is_4k());
    let start = chain
        .iter()
        .position(|s| is_base(s.name))
        .context("chain-groups: сценариев base нет в цепочке")?;
    let blank = |s: &&scenarios::Scenario| matches!(s.target, Target::Installer | Target::IsoInstaller);
    let end = chain[start + 1..]
        .iter()
        .position(blank)
        .map_or(chain.len(), |offset| start + 1 + offset);
    let piece = &chain[start..end];
    let mut tail = HashSet::new();
    for s in piece.iter() {
        if is_base(s.name) {
            if let Some(first) = tail.iter().next() {
                bail!("chain-groups: {} в base, но записан после {first} (не из base): base идёт подряд с начала куска", s.name);
            }
        } else {
            tail.insert(s.name);
        }
    }
    if let Some(stray) = groups.base.iter().find(|b| !piece.iter().any(|s| s.name == b.as_str())) {
        bail!("chain-groups: {stray} в base, но не в куске цепочки после {}", chain[start].name);
    }
    for name in groups.groups.iter().flatten() {
        if !tail.contains(name.as_str()) {
            bail!("chain-groups: {name} в group, но не в куске цепочки после {}", chain[start].name);
        }
    }
    Ok(tail)
}

/// The chain piece of the base cut out of the plan: `(rest of the plan, base
/// runs, tail runs, configuration)`. One configuration (the first chain unit
/// with any of them); the rest of that unit (`install`, `install4k`, ...)
/// stays in the plan as one unit, `shard` cuts it as before.
/// Base runs, tail runs and the configuration they belong to.
type Piece = (Vec<Run>, Vec<Run>, (Arch, bool));

pub fn take_piece(plan: Vec<Unit>, groups: &Groups) -> Result<(Vec<Unit>, Piece)> {
    let is_base = |name: &str| groups.base.iter().any(|b| b == name);
    let mut rest = Vec::new();
    let mut found: Option<Piece> = None;
    for unit in plan {
        let tail_set = tail_names(groups, unit.arch)?;
        let ours = unit.runs.iter().any(|run| is_base(run.scenario.name) || tail_set.contains(run.scenario.name));
        if !ours || found.is_some() {
            rest.push(unit);
            continue;
        }
        let (arch, release, what) = (unit.arch, unit.release, unit.what);
        let (mut base, mut tail, mut others) = (Vec::new(), Vec::new(), Vec::new());
        for run in unit.runs {
            if is_base(run.scenario.name) {
                base.push(run);
            } else if tail_set.contains(run.scenario.name) {
                tail.push(run);
            } else {
                others.push(run);
            }
        }
        if !others.is_empty() {
            rest.push(Unit { arch, release, what, runs: others });
        }
        found = Some((base, tail, (arch, release)));
    }
    Ok((rest, found.unwrap_or((Vec::new(), Vec::new(), (Arch::X86_64, false)))))
}

/// The tail in `n` segments: groups kept whole, longest first to the least
/// loaded segment (ties - the lower number), runs in declaration order.
pub fn segments(tail: Vec<Run>, groups: &Groups, seconds: &HashMap<String, u64>, n: usize) -> Vec<(Vec<Run>, u64)> {
    let group_of = |name: &str| groups.groups.iter().position(|g| g.iter().any(|s| s == name));
    // Blocks in the order of their first run.
    let mut blocks: Vec<Vec<Run>> = Vec::new();
    let mut index_of_group: HashMap<usize, usize> = HashMap::new();
    for run in tail {
        match group_of(run.scenario.name) {
            Some(g) => match index_of_group.get(&g) {
                Some(&b) => blocks[b].push(run),
                None => {
                    index_of_group.insert(g, blocks.len());
                    blocks.push(vec![run]);
                }
            },
            None => blocks.push(vec![run]),
        }
    }
    let cost = |block: &Vec<Run>| -> u64 {
        block
            .iter()
            .map(|run| seconds.get(run.scenario.name).copied().unwrap_or(UNKNOWN_SECONDS))
            .sum()
    };
    let costs: Vec<u64> = blocks.iter().map(cost).collect();
    let n = n.max(1);
    // Declaration order of every scenario in a block, by name.
    let block_runs: Vec<Vec<(&'static str, usize)>> =
        blocks.iter().map(|block| block.iter().map(|run| (run.scenario.name, run.order)).collect()).collect();
    let order_in = |block: usize, name: &str| block_runs[block].iter().find(|(n, _)| *n == name).map(|(_, o)| *o);
    let conflict = |a: usize, b: usize| {
        let apart = groups.apart.iter().any(|(x, y)| {
            (order_in(a, x).is_some() && order_in(b, y).is_some()) || (order_in(a, y).is_some() && order_in(b, x).is_some())
        });
        // `x` leaves what `y` cannot start from: `y` declared after `x`.
        let after = |p: usize, q: usize| {
            groups.noafter.iter().any(|(x, y)| matches!((order_in(p, x), order_in(q, y)), (Some(ox), Some(oy)) if oy > ox))
        };
        apart || after(a, b) || after(b, a)
    };
    // The most constrained blocks first (they have the fewest places), then
    // longest first; ties keep the declaration order.
    let conflicts: Vec<usize> = (0..blocks.len()).map(|b| (0..blocks.len()).filter(|&o| o != b && conflict(b, o)).count()).collect();
    let mut order: Vec<usize> = (0..blocks.len()).collect();
    order.sort_by_key(|&b| (std::cmp::Reverse(conflicts[b]), std::cmp::Reverse(costs[b])));
    let mut load = vec![0u64; n];
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut owner = vec![0usize; blocks.len()];
    for b in order {
        let free = |s: &usize| members[*s].iter().all(|&other| !conflict(b, other));
        let slot = match (0..n).filter(free).min_by_key(|&s| (load[s], s)) {
            Some(slot) => slot,
            None => {
                let slot = (0..n).min_by_key(|&s| (load[s], s)).unwrap_or(0);
                say!(
                    "стенд: chain-groups: {} - нет отрезка без конфликта apart, взят {}",
                    block_runs[b].iter().map(|(n, _)| *n).collect::<Vec<_>>().join(" "),
                    slot + 1
                );
                slot
            }
        };
        load[slot] += costs[b];
        members[slot].push(b);
        owner[b] = slot;
    }
    let mut out: Vec<(Vec<Run>, u64)> = (0..n).map(|s| (Vec::new(), load[s])).collect();
    for (b, block) in blocks.into_iter().enumerate() {
        out[owner[b]].0.extend(block);
    }
    for (runs, _) in &mut out {
        runs.sort_by_key(|run| run.order);
    }
    out
}
