//! The Oficina window: the console page shows machines, batches and tasks.

use std::sync::{Arc, Mutex};

use terramold_batch::{Batch, BatchItem, BatchPhase};
use terramold_service::console::{
    BatchSummary, Console, JobSummary, MachineSummary, Status, TaskSummary, batch_summary,
};

fn full() -> Status {
    Status {
        machines: vec![MachineSummary {
            name: "cnc-3018".into(),
            firmware: "grbl".into(),
            connected: true,
            phase: "Busy".into(),
            message: None,
        }],
        jobs: vec![JobSummary {
            machine: "cnc-3018".into(),
            title: "Monitor stand".into(),
            progress: 40.0,
        }],
        batches: vec![BatchSummary {
            name: "tm-1".into(),
            title: "Monitor stand".into(),
            phase: "running".into(),
            requested: 4,
            made: 1,
            running: 1,
            failed: 0,
        }],
        tasks: vec![TaskSummary {
            key: "t-1".into(),
            machine: "cnc-3018".into(),
            text: "Take the part off the bed".into(),
        }],
        ..Status::default()
    }
}

fn get(console: &Console, path: &str) -> String {
    ureq::get(format!("http://{}{path}", console.address()))
        .call()
        .unwrap()
        .body_mut()
        .read_to_string()
        .unwrap()
}

#[test]
fn a_batch_is_summed_over_its_parts() {
    let mut batch = Batch::new(
        "tm-9",
        vec![BatchItem::new("stand", 3), BatchItem::new("foot", 4)],
    );
    batch.status.phase = BatchPhase::Running;
    batch.status.items[0].made = 2;
    batch.status.items[1].running = 1;
    batch.status.items[1].failed = 1;
    assert_eq!(
        batch_summary(&batch),
        BatchSummary {
            name: "tm-9".into(),
            title: "stand, foot".into(),
            phase: "running".into(),
            requested: 7,
            made: 2,
            running: 1,
            failed: 1,
        }
    );
}

#[test]
fn the_status_carries_jobs_batches_and_tasks() {
    let console =
        Console::start("127.0.0.1:0".parse().unwrap(), Arc::new(Mutex::new(full()))).unwrap();
    let json: serde_json::Value = serde_json::from_str(&get(&console, "/api/status")).unwrap();
    assert_eq!(json["jobs"][0]["progress"], 40.0);
    assert_eq!(json["batches"][0]["requested"], 4);
    assert_eq!(json["tasks"][0]["text"], "Take the part off the bed");
}

#[test]
fn the_page_is_the_workshop_with_its_tabs() {
    let console =
        Console::start("127.0.0.1:0".parse().unwrap(), Arc::new(Mutex::new(full()))).unwrap();
    let page = get(&console, "/");
    for tab in ["overview", "machines", "batches", "tasks"] {
        assert!(page.contains(&format!("data-tab=\"{tab}\"")), "{tab}");
    }
    assert!(page.contains("https://terramold.com/workshop"));
    assert!(
        page.contains("Take the part off the bed"),
        "the first answer is in the page"
    );
}

#[test]
fn text_from_machines_cannot_end_the_page_script() {
    let mut status = full();
    status.tasks[0].text = "</script><script>alert(1)</script>".into();
    let console =
        Console::start("127.0.0.1:0".parse().unwrap(), Arc::new(Mutex::new(status))).unwrap();
    let page = get(&console, "/");
    assert!(!page.contains("</script><script>alert(1)"));
}
