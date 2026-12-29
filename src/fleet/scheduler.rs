//! Choose one lease at a time without consuming capacity needed by other
//! jobs, including renders waiting for artwork. Recompute on every poll.
use super::{now, Fleet, Ledger, Score, Work, CAPS};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

const TYPES: usize = CAPS.len();
const SUBSETS: usize = 1 << TYPES;

// Order matters: preserve the number of jobs we can finish within the
// remaining quotas, then the number we can start in parallel right now.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
struct Coverage {
    daily: usize,
    parallel: usize,
}

struct Capacity([Coverage; SUBSETS]);

impl Capacity {
    // A bipartite flow network has one vertex per tool type and one per
    // online computer. For each subset of tools, a cut pays for all demand
    // outside it plus all computers serving any tool inside it. The minimum
    // of these 16 cuts gives exact maximum coverage, even for shared quotas.
    fn new(demand: [Coverage; TYPES]) -> Self {
        Self(std::array::from_fn(|subset| {
            let mut outside = Coverage::default();
            for (i, count) in demand.iter().enumerate() {
                if subset & (1 << i) == 0 {
                    outside.daily += count.daily;
                    outside.parallel += count.parallel;
                }
            }
            outside
        }))
    }

    fn add(&mut self, tools: usize, remaining: usize, idle: bool) {
        for (subset, cut) in self.0.iter_mut().enumerate() {
            if subset & tools != 0 {
                cut.daily += remaining;
                cut.parallel += usize::from(idle);
            }
        }
    }

    // Forcing this assignment removes one unit of demand and one slot on
    // this computer. Each may cross a given cut independently.
    fn after(&self, tools: usize, cap: usize) -> Coverage {
        let mut best = self.0[0];
        for (subset, cut) in self.0.iter().enumerate() {
            let used = usize::from(subset & (1 << cap) == 0) + usize::from(subset & tools != 0);
            best.daily = best.daily.min(cut.daily - used);
            best.parallel = best.parallel.min(cut.parallel - used);
        }
        best
    }
}

struct Bid<'a> {
    name: &'a str,
    coverage: Coverage,
    streak: u8,
    failure_rate: u64,
    today: u32,
}

struct Queue<'a> {
    busy: BTreeMap<&'a str, &'a Work>,
    demand: [Coverage; TYPES],
    ready: Vec<(usize, usize)>,
}

impl<'a> Queue<'a> {
    fn for_poll(l: &'a Ledger, name: &str, requested: &[String]) -> Option<Self> {
        let tasks = &l.fleet.tasks;
        if l.paused
            || requested.is_empty()
            || !tasks
                .iter()
                .any(|w| w.state == "queued" && requested.contains(&w.cap))
        {
            return None;
        }
        let busy: BTreeMap<_, _> = tasks
            .iter()
            .filter(|w| w.running())
            .map(|w| (w.node.as_str(), w))
            .collect();
        if busy.contains_key(name) {
            return None;
        }
        let active: BTreeSet<_> = l
            .goals
            .iter()
            .filter(|g| !g.paused)
            .map(|g| g.id.as_str())
            .collect();
        let artwork: BTreeMap<_, _> = tasks
            .iter()
            .filter(|w| w.cap == "illustrate")
            .map(|w| (w.id.as_str(), w.state.as_str()))
            .collect();
        let mut demand = [Coverage::default(); TYPES];
        let mut ready = Vec::new();
        for (i, w) in tasks.iter().enumerate() {
            if w.state != "queued" || !active.contains(w.goal.as_str()) {
                continue;
            }
            if let Some(cap) = CAPS.iter().position(|&c| c == w.cap) {
                // A pending illustration creates future demand for a renderer.
                // Do not issue its lease early or plan around a blocked input.
                if !w.requires.is_empty() {
                    match artwork.get(w.requires.as_str()).copied() {
                        Some("done") => {}
                        Some("queued" | "running") => {
                            demand[cap].daily += 1;
                            continue;
                        }
                        _ => continue,
                    }
                }
                demand[cap].daily += 1;
                demand[cap].parallel += 1;
                // A newer poll may have changed the advertised tools while
                // this request was in flight. Check both snapshots.
                if requested.contains(&w.cap) {
                    ready.push((i, cap));
                }
            }
        }
        (!ready.is_empty()).then_some(Self {
            busy,
            demand,
            ready,
        })
    }
}

