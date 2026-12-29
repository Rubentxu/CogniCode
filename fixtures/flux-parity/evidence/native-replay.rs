// Independent native replay oracle for CGH-361 Flux parity lane.
// Native twins copied from the sheet bodies; validates witnesses
// for refuted sheets and exhaustively sweeps proved sheets over
// the laboratory domain. Exits non-zero on any mismatch.
fn good(used: i32, limit: i32) -> i32 {
    if used < limit { used + 1 } else { used }
}
fn edge(used: i32, limit: i32) -> i32 {
    if used <= limit { used + 1 } else { used }
}
fn idle(used: i32, _limit: i32) -> i32 {
    used
}
fn range_holds(_used: i32, limit: i32, out: i32) -> bool {
    out >= 0 && out <= limit
}
fn progress_holds(used: i32, limit: i32, out: i32) -> bool {
    (used < limit && out == used + 1) || (used == limit && out == used)
}
fn pre_holds(used: i32, limit: i32) -> bool {
    (1..=255).contains(&limit) && used >= 0 && used <= limit
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ConsumerClass {
    Agent,
    Ci,
}
#[derive(Clone, Copy, Debug)]
struct QueuePolicy {
    capacity: usize,
    ci_reserved: usize,
}
impl QueuePolicy {
    // Verbatim product body (scheduling.rs QueuePolicy::admits).
    fn admits(&self, class: ConsumerClass, agent_active: usize, ci_active: usize) -> bool {
        let total = agent_active.saturating_add(ci_active);
        if total >= self.capacity {
            return false;
        }
        match class {
            ConsumerClass::Agent => agent_active < self.capacity.saturating_sub(self.ci_reserved),
            ConsumerClass::Ci => true,
        }
    }
}

fn main() {
    let mut failures = 0;
    // Exhaustive laboratory domain sweep.
    let variants: [(&str, fn(i32, i32) -> i32); 3] =
        [("good", good), ("edge", edge), ("idle", idle)];
    for (name, f) in variants {
        let (mut range_viol, mut prog_viol) = (0i64, 0i64);
        let mut range_wit: Option<(i32, i32, i32)> = None;
        let mut prog_wit: Option<(i32, i32, i32)> = None;
        let mut total = 0i64;
        for limit in 1..=255i32 {
            for used in 0..=limit {
                total += 1;
                assert!(pre_holds(used, limit));
                let out = f(used, limit);
                if !range_holds(used, limit, out) {
                    range_viol += 1;
                    if range_wit.is_none() {
                        range_wit = Some((used, limit, out));
                    }
                }
                if !progress_holds(used, limit, out) {
                    prog_viol += 1;
                    if prog_wit.is_none() {
                        prog_wit = Some((used, limit, out));
                    }
                }
            }
        }
        println!(
            "lab-{name}: domain={total} range_violations={range_viol} range_witness={range_wit:?} progress_violations={prog_viol} progress_witness={prog_wit:?}"
        );
        // Expected pattern: good proves both; edge refutes both; idle proves range, refutes progress.
        let expect = match name {
            "good" => (0, 0),
            "edge" => (1, 1),
            "idle" => (0, 1),
            _ => unreachable!(),
        };
        let got = (
            i64::from(range_viol > 0),
            i64::from(prog_viol > 0),
        );
        if got != expect {
            eprintln!("MISMATCH lab-{name}: got violations(range,progress)={got:?} expect={expect:?}");
            failures += 1;
        }
    }
    // Named witnesses (deterministic replay points).
    assert!(pre_holds(1, 1) && edge(1, 1) == 2 && !range_holds(1, 1, 2));
    assert!(pre_holds(1, 1) && !progress_holds(1, 1, edge(1, 1)));
    assert!(pre_holds(0, 1) && idle(0, 1) == 0 && !progress_holds(0, 1, 0));
    println!("named witnesses confirmed: edge(1,1)=2 violates range+progress; idle(0,1)=0 violates progress");

    // Real body: exhaustive small-domain sweep under sheet pre.
    let (mut checked, mut viol) = (0i64, 0i64);
    let mut first: Option<String> = None;
    for cap in 1..=16usize {
        for res in 0..=18usize {
            for a in 0..=16usize {
                for ci in 0..=16usize {
                    // Sheet pre (class == 1 == Ci): cap>=1 && a+ci<cap.
                    if !(cap >= 1 && a + ci < cap) {
                        continue;
                    }
                    checked += 1;
                    let p = QueuePolicy {
                        capacity: cap,
                        ci_reserved: res,
                    };
                    let out = p.admits(ConsumerClass::Ci, a, ci);
                    if !out {
                        viol += 1;
                        if first.is_none() {
                            first = Some(format!("cap={cap} res={res} a={a} ci={ci} out=false"));
                        }
                    }
                }
            }
        }
    }
    // Boundary: huge reservation, minimal capacity/load.
    let edge_p = QueuePolicy {
        capacity: 1,
        ci_reserved: usize::MAX,
    };
    let edge_out = edge_p.admits(ConsumerClass::Ci, 0, 0);
    println!(
        "real QueuePolicy::admits (Ci under pre): checked={checked} violations={viol} first={first:?} boundary(cap=1,res=MAX,a=0,ci=0)={edge_out}"
    );
    if viol != 0 || !edge_out {
        eprintln!("MISMATCH real body: violations={viol} boundary={edge_out}");
        failures += 1;
    }
    // Pre feasibility points (spec_feasible evidence).
    println!(
        "pre feasible: lab(used=0,limit=1)={} real(cap=1,a=0,ci=0,Ci)={}",
        pre_holds(0, 1),
        QueuePolicy {
            capacity: 1,
            ci_reserved: 0
        }
        .admits(ConsumerClass::Ci, 0, 0)
    );
    if failures > 0 {
        eprintln!("REPLAY FAILED failures={failures}");
        std::process::exit(1);
    }
    println!("REPLAY OK");
}
