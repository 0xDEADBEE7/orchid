//! Exercise registry publication, lock contention and recovery.
use orchid::{Child, Session, Status, Store};
use std::{fs, sync::mpsc, thread, time::Duration};

fn family() -> (tempfile::TempDir, Store, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).unwrap();
    let parent = Session::new(None, None, None);
    store.create(&parent).unwrap();
    let id = parent.metadata.id;
    let child = new_child(&store, &id);
    (dir, store, id, child)
}

fn new_child(store: &Store, parent: &str) -> String {
    let mut child = Session::new(None, None, None);
    child.metadata.parent = Some(parent.into());
    store.create(&child).unwrap();
    child.metadata.id
}

fn check(store: &Store, parent: &str, child: &str, version: u64) -> Child {
    let registry = store.metadata(parent).unwrap().children;
    let entry = &registry[child];
    let saved = store.metadata(child).unwrap();
    assert_eq!(entry.id, child);
    assert_eq!(entry.status, saved.status);
    assert_eq!(entry.updated_at, saved.updated_at);
    assert_eq!(entry.termination_reason, saved.termination_reason);
    assert_eq!(entry.version, version);
    assert_eq!(saved.parent_version, Some(version));
    entry.clone()
}

#[test]
fn every_published_child_save_counts_and_reads_do_not() {
    let (_dir, store, parent, child) = family();
    assert_eq!(check(&store, &parent, &child, 1).status, Status::Idle);
    let event = Session::message("user", "start".into());
    let mut worker = store.deliver(&child, event, true).unwrap().unwrap();
    assert_eq!(check(&store, &parent, &child, 2).status, Status::Running);
    store.save(&worker).unwrap();
    store.save(&worker).unwrap();
    check(&store, &parent, &child, 4);
    let queued = Session::message("user", "later".into());
    assert!(store.deliver(&child, queued, false).unwrap().is_none());
    check(&store, &parent, &child, 4);
    store.drain(&mut worker).unwrap();
    check(&store, &parent, &child, 5);
    worker.metadata.termination_reason = Some("failed request".into());
    store.finish(&mut worker, Status::Failed).unwrap();
    let entry = check(&store, &parent, &child, 6);
    assert_eq!(entry.status, Status::Failed);
    assert_eq!(entry.termination_reason.as_deref(), Some("failed request"));
    assert_eq!(worker.metadata.parent_version, Some(6));
    store.update_with_prompt(&child, "changed", |_| {}).unwrap();
    store
        .update(&child, |s| s.metadata.label = Some("new".into()))
        .unwrap();
    check(&store, &parent, &child, 8);
    let event = Session::message("user", "retry".into());
    store.deliver(&child, event, true).unwrap();
    assert_eq!(check(&store, &parent, &child, 9).termination_reason, None);
    store.update(&child, |s| s.metadata.pid = None).unwrap();
    store.reconcile(&child).unwrap();
    let lost = check(&store, &parent, &child, 11);
    assert_eq!(
        lost.termination_reason.as_deref(),
        Some("worker process disappeared")
    );
    assert!(store.load(&parent).unwrap().events.is_empty());
}