impl Fleet {
    fn bids<'a>(&'a self, l: &'a Ledger, queue: &Queue<'_>, name: &str) -> [Vec<Bid<'a>>; TYPES] {
        let demand = queue.demand;
        let t = now();
        let unrated = Score::default();
        let total: usize = demand.iter().map(|d| d.daily).sum();
        let mut capacity = Capacity::new(demand);
        let mut agents = Vec::new();
        let live = self.live.lock().unwrap();
        for (node, grant) in self.all(&l.fleet) {
            let Some(p) = live.get(node) else { continue };
            let score = l.fleet.stats.get(node).unwrap_or(&unrated);
            // A busy node can still handle more work today, but never
            // receives a second concurrent lease. Do not count stale leases.
            let current = queue.busy.get(node.as_str());
            let online = current.map_or(t - p.at <= 8, |w| w.deadline(Some(p)) > t);
            if !online || score.disabled || score.spent(t, grant.daily_limit) {
                continue;
            }
            let mut tools = 0;
            for (cap, &label) in CAPS.iter().enumerate() {
                if demand[cap].daily > 0
                    && p.caps.iter().any(|c| c == label)
                    && grant.caps.iter().any(|c| c == label)
                {
                    let tool = score.tool(label);
                    if !tool.disabled && tool.cooldown <= t {
                        tools |= 1 << cap;
                    }
                }
            }
            if tools != 0 {
                let today = score.today(t);
                let remaining = grant
                    .daily_limit
                    .map_or(total, |max| ((max - today) as usize).min(total));
                capacity.add(tools, remaining, current.is_none());
                if current.is_none() {
                    agents.push((node.as_str(), score, today, tools));
                }
            }
        }
        drop(live);

        // Rank each tool once. A retry can only exclude one previous
        // executor, so even a long backlog needs only two lookups per job.
        let mut bids: [Vec<Bid>; TYPES] = Default::default();
        for (cap, pool) in bids.iter_mut().enumerate() {
            if demand[cap].parallel == 0 {
                continue;
            }
            for &(node, score, today, tools) in &agents {
                if tools & (1 << cap) != 0 {
                    let tool = score.tool(CAPS[cap]);
                    pool.push(Bid {
                        name: node,
                        coverage: capacity.after(tools, cap),
                        streak: tool.streak,
                        failure_rate: tool.failed * 100 / (tool.accepted + tool.failed + 3),
                        today,
                    });
                }
            }
            pool.sort_unstable_by_key(|b| {
                (
                    Reverse(b.coverage),
                    b.streak,
                    b.failure_rate,
                    b.today,
                    b.name != name,
                )
            });
        }
        bids
    }

    pub(super) fn pick(&self, l: &Ledger, name: &str, requested: &[String]) -> Option<usize> {
        let queue = Queue::for_poll(l, name, requested)?;
        let bids = self.bids(l, &queue, name);
        queue
            .ready
            .into_iter()
            .filter_map(|(i, cap)| {
                let pool = &bids[cap];
                let best = pool.first()?;
                let w = &l.fleet.tasks[i];
                let winner = if w.attempts > 0 && w.node == best.name {
                    pool.get(1).unwrap_or(best)
                } else {
                    best
                };
                (winner.name == name).then_some((Reverse(winner.coverage), pool.len(), i))
            })
            .min()
            .map(|(_, _, i)| i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Independent reference: skip a slot or give it each possible job.
    fn brute_force(slots: &[usize], demand: [usize; TYPES]) -> usize {
        let Some((&tools, rest)) = slots.split_first() else {
            return 0;
        };
        let mut best = brute_force(rest, demand);
        for cap in 0..TYPES {
            if tools & (1 << cap) != 0 && demand[cap] != 0 {
                let mut next = demand;
                next[cap] -= 1;
                best = best.max(1 + brute_force(rest, next));
            }
        }
        best
    }

    #[test]
    fn coverage_matches_enumeration_for_shared_quotas_and_busy_peers() {
        // Every nonempty tool mask on each computer, zero to two jobs
        // per tool. Both computers have two daily credits left.
        for caller in 1..SUBSETS {
            for peer in 1..SUBSETS {
                for pattern in 0..3usize.pow(TYPES as u32) {
                    let demand = std::array::from_fn(|i| (pattern / 3usize.pow(i as u32)) % 3);
                    for idle in [false, true] {
                        let mut capacity = Capacity::new(demand.map(|n| Coverage {
                            daily: n,
                            parallel: n,
                        }));
                        capacity.add(caller, 2, true);
                        capacity.add(peer, 2, idle);
                        for cap in 0..TYPES {
                            if demand[cap] == 0 || caller & (1 << cap) == 0 {
                                continue;
                            }
                            let mut next = demand;
                            next[cap] -= 1;
                            let daily = brute_force(&[caller, peer, peer], next);
                            let parallel = if idle { brute_force(&[peer], next) } else { 0 };
                            assert_eq!(
                                capacity.after(caller, cap),
                                Coverage { daily, parallel },
                                "{caller} {peer} {demand:?} {cap} {idle}"
                            );
                        }
                    }
                }
            }
        }
    }
}
