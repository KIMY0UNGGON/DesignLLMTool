//! `active_jobs_by_artifact` against the per-job path `workspace.list` used before it.
use super::*;
use rusqlite::trace::{TraceEvent, TraceEventCodes};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

const ACTIVE: [&str; 3] = ["queued", "running", "validating"];
const FINISHED: [&str; 4] = ["completed", "canceled", "failed", "conflict"];

struct TempRoot(PathBuf);
impl TempRoot {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("active-jobs-{label}-{}", new_id()));
        fs::create_dir_all(&path).expect("create temp workspace");
        Self(path)
    }
}
impl Drop for TempRoot {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn workspace(label: &str) -> (TempRoot, Connection) {
    let root = TempRoot::new(label);
    let (conn, _) = open_db(&root.0, &mut crate::RecoveryReport::default()).expect("open store");
    for (seq, id) in ["a1", "a2", "a3"].iter().enumerate() {
        conn.execute(
            "INSERT INTO artifacts(artifact_id, kind, engine_id, title, origin, current_revision, current_snapshot, base_snapshot, created_seq) \
             VALUES (?1, 'canvas', 'canvas', ?1, 'create', 0, 'snap', 'snap', ?2)",
            params![id, seq as i64],
        ).expect("artifact");
    }
    (root, conn)
}

/// Job `n` on `artifact`; its current attempt is `att-2`, and `att-1` has a stale client name.
fn insert_job(conn: &Connection, n: usize, artifact: &str, status: &str, client: Option<&str>) {
    let job_id = format!("job-{n:06}");
    let request = serde_json::json!({
        "request_id": format!("req-{n}"), "artifact_id": artifact, "allowed_intents": [], "runtime": format!("runtime-{}", n % 3),
        "model": "model", "effort": "medium", "prompt": "p".repeat(300),
    });
    conn.execute(
        "INSERT INTO jobs(job_id, artifact_id, base_revision, allowed_intents, status, current_attempt, attempt_count, request_json, error_json) \
         VALUES (?1, ?2, 0, '[]', ?3, 'att-2', 2, ?4, NULL)",
        params![job_id, artifact, status, request.to_string()],
    ).expect("job");
    conn.execute("INSERT INTO job_clients(job_id, attempt_id, client_name) VALUES (?1, 'att-1', 'stale')", params![job_id]).expect("old client");
    if let Some(name) = client {
        conn.execute("INSERT INTO job_clients(job_id, attempt_id, client_name) VALUES (?1, 'att-2', ?2)", params![job_id, name]).expect("client");
    }
}

/// `finished` completed/canceled/failed/conflict jobs, with `active` (artifact, status, client) spread among them.
fn seed(conn: &mut Connection, finished: usize, active: &[(&str, &str, Option<&str>)]) {
    let tx = conn.transaction().expect("tx");
    let total = finished + active.len();
    let at: BTreeMap<usize, &(&str, &str, Option<&str>)> = active.iter().enumerate().map(|(k, job)| ((k + 1) * total / (active.len() + 1), job)).collect();
    assert_eq!(at.len(), active.len());
    for n in 0..total {
        match at.get(&n) {
            Some((artifact, status, client)) => insert_job(&tx, n, artifact, status, *client),
            None => insert_job(&tx, n, ["a1", "a2", "a3"][n % 3], FINISHED[n % FINISHED.len()], (n % 2 == 0).then_some("finished-client")),
        }
    }
    tx.commit().expect("commit");
}

/// Pre-index host path, kept as a reference for both the job list and the supervisor.
fn old_jobs(conn: &Connection) -> Vec<Job> {
    let mut st = conn.prepare("SELECT job_id, status FROM jobs ORDER BY rowid").unwrap();
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).unwrap();
    let mut out = Vec::new();
    for row in rows {
        let (id, status) = row.unwrap();
        if !ACTIVE.contains(&status.as_str()) { continue; }
        let mut detail = conn.prepare("SELECT job_id, artifact_id, base_revision, allowed_intents, status, current_attempt, \
            attempt_count, request_json, error_json, NULL FROM jobs WHERE job_id = ?1").unwrap();
        let mut found = detail.query([&id]).unwrap();
        let mut job = read_job(found.next().unwrap().unwrap()).unwrap().job();
        job.client_name = conn.query_row("SELECT client_name FROM job_clients WHERE job_id = ?1 AND attempt_id = ?2",
            params![id, job.attempt_id], |r| r.get(0)).optional().unwrap();
        out.push(job);
    }
    out
}