#[test]
fn child_waits_for_the_parent_writer_without_touching_its_transcript() {
    let (dir, store, parent, child) = family();
    let root = dir.path().join("sessions").join(&parent);
    fs::write(root.join("events.jsonl"), "unreadable transcript").unwrap();
    fs::create_dir(root.join("events.jsonl.tmp")).unwrap();
    let lock = fs::File::open(root.join(".flock")).unwrap();
    lock.lock().unwrap();
    let (tx, rx) = mpsc::channel();
    let writer = store.clone();
    let id = child.clone();
    let handle = thread::spawn(move || {
        tx.send(()).unwrap();
        writer
            .update(&id, |s| s.metadata.status = Status::Cancelled)
            .unwrap();
        tx.send(()).unwrap();
    });
    rx.recv().unwrap();
    assert_eq!(
        rx.recv_timeout(Duration::from_millis(100)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    check(&store, &parent, &child, 1);
    drop(lock);
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
    handle.join().unwrap();
    assert_eq!(check(&store, &parent, &child, 2).status, Status::Cancelled);
    assert_eq!(
        fs::read_to_string(root.join("events.jsonl")).unwrap(),
        "unreadable transcript"
    );
}

#[test]
fn concurrent_children_and_a_stale_parent_worker_keep_every_update() {
    let (_dir, store, parent, first) = family();
    let stale = store.load(&parent).unwrap();
    let workers = (0..8)
        .map(|_| {
            let store = store.clone();
            let parent = parent.clone();
            thread::spawn(move || {
                let child = new_child(&store, &parent);
                for _ in 0..6 {
                    store
                        .append_event(&child, Session::message("user", "hi".into()))
                        .unwrap();
                }
                child
            })
        })
        .collect::<Vec<_>>();
    for _ in 0..6 {
        store.save(&stale).unwrap();
    }
    let ids = workers
        .into_iter()
        .map(|t| t.join().unwrap())
        .collect::<Vec<_>>();
    store.save(&stale).unwrap();
    assert_eq!(store.metadata(&parent).unwrap().children.len(), 9);
    for id in ids {
        check(&store, &parent, &id, 7);
    }
    check(&store, &parent, &first, 1);
}

#[test]
fn only_direct_children_are_recorded_and_archiving_detaches_them() {
    let (_dir, store, parent, child) = family();
    let grandchild = new_child(&store, &child);
    store
        .update(&grandchild, |s| s.metadata.status = Status::Failed)
        .unwrap();
    check(&store, &child, &grandchild, 2);
    check(&store, &parent, &child, 1);
    assert_eq!(store.metadata(&parent).unwrap().children.len(), 1);
    let stale = store.load(&parent).unwrap();
    store.archive(&child).unwrap();
    store.save(&stale).unwrap();
    assert!(store.metadata(&parent).unwrap().children.is_empty());
    store
        .append_event(&grandchild, Session::message("user", "continue".into()))
        .unwrap();
    assert!(store.metadata(&child).is_err());
}

#[test]
fn failed_staging_leaves_both_sessions_and_the_version_untouched() {
    let (dir, store, parent, child) = family();
    let base = dir.path().join("sessions");
    let original = store.load(&child).unwrap();
    for id in [&parent, &child] {
        let blocked = base.join(id).join("metadata.json.tmp");
        fs::create_dir(&blocked).unwrap();
        assert!(store
            .append_event(&child, Session::message("user", "new".into()))
            .is_err());
        fs::remove_dir(blocked).unwrap();
        assert_eq!(store.load(&child).unwrap(), original);
        check(&store, &parent, &child, 1);
    }
    let blocked = base.join(&parent).join("metadata.json.tmp");
    fs::create_dir(&blocked).unwrap();
    let mut other = Session::new(None, None, None);
    other.metadata.parent = Some(parent.clone());
    assert!(store.create(&other).is_err());
    assert!(!base.join(&other.metadata.id).exists());
    assert!(store.archive(&child).is_err());
    fs::remove_dir(blocked).unwrap();
    store.save(&original).unwrap();
    check(&store, &parent, &child, 2);
}

#[test]
fn legacy_links_and_interrupted_publications_rebuild_from_child_metadata() {
    let (dir, store, parent, child) = family();
    let root = dir.path().join("sessions").join(&parent);
    let path = root.join("metadata.json");
    let mut raw: serde_json::Value = orchid::config::read_json(&path).unwrap();
    raw.as_object_mut().unwrap().remove("children");
    fs::write(&path, raw.to_string()).unwrap();
    check(&store, &parent, &child, 1);
    let all = store.list_metadata().unwrap();
    let listed = all.iter().find(|m| m.id == parent).unwrap();
    assert_eq!(listed.children[&child].version, 1);
    assert_eq!(fs::read_to_string(&path).unwrap(), raw.to_string());
    store.save(&store.load(&parent).unwrap()).unwrap();
    let old = fs::read(&path).unwrap();
    store
        .update(&child, |s| s.metadata.status = Status::Failed)
        .unwrap();
    fs::rename(&path, root.join("metadata.json.tmp")).unwrap();
    fs::write(&path, old).unwrap();
    assert_eq!(check(&store, &parent, &child, 2).status, Status::Failed);
    let blocked = dir
        .path()
        .join("sessions")
        .join(&child)
        .join("metadata.json.tmp");
    fs::create_dir(&blocked).unwrap();
    assert!(store.update(&child, |_| {}).is_err());
    fs::remove_dir(blocked).unwrap();
    check(&store, &parent, &child, 2);
    store.update(&child, |_| {}).unwrap();
    check(&store, &parent, &child, 3);
}

#[test]
fn editing_a_child_cannot_redirect_a_locked_write_or_reparent_it() {
    let (_dir, store, parent, child) = family();
    let before = store.metadata(&parent).unwrap();
    assert!(store
        .update(&child, |s| s.metadata.id = parent.clone())
        .is_err());
    assert!(store
        .update_with_prompt(&child, "new", |s| s.metadata.parent = None)
        .is_err());
    assert_eq!(store.metadata(&parent).unwrap(), before);
    check(&store, &parent, &child, 1);
}

#[test]
fn a_prompt_edit_does_not_make_the_automatic_workspace_permanent() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let store = Store::new(&root).unwrap();
    let session = Session::new(None, Some(root.to_str().unwrap().into()), None);
    let id = &session.metadata.id;
    store.create(&session).unwrap();
    store
        .update_with_prompt(id, "updated prompt", |_| {})
        .unwrap();
    let new = root.join("sessions");
    let moved = store
        .update(id, |s| {
            s.metadata.working_dir = Some(new.to_str().unwrap().into())
        })
        .unwrap();
    assert_eq!(moved.metadata.agent.workspace, Some(vec![new]));
}
