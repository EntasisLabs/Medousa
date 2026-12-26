use super::*;
use serde_json::json;

const ECHO: &str = r#"query Echo { core.echo(message: "ready") { message } }"#;
fn fixture(source: &str) -> (Snapshot, Proposal) {
    let saved = Script {
        id: "echo".into(),
        version: 1,
        body_hash: digest(source.as_bytes()),
    };
    let p = Proposal {
        workshop: "auth_a".into(),
        work_id: WorkId::parse_storage("work-a").unwrap(),
        subscriber: "review".into(),
        expected_revision: 0,
        after_seq: 5,
        predicate: Predicate::Accepted { disposition: None },
        script: saved.clone(),
    };
    (
        Snapshot {
            authority: p.workshop.clone(),
            saved,
            declared_modules: vec![],
            source: source.into(),
            catalog: grapheme_sdk::discover_module_manifests(),
            allowed: vec![],
        },
        p,
    )
}
fn request(s: &Snapshot, p: Proposal) -> DryRun {
    DryRun{binding:s.validate(&p).unwrap().binding,proposal:p,event:serde_json::from_value(json!({"version":1,"id":"work-a:6:accepted","workshop":"auth_a","work_id":"work-a","origin":"forge","causation":"op-a","at":"2026-01-01T00:00:00Z","fact":{"type":"forge.project.accepted","disposition":"branch_preserved"}})).unwrap()}
}
#[test]
fn old_source_and_explicit_import_preview_without_arguments() {
    for source in [ECHO, &format!("import core from \"grapheme/core\"\n{ECHO}")] {
        let (s, p) = fixture(source);
        let req = request(&s, p);
        let out = serde_json::to_value(s.dry_run(&req).unwrap()).unwrap();
        assert_eq!(out["status"], "preview");
        assert_eq!(out["plan"]["revision"], 1);
        assert_eq!(out["plan"]["operations"], json!(["core.echo"]));
        assert!(!out.to_string().contains("ready"));
        assert!(out.to_string().len() < 1024);
    }
}
#[test]
fn real_diagnostics_and_unknown_modules() {
    let (s, p) = fixture("query Broken {");
    let Err(InvalidSource(d)) = s.validate(&p) else {
        panic!()
    };
    assert_eq!(d[0].kind, "parse");
    assert!(d[0].span.is_some());
    for source in [
        "query Q { missing.op() }",
        &format!("import missing from \"grapheme/missing\"\n{ECHO}"),
    ] {
        let (s, p) = fixture(source);
        assert!(matches!(s.validate(&p), Err(MissingModule)));
    }
    let (mut s, p) = fixture(ECHO);
    s.declared_modules.push("absent".into());
    assert!(matches!(s.validate(&p), Err(MissingModule)));
    s.declared_modules.clear();
    s.catalog
        .iter_mut()
        .find(|m| m.module_id == "core")
        .unwrap()
        .exported_ops
        .clear();
    assert!(matches!(s.validate(&p), Err(MissingOperation)));
}
#[test]
fn proposal_drift() {
    let (s, p) = fixture(ECHO);
    for change in [
        |p: &mut Proposal| p.expected_revision += 1,
        |p: &mut Proposal| p.after_seq += 1,
        |p: &mut Proposal| p.subscriber.push('b'),
        |p: &mut Proposal| p.predicate = Predicate::Merged,
        |p: &mut Proposal| p.work_id = WorkId::new(),
    ] {
        let mut r = request(&s, p.clone());
        change(&mut r.proposal);
        assert!(matches!(s.dry_run(&r), Err(BindingDrift)));
    }
    let mut r = request(&s, p);
    r.proposal.workshop.push('b');
    assert!(matches!(s.dry_run(&r), Err(InvalidProposal)));
}
#[test]
fn rechecks_snapshot_and_permissions() {
    let (mut s, p) = fixture(ECHO);
    let r = request(&s, p);
    s.saved.version += 1;
    assert!(matches!(s.dry_run(&r), Err(ScriptDrift)));
    s.saved.version -= 1;
    s.source.push(' ');
    assert!(matches!(s.dry_run(&r), Err(ScriptDrift)));
    s.source.pop();
    s.allowed.push("http".into());
    assert!(matches!(s.dry_run(&r), Err(NotAllowed)));
    s.allowed.push("core".into());
    assert!(matches!(s.dry_run(&r), Err(BindingDrift)));
    s.allowed.clear();
    let idx = s
        .catalog
        .iter()
        .position(|m| m.module_id == "core")
        .unwrap();
    s.catalog[idx].limits.max_cpu_ms += 1;
    assert!(matches!(s.dry_run(&r), Err(BindingDrift)));
    s.catalog[idx].abi = ModuleAbi::WasixV1;
    assert!(matches!(s.dry_run(&r), Err(NotAllowed)));
    s.catalog[idx].abi = ModuleAbi::MirV1;
    s.catalog[idx]
        .exported_ops
        .iter_mut()
        .find(|o| o.op == "echo")
        .unwrap()
        .effect = EffectKind::Control;
    assert!(matches!(s.dry_run(&r), Err(NotAllowed)));
}
#[test]
fn exact_event_and_exclusive_cutoff() {
    let (s, p) = fixture(ECHO);
    let mut r = request(&s, p);
    let mut extra = serde_json::to_value(&r.event).unwrap();
    extra["destination"] = json!("bad");
    assert!(serde_json::from_value::<Envelope>(extra).is_err());
    r.event.id = "work-a:5:accepted".into();
    assert!(matches!(s.dry_run(&r), Err(NoMatch)));
    r.event.id = "work-a:6:merged".into();
    assert!(matches!(s.dry_run(&r), Err(InvalidEvent)));
    r.event.id = "work-a:6:accepted".into();
    r.event.workshop.push('x');
    assert!(matches!(s.dry_run(&r), Err(InvalidEvent)));
    r.event.workshop.pop();
    r.proposal.predicate = Predicate::Merged;
    r.binding = s.validate(&r.proposal).unwrap().binding;
    assert!(matches!(s.dry_run(&r), Err(NoMatch)));
}
#[test]
fn limits_and_no_host_execution() {
    for source in ["x".repeat(4097), "{".repeat(33)] {
        let (s, p) = fixture(&source);
        assert!(matches!(s.validate(&p), Err(Limit)));
    }
    let (mut s, p) = fixture("query Q { shell.run(command: \"exit 1\") }");
    let mut shell = s
        .catalog
        .iter()
        .find(|m| m.module_id == "core")
        .unwrap()
        .clone();
    shell.module_id = "shell".into();
    shell.exported_ops[0].op = "run".into();
    s.catalog.push(shell);
    assert!(matches!(s.validate(&p), Err(NotAllowed)));
}

#[test]
fn documented_requests_match_and_deny_extra_authority() {
    let guide = include_str!("../../../docs/guides/grapheme-preview.md");
    let mut examples = guide
        .split("```json\n")
        .skip(1)
        .map(|part| part.split("```").next().unwrap());
    let mut p: Proposal = serde_json::from_str(examples.next().unwrap()).unwrap();
    let mut r: DryRun = serde_json::from_str(examples.next().unwrap()).unwrap();
    let (s, _) = fixture(ECHO);
    p.script = s.saved.clone();
    r.proposal.script = p.script.clone();
    r.binding = s.validate(&p).unwrap().binding;
    assert!(matches!(s.dry_run(&r), Ok(Outcome::Preview { .. })));
    p.expected_revision = 64;
    assert!(matches!(s.validate(&p), Err(InvalidProposal)));
    let mut wire = serde_json::to_value(&p).unwrap();
    wire["grant"] = json!(true);
    assert!(serde_json::from_value::<Proposal>(wire).is_err());
}