fn old_path(conn: &Connection, scope: Option<&str>) -> BTreeMap<String, Vec<ActiveJob>> {
    let mut active: BTreeMap<String, Vec<ActiveJob>> = BTreeMap::new();
    for job in old_jobs(conn) {
        active.entry(job.artifact_id).or_default().push(ActiveJob { job_id: job.id, runtime: job.runtime, client_name: job.client_name, state: job.status });
    }
    // The list shows only the scoped artifact's entry.
    if let Some(artifact) = scope { active.retain(|id, _| id == artifact); }
    active
}

/// Statements SQLite started while `f` ran.
fn statements<T>(conn: &mut Connection, f: impl FnOnce(&Connection) -> T) -> (T, usize) {
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    conn.trace_v2(TraceEventCodes::SQLITE_TRACE_STMT, Some(move |event: TraceEvent<'_>| {
        if let TraceEvent::Stmt(..) = event { seen.fetch_add(1, Ordering::Relaxed); }
    })).expect("trace on");
    let out = f(conn);
    conn.trace_v2(TraceEventCodes::SQLITE_TRACE_STMT, None::<fn(TraceEvent<'_>)>).expect("trace off");
    (out, count.load(Ordering::Relaxed))
}

fn assert_same(conn: &mut Connection, scope: Option<&str>, active_jobs: usize) {
    let (old, old_statements) = statements(conn, |c| old_path(c, scope));
    let (new, new_statements) = statements(conn, |c| active_jobs_by_artifact(c, scope).expect("new"));
    assert_eq!(new, old, "scope {scope:?}");
    assert_eq!(old_statements, 1 + 2 * active_jobs);
    assert_eq!(new_statements, 1);
}

#[test]
fn host_sweep_reads_only_active_jobs_in_one_statement() {
    let (_root, mut conn) = workspace("host-sweep");
    seed(&mut conn, 10_000, &[("a2", "validating", Some("client")), ("a1", "running", None), ("a3", "queued", Some("other"))]);
    let (jobs, count) = statements(&mut conn, |conn| active_jobs(conn).unwrap());
    assert_eq!(to_json(&jobs).unwrap(), to_json(&old_jobs(&conn)).unwrap());
    assert_eq!(jobs.len(), 3);
    assert_eq!(jobs[0].status, JobStatus::Validating);
    assert_eq!(jobs[0].client_name.as_deref(), Some("client"));
    assert_eq!(jobs[1].status, JobStatus::Running);
    assert_eq!(jobs[1].client_name, None);
    assert_eq!(jobs[2].status, JobStatus::Queued);
    for job in jobs {
        assert_eq!(to_json(&job).unwrap(), to_json(&job_row(&conn, &job.id).unwrap().job()).unwrap());
    }
    assert_eq!(count, 1);
    let steps = plan(&conn, &format!("{JOB_WITH_CLIENT} {ACTIVE_JOB_FILTER}"), None);
    assert!(steps.iter().any(|step| step.contains("COVERING INDEX jobs_by_status")), "{steps:?}");
    assert!(!steps.iter().any(|step| step.contains("TEMP B-TREE FOR ORDER BY")), "{steps:?}");
    conn.execute("UPDATE jobs SET request_json = 'invalid' WHERE status = 'running'", []).unwrap();
    assert_eq!(active_jobs(&conn).unwrap_err().code, ErrorCode::IntegrityError);
}

#[test]
fn ten_thousand_finished_and_one_active_match_the_old_list() {
    let (_root, mut conn) = workspace("10k");
    seed(&mut conn, 10_000, &[("a2", "running", Some("Claude Code"))]);
    let all = active_jobs_by_artifact(&conn, None).expect("new");
    assert_eq!(all.len(), 1);
    assert_eq!(all["a2"].len(), 1);
    assert_eq!(all["a2"][0].client_name.as_deref(), Some("Claude Code"));
    assert_eq!(all["a2"][0].state, JobStatus::Running);
    assert_same(&mut conn, None, 1);
    assert_same(&mut conn, Some("a2"), 1);
    assert_same(&mut conn, Some("a1"), 1);
}

#[test]
fn statement_count_does_not_grow_with_active_jobs() {
    for count in [1usize, 2, 50] {
        let (_root, mut conn) = workspace(&format!("n{count}"));
        let active: Vec<(&str, &str, Option<&str>)> = (0..count)
            .map(|i| (["a1", "a2", "a3"][i % 3], ACTIVE[i % 3], [Some("Codex"), None, Some("Gemini CLI")][i % 3]))
            .collect();
        seed(&mut conn, 500, &active);
        let found: usize = active_jobs_by_artifact(&conn, None).expect("new").values().map(Vec::len).sum();
        assert_eq!(found, count);
        assert_same(&mut conn, None, count);
        assert_same(&mut conn, Some("a3"), count);
    }
}

fn plan(conn: &Connection, sql: &str, scope: Option<&str>) -> Vec<String> {
    let mut st = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).expect("plan");
    let detail = |r: &rusqlite::Row<'_>| r.get::<_, String>(3);
    let rows = if sql.contains("?1") { st.query_map(params![scope], detail) } else { st.query_map([], detail) };
    rows.expect("plan rows").collect::<rusqlite::Result<Vec<_>>>().expect("plan text")
}

