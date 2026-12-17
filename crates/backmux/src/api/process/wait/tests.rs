use super::*;
use crate::api::{ExecutionId, ProcessObservation, ProcessRef, StoreRef};

fn sample() -> (ExecutionRef, ProcessRecord) {
    let wanted = ExecutionRef {
        process: ProcessRef::try_from("1".repeat(12)).unwrap(),
        store: StoreRef::try_from("2".repeat(16)).unwrap(),
        id: ExecutionId::try_from("3".repeat(32)).unwrap(),
    };
    let record = ProcessRecord {
        acp: false,
        multi: false,
        observed: ProcessObservation {
            id: wanted.process.clone(),
            store: wanted.store.clone(),
            name: None,
            state: ProcessState::Running,
            kind: "server".into(),
            execution: Some(wanted.clone()),
            start_ns: None,
            pid: Some(974),
            broker_pid: None,
            exit_code: None,
            term_signal: None,
            records_exit: true,
            auto_remove: false,
            console: false,
        },
        watch_pid: 974,
        recent: String::new(),
    };
    (wanted, record)
}

fn rejects(wanted: &ExecutionRef, record: &ProcessRecord, code: &str) {
    let reply = outcome(wanted, record).unwrap_err();
    assert_eq!(reply.body["error"]["code"], code);
    assert!(reply.body["data"].get("exit_code").is_none());
}

#[test]
fn only_the_matching_execution_can_supply_an_exit() {
    let (mut wanted, mut record) = sample();
    record.observed.state = ProcessState::Exited;
    record.observed.exit_code = Some(42);
    record.observed.execution.as_mut().unwrap().id = ExecutionId::try_from("4".repeat(32)).unwrap();
    rejects(&wanted, &record, "run_changed");
    record.recent = wanted.id.remember("", None);
    rejects(&wanted, &record, "exit_unavailable");
    record.recent = wanted.id.remember(
        "",
        Some(Completion {
            code: 19,
            signal: None,
        }),
    );
    let done = outcome(&wanted, &record).unwrap().unwrap();
    assert!(done.historical);
    assert_eq!(done.exit_code, 19);
    assert_eq!(done.execution, wanted);
    wanted.process = ProcessRef::try_from("b".repeat(12)).unwrap();
    rejects(&wanted, &record, "not_found");
    wanted.process = record.observed.id.clone();
    wanted.store = StoreRef::try_from("a".repeat(16)).unwrap();
    rejects(&wanted, &record, "store_changed");
}

#[test]
fn unstamped_exits_wait_only_if_a_reaper_can_record_the_status() {
    let (wanted, mut record) = sample();
    for state in [
        ProcessState::Running,
        ProcessState::Unknown,
        ProcessState::Exited,
    ] {
        record.observed.state = state;
        assert_eq!(outcome(&wanted, &record).unwrap(), None);
    }
    record.observed.records_exit = false;
    rejects(&wanted, &record, "exit_unavailable");
    for (state, code) in [
        (ProcessState::Created, "not_started"),
        (ProcessState::Failed, "launch_failed"),
        (ProcessState::Lost, "lost"),
    ] {
        record.observed.state = state;
        rejects(&wanted, &record, code);
    }
}

#[test]
fn a_signal_is_a_terminal_result_even_while_a_group_member_runs() {
    let (wanted, mut record) = sample();
    record.observed.term_signal = Some(15);
    let done = outcome(&wanted, &record).unwrap().unwrap();
    assert_eq!(done.term_signal, Some(15));
    assert_eq!(done.exit_code, 143);
    assert!(!done.historical);
}