#[test]
fn reopening_a_store_without_the_status_index_adds_it_and_the_list_uses_it() {
    let (root, conn) = workspace("reopen");
    conn.execute_batch("DROP INDEX jobs_by_status").expect("store before the index");
    assert!(!plan(&conn, ACTIVE_JOBS_SQL, None).iter().any(|step| step.contains("jobs_by_status")));
    drop(conn);
    let (conn, _) = open_db(&root.0, &mut crate::RecoveryReport::default()).expect("reopen");
    for scope in [None, Some("a1")] {
        let steps = plan(&conn, ACTIVE_JOBS_SQL, scope);
        assert!(steps.iter().any(|step| step.contains("USING INDEX jobs_by_status")), "{steps:?}");
        assert!(!steps.iter().any(|step| step.starts_with("SCAN")), "{steps:?}");
    }
}

fn median_micros(runs: usize, mut f: impl FnMut()) -> u128 {
    f();
    let mut times: Vec<u128> = (0..runs).map(|_| { let start = Instant::now(); f(); start.elapsed().as_micros() }).collect();
    times.sort_unstable();
    times[runs / 2]
}

/// Bug record 7 measurements: `cargo test -p designllm-core active_jobs_tests::measure -- --ignored --nocapture`.
#[test]
#[ignore]
fn measure() {
    let (_root, mut conn) = workspace("measure");
    seed(&mut conn, 10_000, &[("a2", "running", Some("Claude Code"))]);
    conn.execute_batch("DROP INDEX jobs_by_status").expect("store before the index");
    let old_sql = "SELECT job_id, status FROM jobs ORDER BY rowid";
    let report = |conn: &Connection, label: &str| {
        eprintln!("[{label}] old: {:?}", plan(conn, old_sql, None));
        eprintln!("[{label}] old job_row: {:?}", plan(conn, "SELECT artifact_id, base_revision, allowed_intents, status, current_attempt, attempt_count, request_json, error_json FROM jobs WHERE job_id = 'x'", None));
        eprintln!("[{label}] new: {:?}", plan(conn, ACTIVE_JOBS_SQL, None));
        eprintln!("[{label}] new scoped: {:?}", plan(conn, ACTIVE_JOBS_SQL, Some("a2")));
        let old = median_micros(51, || { old_path(conn, None); });
        let new = median_micros(51, || { active_jobs_by_artifact(conn, None).expect("new"); });
        let scoped = median_micros(51, || { active_jobs_by_artifact(conn, Some("a2")).expect("new"); });
        let old_host = median_micros(51, || { old_jobs(conn); });
        let host = median_micros(51, || { active_jobs(conn).expect("host"); });
        eprintln!("[{label}] median of 51: old host {old_host} us, host {host} us");
        eprintln!("[{label}] median of 51: old {old} us, new {new} us, new scoped {scoped} us");
    };
    report(&conn, "no status index");
    conn.execute_batch(SCHEMA_V1_ADDITIONS).expect("index");
    report(&conn, "jobs_by_status");
}
